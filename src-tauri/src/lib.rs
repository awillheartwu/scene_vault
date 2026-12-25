mod commands;
mod db;
mod error;
mod models;
mod services;

use db::AppState;
use services::{
    data_maintenance_service::DataMaintenanceService,
    shortcuts::{CLASSIFY_POPUP_LABEL, NOTE_POPUP_LABEL},
};
use tauri::Manager;

const AUTOMATIC_BACKUP_PREFIX: &str = "scene-vault-auto-backup-";

fn backup_manifest_path(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension(format!(
        "sqlite.{}",
        models::data_maintenance::BACKUP_MANIFEST_EXTENSION
    ))
}

async fn automatic_backup_target(
    directory: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let base = format!("{AUTOMATIC_BACKUP_PREFIX}{stamp}");
    // Pruning can leave gaps in the suffixes. Never reuse a lower number
    // or the newest backup could immediately be pruned as the oldest.
    tokio::fs::create_dir_all(directory).await?;
    let mut entries = tokio::fs::read_dir(directory).await?;
    let mut last_index = None;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        if let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(&base)) {
            let manifest = format!(".{}", models::data_maintenance::BACKUP_MANIFEST_EXTENSION);
            let suffix = suffix.strip_suffix(&manifest).unwrap_or(suffix);
            last_index = last_index.max(automatic_backup_index(suffix));
        }
    }
    let name = match last_index {
        None => format!("{base}.sqlite"),
        Some(index) => {
            let next = index
                .checked_add(1)
                .ok_or_else(|| std::io::Error::other("backup index overflow"))?;
            format!("{base}-{next}.sqlite")
        }
    };
    Ok(directory.join(name))
}

fn automatic_backup_index(suffix: &str) -> Option<u32> {
    let suffix = suffix.strip_suffix(".sqlite")?;
    if suffix.is_empty() {
        return Some(0);
    }
    let digits = suffix.strip_prefix('-')?;
    if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

async fn prune_automatic_backups(
    automatic_directory: &std::path::Path,
) -> Result<(), error::AppError> {
    let mut entries = tokio::fs::read_dir(automatic_directory).await?;
    let mut backups = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(stem) = name
            .to_str()
            .and_then(|name| name.strip_prefix(AUTOMATIC_BACKUP_PREFIX))
        else {
            continue;
        };
        let Some((stamp, suffix)) = stem.split_at_checked(15) else {
            continue;
        };
        let Ok(time) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S") else {
            continue;
        };
        let Some(index) = automatic_backup_index(suffix) else {
            continue;
        };
        if entry.file_type().await?.is_file() {
            backups.push((time, index, entry.path()));
        }
    }
    backups.sort_unstable_by(|left, right| right.cmp(left));
    for (_, _, path) in backups.into_iter().skip(3) {
        if tokio::fs::remove_file(&path).await.is_ok() {
            let _ = tokio::fs::remove_file(backup_manifest_path(&path)).await;
        }
    }
    Ok(())
}

async fn open_and_prepare_database(
    database_path: &std::path::Path,
    backup_directory: &std::path::Path,
) -> Result<(sqlx::SqlitePool, u64), error::AppError> {
    let database_existed = database_path
        .metadata()
        .is_ok_and(|metadata| metadata.len() > 0);
    let pool = db::connect(database_path, true).await?;
    let latest = db::latest_schema_version();
    let migrations_table_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(&pool)
    .await?;
    let applied_version = if migrations_table_exists > 0 {
        sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await?
            .unwrap_or_default()
    } else {
        0
    };

    if database_existed && applied_version < latest {
        let automatic_directory = backup_directory.join("automatic");
        let target_path = automatic_backup_target(&automatic_directory).await?;
        let maintenance = DataMaintenanceService::new(
            database_path.to_path_buf(),
            env!("CARGO_PKG_VERSION"),
            latest,
        );
        if let Err(error) = maintenance.create_backup(&target_path).await {
            pool.close().await;
            return Err(error.into());
        }
        prune_automatic_backups(&automatic_directory).await?;
    }

    if let Err(error) = db::migrate(&pool).await {
        pool.close().await;
        return Err(error);
    }
    let maintenance = DataMaintenanceService::new(
        database_path.to_path_buf(),
        env!("CARGO_PKG_VERSION"),
        latest,
    );
    let report = match maintenance.preflight().await {
        Ok(report) => report,
        Err(error) => {
            pool.close().await;
            return Err(error.into());
        }
    };
    if !report.ok {
        pool.close().await;
        return Err(error::AppError::Conflict(format!(
            "database preflight failed: {}",
            report
                .quick_check
                .into_iter()
                .chain(report.foreign_key_issues)
                .chain(report.migration_issues)
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let recovered = match services::capture_service::recover_interrupted_processing(&pool).await {
        Ok(recovered) => recovered,
        Err(error) => {
            pool.close().await;
            return Err(error);
        }
    };
    Ok((pool, recovered))
}

type DatabaseStartupResult = (sqlx::SqlitePool, u64, Option<String>, bool);

/// Applies a staged restore before opening the live pool, then runs migrations
/// and preflight. If the restored database cannot be prepared, the pre-restore
/// snapshot is put back and opened once more. Keeping this orchestration out of
/// the Tauri setup closure makes the startup ordering directly testable.
async fn initialize_database_startup(
    database_path: &std::path::Path,
    backup_directory: &std::path::Path,
    recovery_directory: &std::path::Path,
    latest_schema_version: i64,
) -> Result<DatabaseStartupResult, error::AppError> {
    let maintenance = DataMaintenanceService::new(
        database_path.to_path_buf(),
        env!("CARGO_PKG_VERSION"),
        latest_schema_version,
    );
    let mut restore_was_applied = false;
    if maintenance.has_pending_restore(recovery_directory).await {
        match maintenance.apply_pending_restore(recovery_directory).await {
            Ok(_) => restore_was_applied = true,
            Err(error) => services::log_service::error(
                "data.maintenance",
                format!("staged database restore failed: {error}"),
            ),
        }
    }

    match open_and_prepare_database(database_path, backup_directory).await {
        Ok((pool, recovered)) => {
            if restore_was_applied {
                maintenance
                    .discard_pre_restore_snapshot(recovery_directory)
                    .await?;
            }
            Ok((pool, recovered, None, restore_was_applied))
        }
        Err(restore_error) if restore_was_applied => {
            maintenance.rollback_restore(recovery_directory).await?;
            match open_and_prepare_database(database_path, backup_directory).await {
                Ok((pool, recovered)) => {
                    services::log_service::error(
                        "data.maintenance",
                        format!(
                            "restored database was rejected; previous database recovered: {restore_error}"
                        ),
                    );
                    Ok((pool, recovered, None, false))
                }
                Err(rollback_error) => {
                    let fallback = db::recovery_pool().await?;
                    Ok((
                        fallback,
                        0,
                        Some(format!(
                            "restored database failed ({restore_error}); previous database could not reopen ({rollback_error})"
                        )),
                        false,
                    ))
                }
            }
        }
        Err(error) => {
            let fallback = db::recovery_pool().await?;
            Ok((fallback, 0, Some(error.to_string()), false))
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let dev_affinity = services::process_resource_service::restore_dev_runtime_affinity();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .on_window_event(|window, event| {
            // The classify/note popups are separate always-on-top windows;
            // closing the main window must close them too, otherwise the app
            // keeps running invisibly in the tray-less background with a
            // popup left on screen.
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::CloseRequested { .. })
            {
                let handle = window.app_handle();
                for label in [CLASSIFY_POPUP_LABEL, NOTE_POPUP_LABEL] {
                    if let Some(popup) = handle.get_webview_window(label) {
                        let _ = popup.close();
                    }
                }
            }
        })
        .setup(move |app| {
            let log_directory = app.path().app_log_dir()?;
            if let Err(error) = services::log_service::initialize(log_directory.clone()) {
                eprintln!("[ERROR] [app.startup] could not initialize logging: {error}");
            }
            if let Err(error) = services::perf_log_service::initialize(log_directory) {
                eprintln!("[ERROR] [app.startup] could not initialize perf logging: {error}");
            }
            match dev_affinity {
                Ok(Some((inherited, available))) => services::log_service::info(
                    "app.startup",
                    format!(
                        "dev application CPU affinity restored from build mask 0x{inherited:X} to system mask 0x{available:X}"
                    ),
                ),
                Err(error) => services::log_service::warn(
                    "app.startup",
                    format!("could not restore dev application CPU affinity: {error}"),
                ),
                Ok(None) => {},
            }
            services::log_service::info(
                "app.startup",
                format!("Scene Vault {} is starting", env!("CARGO_PKG_VERSION")),
            );
            let app_handle = app.handle().clone();
            let cache_root = app.path().app_cache_dir()?.join("capture-output");
            let database_path = db::database_path(app.handle())?;
            let app_data_directory = app.path().app_data_dir()?;
            let backup_directory = app_data_directory.join("backups");
            let recovery_directory = app_data_directory.join("recovery");
            std::fs::create_dir_all(&backup_directory)?;
            std::fs::create_dir_all(&recovery_directory)?;
            let latest_schema_version = db::latest_schema_version();
            let startup = tauri::async_runtime::block_on(initialize_database_startup(
                &database_path,
                &backup_directory,
                &recovery_directory,
                latest_schema_version,
            ))?;
            let (pool, recovered_items, database_error, restored_on_startup) = startup;
            let normal_mode = database_error.is_none();
            app.manage(AppState { pool: pool.clone() });
            services::resource_storage_service::configure_capture_output_dir(
                app.path().app_cache_dir()?.join("capture-output"),
            );
            app.manage(db::StartupState {
                database_path,
                backup_directory,
                recovery_directory,
                database_error: database_error.clone(),
                restored_on_startup,
            });
            if !normal_mode {
                services::log_service::error(
                    "data.maintenance",
                    format!(
                        "database unavailable; entering recovery mode: {}",
                        database_error
                            .as_deref()
                            .unwrap_or("unknown database error")
                    ),
                );
                return Ok(());
            }
            {
                let settings =
                    tauri::async_runtime::block_on(services::log_settings_service::get(&pool))?;
                services::log_service::configure(&settings)?;
                services::perf_log_service::configure(&settings);
            }
            if recovered_items > 0 {
                services::log_service::record_event(models::diagnostics::LogRecord {
                    level: models::diagnostics::LogLevel::Warn,
                    module: "capture.recovery".to_owned(),
                    message: format!("marked {recovered_items} interrupted captures as failed"),
                    event: Some("startup_recovery_completed".to_owned()),
                    outcome: Some("recovered".to_owned()),
                    ..Default::default()
                });
            }
            // A reset job lives in memory only, so a killed process leaves its
            // claims behind. Release them here; otherwise those pictures would
            // stay locked out of labeling and recognition forever.
            if let Err(error) = tauri::async_runtime::block_on(
                services::capture_reset_service::recover_interrupted(&pool),
            ) {
                services::log_service::error(
                    "capture.reset",
                    format!("could not release interrupted reset claims: {error}"),
                );
            }
            if let Err(error) = tauri::async_runtime::block_on(
                services::play_session_service::recover_interrupted(&pool),
            ) {
                services::log_service::error("play_session.recovery", error.to_string());
            }
            {
                let labels: Vec<String> = app.webview_windows().keys().cloned().collect();
                services::log_service::debug(
                    "window.startup",
                    format!("webview windows at startup: {labels:?}"),
                );
            }
            {
                let app_settings =
                    tauri::async_runtime::block_on(services::app_settings_service::get(&pool))?;
                services::shortcuts::register(app.handle(), &app_settings)?;
                services::app_settings_service::apply_runtime(&app_settings);
                if let Err(error) = tauri::async_runtime::block_on(
                    services::renpy_screenshot_settings_service::publish(&pool, app.handle()),
                ) {
                    services::log_service::warn(
                        "engine.screenshot",
                        format!("could not publish screenshot policy: {error}"),
                    );
                }
            }
            {
                // Caches live in the Local app directory; earlier builds kept
                // thumbnails next to the database, so migrate them once.
                services::thumbnail_service::migrate_legacy_cache(
                    &app.path().app_data_dir()?,
                    &app.path().app_local_data_dir()?,
                );
                let cache_root = app.path().app_local_data_dir()?;
                let app_settings =
                    tauri::async_runtime::block_on(services::app_settings_service::get(&pool))?;
                services::thumbnail_service::enforce_cache_limit(
                    &services::thumbnail_service::thumbnail_cache_dir(&cache_root),
                    (app_settings.thumbnail_cache_size_mb as u64).saturating_mul(1024 * 1024),
                );
            }
            {
                // AI-enabled installs ship a PyInstaller sidecar plus bundled
                // models and the annotation font. Fill the missing settings
                // once so the engine works without any manual configuration.
                if let Err(error) = tauri::async_runtime::block_on(
                    services::vision_settings_service::autoconfigure_bundled(
                        &pool,
                        &app.path().app_local_data_dir()?,
                    ),
                ) {
                    services::log_service::error(
                        "vision.settings",
                        format!("bundled vision autoconfigure failed: {error}"),
                    );
                }
            }
            tauri::async_runtime::spawn(
                services::capture_discovery_service::run_background_polling(
                    pool.clone(),
                    app_handle.clone(),
                ),
            );
            services::notes_service::run_background(pool.clone(), app_handle.clone());
            if let Err(error) = services::performance_monitor_service::start(app.handle()) {
                services::log_service::warn(
                    "app.resources",
                    format!("performance monitor unavailable: {error}"),
                );
            }
            services::archive_manifest_service::run_background(pool.clone());
            tauri::async_runtime::spawn(services::capture_worker_service::run(
                pool, app_handle, cache_root,
            ));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::external_connector::list_external_connector_profiles,
            commands::external_connector::upsert_external_connector_profile,
            commands::external_connector::delete_external_connector_profile,
            commands::external_connector::test_external_connector_profile,
            commands::external_connector::get_project_external_sync_overview,
            commands::external_connector::match_external_work,
            commands::external_connector::bind_project_external_work,
            commands::external_connector::unbind_project_external_work,
            commands::external_connector::set_external_version_target,
            commands::external_connector::preview_external_version_push,
            commands::external_connector::push_external_version,
            commands::version::suggest_project_version_label,
            commands::version::get_project_version_overview,
            commands::version::set_project_dialogue_total,
            commands::version::assign_unassigned_captures_version,
            commands::version::create_project_version,
            commands::version::update_project_version,
            commands::version::set_active_project_version,
            commands::version::delete_project_version,
            commands::version::bind_project_version_installation,
            commands::version::set_version_installation_metrics_inclusion,
            commands::version::preflight_remove_project_version_installation,
            commands::version::remove_project_version_installation,
            commands::version::assign_captures_version,
            commands::version::scan_installation_static_metrics,
            commands::play_session::list_play_sessions,
            commands::play_session::list_play_history,
            commands::play_session::get_play_activity,
            commands::play_session::update_play_session_idle,
            commands::play_session::create_manual_play_session,
            commands::play_session::assign_play_session_version,
            commands::play_session::stop_play_session_tracking,
            commands::play_session::delete_play_session,
            commands::data_maintenance::get_database_startup_status,
            commands::data_maintenance::preflight_database,
            commands::data_maintenance::create_database_backup,
            commands::data_maintenance::stage_database_restore,
            commands::data_maintenance::cancel_pending_database_restore,
            commands::data_maintenance::rebuild_database_indexes,
            commands::data_maintenance::restart_after_database_restore,
            commands::project::create_project,
            commands::project::list_projects,
            commands::project::list_project_overviews,
            commands::project::list_project_archive_usage,
            commands::project::cancel_project_archive_usage,
            commands::project::rename_project,
            commands::project::preview_project_deletion,
            commands::project::delete_project,
            commands::project::list_project_source_directories,
            commands::project::add_project_source_directory,
            commands::project::remove_project_source_directory,
            commands::project::set_project_source_directory_enabled,
            commands::project::set_project_destination_directory,
            commands::project::set_project_cover,
            commands::project::read_project_cover,
            commands::asset::create_asset,
            commands::character::create_character,
            commands::character::list_characters,
            commands::character::rename_character,
            commands::character::merge_characters,
            commands::character::preview_character_deletion,
            commands::character::delete_character,
            commands::character::set_character_avatar,
            commands::character::list_project_character_summaries,
            commands::capture_edit::list_capture_reset_candidates,
            commands::capture_edit::preview_capture_reset,
            commands::capture_edit::execute_capture_reset,
            commands::capture_edit::get_capture_reset,
            commands::capture_edit::discard_capture_reset,
            commands::capture_edit::get_capture_face_roi,
            commands::capture_edit::set_capture_face_roi,
            commands::capture_edit::preview_face_repair,
            commands::capture_edit::start_face_repair,
            commands::capture_edit::get_face_repair_status,
            commands::capture_edit::list_project_pending_captures,
            commands::capture::start_capture_session,
            commands::capture::list_capture_sessions,
            commands::capture::list_project_recent_captures,
            commands::capture::end_capture_session,
            commands::capture::list_capture_items,
            commands::capture::list_capture_history,
            commands::capture::discover_captures,
            commands::capture::preview_capture_deletion,
            commands::capture::delete_capture_item,
            commands::capture::reconcile_capture_files,
            commands::capture::reconcile_project_files,
            commands::capture::rebuild_archive_manifest,
            commands::capture::register_capture,
            commands::capture::label_capture,
            commands::capture::relabel_capture_item,
            commands::capture::retry_capture,
            commands::capture::retry_degraded_captures,
            commands::capture::list_category_items,
            commands::capture::list_unimported_captures,
            commands::capture::import_directory_captures,
            commands::capture::deferred_import_recognition_count,
            commands::capture::start_imported_recognition,
            commands::capture::mark_capture_processing,
            commands::capture::complete_capture_processing,
            commands::capture::mark_capture_failed,
            commands::capture::archive_capture,
            commands::capture::read_capture_image,
            commands::capture::read_capture_thumbnail,
            commands::capture::thumbnail_cache_status,
            commands::capture::classify_popup_context,
            commands::notes::get_project_note,
            commands::notes::list_project_notes,
            commands::notes::refresh_project_note,
            commands::notes::resolve_project_note_conflict,
            commands::notes::update_project_note,
            commands::notes::open_project_note,
            commands::notes::reveal_project_note,
            commands::recognition::set_recognition_suggestion,
            commands::recognition::review_recognition_suggestion,
            commands::recognition::accept_recognition_suggestion,
            commands::recognition::reject_suggestion_and_enroll,
            commands::recognition::batch_reject_and_enroll,
            commands::recognition::list_character_capture_items,
            commands::recognition::list_character_face_samples,
            commands::recognition::set_face_sample_status,
            commands::recognition::set_face_sample_flagged,
            commands::recognition::verify_capture_identity,
            commands::recognition::suggest_for_capture,
            commands::recognition::rebuild_face_bank,
            commands::recognition::refresh_capture_face_feature,
            commands::recognition::get_face_bank_model_status,
            commands::recognition::get_recognition_defaults,
            commands::vision::get_vision_settings,
            commands::vision::update_vision_settings,
            commands::vision::check_vision_engine,
            commands::vision::get_capture_runtime_status,
            commands::vision::list_bundled_fonts,
            commands::settings::get_renpy_screenshot_settings,
            commands::settings::update_renpy_screenshot_settings,
            commands::engine::get_project_renpy_screenshot_policy,
            commands::engine::set_project_renpy_screenshot_policy,
            commands::engine::set_installation_renpy_screenshot_policy,
            commands::settings::get_app_settings,
            commands::settings::update_app_settings,
            commands::settings::get_archive_naming_settings,
            commands::settings::update_archive_naming_settings,
            commands::settings::get_archive_output_settings,
            commands::settings::update_archive_output_settings,
            commands::settings::get_recognition_settings,
            commands::settings::update_recognition_settings,
            commands::settings::get_processing_settings,
            commands::settings::update_processing_settings,
            commands::diagnostics::list_debug_logs,
            commands::diagnostics::get_log_settings,
            commands::diagnostics::update_log_settings,
            commands::diagnostics::record_client_event,
            commands::diagnostics::get_log_status,
            commands::diagnostics::cleanup_debug_logs,
            commands::diagnostics::get_diagnostic_summary,
            commands::diagnostics::get_process_resource_status,
            commands::diagnostics::get_storage_resource_status,
            commands::diagnostics::cleanup_resource,
            commands::engine::detect_engine,
            commands::engine::get_project_engine_integration,
            commands::engine::install_project_engine_bridge,
            commands::engine::uninstall_project_engine_bridge,
            commands::engine::get_capture_engine_metadata,
            commands::engine::list_project_games,
            commands::engine::launch_project_game,
            commands::project::get_project_capture_policy,
            commands::project::set_project_archive_output_size,
            commands::project::set_project_capture_policy,
            commands::capture::get_capture_image_facts,
            commands::system::open_directory,
            commands::window::set_window_always_on_top,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Scene Vault");
    app.run(|_, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            services::performance_monitor_service::shutdown();
            tauri::async_runtime::block_on(services::vision_worker_service::shutdown());
        }
    });
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    async fn create_probe_database(path: &std::path::Path, value: &str) {
        let pool = db::connect(path, true)
            .await
            .expect("connect probe database");
        db::migrate(&pool).await.expect("migrate probe database");
        sqlx::query("CREATE TABLE startup_probe (value TEXT NOT NULL)")
            .execute(&pool)
            .await
            .expect("create startup probe");
        sqlx::query("INSERT INTO startup_probe (value) VALUES (?)")
            .bind(value)
            .execute(&pool)
            .await
            .expect("seed startup probe");
        pool.close().await;
    }

    async fn probe_value(pool: &sqlx::SqlitePool) -> String {
        sqlx::query_scalar("SELECT value FROM startup_probe")
            .fetch_one(pool)
            .await
            .expect("read startup probe")
    }

    async fn stage_database(
        live_path: &std::path::Path,
        source_path: &std::path::Path,
        workspace: &std::path::Path,
    ) -> std::path::PathBuf {
        let backups = workspace.join("source-backups");
        let recovery = workspace.join("recovery");
        tokio::fs::create_dir_all(&backups)
            .await
            .expect("create backups");
        tokio::fs::create_dir_all(&recovery)
            .await
            .expect("create recovery");
        let source = DataMaintenanceService::new(
            source_path.to_path_buf(),
            env!("CARGO_PKG_VERSION"),
            db::latest_schema_version(),
        );
        source
            .create_backup(&backups)
            .await
            .expect("create source backup");
        let mut entries = tokio::fs::read_dir(&backups).await.expect("read backups");
        let mut backup = None;
        while let Some(entry) = entries.next_entry().await.expect("read backup entry") {
            if entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "sqlite")
            {
                backup = Some(entry.path());
                break;
            }
        }
        DataMaintenanceService::new(
            live_path.to_path_buf(),
            env!("CARGO_PKG_VERSION"),
            db::latest_schema_version(),
        )
        .stage_restore(backup.expect("backup file"), &recovery)
        .await
        .expect("stage source backup");
        recovery
    }

    #[tokio::test]
    async fn startup_applies_pending_restore_before_opening_the_live_pool() {
        let workspace = tempfile::tempdir().expect("workspace");
        let live_path = workspace.path().join("live.db");
        let source_path = workspace.path().join("source.db");
        let startup_backups = workspace.path().join("startup-backups");
        create_probe_database(&live_path, "old").await;
        create_probe_database(&source_path, "restored").await;
        let recovery = stage_database(&live_path, &source_path, workspace.path()).await;

        let (pool, _, error, restored) = initialize_database_startup(
            &live_path,
            &startup_backups,
            &recovery,
            db::latest_schema_version(),
        )
        .await
        .expect("initialize restored database");

        assert!(error.is_none());
        assert!(restored);
        assert_eq!(probe_value(&pool).await, "restored");
        assert!(!recovery
            .join(models::data_maintenance::PRE_RESTORE_FILE)
            .exists());
        pool.close().await;
    }

    #[tokio::test]
    async fn startup_rolls_back_when_restored_database_fails_migration_validation() {
        let workspace = tempfile::tempdir().expect("workspace");
        let live_path = workspace.path().join("live.db");
        let source_path = workspace.path().join("source.db");
        let startup_backups = workspace.path().join("startup-backups");
        create_probe_database(&live_path, "old").await;
        create_probe_database(&source_path, "rejected").await;
        let source_pool = db::connect(&source_path, false).await.expect("open source");
        sqlx::query("UPDATE _sqlx_migrations SET checksum = X'01' WHERE version = 1")
            .execute(&source_pool)
            .await
            .expect("make migration checksum incompatible");
        source_pool.close().await;
        let recovery = stage_database(&live_path, &source_path, workspace.path()).await;

        let (pool, _, error, restored) = initialize_database_startup(
            &live_path,
            &startup_backups,
            &recovery,
            db::latest_schema_version(),
        )
        .await
        .expect("initialize rolled-back database");

        assert!(error.is_none());
        assert!(!restored);
        assert_eq!(probe_value(&pool).await, "old");
        pool.close().await;
    }

    #[tokio::test]
    async fn prune_automatic_backups_keeps_latest_three_and_preserves_manual_backups() {
        let workspace = tempfile::tempdir().expect("workspace");
        let backup_root = workspace.path().join("backups");
        let automatic_dir = backup_root.join("automatic");
        tokio::fs::create_dir_all(&automatic_dir)
            .await
            .expect("create automatic dir");

        let manual_root = backup_root.join("scene-vault-backup-20261201-010101.sqlite");
        let manual_root_manifest = backup_manifest_path(&manual_root);
        let manual_inside_auto = automatic_dir.join("scene-vault-backup-20261202-010101.sqlite");
        let manual_inside_auto_manifest = backup_manifest_path(&manual_inside_auto);
        for path in [
            &manual_root,
            &manual_root_manifest,
            &manual_inside_auto,
            &manual_inside_auto_manifest,
        ] {
            tokio::fs::write(path, b"manual")
                .await
                .expect("write manual");
        }

        let auto_names = [
            "scene-vault-auto-backup-20261201-010101.sqlite",
            "scene-vault-auto-backup-20261202-010101.sqlite",
            "scene-vault-auto-backup-20261202-010101-1.sqlite",
            "scene-vault-auto-backup-20261202-010101-2.sqlite",
            "scene-vault-auto-backup-20261202-010101-10.sqlite",
        ];
        for name in auto_names {
            let db_file = automatic_dir.join(name);
            let manifest_file = backup_manifest_path(&db_file);
            tokio::fs::write(&db_file, b"auto")
                .await
                .expect("write auto db");
            tokio::fs::write(&manifest_file, b"{}")
                .await
                .expect("write auto manifest");
        }

        prune_automatic_backups(&automatic_dir)
            .await
            .expect("prune automatic backups");

        assert!(manual_root.exists());
        assert!(manual_root_manifest.exists());
        assert!(manual_inside_auto.exists());
        assert!(manual_inside_auto_manifest.exists());

        for pruned in [
            "scene-vault-auto-backup-20261201-010101.sqlite",
            "scene-vault-auto-backup-20261202-010101.sqlite",
        ] {
            let db_file = automatic_dir.join(pruned);
            assert!(!db_file.exists(), "expected pruned: {pruned}");
            assert!(!backup_manifest_path(&db_file).exists());
        }
        for kept in [
            "scene-vault-auto-backup-20261202-010101-1.sqlite",
            "scene-vault-auto-backup-20261202-010101-2.sqlite",
            "scene-vault-auto-backup-20261202-010101-10.sqlite",
        ] {
            let db_file = automatic_dir.join(kept);
            assert!(db_file.exists(), "expected kept: {kept}");
            assert!(backup_manifest_path(&db_file).exists());
        }
    }

    #[tokio::test]
    async fn automatic_backup_target_isolates_prefix_and_advances_after_pruning() {
        let workspace = tempfile::tempdir().expect("workspace");
        let automatic_dir = workspace.path().join("backups").join("automatic");
        let first = automatic_backup_target(&automatic_dir)
            .await
            .expect("first target");
        let first_name = first
            .file_name()
            .and_then(|name| name.to_str())
            .expect("utf8 filename");
        assert!(first_name.starts_with(AUTOMATIC_BACKUP_PREFIX));
        assert!(first_name.ends_with(".sqlite"));

        // Simulate a higher indexed backup already existing for the same second
        // after lower indices were pruned: the next target must advance past it.
        let stem = first_name.trim_end_matches(".sqlite");
        let existing_high = automatic_dir.join(format!("{stem}-10.sqlite"));
        tokio::fs::write(&existing_high, b"auto")
            .await
            .expect("write existing high index");

        let next = automatic_backup_target(&automatic_dir)
            .await
            .expect("next target");
        let next_name = next
            .file_name()
            .and_then(|name| name.to_str())
            .expect("utf8 next filename");
        if next_name.starts_with(stem) {
            assert_eq!(next_name, format!("{stem}-11.sqlite"));
        } else {
            assert!(next_name.starts_with(AUTOMATIC_BACKUP_PREFIX));
        }
    }
}
