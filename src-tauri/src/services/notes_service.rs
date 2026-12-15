use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use super::project_version_service::normalized_path;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::{
    error::AppError,
    models::{
        diagnostics::{LogLevel, LogRecord},
        project_note::{
            GetProjectNoteInput, ListProjectNotesInput, OpenProjectNoteResult, ProjectNote,
            ResolveProjectNoteConflictInput, UpdateProjectNoteInput,
        },
    },
    services::log_service,
};

const NOTES_SUBDIR: &str = "笔记";
const OVERVIEW_NOTE_FILE_NAME: &str = "总览.md";
const LEGACY_OVERVIEW_NOTE_FILE_NAME: &str = "笔记.md";
const SYNC_POLL_INTERVAL: Duration = Duration::from_millis(2000);
const REVISION_CONFLICT: &str = "笔记已在外部更新，请先刷新或处理冲突";
const EXTERNAL_CONFLICT: &str =
    "检测到外部编辑器同时修改，已备份外部版本，请选择保留本地或采用外部内容";
const LEGACY_MIGRATION_CONFLICT: &str =
    "检测到旧版 笔记.md 与新版 笔记/总览.md 内容不一致，已保留两份文件，请先手动合并或移除多余文件后再刷新";

type NoteLocks = Mutex<HashMap<String, Weak<AsyncMutex<()>>>>;

// Use the logical identity even before the row exists, so first access is serialized too.
async fn lock_note(project_id: &str, version_id: Option<&str>) -> OwnedMutexGuard<()> {
    static LOCKS: OnceLock<NoteLocks> = OnceLock::new();
    let key = format!(
        "{}:{}:{}",
        project_id.len(),
        project_id,
        version_id.unwrap_or("")
    );
    let lock = {
        let mut locks = LOCKS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, value| value.strong_count() > 0);
        if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(AsyncMutex::new(()));
            locks.insert(key, Arc::downgrade(&lock));
            lock
        }
    };
    lock.lock_owned().await
}

pub async fn get_or_create(
    pool: &SqlitePool,
    project_id: &str,
    project_version_id: Option<&str>,
) -> Result<ProjectNote, AppError> {
    let _guard = lock_note(project_id, project_version_id).await;
    ensure_note(pool, None, project_id, project_version_id).await
}

// Called while holding the note lock. The write transaction serializes path allocation
// across different notes and guarantees that a persisted path is never renamed.
async fn ensure_note(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    project_id: &str,
    project_version_id: Option<&str>,
) -> Result<ProjectNote, AppError> {
    if project_id.trim().is_empty() {
        return Err(AppError::Validation("project id cannot be empty".into()));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let destination: Option<String> =
        sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("project".into()))?;
    let version_label: Option<String> = if let Some(id) = project_version_id {
        Some(
            sqlx::query_scalar(
                "SELECT version_label FROM project_versions WHERE id = ? AND project_id = ?",
            )
            .bind(id)
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::Validation("版本不属于当前项目或已删除".into()))?,
        )
    } else {
        None
    };
    let inserted = sqlx::query(
        "INSERT INTO project_notes (id, project_id, project_version_id) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
    ).bind(Uuid::new_v4().to_string()).bind(project_id).bind(project_version_id)
        .execute(&mut *tx).await?;
    let mut changed = inserted.rows_affected() != 0;
    let mut note: ProjectNote = sqlx::query_as(
        "SELECT * FROM project_notes WHERE project_id = ? AND project_version_id IS ?",
    )
    .bind(project_id)
    .bind(project_version_id)
    .fetch_one(&mut *tx)
    .await?;
    // Reserve both overview names across the migration's transaction boundary.
    let occupied: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT remote_path FROM project_notes WHERE id != ? AND remote_path IS NOT NULL",
    )
    .bind(&note.id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|path| normalized_path(&path))
    .collect();
    let destination_root = destination
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let overview_taken = project_version_id.is_none()
        && destination_root.is_some_and(|root| {
            (note.remote_path.is_none() || is_legacy_overview(&note, root))
                && [legacy_overview_path(root), overview_path(root)]
                    .iter()
                    .any(|path| occupied.contains(&normalized_path(&path_to_string(path))))
        });
    if overview_taken
        || note
            .remote_path
            .as_deref()
            .is_some_and(|path| occupied.contains(&normalized_path(path)))
    {
        return Err(AppError::Validation(
            "笔记路径已被其他项目或版本占用，请为项目配置独立归档目录".into(),
        ));
    }
    if note.remote_path.is_none() {
        if let Some(destination) = destination_root {
            let path = if let Some(label) = version_label {
                version_path(occupied, destination, project_version_id.unwrap(), &label)
            } else {
                // Reconcile unopened legacy files before selecting the new overview path.
                legacy_overview_path(destination)
            };
            changed = true;
            note = sqlx::query_as(
                "UPDATE project_notes SET destination_directory = ?, remote_path = ?, status = 'pending', attempt_count = 0, next_retry_at = NULL, error_message = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND remote_path IS NULL RETURNING *",
            ).bind(destination).bind(path_to_string(&path)).bind(&note.id).fetch_one(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    // NAS I/O is serialized by the note lock, never by a SQLite write transaction.
    if project_version_id.is_none() {
        if let Some(destination) = destination
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            if is_legacy_overview(&note, destination) {
                match migrate_overview(destination).await {
                    Ok(OverviewMigration::Migrated) => {
                        let clear_migration_conflict = note.status == "conflict"
                            && note.error_message.as_deref() == Some(LEGACY_MIGRATION_CONFLICT);
                        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
                        note = sqlx::query_as(
                            "UPDATE project_notes SET remote_path = ?, status = CASE WHEN ? THEN 'pending' ELSE status END, conflict_backup_path = CASE WHEN ? THEN NULL ELSE conflict_backup_path END, error_message = CASE WHEN ? THEN NULL ELSE error_message END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND remote_path = ? RETURNING *",
                        )
                        .bind(path_to_string(&overview_path(destination)))
                        .bind(clear_migration_conflict)
                        .bind(clear_migration_conflict)
                        .bind(clear_migration_conflict)
                        .bind(&note.id)
                        .bind(&note.remote_path)
                        .fetch_one(&mut *tx)
                        .await?;
                        tx.commit().await?;
                        changed = true;
                    }
                    Ok(OverviewMigration::Conflict) => {
                        note = sqlx::query_as(
                            "UPDATE project_notes SET status = 'conflict', conflict_backup_path = ?, error_message = ?, next_retry_at = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *",
                        )
                        .bind(path_to_string(&overview_path(destination)))
                        .bind(LEGACY_MIGRATION_CONFLICT)
                        .bind(&note.id)
                        .bind(note.content_revision)
                        .fetch_optional(pool)
                        .await?
                        .ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))?;
                        changed = true;
                    }
                    Ok(OverviewMigration::Deferred) | Err(_) => {
                        note_log(
                            &note,
                            LogLevel::Warn,
                            "overview_migration_deferred",
                            "retrying",
                        );
                        if note.status != "conflict" {
                            note = mark_sync_failure(pool, &note).await?;
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    if changed {
        emit_updated(app, &note);
    }
    Ok(note)
}

fn overview_path(destination: &str) -> PathBuf {
    PathBuf::from(destination)
        .join(NOTES_SUBDIR)
        .join(OVERVIEW_NOTE_FILE_NAME)
}

fn legacy_overview_path(destination: &str) -> PathBuf {
    PathBuf::from(destination).join(LEGACY_OVERVIEW_NOTE_FILE_NAME)
}

fn is_legacy_overview(note: &ProjectNote, destination: &str) -> bool {
    note.project_version_id.is_none()
        && note.remote_path.as_deref().is_some_and(|path| {
            super::project_version_service::normalized_path(path)
                == super::project_version_service::normalized_path(&path_to_string(
                    &legacy_overview_path(destination),
                ))
        })
}

enum OverviewMigration {
    Migrated,
    Deferred,
    Conflict,
}

// Only publish a complete, verified temporary file. Never expose a partial target.
#[cfg(not(windows))]
async fn publish_overview(temporary: &Path, new_path: &Path) -> Result<(), std::io::Error> {
    tokio::fs::hard_link(temporary, new_path).await
}

#[cfg(windows)]
async fn publish_overview(temporary: &Path, new_path: &Path) -> Result<(), std::io::Error> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileW(existing: *const u16, new_name: *const u16) -> i32;
    }
    let existing: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = new_path.as_os_str().encode_wide().chain(Some(0)).collect();
    tokio::task::spawn_blocking(move || {
        if unsafe { MoveFileW(existing.as_ptr(), target.as_ptr()) } != 0 {
            return Ok(());
        }
        let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if matches!(code, 183 | 80) {
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "overview target already exists",
            ))
        } else {
            Err(std::io::Error::from_raw_os_error(code as i32))
        }
    })
    .await
    .map_err(|_| std::io::Error::other("overview publication interrupted"))?
}

async fn migrate_overview(destination: &str) -> Result<OverviewMigration, AppError> {
    use std::io::ErrorKind;
    use tokio::io::AsyncWriteExt;
    async fn regular(path: &Path) -> Result<Option<bool>, AppError> {
        match tokio::fs::symlink_metadata(path).await {
            Ok(metadata) => Ok(Some(
                metadata.is_file() && !metadata.file_type().is_symlink(),
            )),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    let new_path = overview_path(destination);
    let legacy_path = legacy_overview_path(destination);
    let new_exists = regular(&new_path).await?;
    let legacy_exists = regular(&legacy_path).await?;
    if new_exists == Some(false) || legacy_exists == Some(false) {
        return Ok(OverviewMigration::Deferred);
    }
    let Some(_) = legacy_exists else {
        return Ok(
            if new_exists == Some(true)
                || (new_exists.is_none() && tokio::fs::read_dir(destination).await.is_ok())
            {
                OverviewMigration::Migrated
            } else {
                OverviewMigration::Deferred
            },
        );
    };
    let bytes = tokio::fs::read(&legacy_path).await?;
    if new_exists.is_some() {
        if tokio::fs::read(&new_path).await? != bytes {
            log_service::warn("notes.sync", "overview files differ; both preserved");
            return Ok(OverviewMigration::Conflict);
        }
    } else {
        let parent = new_path.parent().expect("overview parent");
        tokio::fs::create_dir_all(parent).await?;
        if tokio::fs::symlink_metadata(parent)
            .await?
            .file_type()
            .is_symlink()
        {
            return Ok(OverviewMigration::Deferred);
        }
        let temporary = parent.join(format!(".scene-vault-note-{}.partial", Uuid::new_v4()));
        let publication = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .await?;
            file.write_all(&bytes).await?;
            file.flush().await?;
            drop(file);
            if tokio::fs::read(&temporary).await? != bytes {
                return Err(AppError::Io(std::io::Error::other(
                    "note migration verification failed",
                )));
            }
            match publish_overview(&temporary, &new_path).await {
                Ok(()) => Ok(true),
                Err(_) => Ok(false),
            }
        }
        .await;
        let _ = tokio::fs::remove_file(&temporary).await;
        if !publication? {
            return Ok(OverviewMigration::Deferred);
        }
    }
    if tokio::fs::read(&new_path).await? != bytes {
        return Ok(OverviewMigration::Deferred);
    }
    let legacy_unchanged = regular(&legacy_path).await.ok() == Some(Some(true))
        && tokio::fs::read(&legacy_path)
            .await
            .is_ok_and(|current| current == bytes);
    if !legacy_unchanged {
        log_service::warn("notes.sync", "legacy overview changed; original preserved");
        return Ok(OverviewMigration::Deferred);
    }
    if tokio::fs::remove_file(&legacy_path).await.is_err() {
        log_service::warn(
            "notes.sync",
            "legacy overview removal failed; retry required",
        );
        return Ok(OverviewMigration::Deferred);
    }
    Ok(OverviewMigration::Migrated)
}

fn safe_stem(label: &str, version_id: &str) -> String {
    let mut stem = String::new();
    for c in label.chars() {
        let c = if c.is_control()
            || matches!(c, ':' | '/' | '\\' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            '-'
        } else if c.is_whitespace() {
            ' '
        } else {
            c
        };
        if (c == '-' || c == ' ') && stem.ends_with(['-', ' ']) {
            if c == '-' {
                stem.pop();
                stem.push('-');
            }
            continue;
        }
        stem.push(c);
    }
    stem = stem.trim_matches([' ', '.', '-']).to_owned();
    let device = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            device
                .strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
        });
    if reserved {
        stem.insert(0, '_');
    }
    stem = stem
        .chars()
        .take(80)
        .collect::<String>()
        .trim_end_matches([' ', '.', '-'])
        .to_owned();
    if stem.is_empty() {
        stem = version_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        if stem.is_empty() {
            stem = Uuid::new_v4().simple().to_string()[..8].to_owned();
        }
    }
    stem
}

fn version_path(
    mut paths: HashSet<String>,
    destination: &str,
    version_id: &str,
    label: &str,
) -> PathBuf {
    paths.insert(normalized_path(&path_to_string(&overview_path(
        destination,
    ))));
    let stem = safe_stem(label, version_id);
    let parent = PathBuf::from(destination).join(NOTES_SUBDIR);
    let mut path = parent.join(format!("{stem}.md"));
    let short_id: String = version_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect();
    let mut collision = 0;
    while paths.contains(&normalized_path(&path_to_string(&path))) {
        collision += 1;
        let suffix = if collision == 1 {
            format!("-{short_id}")
        } else {
            format!("-{short_id}-{collision}")
        };
        let prefix: String = stem
            .chars()
            .take(80_usize.saturating_sub(suffix.chars().count()))
            .collect();
        path = parent.join(format!("{prefix}{suffix}.md"));
    }
    path
}

pub async fn get(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: GetProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    if app.is_none() {
        return get_or_create(pool, &input.project_id, input.project_version_id.as_deref()).await;
    }
    let _guard = lock_note(&input.project_id, input.project_version_id.as_deref()).await;
    ensure_note(
        pool,
        app,
        &input.project_id,
        input.project_version_id.as_deref(),
    )
    .await
}

pub async fn list(
    pool: &SqlitePool,
    input: ListProjectNotesInput,
) -> Result<Vec<ProjectNote>, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?)")
        .bind(&input.project_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("project".into()));
    }
    Ok(sqlx::query_as("SELECT * FROM project_notes WHERE project_id = ? ORDER BY project_version_id IS NOT NULL, created_at, id")
        .bind(input.project_id).fetch_all(pool).await?)
}

pub async fn update_content(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: UpdateProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    let _guard = lock_note(&input.project_id, input.project_version_id.as_deref()).await;
    let note = ensure_note(
        pool,
        app,
        &input.project_id,
        input.project_version_id.as_deref(),
    )
    .await?;
    if input
        .expected_revision
        .is_some_and(|revision| revision != note.content_revision)
    {
        return Err(AppError::Conflict(REVISION_CONFLICT.into()));
    }
    let query = if note.status == "conflict" {
        "UPDATE project_notes SET content = ?, content_revision = content_revision + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *"
    } else {
        "UPDATE project_notes SET content = ?, content_revision = content_revision + 1, status = CASE WHEN remote_path IS NULL THEN 'local_only' ELSE 'pending' END, attempt_count = 0, next_retry_at = NULL, error_message = NULL, conflict_backup_path = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *"
    };
    let updated = sqlx::query_as::<_, ProjectNote>(query)
        .bind(input.content)
        .bind(&note.id)
        .bind(note.content_revision)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))?;
    emit_updated(app, &updated);
    if updated.status == "conflict" {
        return Ok(updated);
    }
    let synced = sync_note(pool, &updated, false).await?;
    emit_updated(app, &synced);
    Ok(synced)
}

pub async fn refresh_from_disk(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: GetProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    let _guard = lock_note(&input.project_id, input.project_version_id.as_deref()).await;
    let note = ensure_note(
        pool,
        app,
        &input.project_id,
        input.project_version_id.as_deref(),
    )
    .await?;
    let refreshed = sync_note(pool, &note, true).await?;
    emit_updated(app, &refreshed);
    Ok(refreshed)
}

pub(crate) async fn refresh_for_external_push(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    project_id: &str,
    project_version_id: Option<&str>,
) -> Result<Option<ProjectNote>, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM project_notes WHERE project_id = ? AND project_version_id IS ?)")
        .bind(project_id).bind(project_version_id).fetch_one(pool).await?;
    if !exists {
        if project_version_id.is_some() {
            return Ok(None);
        }
        let destination: Option<String> =
            sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
                .bind(project_id)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| AppError::NotFound("project".into()))?;
        let Some(destination) = destination.as_deref().filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let legacy = tokio::fs::try_exists(legacy_overview_path(destination)).await?;
        let current = tokio::fs::try_exists(overview_path(destination)).await?;
        if !legacy && !current {
            return Ok(None);
        }
    }
    refresh_from_disk(
        pool,
        app,
        GetProjectNoteInput {
            project_id: project_id.into(),
            project_version_id: project_version_id.map(str::to_owned),
        },
    )
    .await
    .map(Some)
}

pub async fn sync_once(pool: &SqlitePool, app: Option<&AppHandle>) -> Result<bool, AppError> {
    let candidate: Option<ProjectNote> = sqlx::query_as(
        "SELECT n.* FROM project_notes n JOIN projects p ON p.id = n.project_id WHERE ((n.status IN ('pending', 'failed') AND (n.next_retry_at IS NULL OR n.next_retry_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))) OR (n.project_version_id IS NULL AND n.remote_path IS NOT NULL AND n.status = 'synced' AND p.destination_directory IS NOT NULL AND trim(p.destination_directory) != '' AND (n.next_retry_at IS NULL OR n.next_retry_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) AND lower(replace(n.remote_path, '\\', '/')) = lower(replace(rtrim(p.destination_directory, '/\\') || '/笔记.md', '\\', '/'))) OR (n.status = 'local_only' AND p.destination_directory IS NOT NULL AND trim(p.destination_directory) != '' AND (n.next_retry_at IS NULL OR n.next_retry_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now') OR n.destination_directory IS NOT p.destination_directory))) ORDER BY n.updated_at, n.id LIMIT 1",
    ).fetch_optional(pool).await?;
    let Some(candidate) = candidate else {
        return Ok(false);
    };
    let _guard = lock_note(
        &candidate.project_id,
        candidate.project_version_id.as_deref(),
    )
    .await;
    // Never use the pre-lock snapshot for disk I/O or CAS writes.
    let note = match ensure_note(
        pool,
        app,
        &candidate.project_id,
        candidate.project_version_id.as_deref(),
    )
    .await
    {
        Ok(note) => note,
        Err(AppError::Validation(message)) => {
            let attempt = candidate.attempt_count.saturating_add(1);
            let retry = match attempt {
                1 => "+2 seconds",
                2 => "+10 seconds",
                3 => "+30 seconds",
                _ => "+60 seconds",
            };
            let project_dest: Option<String> =
                sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
                    .bind(&candidate.project_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            if let Some(deferred) = sqlx::query_as::<_, ProjectNote>(
                "UPDATE project_notes SET destination_directory = CASE WHEN remote_path IS NULL THEN ? ELSE destination_directory END, attempt_count = ?, next_retry_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?), error_message = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? RETURNING *",
            )
            .bind(project_dest)
            .bind(attempt)
            .bind(retry)
            .bind(&message)
            .bind(&candidate.id)
            .fetch_optional(pool)
            .await?
            {
                emit_updated(app, &deferred);
            }
            return Ok(true);
        }
        Err(error) => return Err(error),
    };
    let due: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM project_notes WHERE id = ? AND status IN ('pending', 'failed') AND (next_retry_at IS NULL OR next_retry_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now')))",
    ).bind(&note.id).fetch_one(pool).await?;
    if !due {
        return Ok(candidate.remote_path != note.remote_path);
    }
    let synced = sync_note(pool, &note, false).await?;
    emit_updated(app, &synced);
    Ok(true)
}

async fn sync_note(
    pool: &SqlitePool,
    note: &ProjectNote,
    passive: bool,
) -> Result<ProjectNote, AppError> {
    if note.remote_path.is_none() || note.status == "conflict" {
        return Ok(note.clone());
    }
    if note
        .destination_directory
        .as_deref()
        .is_some_and(|destination| is_legacy_overview(note, destination))
    {
        // Migration will retry under the note lock before the next synchronization.
        return mark_sync_failure(pool, note).await;
    }
    match reconcile(pool, note, passive).await {
        Ok(updated) => Ok(updated),
        Err(AppError::Io(_)) => {
            // Keep paths and OS messages out of persisted diagnostics.
            let failed = mark_sync_failure(pool, note).await?;
            note_log(&failed, LogLevel::Warn, "sync_retry_scheduled", "retrying");
            Ok(failed)
        }
        Err(error) => Err(error),
    }
}

async fn reconcile(
    pool: &SqlitePool,
    note: &ProjectNote,
    passive: bool,
) -> Result<ProjectNote, AppError> {
    let remote = Path::new(note.remote_path.as_deref().ok_or_else(unconfigured)?);
    let disk = match tokio::fs::read_to_string(remote).await {
        Ok(content) => Some(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let Some(disk) = disk else {
        if passive && note.status == "synced" {
            note_log(note, LogLevel::Warn, "remote_note_missing", "preserved");
            return Ok(note.clone());
        }
        atomic_write(remote, &note.content).await?;
        return mark_synced(pool, note, &note.content, false).await;
    };
    if note.last_synced_content.is_none() && note.content.trim().is_empty() && !disk.is_empty() {
        return mark_synced(pool, note, &disk, true).await;
    }
    let base = note.last_synced_content.as_deref().unwrap_or("");
    if disk == note.content {
        if note.status == "synced" && note.last_synced_content.as_deref() == Some(disk.as_str()) {
            return Ok(note.clone());
        }
        return mark_synced(pool, note, &disk, false).await;
    }
    if note.content == base {
        return mark_synced(pool, note, &disk, true).await;
    }
    if disk == base {
        atomic_write(remote, &note.content).await?;
        return mark_synced(pool, note, &note.content, false).await;
    }
    let backup = write_conflict_backup(remote, disk.as_bytes()).await?;
    let updated = sqlx::query_as::<_, ProjectNote>(
        "UPDATE project_notes SET status = 'conflict', conflict_backup_path = ?, error_message = ?, next_retry_at = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *",
    ).bind(path_to_string(&backup)).bind(EXTERNAL_CONFLICT).bind(&note.id).bind(note.content_revision)
        .fetch_optional(pool).await?.ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))?;
    note_log(
        &updated,
        LogLevel::Warn,
        "external_conflict_backed_up",
        "conflict",
    );
    Ok(updated)
}

enum ExpectedFile<'a> {
    Unchecked,
    Matches(&'a [u8]),
    Absent,
}

#[cfg(test)]
tokio::task_local! {
    static FAIL_BACKUP: ();
    static RECREATE_REMOTE: ();
}

async fn atomic_write(remote: &Path, content: &str) -> Result<(), AppError> {
    atomic_write_bytes(remote, content.as_bytes(), ExpectedFile::Unchecked).await
}

async fn atomic_write_bytes(
    remote: &Path,
    content: &[u8],
    expected: ExpectedFile<'_>,
) -> Result<(), AppError> {
    let parent = remote
        .parent()
        .ok_or_else(|| AppError::Validation("note path has no parent directory".into()))?;
    tokio::fs::create_dir_all(parent).await?;
    let temporary = parent.join(format!(".scene-vault-note-{}.partial", Uuid::new_v4()));
    let result = async {
        tokio::fs::write(&temporary, content).await?;
        if tokio::fs::read(&temporary).await? != content {
            return Err(AppError::Io(std::io::Error::other(
                "note content verification failed",
            )));
        }
        if let ExpectedFile::Absent = expected {
            #[cfg(test)]
            if RECREATE_REMOTE.try_with(|_| ()).is_ok() {
                tokio::fs::write(remote, b"recreated").await?;
            }
            publish_overview(&temporary, remote).await?;
            return Ok(());
        }
        if let ExpectedFile::Matches(expected) = expected {
            if tokio::fs::read(remote).await? != expected {
                return Err(AppError::Io(std::io::Error::other(
                    "external note changed again",
                )));
            }
        }
        tokio::fs::rename(&temporary, remote).await?;
        Ok(())
    }
    .await;
    if result.is_err() || matches!(expected, ExpectedFile::Absent) {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    result
}

async fn write_conflict_backup(remote: &Path, content: &[u8]) -> Result<PathBuf, AppError> {
    use tokio::io::AsyncWriteExt;
    #[cfg(test)]
    if FAIL_BACKUP.try_with(|_| ()).is_ok() {
        return Err(AppError::Io(std::io::Error::other("backup unavailable")));
    }
    let stem = remote.file_stem().unwrap_or_default().to_string_lossy();
    let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    // create_new prevents two conflicts in the same second from losing an earlier backup.
    let mut sequence = 0_u64;
    loop {
        let suffix = if sequence == 0 {
            String::new()
        } else {
            format!("-{sequence}")
        };
        let backup = remote.with_file_name(format!("{stem}-conflict-{timestamp}{suffix}.md"));
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
            .await
        {
            Ok(mut file) => {
                file.write_all(content).await?;
                file.flush().await?;
                file.sync_all().await?;
                if tokio::fs::read(&backup).await? != content {
                    return Err(AppError::Io(std::io::Error::other(
                        "note backup verification failed",
                    )));
                }
                return Ok(backup);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => sequence += 1,
            Err(error) => return Err(error.into()),
        }
    }
}

// Both accepting disk content and acknowledging a push must compare the exact revision.
async fn mark_synced(
    pool: &SqlitePool,
    note: &ProjectNote,
    content: &str,
    read_back: bool,
) -> Result<ProjectNote, AppError> {
    sqlx::query_as(
        "UPDATE project_notes SET content = ?, content_revision = content_revision + ?, last_synced_content = ?, status = 'synced', attempt_count = 0, next_retry_at = NULL, conflict_backup_path = NULL, error_message = NULL, synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *",
    ).bind(content).bind(i64::from(read_back)).bind(content).bind(&note.id).bind(note.content_revision)
        .fetch_optional(pool).await?.ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))
}

async fn mark_sync_failure(pool: &SqlitePool, note: &ProjectNote) -> Result<ProjectNote, AppError> {
    let attempt = note.attempt_count.saturating_add(1);
    let retry = match attempt {
        1 => "+2 seconds",
        2 => "+10 seconds",
        3 => "+30 seconds",
        _ => "+60 seconds",
    };
    sqlx::query_as(
        "UPDATE project_notes SET status = ?, attempt_count = ?, next_retry_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?), error_message = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *",
    ).bind(if attempt >= 4 { "failed" } else { "pending" }).bind(attempt).bind(retry)
        .bind("笔记同步暂时不可用，将自动重试").bind(&note.id).bind(note.content_revision)
        .fetch_optional(pool).await?.ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))
}

pub async fn resolve_conflict(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: ResolveProjectNoteConflictInput,
) -> Result<ProjectNote, AppError> {
    if !["keep_local", "use_external"].contains(&input.strategy.as_str()) {
        return Err(AppError::Validation("无效的笔记冲突处理策略".into()));
    }
    let _guard = lock_note(&input.project_id, input.project_version_id.as_deref()).await;
    let note = ensure_note(
        pool,
        app,
        &input.project_id,
        input.project_version_id.as_deref(),
    )
    .await?;
    if note.status != "conflict" {
        return Err(AppError::Validation("当前笔记没有待处理的冲突".into()));
    }
    if note.error_message.as_deref() == Some(LEGACY_MIGRATION_CONFLICT)
        || note
            .destination_directory
            .as_deref()
            .is_some_and(|destination| is_legacy_overview(&note, destination))
    {
        return Err(AppError::Validation(LEGACY_MIGRATION_CONFLICT.into()));
    }
    let remote = Path::new(note.remote_path.as_deref().ok_or_else(unconfigured)?);
    let result = async {
        if input.strategy == "keep_local" {
            let disk = match tokio::fs::read(remote).await {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(AppError::Io(error)),
            };
            if let Some(ref disk_bytes) = disk {
                let backup = match &note.conflict_backup_path {
                    Some(path) => tokio::fs::read(path).await.ok(),
                    None => None,
                };
                if backup.as_deref() != Some(disk_bytes.as_slice()) {
                    write_conflict_backup(remote, disk_bytes).await?;
                }
            }
            atomic_write_bytes(
                remote,
                note.content.as_bytes(),
                disk.as_deref()
                    .map_or(ExpectedFile::Absent, ExpectedFile::Matches),
            )
            .await?;
            mark_synced(pool, &note, &note.content, false).await
        } else {
            let disk = match tokio::fs::read_to_string(remote).await {
                Ok(content) => content,
                Err(error) => {
                    if let Some(backup) = &note.conflict_backup_path {
                        tokio::fs::read_to_string(backup).await?
                    } else {
                        return Err(AppError::Io(error));
                    }
                }
            };
            mark_synced(pool, &note, &disk, true).await
        }
    }
    .await;
    let resolved = match result {
        Ok(note) => note,
        Err(AppError::Io(_)) => {
            // A failed explicit resolution must remain a conflict, never enter the push queue.
            sqlx::query_as(
                "UPDATE project_notes SET error_message = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND content_revision = ? RETURNING *",
            ).bind(if input.strategy == "keep_local" {
                "无法安全备份、校验或替换最新外部笔记，未覆盖外部文件，请重试"
            } else {
                "冲突处理暂时不可用，请稍后重试；外部备份已保留"
            }).bind(&note.id).bind(note.content_revision)
                .fetch_optional(pool).await?.ok_or_else(|| AppError::Conflict(REVISION_CONFLICT.into()))?
        }
        Err(error) => return Err(error),
    };
    emit_updated(app, &resolved);
    Ok(resolved)
}

pub fn run_background(pool: SqlitePool, app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(SYNC_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if sync_once(&pool, Some(&app)).await.is_err() {
                log_service::record_event(LogRecord {
                    level: LogLevel::Error,
                    module: "notes.sync".into(),
                    message: "note background sync cycle failed".into(),
                    event: Some("cycle_failed".into()),
                    outcome: Some("failed".into()),
                    error_code: Some("note_sync_cycle_error".into()),
                    ..Default::default()
                });
            }
        }
    });
}

fn unconfigured() -> AppError {
    AppError::Validation("项目尚未配置归档目录，笔记已保存在本地数据库".into())
}

pub async fn remote_path(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: GetProjectNoteInput,
) -> Result<PathBuf, AppError> {
    get(pool, app, input)
        .await?
        .remote_path
        .map(PathBuf::from)
        .ok_or_else(unconfigured)
}

pub async fn open_note(
    pool: &SqlitePool,
    app: &AppHandle,
    input: GetProjectNoteInput,
    reveal: bool,
) -> Result<OpenProjectNoteResult, AppError> {
    let path = remote_path(pool, Some(app), input).await?;
    let exists = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata.is_file(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if exists {
        if reveal {
            app.opener().reveal_item_in_dir(&path)
        } else {
            app.opener().open_path(path_to_string(&path), None::<&str>)
        }
        .map_err(|_| AppError::Validation("无法打开笔记文件".into()))?;
    }
    Ok(OpenProjectNoteResult {
        opened: exists,
        path: path_to_string(&path),
    })
}

fn emit_updated(app: Option<&AppHandle>, note: &ProjectNote) {
    if let Some(app) = app {
        if app.emit("notes:updated", note).is_err() {
            note_log(note, LogLevel::Warn, "note_event_failed", "failed");
        }
    }
}

fn note_log(note: &ProjectNote, level: LogLevel, event: &str, outcome: &str) {
    log_service::record_event(LogRecord {
        level,
        module: "notes.sync".into(),
        message: event.replace('_', " "),
        event: Some(event.into()),
        project_id: Some(note.project_id.clone()),
        note_id: Some(note.id.clone()),
        attempt: u32::try_from(note.attempt_count).ok(),
        outcome: Some(outcome.into()),
        ..Default::default()
    });
}

fn path_to_string(path: &Path) -> String {
    let value = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(path) = value.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{path}");
        }
        if let Some(path) = value.strip_prefix(r"\\?\") {
            return path.to_owned();
        }
    }
    value.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db,
        models::project::CreateProjectInput,
        services::{project_service, test_support},
    };

    async fn project_with_session(
        pool: &SqlitePool,
    ) -> (tempfile::TempDir, String, PathBuf, PathBuf) {
        let fixture = test_support::project_with_directories(pool, "Note Test")
            .await
            .expect("project fixture");
        let source = fixture.source_directory.clone();
        let destination = fixture.destination_directory.clone();
        let _session = test_support::start_session(pool, &fixture.project_id)
            .await
            .expect("session");
        (fixture._workspace, fixture.project_id, source, destination)
    }

    #[tokio::test]
    async fn creates_note_in_latest_session_destination_and_syncs() {
        let pool = db::test_pool().await;
        let (_workspace, project_id, _source, destination) = project_with_session(&pool).await;

        let created = get_or_create(&pool, &project_id, None)
            .await
            .expect("create note");
        assert_eq!(created.status, "pending");
        assert_eq!(created.content, "");
        assert_eq!(
            created.remote_path.as_deref(),
            Some(
                destination
                    .join(NOTES_SUBDIR)
                    .join(OVERVIEW_NOTE_FILE_NAME)
                    .to_string_lossy()
                    .as_ref()
            )
        );

        let updated = update_content(
            &pool,
            None,
            UpdateProjectNoteInput {
                project_id: project_id.clone(),
                content: "# 今日感想\n\n- 第一条".to_owned(),
                project_version_id: None,
                expected_revision: None,
            },
        )
        .await
        .expect("update note");
        assert_eq!(updated.status, "synced");

        let written = tokio::fs::read_to_string(
            &destination.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME),
        )
        .await
        .expect("read remote");
        assert_eq!(written, "# 今日感想\n\n- 第一条");

        // Idempotent: synced notes are returned as-is.
        let again = get_or_create(&pool, &project_id, None)
            .await
            .expect("get again");
        assert_eq!(again.status, "synced");
        assert_eq!(
            again.last_synced_content.as_deref(),
            Some("# 今日感想\n\n- 第一条")
        );
    }

    #[tokio::test]
    async fn creates_local_note_without_any_session() {
        let pool = db::test_pool().await;
        let project = project_service::create(
            &pool,
            CreateProjectInput {
                name: "No Session".to_owned(),
                description: None,
                cover_asset_id: None,
            },
        )
        .await
        .expect("project");
        let note = get_or_create(&pool, &project.id, None)
            .await
            .expect("local note");
        assert_eq!(note.status, "local_only");
        assert!(note.remote_path.is_none());
    }

    #[tokio::test]
    async fn backs_up_external_edits_and_preserves_both_versions() {
        let pool = db::test_pool().await;
        let (_workspace, project_id, _source, destination) = project_with_session(&pool).await;
        update_content(
            &pool,
            None,
            UpdateProjectNoteInput {
                project_id: project_id.clone(),
                content: "app version".to_owned(),
                project_version_id: None,
                expected_revision: None,
            },
        )
        .await
        .expect("first sync");

        // Simulate an external edit (e.g. Obsidian).
        tokio::fs::write(
            destination.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME),
            "external edit from Obsidian",
        )
        .await
        .expect("external edit");

        let conflicted = update_content(
            &pool,
            None,
            UpdateProjectNoteInput {
                project_id,
                content: "app version 2".to_owned(),
                project_version_id: None,
                expected_revision: None,
            },
        )
        .await
        .expect("second sync");

        let written =
            tokio::fs::read_to_string(destination.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME))
                .await
                .expect("read remote");
        assert_eq!(written, "external edit from Obsidian");
        assert_eq!(conflicted.status, "conflict");
        assert_eq!(conflicted.content, "app version 2");

        let mut entries = tokio::fs::read_dir(destination.join(NOTES_SUBDIR))
            .await
            .expect("read destination");
        let mut backups = Vec::new();
        while let Some(entry) = entries.next_entry().await.expect("entry") {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("总览-conflict-") && name.ends_with(".md") {
                backups.push(name);
            }
        }
        assert_eq!(backups.len(), 1, "external edit must be backed up");
        let backup_content =
            tokio::fs::read_to_string(destination.join(NOTES_SUBDIR).join(&backups[0]))
                .await
                .expect("read backup");
        assert_eq!(backup_content, "external edit from Obsidian");
    }

    #[tokio::test]
    async fn shared_archive_separates_versions_and_blocks_overview_reuse() {
        let pool = db::test_pool().await;
        let workspace = tempfile::tempdir().unwrap();
        let root = path_to_string(workspace.path());
        let mut paths = Vec::new();
        for project in ["first", "second"] {
            sqlx::query("INSERT INTO projects (id, name, destination_directory) VALUES (?, ?, ?)")
                .bind(project)
                .bind(project)
                .bind(&root)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO project_versions (id, project_id, version_label) VALUES (?, ?, '1.0')",
            )
            .bind(project)
            .bind(project)
            .execute(&pool)
            .await
            .unwrap();
            let save = |version: Option<String>| UpdateProjectNoteInput {
                project_id: project.into(),
                project_version_id: version,
                content: project.into(),
                expected_revision: None,
            };
            let note = update_content(&pool, None, save(Some(project.into())))
                .await
                .unwrap();
            assert_eq!(note.status, "synced");
            paths.push(note.remote_path.unwrap());
            let overview = update_content(&pool, None, save(None)).await;
            if project == "first" {
                assert_eq!(overview.unwrap().status, "synced");
            } else {
                assert!(
                    matches!(overview, Err(AppError::Validation(message)) if message.contains("独立归档目录"))
                );
                assert!(refresh_for_external_push(&pool, None, project, None)
                    .await
                    .is_err());
            }
        }
        assert_ne!(normalized_path(&paths[0]), normalized_path(&paths[1]));
        assert_eq!(
            tokio::fs::read(overview_path(&root)).await.unwrap(),
            b"first"
        );
        for (project, path) in ["first", "second"].into_iter().zip(&paths) {
            assert_eq!(tokio::fs::read_to_string(path).await.unwrap(), project);
            let refreshed = refresh_for_external_push(&pool, None, project, Some(project))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(refreshed.content, project);
        }
        // Pre-existing aliases must be blocked before a refresh reads either file.
        sqlx::query("UPDATE project_notes SET remote_path = ? WHERE project_version_id = 'second'")
            .bind(paths[0].to_uppercase().replace('/', "\\"))
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(
            refresh_for_external_push(&pool, None, "first", Some("first")).await,
            Err(AppError::Validation(_))
        ));
    }

    async fn conflict_for_keep_local(
        pool: &SqlitePool,
    ) -> (
        tempfile::TempDir,
        ProjectNote,
        ResolveProjectNoteConflictInput,
    ) {
        let (workspace, project_id, _, destination) = project_with_session(pool).await;
        let save = |content: &str| UpdateProjectNoteInput {
            project_id: project_id.clone(),
            content: content.into(),
            project_version_id: None,
            expected_revision: None,
        };
        update_content(pool, None, save("base")).await.unwrap();
        tokio::fs::write(
            destination.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME),
            "A",
        )
        .await
        .unwrap();
        let note = update_content(pool, None, save("local")).await.unwrap();
        assert_eq!(note.status, "conflict");
        (
            workspace,
            note,
            ResolveProjectNoteConflictInput {
                project_id,
                project_version_id: None,
                strategy: "keep_local".into(),
            },
        )
    }

    #[tokio::test]
    async fn conflict_draft_returning_to_base_waits_for_explicit_resolution() {
        let pool = db::test_pool().await;
        let (_workspace, note, input) = conflict_for_keep_local(&pool).await;
        let remote = note.remote_path.as_ref().unwrap();
        let draft = update_content(
            &pool,
            None,
            UpdateProjectNoteInput {
                project_id: input.project_id.clone(),
                project_version_id: None,
                content: "base".into(),
                expected_revision: Some(note.content_revision),
            },
        )
        .await
        .unwrap();
        assert_eq!(draft.status, "conflict");
        assert_eq!(draft.content_revision, note.content_revision + 1);
        assert_eq!(draft.conflict_backup_path, note.conflict_backup_path);
        assert_eq!(tokio::fs::read(remote).await.unwrap(), b"A");
        let resolved = resolve_conflict(&pool, None, input).await.unwrap();
        assert_eq!(resolved.status, "synced");
        assert_eq!(tokio::fs::read(remote).await.unwrap(), b"base");
        assert_eq!(
            tokio::fs::read(note.conflict_backup_path.unwrap())
                .await
                .unwrap(),
            b"A"
        );
    }

    #[tokio::test]
    async fn keep_local_never_replaces_a_recreated_file() {
        let pool = db::test_pool().await;
        let (_workspace, note, input) = conflict_for_keep_local(&pool).await;
        let remote = note.remote_path.unwrap();
        tokio::fs::remove_file(&remote).await.unwrap();
        let failed = RECREATE_REMOTE
            .scope((), resolve_conflict(&pool, None, input))
            .await
            .unwrap();
        assert_eq!(failed.status, "conflict");
        assert_eq!(tokio::fs::read(&remote).await.unwrap(), b"recreated");
        tokio::fs::remove_file(&remote).await.unwrap();
        let resolved = resolve_conflict(
            &pool,
            None,
            ResolveProjectNoteConflictInput {
                project_id: note.project_id,
                project_version_id: None,
                strategy: "keep_local".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(resolved.status, "synced");
        assert_eq!(tokio::fs::read(&remote).await.unwrap(), b"local");
    }

    #[tokio::test]
    async fn keep_local_preserves_both_external_edits() {
        let pool = db::test_pool().await;
        let (_workspace, note, input) = conflict_for_keep_local(&pool).await;
        let remote = Path::new(note.remote_path.as_ref().unwrap());
        tokio::fs::write(remote, b"B").await.unwrap();
        let resolved = resolve_conflict(&pool, None, input).await.unwrap();
        assert_eq!(resolved.status, "synced");
        assert_eq!(tokio::fs::read(remote).await.unwrap(), b"local");
        assert_eq!(
            tokio::fs::read(note.conflict_backup_path.unwrap())
                .await
                .unwrap(),
            b"A"
        );
        let mut entries = tokio::fs::read_dir(remote.parent().unwrap()).await.unwrap();
        let mut backups = Vec::new();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            if entry.file_name().to_string_lossy().contains("-conflict-") {
                backups.push(tokio::fs::read(entry.path()).await.unwrap());
            }
        }
        backups.sort();
        assert_eq!(backups, [b"A".to_vec(), b"B".to_vec()]);
    }

    #[tokio::test]
    async fn keep_local_aborts_when_latest_backup_cannot_be_created() {
        let pool = db::test_pool().await;
        let (_workspace, note, input) = conflict_for_keep_local(&pool).await;
        let remote = Path::new(note.remote_path.as_ref().unwrap());
        tokio::fs::write(remote, b"B").await.unwrap();
        let resolved = FAIL_BACKUP
            .scope((), resolve_conflict(&pool, None, input))
            .await
            .unwrap();
        assert_eq!(resolved.status, "conflict");
        assert!(resolved.error_message.unwrap().contains("未覆盖"));
        assert_eq!(tokio::fs::read(remote).await.unwrap(), b"B");
        assert_eq!(
            tokio::fs::read(note.conflict_backup_path.unwrap())
                .await
                .unwrap(),
            b"A"
        );
    }

    #[tokio::test]
    async fn sync_failure_retries_then_marks_failed() {
        let pool = db::test_pool().await;
        let (_workspace, project_id, _source, destination) = project_with_session(&pool).await;
        let note = get_or_create(&pool, &project_id, None).await.expect("note");

        // Replace the destination with a file so create_dir_all/rename fails.
        tokio::fs::create_dir_all(&destination)
            .await
            .expect("ensure destination");
        tokio::fs::remove_dir(&destination)
            .await
            .expect("remove dir");
        tokio::fs::write(&destination, b"blocker")
            .await
            .expect("blocker");

        let failed = sync_note(&pool, &note, false).await.expect("sync attempt");
        assert_eq!(failed.status, "pending");
        assert_eq!(failed.attempt_count, 1);
        assert!(failed.next_retry_at.is_some());
        assert!(failed.error_message.is_some());

        // Three more failures push it to failed with a longer retry window.
        let mut current = failed;
        for _ in 0..3 {
            current = sync_note(&pool, &current, false)
                .await
                .expect("sync attempt");
        }
        assert_eq!(current.status, "failed");
        assert_eq!(current.attempt_count, 4);
        assert!(current.next_retry_at.is_some());
    }

    #[tokio::test]
    async fn background_sync_once_processes_due_notes() {
        let pool = db::test_pool().await;
        let (_workspace, project_id, _source, destination) = project_with_session(&pool).await;
        let note = get_or_create(&pool, &project_id, None).await.expect("note");
        sqlx::query(
            "UPDATE project_notes SET content = 'queued content', status = 'pending' WHERE id = ?",
        )
        .bind(&note.id)
        .execute(&pool)
        .await
        .expect("queue content");

        let handled = sync_once(&pool, None).await.expect("sync once");
        assert!(handled);
        let written =
            tokio::fs::read_to_string(destination.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME))
                .await
                .expect("read remote");
        assert_eq!(written, "queued content");
    }

    #[tokio::test]
    async fn background_sync_once_defers_path_collision_without_blocking_other_projects() {
        let pool = db::test_pool().await;
        let (workspace, project_a, _source_a, shared_dest) = project_with_session(&pool).await;
        get_or_create(&pool, &project_a, None).await.unwrap();
        assert!(sync_once(&pool, None).await.unwrap());

        // Project B creates a local_only overview first, then points to A's archive directory.
        let project_b = project_service::create(
            &pool,
            CreateProjectInput {
                name: "Project B".into(),
                description: None,
                cover_asset_id: None,
            },
        )
        .await
        .unwrap()
        .id;
        let note_b = update_content(
            &pool,
            None,
            UpdateProjectNoteInput {
                project_id: project_b.clone(),
                content: "B local".into(),
                project_version_id: None,
                expected_revision: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(note_b.status, "local_only");
        sqlx::query("UPDATE projects SET destination_directory = ? WHERE id = ?")
            .bind(path_to_string(&shared_dest))
            .bind(&project_b)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE project_notes SET updated_at = '2020-01-01T00:00:00.000Z' WHERE id = ?",
        )
        .bind(&note_b.id)
        .execute(&pool)
        .await
        .unwrap();

        // Project C has a valid separate directory and a queued note newer than B.
        let dest_c = workspace.path().join("archive_c");
        tokio::fs::create_dir_all(&dest_c).await.unwrap();
        let project_c = project_service::create(
            &pool,
            CreateProjectInput {
                name: "Project C".into(),
                description: None,
                cover_asset_id: None,
            },
        )
        .await
        .unwrap()
        .id;
        sqlx::query("UPDATE projects SET destination_directory = ? WHERE id = ?")
            .bind(path_to_string(&dest_c))
            .bind(&project_c)
            .execute(&pool)
            .await
            .unwrap();
        let note_c = get_or_create(&pool, &project_c, None).await.unwrap();
        sqlx::query(
            "UPDATE project_notes SET content = 'C queued', status = 'pending' WHERE id = ?",
        )
        .bind(&note_c.id)
        .execute(&pool)
        .await
        .unwrap();

        // First cycle backs off colliding B; second cycle immediately syncs C.
        assert!(sync_once(&pool, None).await.unwrap());
        assert!(sync_once(&pool, None).await.unwrap());
        assert_eq!(
            tokio::fs::read_to_string(dest_c.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME))
                .await
                .unwrap(),
            "C queued"
        );

        // Once B is given its own directory, background sync recovers immediately.
        let dest_b = workspace.path().join("archive_b");
        tokio::fs::create_dir_all(&dest_b).await.unwrap();
        sqlx::query("UPDATE projects SET destination_directory = ? WHERE id = ?")
            .bind(path_to_string(&dest_b))
            .bind(&project_b)
            .execute(&pool)
            .await
            .unwrap();
        assert!(sync_once(&pool, None).await.unwrap());
        assert_eq!(
            tokio::fs::read_to_string(dest_b.join(NOTES_SUBDIR).join(OVERVIEW_NOTE_FILE_NAME))
                .await
                .unwrap(),
            "B local"
        );
    }
}
