use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OwnedMutexGuard};

use crate::{
    error::AppError,
    models::{
        app_settings::{MAX_IMAGE_PROCESSING_CORE_LIMIT, MIN_IMAGE_PROCESSING_CORE_LIMIT},
        capture::CaptureItem,
        diagnostics::{LogLevel, LogRecord},
    },
    services::{capture_service, image_processing_service, log_service, timing::elapsed_ms},
};

/// Longest edge of generated thumbnails. 320px keeps text in annotated views
/// barely readable while staying a few KB as JPEG.
const MAX_DIMENSION: u32 = 320;
const JPEG_QUALITY: u8 = 80;

/// Run the size maintenance only every N writes to avoid scanning the
/// directory on every thumbnail.
const MAINTENANCE_INTERVAL: u64 = 64;

static WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Bounds concurrent thumbnail decoding so a page of placeholders cannot
/// spike CPU/RAM (each decode is a ~30MB buffer for a 3.6K screenshot).
struct GenerationLimiter {
    state: std::sync::Mutex<(usize, usize)>, // (active, limit)
    changed: Notify,
}

struct GenerationPermit(Arc<GenerationLimiter>);

impl Drop for GenerationPermit {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.0 -= 1;
        drop(state);
        self.0.changed.notify_waiters();
    }
}

impl GenerationLimiter {
    fn new(limit: u32) -> Self {
        Self {
            state: std::sync::Mutex::new((0, limit.max(1) as usize)),
            changed: Notify::new(),
        }
    }

    fn try_acquire(self: &Arc<Self>) -> Option<GenerationPermit> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.0 >= state.1 {
            return None;
        }
        state.0 += 1;
        Some(GenerationPermit(Arc::clone(self)))
    }

    async fn acquire(self: &Arc<Self>) -> GenerationPermit {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            // Register before checking to avoid missing a release/resize.
            changed.as_mut().enable();
            if let Some(permit) = self.try_acquire() {
                return permit;
            }
            changed.await;
        }
    }

    fn set_limit(&self, limit: u32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.1 = limit.max(1) as usize;
        drop(state);
        // Existing work retains its slot. After a reduction, new work waits
        // until active work drains below the new bound.
        self.changed.notify_waiters();
    }
}

static GENERATION_LIMIT: LazyLock<Arc<GenerationLimiter>> =
    LazyLock::new(|| Arc::new(GenerationLimiter::new(1)));

fn generation_limit() -> Arc<GenerationLimiter> {
    Arc::clone(&GENERATION_LIMIT)
}

/// Thumbnail concurrency follows the same normalized limit as image codecs
/// and Python processing. There is no separate four-generation cap.
pub fn thumbnail_generation_limit(core_limit: u32) -> u32 {
    core_limit.clamp(
        MIN_IMAGE_PROCESSING_CORE_LIMIT,
        MAX_IMAGE_PROCESSING_CORE_LIMIT,
    )
}

/// Applies the user's image-processing core limit to thumbnail decoding.
pub fn set_processing_parallelism(core_limit: u32) {
    GENERATION_LIMIT.set_limit(thumbnail_generation_limit(core_limit));
}

pub fn thumbnail_cache_dir(root: &Path) -> PathBuf {
    root.join("thumbnails")
}

pub fn cache_path(root: &Path, item_id: &str, variant: &str) -> PathBuf {
    thumbnail_cache_dir(root).join(format!("{item_id}-{variant}.jpg"))
}

/// Only the lifecycle that produces this variant can invalidate it. Original
/// images are tracked by their source fingerprint, never by archive timestamps.
pub fn capture_generation(
    variant: &str,
    processing_version: i64,
    processed_at: Option<&str>,
    archived_at: Option<&str>,
) -> String {
    match variant {
        "source" => "source".to_owned(),
        "destination" => format!("archive:{}", archived_at.unwrap_or("")),
        _ => format!(
            "derived:{processing_version}:{}",
            processed_at.unwrap_or("")
        ),
    }
}

/// Bounded source identity: stat plus three 4 KiB samples. Processing callers
/// can additionally supply their durable generation to cover metadata-preserving
/// rewrites outside the sampled regions without hashing full screenshots on hits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SourceFingerprint {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    change_identity: String,
    samples: Vec<u8>,
    generation: String,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct CacheMetadata {
    // v2 is written only after decoding this source. v1 could adopt unrelated
    // legacy JPEGs by timestamp and cannot be treated as proven source identity.
    #[serde(default)]
    version: u32,
    source: SourceFingerprint,
    thumbnail_sha256: Vec<u8>,
}

fn read_cache_metadata(sidecar: &Path) -> Option<CacheMetadata> {
    let bytes = std::fs::read(sidecar).ok()?;
    let metadata: CacheMetadata = serde_json::from_slice(&bytes).ok()?;
    (metadata.version == 2).then_some(metadata)
}

fn read_paired_thumbnail(cache: &Path, metadata: &CacheMetadata) -> Option<Vec<u8>> {
    let bytes = std::fs::read(cache).ok()?;
    // Verify the JPEG and sidecar belong together after a two-file publish.
    (Sha256::digest(&bytes)[..] == metadata.thumbnail_sha256[..]).then_some(bytes)
}

fn fingerprint(source: &Path, generation: &str) -> Result<SourceFingerprint, AppError> {
    let mut file = std::fs::File::open(source)
        .map_err(|error| AppError::Image(format!("cannot open {}: {error}", source.display())))?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    let change_identity = {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}",
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )
    };
    #[cfg(not(unix))]
    let change_identity = String::new();
    let mut hash = Sha256::new();
    let mut sample = [0_u8; 4096];
    let length = metadata.len().min(sample.len() as u64) as usize;
    for offset in [
        0,
        metadata.len().saturating_sub(length as u64) / 2,
        metadata.len().saturating_sub(length as u64),
    ] {
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut sample[..length])?;
        hash.update(&sample[..length]);
    }
    Ok(SourceFingerprint {
        path: source.to_path_buf(),
        size: metadata.len(),
        modified: metadata.modified()?,
        created: metadata.created().ok(),
        change_identity,
        samples: hash.finalize().to_vec(),
        generation: generation.to_owned(),
    })
}

/// Segment timings of one thumbnail read, reported to diagnostics by the read
/// commands. A cache hit shows up as decode_ms == 0 with cache_hit == true.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThumbnailReadTiming {
    /// Waiting for a generation slot on the fingerprint-checked path.
    pub permit_wait_ms: f64,
    /// Cache validation: source fingerprints, sidecar parse and byte hashing.
    pub lookup_ms: f64,
    /// Decoding the original and encoding the JPEG (cache misses only).
    pub decode_ms: f64,
    /// Metadata build and JPEG/sidecar publication (no directory maintenance).
    pub publish_ms: f64,
    pub cache_hit: bool,
    pub lock_hold_ms: f64,
}

pub struct ThumbnailRead {
    pub bytes: Vec<u8>,
    pub timing: ThumbnailReadTiming,
}

/// Decoded thumbnail awaiting a brief capture-lock generation check before
/// being published to the local cache directory.
pub struct PendingThumbnailPublish {
    cache: PathBuf,
    cache_limit_bytes: u64,
    bytes: Vec<u8>,
    source: SourceFingerprint,
    observed_pair: Option<CacheMetadata>,
    timing: ThumbnailReadTiming,
}

pub enum PreparedThumbnail {
    Hit(ThumbnailRead),
    Generated(Box<PendingThumbnailPublish>),
}

/// Coordinates the two short capture locks; source I/O and decoding stay outside.
pub async fn read_capture_thumbnail(
    app: &tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    input: crate::models::capture::ReadCaptureImageInput,
) -> Result<Vec<u8>, AppError> {
    use tauri::Manager;

    let started = Instant::now();
    let capture_item_id = input.capture_item_id.trim();
    let variant = input.variant.trim();
    // Phase 1: briefly lock the capture to take a consistent item/generation
    // snapshot, then drop the lock before any disk or NAS I/O so slow storage
    // cannot head-of-line block other reads or mutations on the same capture.
    let guard_started = Instant::now();
    let (item, generation, guard_ms, item_ms, mut guard_hold_ms) = {
        let _guard = crate::services::capture_operation_service::lock(pool, capture_item_id).await;
        let guard_ms = elapsed_ms(guard_started);
        let held_started = Instant::now();
        crate::services::capture_operation_service::ensure_available(pool, capture_item_id).await?;
        let item_started = Instant::now();
        let item = capture_service::get_item(pool, capture_item_id).await?;
        let item_ms = elapsed_ms(item_started);
        let generation = capture_generation(
            variant,
            item.processing_version,
            item.processed_at.as_deref(),
            item.archived_at.as_deref(),
        );
        (
            item,
            generation,
            guard_ms,
            item_ms,
            elapsed_ms(held_started),
        )
    };
    let fast_started = Instant::now();
    let cached = if variant == "source" {
        None
    } else if let Ok(root) = app.path().app_local_data_dir() {
        try_read_cached_fast(&root, &item, variant, &generation).await
    } else {
        None
    };
    let fast = cached.is_some();
    let mut guard_ms = guard_ms;
    let (read, identity, validate_ms, settings_ms, thumbnail_ms) = match cached {
        Some(read) => (read, Default::default(), 0.0, 0.0, elapsed_ms(fast_started)),
        None => {
            let validate_started = Instant::now();
            let (path, identity) =
                capture_service::readable_capture_path(pool, &item, variant).await?;
            let validate_ms = elapsed_ms(validate_started);
            let cache_root = app.path().app_local_data_dir()?;
            let settings_started = Instant::now();
            let settings = crate::services::app_settings_service::get(pool).await?;
            let settings_ms = elapsed_ms(settings_started);
            let limit_bytes = (settings.thumbnail_cache_size_mb as u64).saturating_mul(1024 * 1024);
            let thumbnail_started = Instant::now();
            let prepared = prepare_thumbnail_timed(
                &cache_root,
                &item.id,
                variant,
                &path,
                limit_bytes,
                &generation,
            )
            .await?;
            let read = match prepared {
                PreparedThumbnail::Hit(read) => read,
                PreparedThumbnail::Generated(pending) => {
                    // Phase 2: briefly re-lock before writing local cache files
                    // so a stale decode cannot revive or overwrite a thumbnail
                    // after delete/reset/reprocess.
                    let recheck_guard_started = Instant::now();
                    let guard =
                        crate::services::capture_operation_service::lock(pool, capture_item_id)
                            .await;
                    guard_ms += elapsed_ms(recheck_guard_started);
                    let held_started = Instant::now();
                    crate::services::capture_operation_service::ensure_available(
                        pool,
                        capture_item_id,
                    )
                    .await?;
                    let current = capture_service::get_item(pool, capture_item_id).await?;
                    let current_generation = capture_generation(
                        variant,
                        current.processing_version,
                        current.processed_at.as_deref(),
                        current.archived_at.as_deref(),
                    );
                    let current_path = capture_service::image_path(&current, variant)?;
                    if current_generation != generation || current_path != path {
                        return Err(AppError::Conflict(
                            "图片状态已变化，请重新读取缩略图".to_owned(),
                        ));
                    }
                    publish_prepared_thumbnail(*pending, guard, held_started).await?
                }
            };
            (
                read,
                identity,
                validate_ms,
                settings_ms,
                elapsed_ms(thumbnail_started),
            )
        }
    };
    let total_ms = elapsed_ms(started);
    let timing = read.timing;
    guard_hold_ms += timing.lock_hold_ms;
    super::perf_log_service::record_event(LogRecord {
        level: LogLevel::Debug,
        module: "capture.image".to_owned(),
        message: format!(
            "variant={variant} kind=thumb bytes={} total={total_ms:.1} guard={guard_ms:.1} guard_hold={guard_hold_ms:.1} item={item_ms:.1} validate={validate_ms:.1} vstat={:.1} vread={:.1} vhash={:.1} vdb={:.1} settings={settings_ms:.1} thumb={thumbnail_ms:.1} permit={:.1} lookup={:.1} decode={:.1} publish={:.1} hit={} fast={fast}",
            read.bytes.len(),
            identity.stat_ms,
            identity.read_ms,
            identity.hash_ms,
            identity.db_ms,
            timing.permit_wait_ms,
            timing.lookup_ms,
            timing.decode_ms,
            timing.publish_ms,
            timing.cache_hit,
        ),
        event: Some("read_timing".to_owned()),
        operation_id: Some("read_capture_thumbnail".to_owned()),
        capture_item_id: Some(item.id),
        outcome: Some("ok".to_owned()),
        duration_ms: Some(total_ms),
        ..Default::default()
    });
    Ok(read.bytes)
}

/// Reuse derived thumbnails for the stored path and production generation.
/// The display lookup reads only the local cache pair.
pub(crate) async fn try_read_cached_fast(
    root: &Path,
    item: &CaptureItem,
    variant: &str,
    generation: &str,
) -> Option<ThumbnailRead> {
    let generated_at = match variant {
        "destination" if item.destination_file_state == "available" => item.archived_at.as_deref(),
        "avatar" | "annotated" => item.processed_at.as_deref(),
        _ => None,
    }?;
    let expected_path = capture_service::image_path(item, variant).ok()?;
    if generated_at.trim().is_empty() || expected_path.as_os_str().is_empty() {
        return None;
    }

    let cache = cache_path(root, &item.id, variant);
    let generation = generation.to_owned();
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let metadata = read_cache_metadata(&cache.with_extension("json"))?;
        // Compare the stored path text so relinking invalidates the old cache.
        if metadata.source.path.as_os_str() != expected_path.as_os_str()
            || metadata.source.generation != generation
        {
            return None;
        }
        let bytes = read_paired_thumbnail(&cache, &metadata)?;
        Some(ThumbnailRead {
            bytes,
            timing: ThumbnailReadTiming {
                lookup_ms: elapsed_ms(started),
                cache_hit: true,
                ..Default::default()
            },
        })
    })
    .await
    .ok()
    .flatten()
}

/// Looks up or decodes a thumbnail without publishing it to the local cache.
/// Callers can run slow disk/NAS validation and decoding without holding the
/// per-capture mutex, then briefly lock, verify the capture generation, and
/// call [`publish_prepared_thumbnail`].
pub async fn prepare_thumbnail_timed(
    root: &Path,
    item_id: &str,
    variant: &str,
    source: &Path,
    cache_limit_bytes: u64,
    generation: &str,
) -> Result<PreparedThumbnail, AppError> {
    let permit_started = Instant::now();
    let permit = generation_limit().acquire().await;
    let permit_wait_ms = elapsed_ms(permit_started);
    let cache = cache_path(root, item_id, variant);
    let source = source.to_path_buf();
    let generation = generation.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        prepare_cached_timed(&cache, &source, &generation, cache_limit_bytes, generate)
    })
    .await
    .map_err(|error| AppError::Image(format!("thumbnail task failed: {error}")))?;
    match result {
        Ok(PreparedThumbnail::Hit(mut read)) => {
            read.timing.permit_wait_ms = permit_wait_ms;
            Ok(PreparedThumbnail::Hit(read))
        }
        Ok(PreparedThumbnail::Generated(mut pending)) => {
            pending.timing.permit_wait_ms = permit_wait_ms;
            Ok(PreparedThumbnail::Generated(pending))
        }
        Err(error) => {
            log_service::record_event(LogRecord {
                level: LogLevel::Warn,
                module: "thumbnail.cache".to_owned(),
                message: "thumbnail generation failed".to_owned(),
                event: Some("generation_failed".to_owned()),
                capture_item_id: Some(item_id.to_owned()),
                outcome: Some("failed".to_owned()),
                error_code: Some("thumbnail_generation_error".to_owned()),
                ..Default::default()
            });
            Err(error)
        }
    }
}

/// Publishes a previously decoded thumbnail to local cache storage only.
/// Designed to run inside a short per-capture lock after verifying the item's
/// generation has not changed, with zero network/NAS I/O.
async fn publish_prepared_thumbnail(
    pending: PendingThumbnailPublish,
    guard: OwnedMutexGuard<()>,
    held_started: Instant,
) -> Result<ThumbnailRead, AppError> {
    tokio::task::spawn_blocking(move || {
        // The blocking writer owns the lock even if its async waiter is cancelled.
        let cache = pending.cache.clone();
        let limit = pending.cache_limit_bytes;
        let result = publish_pending(pending);
        let lock_hold_ms = elapsed_ms(held_started);
        drop(guard);
        result.map(|(mut read, published)| {
            read.timing.lock_hold_ms = lock_hold_ms;
            if published {
                schedule_maintenance(&cache, limit);
            }
            read
        })
    })
    .await
    .map_err(|error| AppError::Image(format!("thumbnail publish task failed: {error}")))?
}

fn publish_pending(pending: PendingThumbnailPublish) -> Result<(ThumbnailRead, bool), AppError> {
    let PendingThumbnailPublish {
        cache,
        bytes,
        source,
        observed_pair,
        mut timing,
        ..
    } = pending;
    let started = Instant::now();
    // Protect pairs published during decoding, while allowing a cache pair
    // already stale before decoding to be replaced.
    if let Some(metadata) = read_cache_metadata(&cache.with_extension("json")).filter(|metadata| {
        metadata.source.path == source.path
            && metadata.source.generation == source.generation
            && observed_pair.as_ref() != Some(metadata)
    }) {
        if let Some(existing) = read_paired_thumbnail(&cache, &metadata) {
            timing.publish_ms += elapsed_ms(started);
            let read = ThumbnailRead {
                bytes: if metadata.source == source {
                    existing
                } else {
                    bytes
                },
                timing,
            };
            return Ok((read, false));
        }
    }
    publish_local_pair(&cache, &source, &bytes)?;
    timing.publish_ms += elapsed_ms(started);
    Ok((ThumbnailRead { bytes, timing }, true))
}

fn schedule_maintenance(cache: &Path, limit_bytes: u64) {
    let writes = WRITE_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    if writes.is_multiple_of(MAINTENANCE_INTERVAL) {
        let parent = cache
            .parent()
            .expect("thumbnail has a cache directory")
            .to_owned();
        tokio::task::spawn_blocking(move || enforce_cache_limit(&parent, limit_bytes));
    }
}

fn prepare_cached_timed(
    cache: &Path,
    source: &Path,
    generation: &str,
    cache_limit_bytes: u64,
    decode: impl Fn(&Path) -> Result<Vec<u8>, AppError>,
) -> Result<PreparedThumbnail, AppError> {
    let started = Instant::now();
    let mut timing = ThumbnailReadTiming::default();
    let sidecar = cache.with_extension("json");
    for _ in 0..3 {
        let before = fingerprint(source, generation)?;
        let cached = read_cache_metadata(&sidecar)
            .filter(|metadata| {
                metadata.source.path == source && metadata.source.generation == generation
            })
            .and_then(|metadata| {
                let bytes = read_paired_thumbnail(cache, &metadata)?;
                Some((metadata, bytes))
            });
        let observed_pair = if let Some((metadata, bytes)) = cached {
            if metadata.source == before {
                if fingerprint(source, generation)? != before {
                    continue;
                }
                timing.cache_hit = true;
                finish_timing(&mut timing, started);
                return Ok(PreparedThumbnail::Hit(ThumbnailRead { bytes, timing }));
            }
            Some(metadata)
        } else {
            None
        };
        let decode_started = Instant::now();
        let bytes = decode(source)?;
        timing.decode_ms += elapsed_ms(decode_started);
        if fingerprint(source, generation)? != before {
            continue;
        }
        finish_timing(&mut timing, started);
        return Ok(PreparedThumbnail::Generated(Box::new(
            PendingThumbnailPublish {
                cache: cache.to_path_buf(),
                cache_limit_bytes,
                bytes,
                source: before,
                observed_pair,
                timing,
            },
        )));
    }
    Err(AppError::Image(
        "thumbnail source changed repeatedly during generation".to_owned(),
    ))
}

fn publish_local_pair(
    cache: &Path,
    source: &SourceFingerprint,
    bytes: &[u8],
) -> Result<(), AppError> {
    let sidecar = cache.with_extension("json");
    let metadata = CacheMetadata {
        version: 2,
        source: source.clone(),
        thumbnail_sha256: Sha256::digest(bytes).to_vec(),
    };
    let parent = cache.parent().expect("thumbnail has a cache directory");
    std::fs::create_dir_all(parent)?;
    let temporary = cache.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let temporary_metadata = temporary.with_extension("json.tmp");
    let publish = (|| -> Result<(), AppError> {
        std::fs::write(&temporary, bytes)?;
        std::fs::write(
            &temporary_metadata,
            serde_json::to_vec(&metadata).map_err(|error| {
                AppError::Image(format!("cannot encode thumbnail metadata: {error}"))
            })?,
        )?;
        std::fs::rename(&temporary, cache)?;
        std::fs::rename(&temporary_metadata, &sidecar)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&temporary);
    let _ = std::fs::remove_file(&temporary_metadata);
    publish?;
    Ok(())
}

/// Pass the capture processing_version (and source/derived variant identity)
/// here when available. Generation must change whenever derived files change.
/// Reads the cached thumbnail, generating and publishing it on a cache miss,
/// and reports segment timings for read-path diagnostics.
#[cfg(test)]
pub async fn read_thumbnail_timed(
    root: &Path,
    item_id: &str,
    variant: &str,
    source: &Path,
    cache_limit_bytes: u64,
    generation: &str,
) -> Result<ThumbnailRead, AppError> {
    match prepare_thumbnail_timed(
        root,
        item_id,
        variant,
        source,
        cache_limit_bytes,
        generation,
    )
    .await?
    {
        PreparedThumbnail::Hit(read) => Ok(read),
        PreparedThumbnail::Generated(pending) => {
            tokio::task::spawn_blocking(move || publish_pending(*pending))
                .await
                .map_err(|error| {
                    AppError::Image(format!("thumbnail publish task failed: {error}"))
                })?
                .map(|(read, _)| read)
        }
    }
}

/// Everything that is neither decoding nor publishing counts as cache lookup.
fn finish_timing(timing: &mut ThumbnailReadTiming, started: Instant) {
    timing.lookup_ms = (elapsed_ms(started) - timing.decode_ms - timing.publish_ms).max(0.0);
}

/// Test-only bytes-only wrapper around read_cached_timed.
#[cfg(test)]
fn read_cached(
    cache: &Path,
    source: &Path,
    generation: &str,
    cache_limit_bytes: u64,
    decode: impl Fn(&Path) -> Result<Vec<u8>, AppError>,
) -> Result<Vec<u8>, AppError> {
    read_cached_timed(cache, source, generation, cache_limit_bytes, decode)
        .map(|(bytes, _timing)| bytes)
}

#[cfg(test)]
fn read_cached_timed(
    cache: &Path,
    source: &Path,
    generation: &str,
    cache_limit_bytes: u64,
    decode: impl Fn(&Path) -> Result<Vec<u8>, AppError>,
) -> Result<(Vec<u8>, ThumbnailReadTiming), AppError> {
    let read = match prepare_cached_timed(cache, source, generation, cache_limit_bytes, decode)? {
        PreparedThumbnail::Hit(read) => read,
        PreparedThumbnail::Generated(pending) => publish_pending(*pending)?.0,
    };
    Ok((read.bytes, read.timing))
}

/// One-time relocation: earlier builds kept the thumbnail cache next to the
/// database (app data / Roaming); caches now live in the Local app directory
/// together with the other intermediate/cache folders.
pub fn migrate_legacy_cache(old_root: &Path, new_root: &Path) {
    let old_dir = thumbnail_cache_dir(old_root);
    let new_dir = thumbnail_cache_dir(new_root);
    if !old_dir.is_dir() {
        return;
    }
    if std::fs::create_dir_all(&new_dir).is_err() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&old_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        let _ = std::fs::rename(&path, new_dir.join(name));
    }
    let _ = std::fs::remove_dir(&old_dir);
}

/// Decodes the source image and encodes a small JPEG thumbnail.
/// Called on the blocking pool while holding the generation permit.
fn generate(source: &Path) -> Result<Vec<u8>, AppError> {
    image_processing_service::run(|| generate_in_pool(source))
}

fn generate_in_pool(source: &Path) -> Result<Vec<u8>, AppError> {
    // Sniff the format from the file content: some captures carry a
    // misleading extension (a PNG named .jpg), which extension-based
    // decoding rejects even though every other reader accepts the file.
    let image = image::ImageReader::open(source)
        .map_err(|error| AppError::Image(format!("cannot open {}: {error}", source.display())))?
        .with_guessed_format()
        .map_err(|error| AppError::Image(format!("cannot sniff {}: {error}", source.display())))?
        .decode()
        .map_err(|error| AppError::Image(format!("cannot decode {}: {error}", source.display())))?;
    let thumb = image.thumbnail(MAX_DIMENSION, MAX_DIMENSION);
    let mut bytes = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    thumb
        .write_with_encoder(encoder)
        .map_err(|error| AppError::Image(format!("cannot encode thumbnail: {error}")))?;
    Ok(bytes)
}

/// Evicts the oldest cache files until the directory fits the budget.
/// Best-effort: failures are ignored so a broken cache never blocks reads.
pub fn enforce_cache_limit(dir: &Path, limit_bytes: u64) {
    let evict_to = (limit_bytes as u128 * 3 / 4) as u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "tmp") || !path.is_file() {
                return None;
            }
            // Reset/deletion in older callers only removes the deterministic
            // JPEG. Sweep its orphan sidecar even below the byte budget.
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
                && !path.with_extension("jpg").is_file()
            {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            let modified = entry
                .metadata()
                .ok()?
                .modified()
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    let total: u64 = files
        .iter()
        .filter_map(|(_, path)| std::fs::metadata(path).ok().map(|meta| meta.len()))
        .sum();
    if total <= limit_bytes {
        return;
    }
    files.sort_by_key(|(modified, _)| *modified);
    let mut remaining = total;
    let mut removed_files = 0_u32;
    for (_, path) in files {
        if remaining <= evict_to {
            break;
        }
        let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if std::fs::remove_file(&path).is_ok() {
            remaining = remaining.saturating_sub(bytes);
            removed_files = removed_files.saturating_add(1);
            if path.extension().is_some_and(|extension| extension == "jpg") {
                let sidecar = path.with_extension("json");
                let sidecar_bytes = std::fs::metadata(&sidecar)
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                if std::fs::remove_file(sidecar).is_ok() {
                    remaining = remaining.saturating_sub(sidecar_bytes);
                    removed_files = removed_files.saturating_add(1);
                }
            }
        }
    }
    if removed_files > 0 {
        log_service::record_event(LogRecord {
            level: LogLevel::Info,
            module: "thumbnail.cache".to_owned(),
            message: format!(
                "evicted {removed_files} thumbnail files and reclaimed {} bytes",
                total.saturating_sub(remaining)
            ),
            event: Some("eviction_completed".to_owned()),
            outcome: Some("succeeded".to_owned()),
            ..Default::default()
        });
    }
}

/// Total bytes currently stored in the thumbnail cache directory.
pub fn cache_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageBuffer;
    use tempfile::tempdir;

    /// Test-local convenience wrapper: no durable generation hint.
    async fn read_thumbnail(
        root: &Path,
        item_id: &str,
        variant: &str,
        source: &Path,
        cache_limit_bytes: u64,
    ) -> Result<Vec<u8>, AppError> {
        Ok(
            read_thumbnail_timed(root, item_id, variant, source, cache_limit_bytes, "")
                .await?
                .bytes,
        )
    }

    fn write_test_png(path: &Path, width: u32, height: u32) {
        let buffer: ImageBuffer<image::Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_fn(width, height, |x, y| {
                image::Rgba([(x % 255) as u8, (y % 255) as u8, 128, 255])
            });
        buffer.save(path).expect("save test png");
    }

    #[tokio::test]
    async fn generates_and_caches_thumbnail() {
        let dir = tempdir().expect("temp dir");
        let source = dir.path().join("source.png");
        write_test_png(&source, 1200, 800);
        let app_data = dir.path().join("app-data");

        let first = read_thumbnail(&app_data, "item-1", "source", &source, 10 * 1024 * 1024)
            .await
            .expect("first read");
        let second = read_thumbnail(&app_data, "item-1", "source", &source, 10 * 1024 * 1024)
            .await
            .expect("cached read");

        assert_eq!(first, second);
        assert!(!first.is_empty());
        let image = image::load_from_memory(&first).expect("valid jpeg");
        assert_eq!(image.width(), 320);
        assert_eq!(image.height(), 213);
        assert!(cache_path(&app_data, "item-1", "source").is_file());
    }

    #[test]
    fn original_cache_survives_reprocessing_and_archiving_other_variants() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("source.png");
        write_test_png(&source, 80, 40);
        let cache = cache_path(dir.path(), "item", "source");
        let first = capture_generation("source", 0, None, None);
        let after = capture_generation("source", 3, Some("processed"), Some("archived"));
        let expected = read_cached(&cache, &source, &first, u64::MAX, generate).unwrap();
        assert_eq!(
            read_cached(&cache, &source, &after, u64::MAX, |_| panic!(
                "unchanged original must hit"
            ))
            .unwrap(),
            expected
        );
        assert_eq!(
            capture_generation("avatar", 1, Some("processed"), None),
            capture_generation("avatar", 1, Some("processed"), Some("archived"))
        );
        assert_ne!(
            capture_generation("avatar", 1, Some("old"), None),
            capture_generation("avatar", 1, Some("new"), None)
        );
        assert_ne!(
            capture_generation("destination", 1, None, Some("old")),
            capture_generation("destination", 1, None, Some("new"))
        );
    }

    #[tokio::test]
    async fn replaced_derived_file_at_same_path_regenerates() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 400, 200);
        let first = read_thumbnail(dir.path(), "item", "avatar", &source, u64::MAX)
            .await
            .unwrap();
        // Atomic replacement can preserve size/mtime. Sample content and file
        // identity supplement timestamps; normal in-place writes work as well.
        let replacement = dir.path().join("replacement.png");
        image::RgbImage::from_pixel(400, 200, image::Rgb([240, 20, 30]))
            .save(&replacement)
            .unwrap();
        let original_time = std::fs::metadata(&source).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(original_time)
            .unwrap();
        std::fs::rename(&replacement, &source).unwrap();
        let second = read_thumbnail(dir.path(), "item", "avatar", &source, u64::MAX)
            .await
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(second, generate(&source).unwrap());
    }

    #[tokio::test]
    async fn timed_read_distinguishes_cache_hits_from_generation() {
        let dir = tempdir().expect("temp dir");
        let source = dir.path().join("source.png");
        write_test_png(&source, 800, 480);

        let first = read_thumbnail_timed(dir.path(), "item", "source", &source, u64::MAX, "source")
            .await
            .expect("first read");
        assert!(!first.timing.cache_hit);
        assert!(
            first.timing.decode_ms > 0.0,
            "a cache miss must report decode time"
        );
        assert!(first.timing.lookup_ms >= 0.0);
        assert!(first.timing.publish_ms >= 0.0);

        let second =
            read_thumbnail_timed(dir.path(), "item", "source", &source, u64::MAX, "source")
                .await
                .expect("second read");
        assert!(second.timing.cache_hit);
        assert_eq!(second.timing.decode_ms, 0.0);
        assert!(
            second.timing.lookup_ms > 0.0,
            "a cache hit still validates the cache"
        );
        assert_eq!(first.bytes, second.bytes);
    }

    #[test]
    fn thumbnail_parallelism_follows_the_core_limit_with_bounds() {
        assert_eq!(thumbnail_generation_limit(0), 1);
        assert_eq!(thumbnail_generation_limit(1), 1);
        assert_eq!(thumbnail_generation_limit(3), 3);
        assert_eq!(thumbnail_generation_limit(8), 8);
        assert_eq!(thumbnail_generation_limit(32), 32);
        assert_eq!(thumbnail_generation_limit(128), 32);
    }

    #[test]
    fn legacy_cache_cannot_bless_a_replaced_source_with_an_old_timestamp() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 80, 40);
        let old_time = std::fs::metadata(&source).unwrap().modified().unwrap();
        let cache = cache_path(dir.path(), "item", "avatar");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let old_bytes = generate(&source).unwrap();
        std::fs::write(&cache, &old_bytes).unwrap();
        image::RgbImage::from_pixel(80, 40, image::Rgb([240, 10, 10]))
            .save(&source)
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let fresh = read_cached(&cache, &source, "new", u64::MAX, generate).unwrap();
        assert_ne!(fresh, old_bytes);
        assert_eq!(fresh, generate(&source).unwrap());
        assert_eq!(
            read_cached(&cache, &source, "new", u64::MAX, |_| panic!(
                "verified cache should hit"
            ))
            .unwrap(),
            fresh
        );
    }

    #[tokio::test]
    async fn resizing_counts_existing_work_and_cancelled_waiters() {
        use std::time::Duration;
        let limiter = Arc::new(GenerationLimiter::new(4));
        let mut permits: Vec<_> = (0..4).map(|_| limiter.try_acquire().unwrap()).collect();
        limiter.set_limit(4);
        assert!(limiter.try_acquire().is_none());
        limiter.set_limit(1);
        permits.truncate(1);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), limiter.acquire())
                .await
                .is_err()
        );
        permits.clear();
        let first = limiter.try_acquire().unwrap();
        assert!(limiter.try_acquire().is_none());
        limiter.set_limit(2);
        let second = limiter.acquire().await;
        assert!(limiter.try_acquire().is_none());
        drop((first, second));
        assert_eq!(limiter.state.lock().unwrap().0, 0);
    }

    #[test]
    fn previously_adopted_sidecar_is_revalidated_once() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 80, 40);
        let cache = cache_path(dir.path(), "item", "avatar");
        read_cached(&cache, &source, "new", u64::MAX, generate).unwrap();
        let sidecar = cache.with_extension("json");
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
        metadata.as_object_mut().unwrap().remove("version");
        std::fs::write(&sidecar, serde_json::to_vec(&metadata).unwrap()).unwrap();
        let calls = std::cell::Cell::new(0);
        let expected = read_cached(&cache, &source, "new", u64::MAX, |path| {
            calls.set(calls.get() + 1);
            generate(path)
        })
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(
            read_cached(&cache, &source, "new", u64::MAX, |_| panic!(
                "must not repeatedly regenerate"
            ))
            .unwrap(),
            expected
        );
    }

    #[test]
    fn legacy_mismatched_and_new_generation_caches_regenerate() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 80, 40);
        let cache = cache_path(dir.path(), "item", "avatar");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, b"legacy JPEG without metadata").unwrap();
        let fresh = read_cached(&cache, &source, "1", u64::MAX, generate).unwrap();
        assert_eq!(fresh, generate(&source).unwrap());
        assert_eq!(
            read_cached(&cache, &source, "1", u64::MAX, |_| panic!(
                "cache hit must not decode"
            ))
            .unwrap(),
            fresh
        );
        std::fs::write(&cache, b"JPEG from interrupted publication").unwrap();
        assert_eq!(
            read_cached(&cache, &source, "1", u64::MAX, generate).unwrap(),
            fresh
        );
        let decoded = std::cell::Cell::new(false);
        read_cached(&cache, &source, "2", u64::MAX, |path| {
            decoded.set(true);
            generate(path)
        })
        .unwrap();
        assert!(
            decoded.get(),
            "a new processing generation must miss even with unchanged metadata"
        );
    }

    #[test]
    fn source_changed_during_decode_cannot_publish_stale_thumbnail() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 80, 40);
        let cache = cache_path(dir.path(), "item", "avatar");
        let calls = std::cell::Cell::new(0);
        let result = read_cached(&cache, &source, "1", u64::MAX, |path| {
            let bytes = generate(path)?;
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                write_test_png(path, 40, 80);
            }
            Ok(bytes)
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(result, generate(&source).unwrap());
        assert_eq!(
            result,
            read_cached(&cache, &source, "1", u64::MAX, |_| panic!(
                "fresh cache expected"
            ))
            .unwrap()
        );
    }

    #[test]
    fn continuously_changing_source_has_bounded_retries() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("avatar.png");
        write_test_png(&source, 80, 40);
        let cache = cache_path(dir.path(), "item", "avatar");
        let calls = std::cell::Cell::new(0);
        let result = read_cached(&cache, &source, "1", u64::MAX, |path| {
            let bytes = generate(path)?;
            calls.set(calls.get() + 1);
            write_test_png(path, 80 + calls.get(), 40);
            Ok(bytes)
        });
        assert!(result.is_err());
        assert_eq!(calls.get(), 3);
        assert!(!cache.exists());
    }

    #[tokio::test]
    async fn generates_a_thumbnail_when_the_extension_lies() {
        let dir = tempdir().expect("temp dir");
        let png_source = dir.path().join("source.png");
        write_test_png(&png_source, 400, 200);
        // A PNG saved under a .jpg name: extension-based decoding failed on it.
        let source = dir.path().join("mismatched.jpg");
        tokio::fs::copy(&png_source, &source)
            .await
            .expect("copy source");
        let app_data = dir.path().join("app-data");

        let bytes = read_thumbnail(&app_data, "item-2", "source", &source, 10 * 1024 * 1024)
            .await
            .expect("thumbnail from mismatched extension");

        let image = image::load_from_memory(&bytes).expect("valid jpeg");
        assert_eq!(image.width(), 320);
        assert_eq!(image.height(), 160);
    }

    #[tokio::test]
    async fn missing_source_is_a_not_found_error() {
        let dir = tempdir().expect("temp dir");
        let error = read_thumbnail(
            dir.path(),
            "item-1",
            "source",
            &dir.path().join("missing.png"),
            10 * 1024 * 1024,
        )
        .await
        .expect_err("missing source");
        assert!(matches!(error, AppError::Image(_)));
    }

    #[test]
    fn cache_maintenance_cleans_orphan_metadata_below_budget() {
        let dir = tempdir().unwrap();
        let orphan = dir.path().join("deleted-avatar.json");
        let cache = dir.path().join("kept-avatar.jpg");
        std::fs::write(&orphan, b"orphan").unwrap();
        std::fs::write(&cache, b"jpeg").unwrap();
        std::fs::write(cache.with_extension("json"), b"metadata").unwrap();
        enforce_cache_limit(dir.path(), u64::MAX);
        assert!(!orphan.exists());
        assert!(cache.with_extension("json").exists());
        enforce_cache_limit(dir.path(), 0);
        assert!(!cache.exists());
        assert!(!cache.with_extension("json").exists());
    }

    #[test]
    fn fingerprint_samples_detect_same_size_and_mtime_rewrites() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, vec![0_u8; 20_000]).unwrap();
        let before = fingerprint(&source, "1").unwrap();
        std::fs::write(&source, vec![1_u8; 20_000]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(before.modified)
            .unwrap();
        let after = fingerprint(&source, "1").unwrap();
        assert_eq!(before.size, after.size);
        assert_eq!(before.modified, after.modified);
        assert_ne!(before.samples, after.samples);
    }

    #[test]
    fn cache_limit_evicts_oldest_files() {
        let dir = tempdir().expect("temp dir");
        let old = dir.path().join("old.jpg");
        let fresh = dir.path().join("fresh.jpg");
        std::fs::write(&old, vec![0u8; 50]).expect("old file");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&fresh, vec![0u8; 20]).expect("fresh file");

        enforce_cache_limit(dir.path(), 30);

        assert!(!old.exists());
        assert!(fresh.exists());
    }

    #[test]
    fn migrates_legacy_thumbnails_into_new_root() {
        let dir = tempdir().expect("temp dir");
        let old_root = dir.path().join("roaming");
        let new_root = dir.path().join("local");
        let old_dir = thumbnail_cache_dir(&old_root);
        std::fs::create_dir_all(&old_dir).expect("old dir");
        std::fs::write(old_dir.join("a.jpg"), b"a").expect("a");
        std::fs::write(old_dir.join("b.jpg"), b"b").expect("b");

        migrate_legacy_cache(&old_root, &new_root);

        assert!(thumbnail_cache_dir(&new_root).join("a.jpg").is_file());
        assert!(thumbnail_cache_dir(&new_root).join("b.jpg").is_file());
        assert!(!old_dir.exists());
    }
}
