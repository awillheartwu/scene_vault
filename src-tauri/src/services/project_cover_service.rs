use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Instant,
};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::{
    error::AppError,
    models::{
        capture::CaptureItem,
        diagnostics::{LogLevel, LogRecord},
    },
};

use super::{capture_service, image_processing_service, perf_log_service, project_service};

const COVER_VERSION: u32 = 1;
const MAX_DIMENSION: u32 = 800;
const JPEG_QUALITY: u8 = 84;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverSidecar {
    version: u32,
    capture_item_id: String,
}

/// Serialize the local file pair with project cover updates and deletion. Slow
/// source decoding happens outside this lock and rechecks the target before publishing.
pub(crate) async fn lock(project_id: &str) -> OwnedMutexGuard<()> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>> = OnceLock::new();
    let mutex = {
        let mut locks = LOCKS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(project_id).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(AsyncMutex::new(()));
            locks.insert(project_id.to_owned(), Arc::downgrade(&lock));
            lock
        }
    };
    mutex.lock_owned().await
}

pub async fn read_or_ensure_cover(
    pool: &SqlitePool,
    app_data_root: &Path,
    project_id: &str,
) -> Result<Vec<u8>, AppError> {
    let started = Instant::now();
    let project_id = project_id.trim();
    let (base, capture_item_id, cached) = {
        let _guard = lock(project_id).await;
        let Some(capture_item_id) =
            project_service::resolve_cover_capture_item_id(pool, project_id).await?
        else {
            remove_cover(app_data_root, project_id);
            return Err(AppError::NotFound("project cover".to_owned()));
        };
        let base = cover_base_path(app_data_root, project_id)
            .ok_or_else(|| AppError::Validation("invalid project cover id".to_owned()))?;
        let cached = read_cached_cover(&base, &capture_item_id).await;
        (base, capture_item_id, cached)
    };

    let (bytes, hit) = match cached {
        Some(bytes) => (bytes, true),
        None => (
            generate_and_publish(pool, &base, project_id, &capture_item_id).await?,
            false,
        ),
    };
    let total_ms = super::timing::elapsed_ms(started);
    perf_log_service::record_event(LogRecord {
        level: LogLevel::Debug,
        module: "project.cover".to_owned(),
        event: Some("read_timing".to_owned()),
        operation_id: Some("read_project_cover".to_owned()),
        project_id: Some(project_id.to_owned()),
        capture_item_id: Some(capture_item_id),
        message: format!("hit={hit} bytes={} total={total_ms:.1}", bytes.len()),
        duration_ms: Some(total_ms),
        outcome: Some("ok".to_owned()),
        ..Default::default()
    });
    Ok(bytes)
}

pub async fn refresh_cover(
    pool: &SqlitePool,
    app_data_root: &Path,
    project_id: &str,
    capture_item_id: &str,
) -> Result<(), AppError> {
    let base = cover_base_path(app_data_root, project_id)
        .ok_or_else(|| AppError::Validation("invalid project cover id".to_owned()))?;
    generate_and_publish(pool, &base, project_id, capture_item_id).await?;
    Ok(())
}

pub fn remove_cover(app_data_root: &Path, project_id: &str) {
    if let Some(base) = cover_base_path(app_data_root, project_id) {
        let _ = fs::remove_file(base.with_extension("json"));
        let _ = fs::remove_file(base.with_extension("jpg"));
    }
}

fn cover_base_path(app_data_root: &Path, project_id: &str) -> Option<PathBuf> {
    // The id can come from IPC, including when a project no longer exists.
    if project_id.is_empty()
        || !project_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    Some(app_data_root.join("project-covers").join(project_id))
}

async fn read_cached_cover(base: &Path, capture_item_id: &str) -> Option<Vec<u8>> {
    let sidecar = tokio::fs::read(base.with_extension("json")).await.ok()?;
    let sidecar: CoverSidecar = serde_json::from_slice(&sidecar).ok()?;
    if sidecar.version != COVER_VERSION || sidecar.capture_item_id != capture_item_id {
        return None;
    }
    tokio::fs::read(base.with_extension("jpg"))
        .await
        .ok()
        .filter(|bytes| !bytes.is_empty())
}

async fn generate_and_publish(
    pool: &SqlitePool,
    base: &Path,
    project_id: &str,
    capture_item_id: &str,
) -> Result<Vec<u8>, AppError> {
    let item = capture_service::get_item(pool, capture_item_id).await?;
    if item.project_id != project_id || item.classification == "private" {
        return Err(AppError::NotFound("project cover".to_owned()));
    }
    let bytes =
        tokio::task::spawn_blocking(move || image_processing_service::run(|| encode_cover(&item)))
            .await
            .map_err(|error| AppError::Image(format!("project cover worker failed: {error}")))??;

    let _guard = lock(project_id).await;
    let selected = project_service::resolve_cover_capture_item_id(pool, project_id).await?;
    if selected.as_deref() != Some(capture_item_id) {
        return Err(AppError::Conflict(
            "project cover selection changed".to_owned(),
        ));
    }
    publish_cover(base, capture_item_id, &bytes)?;
    Ok(bytes)
}

fn encode_cover(item: &CaptureItem) -> Result<Vec<u8>, AppError> {
    let mut last_error = AppError::NotFound("project cover image".to_owned());
    for path in [
        Some(item.source_path.as_str()),
        item.destination_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|path| !path.is_empty())
    {
        let image = match decode_file(Path::new(path)) {
            Ok(image) => image,
            Err(error) => {
                last_error = error;
                continue;
            }
        };
        let resized = image.thumbnail(MAX_DIMENSION, MAX_DIMENSION).into_rgb8();
        let mut bytes = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
        resized
            .write_with_encoder(encoder)
            .map_err(|error| AppError::Image(format!("cannot encode project cover: {error}")))?;
        return Ok(bytes);
    }
    Err(last_error)
}

fn decode_file(path: &Path) -> Result<image::DynamicImage, AppError> {
    if !fs::metadata(path)?.is_file() {
        return Err(AppError::NotFound("project cover image".to_owned()));
    }
    image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()
        .map_err(|error| AppError::Image(format!("cannot decode {}: {error}", path.display())))
}

fn publish_cover(base: &Path, capture_item_id: &str, bytes: &[u8]) -> Result<(), AppError> {
    let jpg = base.with_extension("jpg");
    let json = base.with_extension("json");
    let suffix = Uuid::new_v4();
    let tmp_jpg = base.with_extension(format!("jpg.tmp.{suffix}"));
    let tmp_json = base.with_extension(format!("json.tmp.{suffix}"));
    let sidecar = serde_json::to_vec(&CoverSidecar {
        version: COVER_VERSION,
        capture_item_id: capture_item_id.to_owned(),
    })
    .map_err(std::io::Error::other)?;
    fs::create_dir_all(base.parent().expect("project covers directory"))?;

    let result = (|| {
        fs::write(&tmp_jpg, bytes)?;
        fs::write(&tmp_json, sidecar)?;
        // The sidecar is the commit marker. Invalidate it first so a partial
        // publish cannot pair a new image with the previous capture id.
        match fs::remove_file(&json) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::rename(&tmp_jpg, jpg)?;
        fs::rename(&tmp_json, json)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp_jpg);
        let _ = fs::remove_file(tmp_json);
    }
    result.map_err(AppError::from)
}
