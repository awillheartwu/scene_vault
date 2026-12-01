use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

use serde_json::json;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{
    error::AppError,
    models::{
        archive_naming::ArchiveNamingSettings,
        capture::{CaptureItem, CaptureItemIdInput},
        diagnostics::{LogLevel, LogRecord},
        image_facts::ArchiveImageFacts,
    },
    services::{
        archive_naming::{self, ArchiveNameContext},
        archive_naming_settings_service, capture_service, image_facts_service,
        image_processing_service, log_service, perf_log_service, processing_settings_service,
        timing::elapsed_ms,
    },
};

pub async fn archive(
    pool: &SqlitePool,
    input: CaptureItemIdInput,
) -> Result<CaptureItem, AppError> {
    let started = Instant::now();
    let capture_item_id = input.capture_item_id.trim().to_owned();
    let result = archive_inner(pool, input).await;
    perf_log_service::record_event(LogRecord {
        level: LogLevel::Debug,
        module: "capture.archive".to_owned(),
        event: Some("archive_total".to_owned()),
        message: "archive operation including validation, output preparation, copy and persistence"
            .to_owned(),
        capture_item_id: Some(capture_item_id),
        project_id: result.as_ref().ok().map(|item| item.project_id.clone()),
        duration_ms: Some(elapsed_ms(started)),
        outcome: Some(
            if result.is_ok() {
                "succeeded"
            } else {
                "failed"
            }
            .to_owned(),
        ),
        ..Default::default()
    });
    result
}

async fn archive_inner(
    pool: &SqlitePool,
    input: CaptureItemIdInput,
) -> Result<CaptureItem, AppError> {
    let capture_item_id = input.capture_item_id.trim();
    if capture_item_id.is_empty() {
        return Err(AppError::Validation(
            "capture item id cannot be empty".to_owned(),
        ));
    }

    let _guard = super::capture_operation_service::lock(pool, capture_item_id).await;
    super::capture_operation_service::ensure_available(pool, capture_item_id).await?;
    let current = capture_service::get_item(pool, capture_item_id).await?;
    if current.status == "completed" {
        return Ok(current);
    }
    // Every archive entry point must verify the capture's original identity,
    // including direct IPC calls that do not pass through the worker.
    capture_service::validate_source_identity(pool, &current).await?;
    let item = capture_service::set_archive_pending_for_retry(pool, capture_item_id).await?;

    match archive_pending_item(pool, &item).await {
        Ok(completed) => {
            // Throttled, best-effort cache maintenance that also covers the
            // background worker path (which archives without going through
            // the IPC command).
            super::resource_storage_service::request_auto_cleanup(pool.clone());
            Ok(completed)
        }
        Err(error) => {
            archive_event(
                &item,
                LogLevel::Error,
                "archive_operation_failed",
                "failed",
                Some("archive_operation_error"),
            );
            // A filesystem or persistence failure must be visible after restart.
            // Keep the generated local files and any verified archive files so a
            // later call can resume safely.
            if let Err(record_error) =
                capture_service::record_failure(pool, capture_item_id, &error.to_string()).await
            {
                return Err(AppError::Archive(format!(
                    "{error}; additionally failed to persist the error: {record_error}"
                )));
            }
            Err(error)
        }
    }
}

async fn archive_pending_item(
    pool: &SqlitePool,
    item: &CaptureItem,
) -> Result<CaptureItem, AppError> {
    let session = capture_service::get_session(pool, &item.session_id).await?;
    let destination: Option<String> =
        sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
            .bind(&session.project_id)
            .fetch_one(pool)
            .await?;
    let destination_root = PathBuf::from(
        destination.ok_or_else(|| AppError::Validation("项目还没有配置归档目录".to_owned()))?,
    );
    tokio::fs::create_dir_all(&destination_root).await?;
    let canonical_destination = tokio::fs::canonicalize(&destination_root).await?;
    let session_dirs = capture_service::session_directories(pool, &session).await?;
    for source in &session_dirs {
        if capture_service::path_is_within(&canonical_destination, source) {
            return Err(AppError::Validation(
                "archive destination cannot be inside a capture source directory".to_owned(),
            ));
        }
    }
    let mut naming = archive_naming_settings_service::get(pool).await?;
    // Retained archives belong to the previous classification. Give each reset
    // generation a deterministic new name even for templates without {seq}.
    let reset_generation: i64 =
        sqlx::query_scalar("SELECT reset_generation FROM capture_items WHERE id = ?")
            .bind(&item.id)
            .fetch_one(pool)
            .await?;
    if reset_generation > 0 {
        naming
            .template
            .push_str(&format!(" - reset-{reset_generation}"));
    }
    let character_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM characters WHERE id = ?")
            .bind(item.character_id.as_deref())
            .fetch_optional(pool)
            .await?
            .flatten();
    // Only when explicit annotation is disabled is a missing annotated output
    // intentional; with annotation enabled a person capture without one is the
    // degraded fallback (engine not configured or failed).
    let annotation_expected = processing_settings_service::get(pool)
        .await?
        .annotate_person
        .unwrap_or(true);
    // Effective archive policy: the project override, or the global default
    // when the project inherits it. `native` additionally needs this
    // capture's engine-reported screen size.
    let policy =
        super::archive_output_settings_service::resolve_spec_for_project(pool, &session.project_id)
            .await?;
    let native_size = if policy.size == "native" {
        capture_engine_screen_size(pool, &item.id).await?
    } else {
        None
    };
    let spec = ArchiveSpec {
        size: policy.size,
        format: policy.format,
        quality: policy.quality,
        native_size,
    };

    match item.classification.as_str() {
        // A person capture without an annotated output was archived through
        // the degraded fallback (no Python engine configured): keep the raw
        // screenshot under a clearly separated directory so a later full
        // reprocess can write the regular annotated output without conflict.
        "person" if item.annotated_path.is_some() => {
            archive_person_item(pool, item, &destination_root, &naming, &spec).await
        }
        // Explicit annotation disabled: the capture is fully recognized (face
        // vector + character) but has no labeled copy, so the raw screenshot
        // is archived under the character name.
        "person" if !annotation_expected => {
            archive_source_direct(
                pool,
                item,
                &destination_root,
                "人物图（原图）",
                character_name.as_deref(),
                &naming,
                &spec,
            )
            .await
        }
        // Degraded fallback (no Python engine configured, or engine failed
        // before producing an annotated output): keep the raw screenshot under
        // a clearly separated directory so a later reprocess can write the
        // regular annotated output without conflict.
        "person" => {
            archive_source_direct(
                pool,
                item,
                &destination_root,
                "人物图（未识别）",
                None,
                &naming,
                &spec,
            )
            .await
        }
        "scene" => {
            archive_source_direct(
                pool,
                item,
                &destination_root,
                "游戏截图",
                None,
                &naming,
                &spec,
            )
            .await
        }
        "private" => {
            archive_source_direct(
                pool,
                item,
                &destination_root,
                "收藏图",
                None,
                &naming,
                &spec,
            )
            .await
        }
        _ => Err(AppError::Validation(
            "unclassified capture cannot be archived".to_owned(),
        )),
    }
}

/// Engine-reported screen size for one capture, used by the `native` size
/// policy. Missing metadata (or a non-engine capture) yields None, and the
/// archive keeps the original size.
async fn capture_engine_screen_size(
    pool: &SqlitePool,
    capture_item_id: &str,
) -> Result<Option<(u32, u32)>, AppError> {
    let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT virtual_width, virtual_height FROM capture_engine_metadata \
         WHERE capture_item_id = ?",
    )
    .bind(capture_item_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(width, height)| match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            Some((width as u32, height as u32))
        }
        _ => None,
    }))
}

async fn archive_person_item(
    pool: &SqlitePool,
    item: &CaptureItem,
    destination_root: &Path,
    naming: &ArchiveNamingSettings,
    spec: &ArchiveSpec,
) -> Result<CaptureItem, AppError> {
    let annotated_path = item
        .annotated_path
        .as_deref()
        .ok_or_else(|| AppError::Validation("capture has no annotated output".to_owned()))?;
    let annotated_path = validate_local_archive_source(Path::new(annotated_path)).await?;
    let avatar_path = if let Some(path) = item.avatar_path.as_deref() {
        Some(validate_local_archive_source(Path::new(path)).await?)
    } else {
        None
    };
    // Annotated frames and oversized avatar crops follow the same output
    // bound as raw copies; nothing is ever upscaled.
    let prepared_annotated =
        prepare_archive_source(&annotated_path, spec, destination_root).await?;
    log_resize_event(item, &spec.size, &prepared_annotated, "annotated");
    let prepared_avatar = match avatar_path.as_deref() {
        Some(path) => {
            let prepared = prepare_archive_source(path, spec, destination_root).await?;
            log_resize_event(item, &spec.size, &prepared, "avatar");
            Some(prepared)
        }
        None => None,
    };

    let outcome = async {
        let character_name: Option<String> =
            sqlx::query_scalar("SELECT name FROM characters WHERE id = ?")
                .bind(item.character_id.as_deref())
                .fetch_optional(pool)
                .await?
                .flatten();
        let source_stem = Path::new(&item.source_path)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("capture");
        let annotated_extension = prepared_annotated
            .path
            .extension()
            .and_then(|value| value.to_str())
            .ok_or_else(|| AppError::Validation("annotated output has no extension".to_owned()))?;
        let annotated_directory = destination_root.join("人物图");
        let annotated_context = ArchiveNameContext {
            source_stem,
            character_name: character_name.as_deref(),
            capture_item_id: &item.id,
            classification: &item.classification,
            captured_at: Some(&item.captured_at),
            avatar: false,
        };
        let final_annotated = resolve_archive_destination(
            naming,
            &annotated_context,
            &annotated_directory,
            annotated_extension,
            &prepared_annotated.path,
        )
        .await?;
        let final_annotated = resolve_legacy_repair_destination(
            pool,
            item,
            &prepared_annotated.path,
            final_annotated,
        )
        .await?;
        let annotated_size =
            copy_tracked_archive(pool, item, &prepared_annotated.path, &final_annotated).await?;

        let final_avatar = if let Some(prepared_avatar) = prepared_avatar.as_ref() {
            let avatar_extension = prepared_avatar
                .path
                .extension()
                .and_then(|value| value.to_str())
                .ok_or_else(|| AppError::Validation("avatar output has no extension".to_owned()))?;
            let avatar_directory = destination_root.join("头像图");
            let avatar_context = ArchiveNameContext {
                avatar: true,
                ..annotated_context
            };
            let destination = resolve_archive_destination(
                naming,
                &avatar_context,
                &avatar_directory,
                avatar_extension,
                &prepared_avatar.path,
            )
            .await?;
            let destination =
                resolve_legacy_repair_destination(pool, item, &prepared_avatar.path, destination)
                    .await?;
            copy_tracked_archive(pool, item, &prepared_avatar.path, &destination).await?;
            Some(destination)
        } else {
            None
        };

        persist_completed_archive(
            pool,
            item,
            &final_annotated,
            final_avatar.as_deref(),
            annotated_size,
            &prepared_annotated.facts,
        )
        .await
    }
    .await;
    prepared_annotated.cleanup().await;
    if let Some(prepared) = prepared_avatar.as_ref() {
        prepared.cleanup().await;
    }
    outcome
}

async fn archive_source_direct(
    pool: &SqlitePool,
    item: &CaptureItem,
    destination_root: &Path,
    subdirectory: &str,
    character_name: Option<&str>,
    naming: &ArchiveNamingSettings,
    spec: &ArchiveSpec,
) -> Result<CaptureItem, AppError> {
    let source = Path::new(&item.source_path);
    let source = validate_local_archive_source(source).await?;
    let source_stem = source
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("capture")
        .to_owned();
    // Optional archive-time downscale. The prepared copy becomes the archived
    // identity so {seq} reuse and retry checks compare against the same bytes
    // that are actually written.
    let prepared = prepare_archive_source(&source, spec, destination_root).await?;
    log_resize_event(item, &spec.size, &prepared, "capture");
    let outcome = async {
        let extension = prepared
            .path
            .extension()
            .and_then(|value| value.to_str())
            .ok_or_else(|| {
                AppError::Validation("prepared archive source has no extension".to_owned())
            })?;
        let directory = destination_root.join(subdirectory);
        let context = ArchiveNameContext {
            source_stem: &source_stem,
            character_name,
            capture_item_id: &item.id,
            classification: &item.classification,
            captured_at: Some(&item.captured_at),
            avatar: false,
        };
        let final_path =
            resolve_archive_destination(naming, &context, &directory, extension, &prepared.path)
                .await?;
        let final_path =
            resolve_legacy_repair_destination(pool, item, &prepared.path, final_path).await?;
        let archived_size = copy_tracked_archive(pool, item, &prepared.path, &final_path).await?;
        persist_completed_archive(
            pool,
            item,
            &final_path,
            None,
            archived_size,
            &prepared.facts,
        )
        .await
    }
    .await;
    prepared.cleanup().await;
    outcome
}

/// Fully resolved archive policy handed to the preparation step.
#[derive(Debug, Clone)]
struct ArchiveSpec {
    size: String,
    format: String,
    quality: i64,
    /// Engine screen size, only used when `size` is `native`.
    native_size: Option<(u32, u32)>,
}

/// A source file to archive: either the original capture or a re-encoded
/// temporary copy prepared for this archival.
struct PreparedSource {
    path: PathBuf,
    temporary: Option<PathBuf>,
    resize: Option<ResizeInfo>,
    /// Facts for the bytes this preparation produced; the archive step
    /// refreshes `bytes` with the size actually written.
    facts: ArchiveImageFacts,
    timings: BTreeMap<&'static str, f64>,
}

#[derive(Debug, Clone)]
struct ResizeInfo {
    from: (u32, u32),
    to: (u32, u32),
    from_bytes: u64,
    to_bytes: u64,
    duration_ms: f64,
    output_format: String,
    quality: Option<i64>,
}

/// One structured record per archived file: the actual downscale (with
/// duration and byte counts), or a debug "skipped" entry when the policy
/// asked for a size but the source was already small / unsupported.
fn log_resize_event(item: &CaptureItem, policy: &str, prepared: &PreparedSource, file_kind: &str) {
    match &prepared.resize {
        Some(info) => perf_log_service::record_event(LogRecord {
            level: LogLevel::Info,
            module: "capture.archive".to_owned(),
            message: format!(
                "archive output: {}x{} -> {}x{}, {} -> {} bytes, {}{}",
                info.from.0,
                info.from.1,
                info.to.0,
                info.to.1,
                info.from_bytes,
                info.to_bytes,
                info.output_format,
                match info.quality {
                    Some(quality) => format!(" q{quality}"),
                    None => " lossless".to_owned(),
                }
            ),
            event: Some("archive_resize".to_owned()),
            project_id: Some(item.project_id.clone()),
            capture_item_id: Some(item.id.clone()),
            duration_ms: Some(info.duration_ms),
            metrics: Some(json!(prepared.timings)),
            outcome: Some("succeeded".to_owned()),
            policy: Some(policy.to_owned()),
            file_kind: Some(file_kind.to_owned()),
            input_width: Some(info.from.0),
            input_height: Some(info.from.1),
            output_width: Some(info.to.0),
            output_height: Some(info.to.1),
            input_bytes: Some(info.from_bytes),
            output_bytes: Some(info.to_bytes),
            ..Default::default()
        }),
        None if policy != "keep" => perf_log_service::record_event(LogRecord {
            level: LogLevel::Debug,
            module: "capture.archive".to_owned(),
            message: format!("archive resize skipped (policy={policy})"),
            event: Some("archive_resize".to_owned()),
            project_id: Some(item.project_id.clone()),
            capture_item_id: Some(item.id.clone()),
            outcome: Some("skipped".to_owned()),
            policy: Some(policy.to_owned()),
            file_kind: Some(file_kind.to_owned()),
            duration_ms: prepared.timings.get("total_ms").copied(),
            metrics: Some(json!(prepared.timings)),
            ..Default::default()
        }),
        None => perf_log_service::record_event(LogRecord {
            level: LogLevel::Debug,
            module: "capture.archive".to_owned(),
            message: format!("archive resize unchanged (policy={policy})"),
            event: Some("archive_resize".to_owned()),
            project_id: Some(item.project_id.clone()),
            capture_item_id: Some(item.id.clone()),
            outcome: Some("unchanged".to_owned()),
            policy: Some(policy.to_owned()),
            file_kind: Some(file_kind.to_owned()),
            duration_ms: prepared.timings.get("total_ms").copied(),
            metrics: Some(json!(prepared.timings)),
            ..Default::default()
        }),
    }
}

impl PreparedSource {
    async fn cleanup(&self) {
        if let Some(temporary) = &self.temporary {
            let _ = tokio::fs::remove_file(temporary).await;
        }
    }
}

fn archive_output_height(policy: &str) -> Option<u32> {
    match policy {
        "1080p" => Some(1080),
        "1440p" => Some(1440),
        "2160p" => Some(2160),
        _ => None,
    }
}

/// Applies the project's archive policy to one source file: optional
/// downscale (never upscale) plus optional format conversion. A file is only
/// re-encoded when the size or format changes, or an explicit JPEG/WebP
/// policy requires encoding its quality. "keep + keep" stays a copy.
async fn prepare_archive_source(
    source: &Path,
    spec: &ArchiveSpec,
    destination_root: &Path,
) -> Result<PreparedSource, AppError> {
    let started = std::time::Instant::now();
    let probe = image_facts_service::probe_file(source).await;
    let mut timings = BTreeMap::from([("probe_ms", elapsed_ms(started))]);
    let source_format = probe.as_ref().map(|probe| probe.format.clone());
    let wants_convert = spec.format != "keep";
    let target_format = if wants_convert {
        Some(spec.format.clone())
    } else {
        source_format.clone()
    };
    let target_height = match spec.size.as_str() {
        "keep" => None,
        "native" => spec.native_size.map(|(_, height)| height),
        other => archive_output_height(other),
    };
    let needs_resize = match (target_height, probe.as_ref()) {
        (Some(target), Some(probe)) => target < probe.height,
        _ => false,
    };
    // A "keep" policy never re-encodes a WebP source: without an explicit
    // compression choice, preserve its existing lossless/lossy encoding.
    let reencodable = probe.is_some()
        && (wants_convert || matches!(source_format.as_deref(), Some("png") | Some("jpeg")));
    let convert_needed = wants_convert && target_format.as_deref() != source_format.as_deref();
    let explicit_encoding = matches!(spec.format.as_str(), "jpeg" | "webp");
    let reencode = reencodable && (convert_needed || needs_resize || explicit_encoding);
    let size_policy_applied = if spec.size == "keep" {
        true
    } else if spec.size == "native" && spec.native_size.is_none() {
        false
    } else {
        probe.is_some() && (!needs_resize || reencode)
    };
    let format_applied = !wants_convert || !convert_needed || reencode;

    if !reencode {
        let bytes = tokio::fs::metadata(source).await?.len();
        let facts = ArchiveImageFacts {
            width: probe.as_ref().map(|probe| probe.width),
            height: probe.as_ref().map(|probe| probe.height),
            format: source_format.clone(),
            bytes: Some(bytes),
            quality_kind: Some(
                if source_format.as_deref() == Some("png") {
                    "lossless"
                } else {
                    "unknown"
                }
                .to_owned(),
            ),
            quality: None,
            size_policy: Some(spec.size.clone()),
            size_policy_applied: Some(size_policy_applied),
            format_applied: Some(format_applied),
        };
        timings.insert("total_ms", elapsed_ms(started));
        return Ok(PreparedSource {
            path: source.to_path_buf(),
            temporary: None,
            resize: None,
            facts,
            timings,
        });
    }

    let phase_started = Instant::now();
    let bytes = tokio::fs::read(source).await?;
    timings.insert("read_ms", elapsed_ms(phase_started));
    let output_format = target_format.unwrap_or_else(|| "png".to_owned());
    let encoding_format = if wants_convert {
        spec.format.clone()
    } else {
        output_format.clone()
    };
    let encoding_quality = spec.quality;
    let from_bytes = bytes.len() as u64;
    let (buffer, from, to, quality_kind, quality, encoding_timings) =
        tokio::task::spawn_blocking(move || {
            image_processing_service::run(|| {
                let mut timings = BTreeMap::new();
                let phase_started = Instant::now();
                let image = image::load_from_memory(&bytes).map_err(|error| {
                    AppError::Image(format!("cannot decode archive source: {error}"))
                })?;
                timings.insert("decode_ms", elapsed_ms(phase_started));
                let from = (image.width(), image.height());
                let phase_started = Instant::now();
                let output = if needs_resize {
                    let target = target_height.expect("resize requires a resolved target height");
                    let scale = f64::from(target) / f64::from(image.height());
                    let width = ((f64::from(image.width()) * scale).round() as u32).max(1);
                    image.resize_exact(width, target, image::imageops::FilterType::Lanczos3)
                } else {
                    image
                };
                if needs_resize {
                    timings.insert("resize_ms", elapsed_ms(phase_started));
                }
                let to = (output.width(), output.height());
                let phase_started = Instant::now();
                let (buffer, quality_kind, quality) =
                    encode_archive_output(&output, &encoding_format, encoding_quality)?;
                timings.insert("encode_ms", elapsed_ms(phase_started));
                Ok((buffer, from, to, quality_kind, quality, timings))
            })
        })
        .await
        .map_err(|error| AppError::Image(format!("archive image task failed: {error}")))??;
    timings.extend(encoding_timings);
    let temporary = destination_root.join(format!(
        ".scenevault-resize-{}.{}",
        uuid::Uuid::new_v4(),
        extension_for_format(&output_format)
    ));
    let to_bytes = buffer.len() as u64;
    let phase_started = Instant::now();
    tokio::fs::write(&temporary, &buffer).await?;
    timings.insert("write_ms", elapsed_ms(phase_started));
    timings.insert("total_ms", elapsed_ms(started));
    Ok(PreparedSource {
        path: temporary.clone(),
        temporary: Some(temporary),
        resize: Some(ResizeInfo {
            from,
            to,
            from_bytes,
            to_bytes,
            duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            output_format: output_format.clone(),
            quality,
        }),
        facts: ArchiveImageFacts {
            width: Some(to.0),
            height: Some(to.1),
            format: Some(output_format),
            bytes: Some(to_bytes),
            quality_kind: Some(quality_kind.to_owned()),
            quality,
            size_policy: Some(spec.size.clone()),
            size_policy_applied: Some(size_policy_applied),
            format_applied: Some(format_applied),
        },
        timings,
    })
}

fn extension_for_format(format: &str) -> &'static str {
    match format {
        "jpeg" => "jpg",
        "webp" => "webp",
        _ => "png",
    }
}

/// JPEG has no alpha channel: composite transparency on a white background
/// instead of silently dropping the alpha bytes.
fn flatten_on_white(image: &image::DynamicImage) -> image::RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let pixel = rgba.get_pixel(x, y);
        let alpha = u32::from(pixel[3]);
        let blend = |channel: u8| -> u8 {
            ((u32::from(channel) * alpha + 255 * (255 - alpha)) / 255) as u8
        };
        image::Rgb([blend(pixel[0]), blend(pixel[1]), blend(pixel[2])])
    })
}

/// Encodes one prepared image. The returned kind/quality feed the facts and
/// the perf log, so the UI never has to guess what a file went through.
fn encode_archive_output(
    image: &image::DynamicImage,
    format: &str,
    quality: i64,
) -> Result<(Vec<u8>, &'static str, Option<i64>), AppError> {
    let mut buffer = Vec::new();
    match format {
        "jpeg" => {
            let rgb = flatten_on_white(image);
            rgb.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut buffer,
                quality as u8,
            ))
            .map_err(|error| AppError::Image(format!("cannot encode resized jpeg: {error}")))?;
            Ok((buffer, "quality", Some(quality)))
        }
        "webp" => {
            let has_alpha = image.color().has_alpha();
            let (pixels, color) = if has_alpha {
                (image.to_rgba8().into_raw(), image::ExtendedColorType::Rgba8)
            } else {
                (image.to_rgb8().into_raw(), image::ExtendedColorType::Rgb8)
            };
            image::codecs::webp::WebPEncoder::new_lossless(std::io::Cursor::new(&mut buffer))
                .encode(&pixels, image.width(), image.height(), color)
                .map_err(|error| AppError::Image(format!("cannot encode resized webp: {error}")))?;
            Ok((buffer, "lossless", None))
        }
        _ => {
            image
                .write_to(
                    &mut std::io::Cursor::new(&mut buffer),
                    image::ImageFormat::Png,
                )
                .map_err(|error| AppError::Image(format!("cannot encode resized png: {error}")))?;
            Ok((buffer, "lossless", None))
        }
    }
}

/// Called while the completed capture is locked, BEFORE its old local outputs
/// are cleared or rewritten. Never infer identity from size, filename or current
/// target bytes alone, and never replace an existing authoritative fingerprint.
pub(crate) async fn verify_legacy_outputs_before_reprocessing(
    pool: &SqlitePool,
    item: &CaptureItem,
) -> Result<(), AppError> {
    for (local, destination) in [
        (
            item.annotated_path.as_deref(),
            item.destination_path.as_deref(),
        ),
        (
            item.avatar_path.as_deref(),
            item.destination_avatar_path.as_deref(),
        ),
    ] {
        let (Some(local), Some(destination)) = (local, destination) else {
            continue;
        };
        let recorded: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM capture_archive_fingerprints WHERE capture_item_id = ? AND path = ?)")
            .bind(&item.id).bind(destination).fetch_one(pool).await?;
        if recorded || local == destination || local == item.source_path {
            continue;
        }
        let Ok(local) = validate_local_archive_source(Path::new(local)).await else {
            continue;
        };
        let Ok(local_hash) = capture_service::sha256_file(&local).await else {
            continue;
        };
        let Ok(Some(target_hash)) = destination_hash(Path::new(destination)).await else {
            continue;
        };
        if local_hash != target_hash {
            continue;
        }
        sqlx::query("INSERT INTO capture_archive_fingerprints(capture_item_id, path, content_hash) VALUES (?, ?, ?) ON CONFLICT DO NOTHING")
            .bind(&item.id).bind(destination).bind(local_hash).execute(pool).await?;
    }
    Ok(())
}

/// Old captures may have no surviving local output to prove ownership. Save
/// the repaired output at a deterministic, capture-specific new name instead
/// of blocking all historical repair or trusting an unknown old file. Keeping
/// the name stable allows retries and later reprocessing to reuse it safely.
async fn resolve_legacy_repair_destination(
    pool: &SqlitePool,
    item: &CaptureItem,
    source: &Path,
    proposed: PathBuf,
) -> Result<PathBuf, AppError> {
    let stem = proposed
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("capture");
    let extension = proposed
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png");
    // IDs are application-generated UUIDs; sanitize nonetheless at the path boundary.
    let suffix = archive_naming::sanitize_windows_component(&item.id);
    let alternative = proposed.with_file_name(format!("{stem} - repaired-{suffix}.{extension}"));
    let proposed_text = capture_service::path_to_string(&proposed);
    let alternative_text = capture_service::path_to_string(&alternative);
    let is_previous = [
        item.destination_path.as_deref(),
        item.destination_avatar_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|path| path == proposed_text || path == alternative_text);
    if !is_previous {
        return Ok(proposed);
    }
    // Known identities (including a known mismatch) retain strict overwrite
    // checks. Only genuinely unrecorded historical destinations take this path.
    let recorded: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM capture_archive_fingerprints WHERE capture_item_id = ? AND path = ?)")
        .bind(&item.id).bind(&proposed_text).fetch_one(pool).await?;
    if recorded {
        return Ok(proposed);
    }
    let Some(existing) = destination_hash(&proposed).await? else {
        return Ok(proposed);
    };
    if existing == capture_service::sha256_file(source).await? {
        return Ok(proposed);
    }
    log_service::record_event(LogRecord {
        level: LogLevel::Info,
        module: "capture.archive".to_owned(),
        message: "历史归档缺少可信指纹：保留旧文件，修复结果使用独立文件名".to_owned(),
        event: Some("legacy_archive_preserved".to_owned()),
        capture_item_id: Some(item.id.clone()),
        project_id: Some(item.project_id.clone()),
        outcome: Some("preserved".to_owned()),
        ..Default::default()
    });
    Ok(alternative)
}

/// Only a previously recorded content identity authorizes replacement. Path
/// equality alone cannot distinguish our output from a user's replacement.
async fn previous_archive_hash(
    pool: &SqlitePool,
    item: &CaptureItem,
    destination: &Path,
) -> Result<Option<String>, AppError> {
    let path = capture_service::path_to_string(destination);
    if item.destination_path.as_deref() != Some(&path)
        && item.destination_avatar_path.as_deref() != Some(&path)
    {
        return Ok(None);
    }
    // A shared target cannot be replaced on behalf of just one capture/project.
    let shared: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM capture_items WHERE id != ? AND (destination_path = ? OR destination_avatar_path = ?)) OR EXISTS(SELECT 1 FROM assets a JOIN project_assets pa ON pa.asset_id = a.id WHERE a.path = ? AND pa.project_id != ?)",
    )
    .bind(&item.id).bind(&path).bind(&path).bind(&path).bind(&item.project_id)
    .fetch_one(pool).await?;
    if shared {
        return Ok(None);
    }
    Ok(sqlx::query_scalar(
        "SELECT content_hash FROM capture_archive_fingerprints WHERE capture_item_id = ? AND path = ?",
    ).bind(&item.id).bind(path).fetch_optional(pool).await?)
}

async fn copy_tracked_archive(
    pool: &SqlitePool,
    item: &CaptureItem,
    source: &Path,
    destination: &Path,
) -> Result<u64, AppError> {
    let previous_hash = previous_archive_hash(pool, item, destination).await?;
    let (size, hash) =
        copy_verified_atomic(source, destination, &item.id, previous_hash.as_deref()).await?;
    // Persist after each individual verified output, not just after both files
    // complete. A failed avatar/DB write or restart can safely retry the image.
    let started = Instant::now();
    sqlx::query(
        "INSERT INTO capture_archive_fingerprints(capture_item_id, path, content_hash) VALUES (?, ?, ?) ON CONFLICT(capture_item_id, path) DO UPDATE SET content_hash = excluded.content_hash",
    ).bind(&item.id).bind(capture_service::path_to_string(destination)).bind(hash)
        .execute(pool).await?;
    perf_log_service::record_event(LogRecord {
        level: LogLevel::Debug,
        module: "capture.archive".to_owned(),
        event: Some("archive_fingerprint_saved".to_owned()),
        message: "verified archive fingerprint persisted".to_owned(),
        capture_item_id: Some(item.id.clone()),
        duration_ms: Some(elapsed_ms(started)),
        outcome: Some("succeeded".to_owned()),
        ..Default::default()
    });
    Ok(size)
}

/// With {seq}, skip occupied files unless their actual content equals the new
/// output. Equal lengths are not evidence of an idempotent retry.
async fn resolve_archive_destination(
    naming: &ArchiveNamingSettings,
    context: &ArchiveNameContext<'_>,
    directory: &Path,
    extension: &str,
    source: &Path,
) -> Result<PathBuf, AppError> {
    if !archive_naming::uses_seq(naming) {
        let base_name = archive_naming::render(naming, context);
        return Ok(directory.join(format!("{base_name}.{extension}")));
    }

    let expected_size = tokio::fs::metadata(source).await?.len();
    let mut expected_hash = None;
    let mut seq: u32 = 1;
    loop {
        let base_name = archive_naming::render_with_seq(naming, context, seq);
        let candidate = directory.join(format!("{base_name}.{extension}"));
        match tokio::fs::metadata(&candidate).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Ok(metadata) if metadata.is_file() && metadata.len() == expected_size => {
                if expected_hash.is_none() {
                    expected_hash = Some(capture_service::sha256_file(source).await?);
                }
                let candidate_hash = capture_service::sha256_file(&candidate).await?;
                if expected_hash.as_deref() == Some(candidate_hash.as_str()) {
                    return Ok(candidate);
                }
            }
            Ok(_) => {}
            Err(error) => return Err(AppError::Io(error)),
        }
        seq += 1;
        if seq > 1000 {
            return Err(AppError::Archive(format!(
                "cannot find a unique archive name after 1000 attempts in {}",
                directory.display()
            )));
        }
    }
}

async fn persist_completed_archive(
    pool: &SqlitePool,
    item: &CaptureItem,
    final_path: &Path,
    final_avatar: Option<&Path>,
    archived_size: u64,
    facts: &ArchiveImageFacts,
) -> Result<CaptureItem, AppError> {
    let asset_path = capture_service::path_to_string(final_path);
    let avatar_path = final_avatar.map(capture_service::path_to_string);
    let asset_name = final_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("capture")
        .to_owned();
    let file_size = i64::try_from(archived_size)
        .map_err(|_| AppError::Validation("archived file is too large to index".to_owned()))?;
    let mime_type = image_mime_type(final_path);
    let metadata_json = serde_json::to_string(&json!({
        "source": "captureSession",
        "captureItemId": item.id,
        "sourcePath": item.source_path,
        "classification": item.classification,
        "archivedAvatarPath": avatar_path,
        "processingWarnings": serde_json::from_str::<serde_json::Value>(&item.processing_warnings_json)
            .unwrap_or_else(|_| json!([])),
    }))
    .map_err(|error| AppError::Validation(format!("cannot encode asset metadata: {error}")))?;

    let mut transaction = pool.begin().await?;
    let asset_id: String = sqlx::query_scalar(
        r#"
        INSERT INTO assets (
            id, name, asset_type, path, mime_type, file_size, metadata_json
        )
        VALUES (?, ?, 'image', ?, ?, ?, ?)
        ON CONFLICT(path) DO UPDATE SET
            name = excluded.name,
            mime_type = excluded.mime_type,
            file_size = excluded.file_size,
            metadata_json = excluded.metadata_json,
            status = 'available',
            updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
        RETURNING id
        "#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(asset_name)
    .bind(&asset_path)
    .bind(mime_type)
    .bind(file_size)
    .bind(metadata_json)
    .fetch_one(&mut *transaction)
    .await?;

    let project_id: String =
        sqlx::query_scalar("SELECT project_id FROM capture_sessions WHERE id = ?")
            .bind(&item.session_id)
            .fetch_one(&mut *transaction)
            .await?;
    sqlx::query(
        r#"
        INSERT INTO project_assets (project_id, asset_id)
        VALUES (?, ?)
        ON CONFLICT(project_id, asset_id) DO NOTHING
        "#,
    )
    .bind(&project_id)
    .bind(&asset_id)
    .execute(&mut *transaction)
    .await?;

    if let Some(character_id) = item.character_id.as_deref() {
        sqlx::query(
            r#"
            INSERT INTO asset_characters (
                asset_id, character_id, face_box_json, is_primary
            )
            VALUES (?, ?, ?, 1)
            ON CONFLICT(asset_id, character_id) DO UPDATE SET
                face_box_json = excluded.face_box_json,
                is_primary = 1
            "#,
        )
        .bind(&asset_id)
        .bind(character_id)
        .bind(item.face_box_json.as_deref())
        .execute(&mut *transaction)
        .await?;
    }

    let completed = sqlx::query_as::<_, CaptureItem>(
        r#"
        UPDATE capture_items
        SET
            asset_id = ?,
            destination_path = ?,
            destination_avatar_path = ?,
            destination_file_state = 'available',
            destination_avatar_file_state = CASE WHEN ? IS NULL THEN 'none' ELSE 'available' END,
            status = 'completed',
            error_message = NULL,
            archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
            updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
        WHERE id = ? AND status = 'archive_pending'
        RETURNING
            id, project_id, project_version_id, session_id, asset_id, character_id, classification, source_path, file_size, modified_at_ms, content_hash,
            annotated_path, avatar_path, destination_path,
            destination_avatar_path, status, face_box_json, face_count,
            suggested_character_id, recognition_confidence, recognition_source,
            review_status, error_message,
            failure_stage, attempt_count, next_retry_at, processing_warnings_json,
            captured_at, processed_at, archived_at, created_at, updated_at, source_file_state, destination_file_state, destination_avatar_file_state, processing_version, manual_face_roi_json, manual_face_roi_ready, face_detection_mode
        "#,
    )
    .bind(&asset_id)
    .bind(&asset_path)
    .bind(&avatar_path)
    .bind(&avatar_path)
    .bind(&item.id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or_else(|| AppError::Conflict("capture archive state changed".to_owned()))?;

    // Record what the archived bytes actually are (resolution, format,
    // quality, size) so the UI shows facts instead of re-deriving anything.
    let mut facts = facts.clone();
    facts.bytes = Some(archived_size);
    super::image_facts_service::upsert_destination_tx(&mut transaction, &item.id, &facts).await?;

    transaction.commit().await?;

    if item.classification == "person" {
        super::archive_manifest_service::request_rebuild(&project_id);
    }

    // Reprocessing (degraded fallback or workbench relabel) replaces the
    // previous archive: once the new artifact is verified, move old target
    // files to the Windows recycle bin. There is deliberately no permanent
    // deletion fallback; unsupported targets remain on disk for safety.
    if let Some(previous) = item.destination_path.as_deref() {
        if previous != asset_path
            && can_retire_previous_archive(pool, item, Path::new(previous)).await
        {
            let _ = super::file_recycle_service::recycle(Path::new(previous)).await;
            if let Some(previous_asset_id) = item.asset_id.as_deref() {
                let _ = sqlx::query("DELETE FROM assets WHERE id = ?")
                    .bind(previous_asset_id)
                    .execute(pool)
                    .await;
            }
        }
    }
    if let Some(previous_avatar) = item.destination_avatar_path.as_deref() {
        if final_avatar.map(capture_service::path_to_string).as_deref() != Some(previous_avatar)
            && can_retire_previous_archive(pool, item, Path::new(previous_avatar)).await
        {
            let _ = super::file_recycle_service::recycle(Path::new(previous_avatar)).await;
        }
    }

    Ok(completed)
}

async fn can_retire_previous_archive(pool: &SqlitePool, item: &CaptureItem, path: &Path) -> bool {
    // Switching to a new name must not turn a refused overwrite into deletion
    // of the same unknown, modified or shared old target.
    let Ok(Some(expected)) = previous_archive_hash(pool, item, path).await else {
        return false;
    };
    matches!(destination_hash(path).await, Ok(Some(actual)) if actual == expected)
}

/// Return the actual hash if the destination exists. Do not treat permission
/// errors or disconnected shares as an absent file.
async fn destination_hash(path: &Path) -> Result<Option<String>, AppError> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_file() => Ok(Some(capture_service::sha256_file(path).await?)),
        Ok(_) => Err(AppError::Archive(format!(
            "归档目标不是文件：{}",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn check_destination_identity(
    actual: Option<&str>,
    expected_new: &str,
    expected_previous: Option<&str>,
    path: &Path,
) -> Result<bool, AppError> {
    match actual {
        Some(hash) if hash == expected_new => Ok(true),
        None => Ok(false),
        Some(hash) if Some(hash) == expected_previous => Ok(false),
        Some(_) => Err(AppError::Archive(format!(
            "归档目标已被外部修改，或缺少可信的历史内容指纹，已保留原文件：{}。请核对文件后使用新的归档目录或命名重试。",
            path.display()
        ))),
    }
}

async fn copy_verified_atomic(
    source: &Path,
    destination: &Path,
    capture_item_id: &str,
    expected_previous_hash: Option<&str>,
) -> Result<(u64, String), AppError> {
    let started = Instant::now();
    let mut timings = BTreeMap::new();
    let result = copy_verified_atomic_inner(
        source,
        destination,
        capture_item_id,
        expected_previous_hash,
        &mut timings,
    )
    .await;
    timings.insert("total_ms", elapsed_ms(started));
    perf_log_service::record_event(LogRecord {
        level: LogLevel::Debug,
        module: "capture.archive".to_owned(),
        event: Some("archive_copy".to_owned()),
        message: "verified atomic archive copy".to_owned(),
        capture_item_id: Some(capture_item_id.to_owned()),
        duration_ms: Some(elapsed_ms(started)),
        outcome: Some(
            if result.is_ok() {
                "succeeded"
            } else {
                "failed"
            }
            .to_owned(),
        ),
        metrics: Some(json!(timings)),
        ..Default::default()
    });
    result
}

async fn copy_verified_atomic_inner(
    source: &Path,
    destination: &Path,
    capture_item_id: &str,
    expected_previous_hash: Option<&str>,
    timings: &mut BTreeMap<&'static str, f64>,
) -> Result<(u64, String), AppError> {
    let phase_started = Instant::now();
    let source_metadata = tokio::fs::metadata(source).await?;
    if !source_metadata.is_file() || source_metadata.len() == 0 {
        return Err(AppError::Validation(
            "archive source must be a non-empty file".to_owned(),
        ));
    }
    let expected_length = source_metadata.len();
    let expected_hash = capture_service::sha256_file(source).await?;
    timings.insert("source_hash_ms", elapsed_ms(phase_started));
    let phase_started = Instant::now();
    let existing_hash = destination_hash(destination).await?;
    timings.insert("destination_check_ms", elapsed_ms(phase_started));
    if check_destination_identity(
        existing_hash.as_deref(),
        &expected_hash,
        expected_previous_hash,
        destination,
    )? {
        return Ok((expected_length, expected_hash));
    }
    let parent = destination.parent().ok_or_else(|| {
        AppError::Validation("archive destination has no parent directory".to_owned())
    })?;
    tokio::fs::create_dir_all(parent).await?;
    let temporary = parent.join(format!(
        ".scene-vault-{}-{}.partial",
        archive_naming::short_identifier(capture_item_id),
        Uuid::new_v4()
    ));
    let result = async {
        let phase_started = Instant::now();
        let copied = tokio::fs::copy(source, &temporary).await;
        timings.insert("copy_ms", elapsed_ms(phase_started));
        let copied = copied?;
        let phase_started = Instant::now();
        if copied != expected_length
            || capture_service::sha256_file(&temporary).await? != expected_hash
        {
            return Err(AppError::Archive(format!(
                "archive content verification failed for {}",
                destination.display()
            )));
        }
        timings.insert("temporary_verify_ms", elapsed_ms(phase_started));
        log_service::record_event(LogRecord {
            level: LogLevel::Debug,
            module: "capture.archive".to_owned(),
            message: "temporary archive copy passed SHA-256 verification".to_owned(),
            event: Some("copy_verified".to_owned()),
            capture_item_id: Some(capture_item_id.to_owned()),
            outcome: Some("succeeded".to_owned()),
            ..Default::default()
        });
        // Copying to NAS can take time. Recheck immediately before promotion.
        let phase_started = Instant::now();
        let existing_hash = destination_hash(destination).await?;
        timings.insert("destination_recheck_ms", elapsed_ms(phase_started));
        if check_destination_identity(
            existing_hash.as_deref(),
            &expected_hash,
            expected_previous_hash,
            destination,
        )? {
            return Ok((expected_length, expected_hash.clone()));
        }
        let phase_started = Instant::now();
        let rename_result = tokio::fs::rename(&temporary, destination).await;
        timings.insert("rename_ms", elapsed_ms(phase_started));
        let phase_started = Instant::now();
        verify_archive_promotion(destination, &expected_hash, rename_result).await?;
        timings.insert("final_verify_ms", elapsed_ms(phase_started));
        log_service::record_event(LogRecord {
            level: LogLevel::Debug,
            module: "capture.archive".to_owned(),
            message: "archive file promoted by atomic rename and verified".to_owned(),
            event: Some("atomic_rename_completed".to_owned()),
            capture_item_id: Some(capture_item_id.to_owned()),
            outcome: Some("succeeded".to_owned()),
            ..Default::default()
        });
        Ok((expected_length, expected_hash.clone()))
    }
    .await;
    if result.is_err() || tokio::fs::try_exists(&temporary).await.unwrap_or(false) {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    result
}

/// A rename error can be an idempotent retry only when the destination is
/// byte-identical to the new output. Also verify every successful promotion.
async fn verify_archive_promotion(
    destination: &Path,
    expected_hash: &str,
    rename_result: std::io::Result<()>,
) -> Result<(), AppError> {
    if destination_hash(destination).await?.as_deref() == Some(expected_hash) {
        return Ok(());
    }
    rename_result?;
    Err(AppError::Archive(format!(
        "archive final content verification failed for {}",
        destination.display()
    )))
}

fn archive_event(
    item: &CaptureItem,
    level: LogLevel,
    event: &str,
    outcome: &str,
    error_code: Option<&str>,
) {
    log_service::record_event(LogRecord {
        level,
        module: "capture.archive".to_owned(),
        message: event.replace('_', " "),
        event: Some(event.to_owned()),
        project_id: Some(item.project_id.clone()),
        session_id: Some(item.session_id.clone()),
        capture_item_id: Some(item.id.clone()),
        attempt: u32::try_from(item.attempt_count).ok(),
        outcome: Some(outcome.to_owned()),
        error_code: error_code.map(str::to_owned),
        ..Default::default()
    });
}

async fn validate_local_archive_source(path: &Path) -> Result<PathBuf, AppError> {
    if !path.is_absolute() {
        return Err(AppError::Validation(
            "archive source path must be absolute".to_owned(),
        ));
    }
    if path.to_string_lossy().starts_with(r"\\") {
        return Err(AppError::Validation(
            "Python output must be local before Rust archives it".to_owned(),
        ));
    }
    let canonical = tokio::fs::canonicalize(path).await?;
    let metadata = tokio::fs::metadata(&canonical).await?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(AppError::Validation(
            "archive source must be a non-empty file".to_owned(),
        ));
    }
    Ok(canonical)
}

fn image_mime_type(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("bmp") => Some("image/bmp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db,
        models::{
            archive_naming::{ArchiveNamingSettings, UpdateArchiveNamingSettingsInput},
            capture::{
                CaptureItemIdInput, CompleteCaptureProcessingInput, LabelCaptureInput,
                RegisterCaptureInput, RelabelCaptureInput,
            },
            character::CreateCharacterInput,
        },
        services::{
            archive_naming_settings_service, capture_service, character_service, test_support,
        },
    };

    struct Fixture {
        _workspace: tempfile::TempDir,
        item: CaptureItem,
        source: PathBuf,
        annotated: PathBuf,
        avatar: PathBuf,
        destination: PathBuf,
    }

    async fn ready_to_archive(pool: &SqlitePool) -> Fixture {
        let project = test_support::project_with_directories(pool, "Archive")
            .await
            .expect("project fixture");
        let character = character_service::create(
            pool,
            CreateCharacterInput {
                project_id: project.project_id.clone(),
                name: "Ava:Star".to_owned(),
                aliases_json: None,
            },
        )
        .await
        .expect("character");
        let source_directory = project.source_directory.clone();
        let output_directory = project.output_directory.clone();
        let destination = project.destination_directory.clone();
        let source = source_directory.join("shot-001.png");
        let annotated = output_directory.join("shot-001-annotated.png");
        let avatar = output_directory.join("shot-001-avatar.png");
        tokio::fs::write(&annotated, b"annotated result")
            .await
            .expect("annotated");
        tokio::fs::write(&avatar, b"avatar result")
            .await
            .expect("avatar");

        let session = test_support::start_session(pool, &project.project_id)
            .await
            .expect("session");
        tokio::fs::write(&source, b"untouched source")
            .await
            .expect("source");
        let item = capture_service::register_capture(
            pool,
            RegisterCaptureInput {
                session_id: session.id,
                source_path: capture_service::path_to_string(&source),
            },
        )
        .await
        .expect("register");
        let item = capture_service::label_capture(
            pool,
            LabelCaptureInput {
                capture_item_id: item.id,
                character_id: Some(character.id),
                classification: Some("person".to_owned()),
            },
        )
        .await
        .expect("label");
        let item = capture_service::mark_processing(
            pool,
            CaptureItemIdInput {
                capture_item_id: item.id,
            },
        )
        .await
        .expect("processing");
        let item = capture_service::complete_processing(
            pool,
            CompleteCaptureProcessingInput {
                capture_item_id: item.id,
                annotated_path: Some(capture_service::path_to_string(&annotated)),
                avatar_path: Some(capture_service::path_to_string(&avatar)),
                face_box_json: Some(r#"{"x":1,"y":2,"width":3,"height":4}"#.to_owned()),
                face_feature: None,
                face_feature_model_id: None,
                face_feature_model_version: None,
                face_count: None,
                face_sharpness: None,
                face_area_ratio: None,
                warnings_json: None,
            },
        )
        .await
        .expect("processed");

        Fixture {
            _workspace: project._workspace,
            item,
            source,
            annotated,
            avatar,
            destination,
        }
    }

    #[tokio::test]
    async fn direct_archive_rejects_replaced_source_even_with_ready_derived_outputs() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        let original = tokio::fs::read(&fixture.source).await.unwrap();
        let replacement = b"different source";
        assert_eq!(original.len(), replacement.len());
        tokio::fs::write(&fixture.source, replacement)
            .await
            .unwrap();

        let result = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await;
        assert!(matches!(result, Err(AppError::Conflict(_))));
        let current = capture_service::get_item(&pool, &fixture.item.id)
            .await
            .unwrap();
        assert_eq!(current.source_file_state, "replaced");
        assert!(current.destination_path.is_none());
        assert!(current.asset_id.is_none());
        assert_eq!(tokio::fs::read(&fixture.source).await.unwrap(), replacement);
        assert_eq!(
            tokio::fs::read(&fixture.annotated).await.unwrap(),
            b"annotated result"
        );
    }

    #[tokio::test]
    async fn copy_verified_atomic_replaces_only_the_items_own_archive() {
        let workspace = tempfile::tempdir().expect("workspace");
        let source = workspace.path().join("new.png");
        let destination = workspace.path().join("archived.png");
        tokio::fs::write(&source, b"fresh-annotated-content")
            .await
            .expect("source");
        tokio::fs::write(&destination, b"old")
            .await
            .expect("destination");

        // A foreign file at the destination stays protected.
        let error = copy_verified_atomic(&source, &destination, "item-1", None)
            .await
            .expect_err("foreign destination must be refused");
        assert!(matches!(error, AppError::Archive(_)));
        assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"old");

        // Re-processing the item itself replaces its own previous archive.
        let expected = tokio::fs::metadata(&source).await.unwrap().len();
        let size = copy_verified_atomic(
            &source,
            &destination,
            "item-1",
            Some(&capture_service::sha256_file(&destination).await.unwrap()),
        )
        .await
        .expect("replace own archive");
        assert_eq!(size.0, expected);
        assert_eq!(
            tokio::fs::read(&destination).await.unwrap(),
            b"fresh-annotated-content"
        );
    }

    #[tokio::test]
    async fn equal_length_replacement_requires_old_hash_and_writes_new_bytes() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("new.png");
        let destination = workspace.path().join("old.png");
        tokio::fs::write(&source, b"new!").await.unwrap();
        tokio::fs::write(&destination, b"old!").await.unwrap();
        let old_hash = capture_service::sha256_file(&destination).await.unwrap();
        assert!(copy_verified_atomic(&source, &destination, "id", None)
            .await
            .is_err());
        assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"old!");
        let (size, hash) = copy_verified_atomic(&source, &destination, "id", Some(&old_hash))
            .await
            .unwrap();
        assert_eq!(size, 4);
        assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"new!");
        assert_eq!(hash, capture_service::sha256_file(&source).await.unwrap());
        // A retry after promotion, before persisting its new fingerprint, can
        // reuse exactly the new output even though the old hash is obsolete.
        assert!(
            copy_verified_atomic(&source, &destination, "id", Some(&old_hash))
                .await
                .is_ok()
        );
        // An external edit with the same byte length must not be overwritten.
        tokio::fs::write(&destination, b"edit").await.unwrap();
        assert!(
            copy_verified_atomic(&source, &destination, "id", Some(&hash))
                .await
                .is_err()
        );
        assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"edit");
    }

    #[tokio::test]
    async fn legacy_local_output_adopts_only_a_byte_identical_destination() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let destination = PathBuf::from(completed.destination_path.clone().unwrap());
        let clear = |pool: sqlx::SqlitePool, id: String| async move {
            sqlx::query("DELETE FROM capture_archive_fingerprints WHERE capture_item_id = ?")
                .bind(id)
                .execute(&pool)
                .await
                .expect("clear fingerprints");
        };
        let fingerprint = |pool: sqlx::SqlitePool, id: String, path: String| async move {
            sqlx::query_scalar::<_, String>(
                "SELECT content_hash FROM capture_archive_fingerprints WHERE capture_item_id = ? AND path = ?",
            )
            .bind(id)
            .bind(path)
            .fetch_optional(&pool)
            .await
            .expect("fingerprint")
        };

        // A pre-fingerprint archive whose old local output still matches the
        // destination can be adopted: the local file is our own product.
        clear(pool.clone(), completed.id.clone()).await;
        verify_legacy_outputs_before_reprocessing(&pool, &completed)
            .await
            .expect("verify legacy outputs");
        let adopted = fingerprint(
            pool.clone(),
            completed.id.clone(),
            capture_service::path_to_string(&destination),
        )
        .await;
        assert_eq!(
            adopted,
            Some(capture_service::sha256_file(&destination).await.unwrap())
        );

        // An externally edited destination differs from the local output and
        // must never be adopted as ours.
        clear(pool.clone(), completed.id.clone()).await;
        tokio::fs::write(&destination, b"edited by hand")
            .await
            .expect("edit destination");
        verify_legacy_outputs_before_reprocessing(&pool, &completed)
            .await
            .expect("verify legacy outputs");
        assert!(
            fingerprint(
                pool.clone(),
                completed.id.clone(),
                capture_service::path_to_string(&destination),
            )
            .await
            .is_none(),
            "an unverifiable destination must not be adopted"
        );
    }

    #[tokio::test]
    async fn legacy_destination_without_proof_gets_a_stable_repair_name() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let destination = PathBuf::from(completed.destination_path.clone().unwrap());
        sqlx::query("DELETE FROM capture_archive_fingerprints WHERE capture_item_id = ?")
            .bind(&completed.id)
            .execute(&pool)
            .await
            .expect("clear fingerprints");
        // The repaired output differs from the unknown old file.
        tokio::fs::write(&fixture.annotated, b"repaired annotated bytes")
            .await
            .expect("repaired output");

        let resolved = resolve_legacy_repair_destination(
            &pool,
            &completed,
            &fixture.annotated,
            destination.clone(),
        )
        .await
        .expect("resolve repaired destination");
        assert_ne!(resolved, destination);
        assert!(
            resolved
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(" - repaired-")),
            "expected the preserved-name fallback, got {}",
            resolved.display()
        );
        // Retries resolve to the same deterministic name...
        let again = resolve_legacy_repair_destination(
            &pool,
            &completed,
            &fixture.annotated,
            destination.clone(),
        )
        .await
        .expect("resolve again");
        assert_eq!(again, resolved);
        // ...and the unknown old file is left untouched.
        assert_eq!(
            tokio::fs::read(&destination).await.unwrap(),
            b"annotated result"
        );
        // A recorded identity keeps the strict in-place path.
        sqlx::query(
            "INSERT INTO capture_archive_fingerprints(capture_item_id, path, content_hash) VALUES (?, ?, ?)",
        )
        .bind(&completed.id)
        .bind(capture_service::path_to_string(&destination))
        .bind("recorded")
        .execute(&pool)
        .await
        .expect("record fingerprint");
        let strict = resolve_legacy_repair_destination(
            &pool,
            &completed,
            &fixture.annotated,
            destination.clone(),
        )
        .await
        .expect("resolve strict");
        assert_eq!(strict, destination);
    }

    #[tokio::test]
    async fn tracked_outputs_have_independent_hashes_and_legacy_targets_fail_closed() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .unwrap();
        let image = Path::new(completed.destination_path.as_deref().unwrap());
        let avatar = Path::new(completed.destination_avatar_path.as_deref().unwrap());
        let image_hash = previous_archive_hash(&pool, &completed, image)
            .await
            .unwrap()
            .unwrap();
        let avatar_hash = previous_archive_hash(&pool, &completed, avatar)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(image_hash, avatar_hash);
        assert_eq!(
            avatar_hash,
            capture_service::sha256_file(avatar).await.unwrap()
        );
        // A partial write records its new identity independently, so a later
        // avatar failure/retry does not invalidate the already completed image.
        tokio::fs::write(&fixture.annotated, b"new image")
            .await
            .unwrap();
        copy_tracked_archive(&pool, &completed, &fixture.annotated, image)
            .await
            .unwrap();
        assert_ne!(
            previous_archive_hash(&pool, &completed, image)
                .await
                .unwrap()
                .unwrap(),
            image_hash
        );
        assert_eq!(
            previous_archive_hash(&pool, &completed, avatar)
                .await
                .unwrap()
                .unwrap(),
            avatar_hash
        );
        // Legacy archives cannot be blessed by hashing their current bytes.
        sqlx::query("DELETE FROM capture_archive_fingerprints WHERE capture_item_id = ?")
            .bind(&completed.id)
            .execute(&pool)
            .await
            .unwrap();
        tokio::fs::write(&fixture.avatar, b"new avatar")
            .await
            .unwrap();
        assert!(
            copy_tracked_archive(&pool, &completed, &fixture.avatar, avatar)
                .await
                .is_err()
        );
        assert_eq!(tokio::fs::read(avatar).await.unwrap(), b"avatar result");
        assert!(!can_retire_previous_archive(&pool, &completed, avatar).await);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM capture_archive_fingerprints")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn rename_failure_fallback_requires_exact_new_content() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("new.png");
        let destination = workspace.path().join("old.png");
        tokio::fs::write(&source, b"new!").await.unwrap();
        tokio::fs::write(&destination, b"old!").await.unwrap();
        let expected = capture_service::sha256_file(&source).await.unwrap();
        let failed = || {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated rename failure",
            ))
        };
        assert!(verify_archive_promotion(&destination, &expected, failed())
            .await
            .is_err());
        assert!(verify_archive_promotion(&destination, &expected, Ok(()))
            .await
            .is_err());
        tokio::fs::write(&destination, b"new!").await.unwrap();
        assert!(verify_archive_promotion(&destination, &expected, failed())
            .await
            .is_ok());
        assert!(verify_archive_promotion(&destination, &expected, Ok(()))
            .await
            .is_ok());
    }

    #[test]
    fn promotion_checks_and_retry_checks_do_not_accept_equal_length_foreign_content() {
        let path = Path::new("archive.png");
        assert!(
            check_destination_identity(Some("externally-edited"), "new", Some("old"), path)
                .is_err()
        );
        assert!(check_destination_identity(Some("new"), "new", Some("old"), path).unwrap());
        assert!(!check_destination_identity(Some("old"), "new", Some("old"), path).unwrap());
    }

    #[tokio::test]
    async fn archives_outputs_atomically_and_indexes_the_asset() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        assert_eq!(completed.status, "completed");
        assert!(completed.archived_at.is_some());
        let asset_id = completed.asset_id.as_deref().expect("asset id");
        let final_image =
            PathBuf::from(completed.destination_path.as_deref().expect("destination"));
        let final_avatar = PathBuf::from(
            completed
                .destination_avatar_path
                .as_deref()
                .expect("avatar destination"),
        );
        assert_eq!(
            tokio::fs::read(&final_image).await.expect("archived image"),
            b"annotated result"
        );
        assert_eq!(
            tokio::fs::read(&final_avatar)
                .await
                .expect("archived avatar"),
            b"avatar result"
        );
        assert!(final_avatar.starts_with(fixture.destination.join("头像图")));

        // Archival never removes the user's screenshot or Python's recoverable
        // local outputs.
        assert_eq!(
            tokio::fs::read(&fixture.source).await.expect("source"),
            b"untouched source"
        );
        assert!(tokio::fs::try_exists(&fixture.annotated)
            .await
            .expect("annotated exists"));
        assert!(tokio::fs::try_exists(&fixture.avatar)
            .await
            .expect("avatar exists"));

        let project_link_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM project_assets WHERE asset_id = ?")
                .bind(asset_id)
                .fetch_one(&pool)
                .await
                .expect("project link");
        let character_link_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM asset_characters WHERE asset_id = ?")
                .bind(asset_id)
                .fetch_one(&pool)
                .await
                .expect("character link");
        assert_eq!(project_link_count, 1);
        assert_eq!(character_link_count, 1);

        let repeated = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id,
            },
        )
        .await
        .expect("idempotent archive");
        assert_eq!(repeated.asset_id.as_deref(), Some(asset_id));
    }

    #[tokio::test]
    async fn records_archive_failure_and_can_retry_without_losing_outputs() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        // The destination existed when the session started. Turning it into a
        // regular file simulates an unavailable/invalid NAS target.
        tokio::fs::remove_dir(&fixture.destination)
            .await
            .expect("remove destination directory");
        tokio::fs::write(&fixture.destination, b"not a directory")
            .await
            .expect("blocking file");

        let result = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await;
        assert!(result.is_err());
        let failed = capture_service::get_item(&pool, &fixture.item.id)
            .await
            .expect("failed item");
        assert_eq!(failed.status, "failed");
        assert!(failed.error_message.is_some());
        assert!(tokio::fs::try_exists(&fixture.annotated)
            .await
            .expect("local output remains"));

        tokio::fs::remove_file(&fixture.destination)
            .await
            .expect("remove test blocker");
        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id,
            },
        )
        .await
        .expect("retry archive");
        assert_eq!(completed.status, "completed");
    }

    #[test]
    fn sanitizes_windows_names_and_reserved_components() {
        assert_eq!(
            archive_naming::sanitize_windows_component("Ava:Star?"),
            "Ava_Star_"
        );
        assert_eq!(archive_naming::sanitize_windows_component("CON"), "_CON");
        assert_eq!(
            archive_naming::sanitize_windows_component("  . "),
            "capture"
        );
    }

    #[tokio::test]
    async fn archives_with_a_custom_naming_template() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        archive_naming_settings_service::update(
            &pool,
            UpdateArchiveNamingSettingsInput {
                settings: ArchiveNamingSettings {
                    template: "{date}_{source}_{classification}_{id}".to_owned(),
                    separator: "_".to_owned(),
                },
            },
        )
        .await
        .expect("save naming settings");

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let date: String = fixture
            .item
            .captured_at
            .chars()
            .filter(|character| character.is_ascii_digit())
            .take(8)
            .collect();
        let short_id = archive_naming::short_identifier(&fixture.item.id);
        let file_name = completed
            .destination_path
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .expect("destination file name");
        assert_eq!(file_name, format!("{date}_shot-001_person_{short_id}.png"));
    }

    #[tokio::test]
    async fn seq_placeholder_bumps_when_the_destination_is_taken() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        archive_naming_settings_service::update(
            &pool,
            UpdateArchiveNamingSettingsInput {
                settings: ArchiveNamingSettings {
                    template: "{source} {seq}".to_owned(),
                    separator: " - ".to_owned(),
                },
            },
        )
        .await
        .expect("save naming settings");

        // A different capture already claimed `{seq}=1` with different content.
        let taken = fixture.destination.join("人物图").join("shot-001 1.png");
        tokio::fs::create_dir_all(taken.parent().expect("parent"))
            .await
            .expect("directory");
        tokio::fs::write(&taken, b"different bytes")
            .await
            .expect("blocking file");

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let file_name = completed
            .destination_path
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .expect("destination file name");
        assert_eq!(file_name, "shot-001 2.png");
    }

    #[tokio::test]
    async fn reset_generation_names_the_archive_even_without_seq() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        archive_naming_settings_service::update(
            &pool,
            UpdateArchiveNamingSettingsInput {
                settings: ArchiveNamingSettings {
                    template: "{source}".to_owned(),
                    separator: " - ".to_owned(),
                },
            },
        )
        .await
        .expect("save naming settings");
        // The picture was reset before: a retained archive may still hold the
        // plain name, so the re-archived one has to differ.
        sqlx::query("UPDATE capture_items SET reset_generation = 1 WHERE id = ?")
            .bind(&fixture.item.id)
            .execute(&pool)
            .await
            .expect("bump reset generation");

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let file_name = completed
            .destination_path
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .expect("destination file name");
        assert!(
            file_name.contains(" - reset-1"),
            "expected the reset generation in {file_name}"
        );
    }

    #[tokio::test]
    async fn relabel_completed_person_reprocesses_and_replaces_old_archive() {
        let pool = db::test_pool().await;
        let fixture = ready_to_archive(&pool).await;
        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: fixture.item.id.clone(),
            },
        )
        .await
        .expect("archive");
        let old_destination =
            PathBuf::from(completed.destination_path.as_deref().expect("destination"));
        let old_avatar = PathBuf::from(
            completed
                .destination_avatar_path
                .as_deref()
                .expect("avatar destination"),
        );
        let old_asset_id = completed.asset_id.as_deref().expect("asset id").to_owned();
        assert!(old_destination.is_file());
        assert!(old_avatar.is_file());

        let project_id: String =
            sqlx::query_scalar("SELECT project_id FROM capture_sessions WHERE id = ?")
                .bind(&completed.session_id)
                .fetch_one(&pool)
                .await
                .expect("project id");
        let other = character_service::create(
            &pool,
            CreateCharacterInput {
                project_id,
                name: "Bella".to_owned(),
                aliases_json: None,
            },
        )
        .await
        .expect("other character");

        let relabeled = capture_service::relabel_capture_item(
            &pool,
            RelabelCaptureInput {
                capture_item_id: fixture.item.id.clone(),
                character_id: Some(other.id.clone()),
                classification: Some("person".to_owned()),
            },
        )
        .await
        .expect("relabel");
        assert_eq!(relabeled.status, "queued");
        assert!(relabeled.annotated_path.is_none());
        assert!(relabeled.avatar_path.is_none());
        assert!(relabeled.destination_path.is_some());
        assert!(relabeled.destination_avatar_path.is_some());
        assert!(relabeled.archived_at.is_none());

        // Full reprocessing with a configured engine writes fresh outputs.
        let processed = capture_service::mark_processing(
            &pool,
            CaptureItemIdInput {
                capture_item_id: relabeled.id.clone(),
            },
        )
        .await
        .expect("processing");
        assert_eq!(processed.status, "processing");
        let new_annotated = fixture.annotated.with_file_name("shot-001-annotated-2.png");
        let new_avatar = fixture.avatar.with_file_name("shot-001-avatar-2.png");
        tokio::fs::write(&new_annotated, b"annotated result v2")
            .await
            .expect("annotated v2");
        tokio::fs::write(&new_avatar, b"avatar result v2")
            .await
            .expect("avatar v2");
        capture_service::complete_processing(
            &pool,
            CompleteCaptureProcessingInput {
                capture_item_id: relabeled.id.clone(),
                annotated_path: Some(capture_service::path_to_string(&new_annotated)),
                avatar_path: Some(capture_service::path_to_string(&new_avatar)),
                face_box_json: Some(r#"{"x":1,"y":2,"width":3,"height":4}"#.to_owned()),
                face_feature: None,
                face_feature_model_id: None,
                face_feature_model_version: None,
                face_count: None,
                face_sharpness: None,
                face_area_ratio: None,
                warnings_json: None,
            },
        )
        .await
        .expect("complete processing");

        let rearchived = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: relabeled.id,
            },
        )
        .await
        .expect("rearchive");
        assert_eq!(rearchived.status, "completed");
        assert_eq!(rearchived.character_id.as_deref(), Some(other.id.as_str()));

        let new_destination = PathBuf::from(
            rearchived
                .destination_path
                .as_deref()
                .expect("new destination"),
        );
        assert_ne!(new_destination, old_destination);
        assert!(new_destination.is_file());
        #[cfg(windows)]
        {
            assert!(!old_destination.exists(), "old archive must be recycled");
            assert!(!old_avatar.exists(), "old avatar archive must be recycled");
        }
        #[cfg(not(windows))]
        {
            assert!(
                old_destination.exists(),
                "unsupported recycle must fail closed"
            );
            assert!(old_avatar.exists(), "unsupported recycle must fail closed");
        }

        let old_asset_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM assets WHERE id = ?")
            .bind(&old_asset_id)
            .fetch_one(&pool)
            .await
            .expect("old asset count");
        assert_eq!(old_asset_rows, 0, "old asset row must be removed");
        let old_project_links: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM project_assets WHERE asset_id = ?")
                .bind(&old_asset_id)
                .fetch_one(&pool)
                .await
                .expect("old link count");
        assert_eq!(old_project_links, 0, "old project link must be removed");

        // The user's source screenshot stays untouched through the whole cycle.
        assert_eq!(
            tokio::fs::read(&fixture.source).await.expect("source"),
            b"untouched source"
        );
    }

    async fn direct_capture_fixture(
        pool: &SqlitePool,
        classification: &str,
    ) -> (tempfile::TempDir, CaptureItem, PathBuf, PathBuf) {
        let project = test_support::project_with_directories(pool, "Direct")
            .await
            .expect("project fixture");
        let source_directory = project.source_directory.clone();
        let destination = project.destination_directory.clone();
        let source = source_directory.join("shot-002.png");
        let session = test_support::start_session(pool, &project.project_id)
            .await
            .expect("session");
        tokio::fs::write(&source, b"raw game frame")
            .await
            .expect("source");
        let item = capture_service::register_capture(
            pool,
            RegisterCaptureInput {
                session_id: session.id,
                source_path: capture_service::path_to_string(&source),
            },
        )
        .await
        .expect("register");
        let item = capture_service::label_capture(
            pool,
            LabelCaptureInput {
                capture_item_id: item.id,
                character_id: None,
                classification: Some(classification.to_owned()),
            },
        )
        .await
        .expect("label");
        assert_eq!(item.classification, classification);
        let item = capture_service::mark_processing(
            pool,
            CaptureItemIdInput {
                capture_item_id: item.id,
            },
        )
        .await
        .expect("processing");
        let item = capture_service::mark_archive_pending_from_processing(pool, &item.id)
            .await
            .expect("archive pending");
        (project._workspace, item, source, destination)
    }

    #[tokio::test]
    async fn archives_scene_source_directly_into_game_directory() {
        let pool = db::test_pool().await;
        let (_workspace, item, source, destination) = direct_capture_fixture(&pool, "scene").await;

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: item.id,
            },
        )
        .await
        .expect("archive");
        assert_eq!(completed.status, "completed");
        assert!(completed.asset_id.is_some());
        let final_path = PathBuf::from(completed.destination_path.as_deref().expect("destination"));
        assert!(final_path.starts_with(destination.join("游戏截图")));
        assert_eq!(
            tokio::fs::read(&final_path).await.expect("archived source"),
            b"raw game frame"
        );
        assert!(completed.destination_avatar_path.is_none());
        assert_eq!(
            tokio::fs::read(&source).await.expect("source preserved"),
            b"raw game frame"
        );
    }

    #[tokio::test]
    async fn archives_private_source_directly_into_private_directory() {
        let pool = db::test_pool().await;
        let (_workspace, item, source, destination) =
            direct_capture_fixture(&pool, "private").await;

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: item.id,
            },
        )
        .await
        .expect("archive");
        assert_eq!(completed.status, "completed");
        let final_path = PathBuf::from(completed.destination_path.as_deref().expect("destination"));
        assert!(final_path.starts_with(destination.join("收藏图")));
        assert_eq!(
            tokio::fs::read(&final_path).await.expect("archived source"),
            b"raw game frame"
        );
        assert_eq!(
            tokio::fs::read(&source).await.expect("source preserved"),
            b"raw game frame"
        );
    }

    #[tokio::test]
    async fn scene_label_requires_no_character_and_queues() {
        let pool = db::test_pool().await;
        let project = test_support::project_with_directories(&pool, "SceneOnly")
            .await
            .expect("project fixture");
        let source_directory = project.source_directory.clone();
        let source = source_directory.join("shot-003.png");
        let session = test_support::start_session(&pool, &project.project_id)
            .await
            .expect("session");
        tokio::fs::write(&source, b"pending").await.expect("source");
        let item = capture_service::register_capture(
            &pool,
            RegisterCaptureInput {
                session_id: session.id,
                source_path: capture_service::path_to_string(&source),
            },
        )
        .await
        .expect("register");
        assert_eq!(item.classification, "unclassified");
        assert_eq!(item.status, "awaiting_label");

        let scene = capture_service::label_capture(
            &pool,
            LabelCaptureInput {
                capture_item_id: item.id.clone(),
                character_id: None,
                classification: Some("scene".to_owned()),
            },
        )
        .await
        .expect("label scene");
        assert_eq!(scene.classification, "scene");
        assert_eq!(scene.status, "queued");
    }

    #[tokio::test]
    async fn archives_person_without_annotated_to_unrecognized_directory() {
        let pool = db::test_pool().await;
        let project = test_support::project_with_directories(&pool, "Degraded")
            .await
            .expect("project fixture");
        let source_directory = project.source_directory.clone();
        let source = source_directory.join("shot-004.png");
        let session = test_support::start_session(&pool, &project.project_id)
            .await
            .expect("session");
        // The screenshot must appear after the session baseline snapshot so
        // discovery would treat it as a new capture.
        tokio::fs::write(&source, b"raw-capture")
            .await
            .expect("source file");
        let character = character_service::create(
            &pool,
            CreateCharacterInput {
                project_id: project.project_id.clone(),
                name: "Aurora".to_owned(),
                aliases_json: None,
            },
        )
        .await
        .expect("character");
        let item = capture_service::register_capture(
            &pool,
            RegisterCaptureInput {
                session_id: session.id.clone(),
                source_path: capture_service::path_to_string(&source),
            },
        )
        .await
        .expect("register");
        let labelled = capture_service::label_capture(
            &pool,
            LabelCaptureInput {
                capture_item_id: item.id.clone(),
                character_id: Some(character.id.clone()),
                classification: Some("person".to_owned()),
            },
        )
        .await
        .expect("label person");
        let claimed = capture_service::mark_processing(
            &pool,
            CaptureItemIdInput {
                capture_item_id: labelled.id.clone(),
            },
        )
        .await
        .expect("claim processing");
        assert_eq!(claimed.status, "processing");
        let pending = capture_service::complete_processing_without_engine(&pool, &item.id)
            .await
            .expect("degraded complete");
        assert_eq!(pending.status, "archive_pending");

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: pending.id.clone(),
            },
        )
        .await
        .expect("archive degraded person");
        assert_eq!(completed.status, "completed");
        assert_eq!(completed.classification, "person");
        let destination = completed.destination_path.as_deref().expect("destination");
        assert!(
            destination.contains("人物图（未识别）"),
            "unexpected destination: {destination}"
        );
        assert!(completed.annotated_path.is_none());

        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM asset_characters WHERE asset_id = ? AND character_id = ?",
        )
        .bind(&completed.asset_id)
        .bind(character.id)
        .fetch_one(&pool)
        .await
        .expect("asset character link");
        assert_eq!(linked, 1);
        assert!(source.is_file(), "source screenshot must stay untouched");
    }

    #[tokio::test]
    async fn archives_recognized_person_to_original_directory_when_annotation_disabled() {
        let pool = db::test_pool().await;
        processing_settings_service::update(
            &pool,
            crate::models::vision::ProcessingSettings {
                annotate_person: Some(false),
                ..Default::default()
            },
        )
        .await
        .expect("disable annotation");
        let project = test_support::project_with_directories(&pool, "NoAnnotation")
            .await
            .expect("project fixture");
        let source_directory = project.source_directory.clone();
        let source = source_directory.join("shot-005.png");
        let session = test_support::start_session(&pool, &project.project_id)
            .await
            .expect("session");
        tokio::fs::write(&source, b"raw-capture-5")
            .await
            .expect("source file");
        let character = character_service::create(
            &pool,
            CreateCharacterInput {
                project_id: project.project_id.clone(),
                name: "Aurora".to_owned(),
                aliases_json: None,
            },
        )
        .await
        .expect("character");
        let item = capture_service::register_capture(
            &pool,
            RegisterCaptureInput {
                session_id: session.id.clone(),
                source_path: capture_service::path_to_string(&source),
            },
        )
        .await
        .expect("register");
        let labelled = capture_service::label_capture(
            &pool,
            LabelCaptureInput {
                capture_item_id: item.id.clone(),
                character_id: Some(character.id.clone()),
                classification: Some("person".to_owned()),
            },
        )
        .await
        .expect("label person");
        let claimed = capture_service::mark_processing(
            &pool,
            CaptureItemIdInput {
                capture_item_id: labelled.id.clone(),
            },
        )
        .await
        .expect("claim processing");
        assert_eq!(claimed.status, "processing");
        // Simulates a successful processing pass with annotation skipped:
        // feature/avatar data may exist, but no annotated output is written.
        let pending = capture_service::complete_processing(
            &pool,
            CompleteCaptureProcessingInput {
                capture_item_id: item.id.clone(),
                annotated_path: None,
                avatar_path: None,
                face_box_json: None,
                face_feature: None,
                face_feature_model_id: None,
                face_feature_model_version: None,
                face_count: None,
                face_sharpness: None,
                face_area_ratio: None,
                warnings_json: None,
            },
        )
        .await
        .expect("complete without annotation");
        assert_eq!(pending.status, "archive_pending");

        let completed = archive(
            &pool,
            CaptureItemIdInput {
                capture_item_id: pending.id.clone(),
            },
        )
        .await
        .expect("archive person without annotation");
        assert_eq!(completed.status, "completed");
        let destination = completed.destination_path.as_deref().expect("destination");
        assert!(
            destination.contains("人物图（原图）"),
            "unexpected destination: {destination}"
        );
        assert!(
            destination.contains("Aurora"),
            "name missing: {destination}"
        );
        assert!(completed.annotated_path.is_none());
        assert!(source.is_file(), "source screenshot must stay untouched");
    }
}

#[cfg(test)]
mod storage_policy_tests {
    use super::*;
    use tempfile::tempdir;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([200, 100, 50]),
        ));
        let mut bytes = Vec::new();
        image
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))
            .expect("encode png");
        bytes
    }

    fn spec(size: &str, format: &str) -> ArchiveSpec {
        ArchiveSpec {
            size: size.to_owned(),
            format: format.to_owned(),
            quality: 90,
            native_size: None,
        }
    }

    #[tokio::test]
    async fn direct_archives_use_the_prepared_extension_and_mime_type() {
        for (format, extension, mime_type, image_format) in [
            ("jpeg", "jpg", "image/jpeg", image::ImageFormat::Jpeg),
            ("webp", "webp", "image/webp", image::ImageFormat::WebP),
        ] {
            let pool = crate::db::test_pool().await;
            let project = crate::services::test_support::project_with_directories(&pool, "Format")
                .await
                .unwrap();
            let session = crate::services::test_support::start_session(&pool, &project.project_id)
                .await
                .unwrap();
            let source = project.source_directory.join("capture.png");
            let original = png_bytes(80, 60);
            tokio::fs::write(&source, &original).await.unwrap();
            let item = capture_service::register_capture(
                &pool,
                crate::models::capture::RegisterCaptureInput {
                    session_id: session.id,
                    source_path: capture_service::path_to_string(&source),
                },
            )
            .await
            .unwrap();
            sqlx::query(
                "UPDATE capture_items SET classification = 'scene', status = 'archive_pending' WHERE id = ?",
            )
            .bind(&item.id)
            .execute(&pool)
            .await
            .unwrap();
            let item = capture_service::get_item(&pool, &item.id).await.unwrap();
            let naming = archive_naming_settings_service::get(&pool).await.unwrap();
            let completed = archive_source_direct(
                &pool,
                &item,
                &project.destination_directory,
                "游戏截图",
                None,
                &naming,
                &spec("keep", format),
            )
            .await
            .unwrap();
            let path = Path::new(completed.destination_path.as_deref().unwrap());
            assert_eq!(
                path.extension().and_then(|value| value.to_str()),
                Some(extension)
            );
            let archived = tokio::fs::read(path).await.unwrap();
            assert_eq!(image::guess_format(&archived).unwrap(), image_format);
            assert_eq!(image::image_dimensions(path).unwrap(), (80, 60));
            let stored_mime: Option<String> =
                sqlx::query_scalar("SELECT mime_type FROM assets WHERE id = ?")
                    .bind(completed.asset_id.as_deref())
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(stored_mime.as_deref(), Some(mime_type));
            let facts = image_facts_service::read(&pool, &item.id)
                .await
                .unwrap()
                .destination
                .unwrap();
            assert_eq!(facts.format.as_deref(), Some(format));
            assert_eq!(facts.bytes, Some(archived.len() as u64));
            assert_eq!(tokio::fs::read(&source).await.unwrap(), original);
        }
    }

    #[test]
    fn policy_maps_to_target_height_only_for_known_sizes() {
        assert_eq!(archive_output_height("keep"), None);
        assert_eq!(archive_output_height("1080p"), Some(1080));
        assert_eq!(archive_output_height("1440p"), Some(1440));
        assert_eq!(archive_output_height("2160p"), Some(2160));
        assert_eq!(archive_output_height("720p"), None);
    }

    #[tokio::test]
    async fn downscales_oversized_raw_copies_and_leaves_smaller_ones_alone() {
        let workspace = tempdir().unwrap();
        let oversized = workspace.path().join("capture.png");
        tokio::fs::write(&oversized, png_bytes(3840, 2160))
            .await
            .unwrap();

        let prepared = prepare_archive_source(&oversized, &spec("1080p", "keep"), workspace.path())
            .await
            .expect("prepare");
        assert!(prepared.temporary.is_some(), "expected a resized copy");
        assert_eq!(
            image::image_dimensions(&prepared.path).unwrap(),
            (1920, 1080)
        );
        let temporary = prepared.path.clone();
        prepared.cleanup().await;
        assert!(!temporary.exists(), "resize scratch file must be removed");

        let small = workspace.path().join("small.png");
        tokio::fs::write(&small, png_bytes(1280, 720))
            .await
            .unwrap();
        let kept = prepare_archive_source(&small, &spec("1080p", "keep"), workspace.path())
            .await
            .expect("prepare small");
        assert!(kept.temporary.is_none());
        assert_eq!(kept.path, small);
        assert_eq!(kept.facts.size_policy_applied, Some(true));

        let keep_policy =
            prepare_archive_source(&oversized, &spec("keep", "keep"), workspace.path())
                .await
                .expect("prepare keep");
        assert!(keep_policy.temporary.is_none());
        assert_eq!(keep_policy.path, oversized);
        assert_eq!(keep_policy.facts.quality_kind.as_deref(), Some("lossless"));
    }

    #[tokio::test]
    async fn converts_format_even_when_the_size_is_kept() {
        let workspace = tempdir().unwrap();
        let source = workspace.path().join("capture.png");
        tokio::fs::write(&source, png_bytes(800, 600))
            .await
            .unwrap();
        let prepared = prepare_archive_source(&source, &spec("keep", "webp"), workspace.path())
            .await
            .expect("prepare");
        assert!(
            prepared.temporary.is_some(),
            "format conversion must re-encode"
        );
        assert_eq!(
            prepared.path.extension().and_then(|value| value.to_str()),
            Some("webp")
        );
        assert_eq!(image::image_dimensions(&prepared.path).unwrap(), (800, 600));
        assert_eq!(prepared.facts.format.as_deref(), Some("webp"));
        assert_eq!(prepared.facts.quality_kind.as_deref(), Some("lossless"));
        assert_eq!(prepared.facts.quality, None);
        assert_eq!(prepared.facts.size_policy.as_deref(), Some("keep"));
        assert_eq!(prepared.facts.format_applied, Some(true));
        prepared.cleanup().await;
    }

    #[tokio::test]
    async fn jpeg_conversion_flattens_transparency_on_white_and_records_the_quality() {
        let workspace = tempdir().unwrap();
        let transparent = workspace.path().join("cutout.png");
        let mut image = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 0]));
        for x in 8..16 {
            for y in 0..16 {
                image.put_pixel(x, y, image::Rgba([200, 10, 10, 255]));
            }
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))
            .expect("encode png");
        tokio::fs::write(&transparent, bytes).await.unwrap();

        let mut jpeg_spec = spec("keep", "jpeg");
        jpeg_spec.quality = 88;
        let prepared = prepare_archive_source(&transparent, &jpeg_spec, workspace.path())
            .await
            .expect("prepare");
        assert_eq!(prepared.facts.quality_kind.as_deref(), Some("quality"));
        assert_eq!(prepared.facts.quality, Some(88));
        let decoded = image::open(&prepared.path).expect("decode jpeg").to_rgb8();
        let white = decoded.get_pixel(2, 2);
        assert!(
            white[0] >= 240 && white[1] >= 240 && white[2] >= 240,
            "transparent pixels must composite on white, got {white:?}"
        );
        let red = decoded.get_pixel(13, 13);
        assert!(
            red[0] > 150 && red[0] > red[2],
            "opaque pixels keep their color, got {red:?}"
        );
        prepared.cleanup().await;
    }

    #[tokio::test]
    async fn same_format_jpeg_applies_quality_without_resizing() {
        let workspace = tempdir().unwrap();
        let source = workspace.path().join("capture.jpg");
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| {
            image::Rgb([(x * 17) as u8, (y * 23) as u8, (x * y * 7) as u8])
        }));
        let mut original = Vec::new();
        image
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut original,
                100,
            ))
            .unwrap();
        tokio::fs::write(&source, &original).await.unwrap();

        let kept = prepare_archive_source(&source, &spec("keep", "keep"), workspace.path())
            .await
            .unwrap();
        assert!(kept.temporary.is_none());
        assert_eq!(kept.path, source);
        assert_eq!(kept.facts.quality, None);

        let mut low_spec = spec("keep", "jpeg");
        low_spec.quality = 20;
        let low = prepare_archive_source(&source, &low_spec, workspace.path())
            .await
            .unwrap();
        let high = prepare_archive_source(&source, &spec("keep", "jpeg"), workspace.path())
            .await
            .unwrap();
        assert!(low.temporary.is_some());
        assert!(high.temporary.is_some());
        assert_eq!(image::image_dimensions(&low.path).unwrap(), (64, 48));
        assert_eq!(image::image_dimensions(&high.path).unwrap(), (64, 48));
        assert_eq!(low.facts.quality_kind.as_deref(), Some("quality"));
        assert_eq!(low.facts.quality, Some(20));
        assert_eq!(high.facts.quality, Some(90));
        let low_bytes = tokio::fs::read(&low.path).await.unwrap();
        let high_bytes = tokio::fs::read(&high.path).await.unwrap();
        assert!(low_bytes.len() < high_bytes.len());
        assert_ne!(low_bytes, original);
        assert_eq!(tokio::fs::read(&source).await.unwrap(), original);
        low.cleanup().await;
        high.cleanup().await;
    }

    #[tokio::test]
    async fn explicit_webp_reencodes_lossy_webp_as_lossless_while_keep_copies_it() {
        // One-pixel lossy WebP (VP8), so passing through the original bytes
        // cannot satisfy the explicit lossless output policy.
        let original: &[u8] = &[
            0x52, 0x49, 0x46, 0x46, 0x22, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50,
            0x38, 0x20, 0x16, 0x00, 0x00, 0x00, 0x30, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x01, 0x00,
            0x01, 0x00, 0x0e, 0xc0, 0xfe, 0x25, 0xa4, 0x00, 0x03, 0x70, 0x00, 0x00, 0x00, 0x00,
        ];
        let workspace = tempdir().unwrap();
        let source = workspace.path().join("capture.webp");
        tokio::fs::write(&source, original).await.unwrap();
        let decoded_source = image::open(&source).unwrap().to_rgba8();
        let kept = prepare_archive_source(&source, &spec("keep", "keep"), workspace.path())
            .await
            .unwrap();
        assert!(kept.temporary.is_none());
        assert_eq!(kept.path, source);
        assert_eq!(kept.facts.quality_kind.as_deref(), Some("unknown"));

        let prepared = prepare_archive_source(&source, &spec("keep", "webp"), workspace.path())
            .await
            .unwrap();
        assert!(prepared.temporary.is_some());
        let encoded = tokio::fs::read(&prepared.path).await.unwrap();
        assert_eq!(&encoded[12..16], b"VP8L");
        assert_eq!(
            image::open(&prepared.path).unwrap().to_rgba8(),
            decoded_source
        );
        assert_eq!(prepared.facts.quality_kind.as_deref(), Some("lossless"));
        assert_eq!(prepared.facts.quality, None);
        assert_eq!(prepared.facts.format_applied, Some(true));
        assert_eq!(tokio::fs::read(&source).await.unwrap(), original);
        prepared.cleanup().await;
    }

    #[tokio::test]
    async fn native_policy_follows_the_engine_size_and_marks_missing_metadata() {
        let workspace = tempdir().unwrap();
        let source = workspace.path().join("capture.png");
        tokio::fs::write(&source, png_bytes(3840, 2160))
            .await
            .unwrap();

        let mut native = spec("native", "keep");
        native.native_size = Some((800, 1080));
        let prepared = prepare_archive_source(&source, &native, workspace.path())
            .await
            .expect("prepare");
        assert_eq!(
            image::image_dimensions(&prepared.path).unwrap(),
            (1920, 1080)
        );
        assert_eq!(prepared.facts.size_policy.as_deref(), Some("native"));
        assert_eq!(prepared.facts.size_policy_applied, Some(true));
        prepared.cleanup().await;

        native.native_size = Some((6400, 4320));
        let kept = prepare_archive_source(&source, &native, workspace.path())
            .await
            .unwrap();
        assert!(kept.temporary.is_none(), "native must never upscale");
        assert_eq!(image::image_dimensions(&kept.path).unwrap(), (3840, 2160));

        let missing = spec("native", "keep");
        let kept = prepare_archive_source(&source, &missing, workspace.path())
            .await
            .expect("prepare without engine data");
        assert!(kept.temporary.is_none());
        assert_eq!(kept.path, source);
        assert_eq!(kept.facts.size_policy_applied, Some(false));
    }

    #[tokio::test]
    async fn undecodable_sources_pass_through_and_report_the_unapplied_conversion() {
        let workspace = tempdir().unwrap();
        let source = workspace.path().join("weird.bmp");
        tokio::fs::write(&source, b"BMfake-bytes-that-no-decoder-accepts")
            .await
            .unwrap();
        let prepared = prepare_archive_source(&source, &spec("keep", "png"), workspace.path())
            .await
            .expect("prepare");
        assert!(prepared.temporary.is_none());
        assert_eq!(prepared.path, source);
        assert_eq!(prepared.facts.format, None);
        assert_eq!(prepared.facts.format_applied, Some(false));
        assert_eq!(prepared.facts.size_policy_applied, Some(true));
    }
}
