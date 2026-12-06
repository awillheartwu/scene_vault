use std::{collections::HashSet, path::Path};

use sqlx::{QueryBuilder, Sqlite, SqliteConnection, SqlitePool};
use tauri::AppHandle;
use uuid::Uuid;

use crate::{
    error::AppError,
    models::{engine::UninstallEngineBridgeInput, version::*},
};

use super::{
    capture_service, external_connector_service, install_metrics_service, log_service,
    renpy_bridge_service, version_label,
};

async fn require_project(
    connection: &mut SqliteConnection,
    project_id: &str,
) -> Result<(), AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?)")
        .bind(project_id)
        .fetch_one(connection)
        .await?;
    if !exists {
        return Err(AppError::NotFound("project".into()));
    }
    Ok(())
}

async fn require_version(
    connection: &mut SqliteConnection,
    project_id: &str,
    version_id: &str,
) -> Result<ProjectVersion, AppError> {
    sqlx::query_as("SELECT * FROM project_versions WHERE project_id = ? AND id = ?")
        .bind(project_id)
        .bind(version_id)
        .fetch_optional(connection)
        .await?
        .ok_or_else(|| AppError::Validation("版本不属于当前项目或已删除".into()))
}

fn validate_label(label: &str) -> Result<&str, AppError> {
    let label = label.trim();
    if label.is_empty() {
        return Err(AppError::Validation("版本名称不能为空".into()));
    }
    Ok(label)
}

fn validate_fields(
    directory: Option<&str>,
    count: Option<i64>,
    source: Option<&str>,
) -> Result<(), AppError> {
    if directory.is_some_and(|name| {
        name.trim().is_empty()
            || name == "."
            || name == ".."
            || name.contains(['/', '\\', ':', '\0'])
    }) {
        return Err(AppError::Validation("来源目录名称必须为单层目录名".into()));
    }
    if count.is_some_and(|value| value < 0) {
        return Err(AppError::Validation("对话块数量不能为负数".into()));
    }
    if source.is_some_and(|value| !["bridge", "static_estimate", "manual"].contains(&value)) {
        return Err(AppError::Validation("无效的对话块数量来源".into()));
    }
    Ok(())
}

async fn dialogue_total_version_ids(
    connection: &mut SqliteConnection,
    project_id: &str,
) -> Result<Option<Vec<String>>, AppError> {
    let rows: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT v.project_version_id FROM project_dialogue_totals t LEFT JOIN project_dialogue_total_versions v ON v.project_id = t.project_id WHERE t.project_id = ? ORDER BY v.project_version_id",
    )
    .bind(project_id)
    .fetch_all(connection)
    .await?;
    Ok((!rows.is_empty()).then(|| rows.into_iter().flatten().collect()))
}

pub async fn set_dialogue_total(
    pool: &SqlitePool,
    input: SetProjectDialogueTotalInput,
) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut tx, &input.project_id).await?;
    sqlx::query("DELETE FROM project_dialogue_totals WHERE project_id = ?")
        .bind(&input.project_id)
        .execute(&mut *tx)
        .await?;
    if let Some(ids) = input.version_ids {
        sqlx::query("INSERT INTO project_dialogue_totals (project_id) VALUES (?)")
            .bind(&input.project_id)
            .execute(&mut *tx)
            .await?;
        for id in ids.into_iter().collect::<HashSet<_>>() {
            require_version(&mut tx, &input.project_id, &id).await?;
            sqlx::query("INSERT INTO project_dialogue_total_versions (project_id, project_version_id) VALUES (?, ?)")
                .bind(&input.project_id).bind(id).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

pub async fn create_version(
    pool: &SqlitePool,
    input: CreateProjectVersionInput,
) -> Result<ProjectVersion, AppError> {
    let label = validate_label(&input.version_label)?;
    validate_fields(
        input.source_directory_name.as_deref(),
        input.dialogue_count,
        input.dialogue_count_source.as_deref(),
    )?;
    let source = input.label_source.as_deref().unwrap_or("manual");
    if !["manual", "directory", "script_version"].contains(&source) {
        return Err(AppError::Validation("无效的版本名称来源".into()));
    }
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    if input.set_active {
        clear_active(&mut transaction, &input.project_id).await?;
    }
    let version: ProjectVersion = sqlx::query_as(
        "INSERT INTO project_versions (id, project_id, version_label, normalized_key, label_source, script_version, dialogue_count, dialogue_count_source, source_directory_name, sort_order, is_active) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
    ).bind(Uuid::new_v4().to_string()).bind(&input.project_id).bind(label).bind(version_label::normalize_version_identity(label))
        .bind(source).bind(input.script_version).bind(input.dialogue_count).bind(input.dialogue_count_source)
        .bind(input.source_directory_name).bind(input.sort_order).bind(input.set_active)
        .fetch_one(&mut *transaction).await?;
    if !input.replace_dialogue_total_version_ids.is_empty() {
        for old_id in input
            .replace_dialogue_total_version_ids
            .into_iter()
            .collect::<HashSet<_>>()
        {
            let deleted = sqlx::query("DELETE FROM project_dialogue_total_versions WHERE project_id = ? AND project_version_id = ?")
                .bind(&input.project_id).bind(old_id).execute(&mut *transaction).await?;
            if deleted.rows_affected() == 0 {
                return Err(AppError::Validation(
                    "合计中的代表包已变化，请刷新后重新选择".into(),
                ));
            }
        }
        sqlx::query("INSERT INTO project_dialogue_total_versions (project_id, project_version_id) VALUES (?, ?)")
            .bind(&input.project_id).bind(&version.id).execute(&mut *transaction).await?;
    }
    transaction.commit().await?;
    Ok(version)
}

pub async fn update_version(
    pool: &SqlitePool,
    input: UpdateProjectVersionInput,
) -> Result<ProjectVersion, AppError> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let old = require_version(&mut transaction, &input.project_id, &input.version_id).await?;
    let label = validate_label(input.version_label.as_deref().unwrap_or(&old.version_label))?;
    let directory = input
        .source_directory_name
        .unwrap_or(old.source_directory_name);
    let count = input.dialogue_count.unwrap_or(old.dialogue_count);
    let source = input
        .dialogue_count_source
        .unwrap_or(old.dialogue_count_source);
    validate_fields(directory.as_deref(), count, source.as_deref())?;
    let status = input.status.as_deref().unwrap_or(&old.status);
    if !["active", "archived"].contains(&status) {
        return Err(AppError::Validation("无效的版本状态".into()));
    }
    let version = sqlx::query_as(
        "UPDATE project_versions SET version_label = ?, normalized_key = ?, script_version = ?, dialogue_count = ?, dialogue_count_source = ?, source_directory_name = ?, status = ?, sort_order = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ? RETURNING *",
    ).bind(label).bind(version_label::normalize_version_identity(label)).bind(input.script_version.unwrap_or(old.script_version))
        .bind(count).bind(source).bind(directory).bind(status).bind(input.sort_order.unwrap_or(old.sort_order))
        .bind(&input.project_id).bind(&input.version_id).fetch_one(&mut *transaction).await?;
    transaction.commit().await?;
    Ok(version)
}

async fn clear_active(connection: &mut SqliteConnection, project_id: &str) -> Result<(), AppError> {
    sqlx::query("UPDATE project_versions SET is_active = 0, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND is_active = 1")
        .bind(project_id).execute(connection).await?;
    Ok(())
}

pub async fn assign_unassigned_captures(
    pool: &SqlitePool,
    input: AssignUnassignedCapturesInput,
) -> Result<u64, AppError> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    let version_id = input.project_version_id.trim();
    if version_id.is_empty() {
        return Err(AppError::Validation("版本不能为空".into()));
    }
    require_version(&mut transaction, &input.project_id, version_id).await?;
    let result = sqlx::query("UPDATE capture_items SET project_version_id = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND project_version_id IS NULL")
        .bind(version_id).bind(&input.project_id).execute(&mut *transaction).await?;
    transaction.commit().await?;
    Ok(result.rows_affected())
}

pub async fn set_active_version(
    pool: &SqlitePool,
    input: SetActiveProjectVersionInput,
) -> Result<(), AppError> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    if let Some(id) = &input.version_id {
        require_version(&mut transaction, &input.project_id, id).await?;
    }
    clear_active(&mut transaction, &input.project_id).await?;
    if let Some(id) = input.version_id {
        sqlx::query("UPDATE project_versions SET is_active = 1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ?")
            .bind(&input.project_id).bind(id).execute(&mut *transaction).await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub async fn delete_version(
    pool: &SqlitePool,
    input: DeleteProjectVersionInput,
) -> Result<(), AppError> {
    const MISSING_NOTE: &str = "该版本存在非空随记，但无法确认磁盘上的 Markdown 文件仍存在（可能已被外部删除或归档目录离线）。请先备份或在确认框中明确放弃随记后再删除";
    const UNSYNCED_NOTE: &str = "该版本存在尚未同步到磁盘的随记内容，请先同步或备份后再删除，或在确认框中明确放弃未同步随记";
    let preflight: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT content, status, remote_path FROM project_notes WHERE project_id = ? AND project_version_id = ?",
    ).bind(&input.project_id).bind(&input.version_id).fetch_optional(pool).await?;
    let mut verified_copy: Option<(String, String)> = None;
    if let Some((content, status, path)) = &preflight {
        if !content.trim().is_empty() && !input.confirm_discard_unsynced_note {
            if status != "synced" {
                return Err(AppError::Validation(UNSYNCED_NOTE.into()));
            }
            if let Some(path) = path {
                let is_regular_file = tokio::fs::symlink_metadata(path)
                    .await
                    .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink());
                if is_regular_file
                    && tokio::fs::read_to_string(path)
                        .await
                        .is_ok_and(|disk| disk == *content)
                {
                    verified_copy = Some((path.clone(), content.clone()));
                }
            }
            if verified_copy.is_none() {
                return Err(AppError::Validation(MISSING_NOTE.into()));
            }
        }
    }
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_version(&mut transaction, &input.project_id, &input.version_id).await?;
    if !input.confirm_dialogue_total_change
        && dialogue_total_version_ids(&mut transaction, &input.project_id)
            .await?
            .is_some_and(|ids| ids.contains(&input.version_id))
    {
        return Err(AppError::Validation(
            "此版本正在参与已选对话数合计，请确认合计影响后再删除".into(),
        ));
    }
    let note: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT content, status, remote_path FROM project_notes WHERE project_id = ? AND project_version_id = ?",
    ).bind(&input.project_id).bind(&input.version_id).fetch_optional(&mut *transaction).await?;
    if let Some((content, status, path)) = note {
        if !content.trim().is_empty() && !input.confirm_discard_unsynced_note {
            if status != "synced" {
                return Err(AppError::Validation(UNSYNCED_NOTE.into()));
            }
            // A newly created, edited, or relocated note was not verified before this transaction.
            let verified =
                verified_copy
                    .as_ref()
                    .is_some_and(|(verified_path, verified_content)| {
                        path.as_deref() == Some(verified_path.as_str())
                            && content == *verified_content
                    });
            if !verified {
                return Err(AppError::Validation(MISSING_NOTE.into()));
            }
        }
    }
    external_connector_service::protect_unconfirmed_version_send(
        &mut transaction,
        &input.version_id,
    )
    .await?;
    sqlx::query("DELETE FROM project_versions WHERE project_id = ? AND id = ?")
        .bind(input.project_id)
        .bind(input.version_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// Lexical normalization works for native Windows and UNC paths even on other hosts.
/// Comparison always uses a segment boundary, never a raw string prefix alone.
pub(crate) fn normalized_path(path: &str) -> String {
    let slashes = path.trim().replace('\\', "/");
    let path = slashes.strip_prefix("//?/").unwrap_or(&slashes);
    let path = if path
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("UNC/"))
    {
        format!("//{}", &path[4..])
    } else {
        path.to_owned()
    };
    let root = if path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments
                    .last()
                    .is_some_and(|last: &&str| !last.ends_with(':'))
                {
                    segments.pop();
                }
            }
            _ => segments.push(segment),
        }
    }
    format!("{root}{}", segments.join("/")).to_lowercase()
}

fn inside(path: &str, root: &str) -> bool {
    !root.is_empty()
        && (path == root
            || path
                .strip_prefix(root)
                .is_some_and(|tail| root.ends_with('/') || tail.starts_with('/')))
}

fn directory_name(path: &str) -> Result<String, AppError> {
    let path = path.trim_end_matches(['/', '\\']);
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    validate_fields(Some(name), None, None)?;
    Ok(name.to_owned())
}

/// Called inside the bridge transaction, so a failed sync rolls back the bridge record too.
pub(crate) async fn ensure_bridge_installation(
    connection: &mut SqliteConnection,
    project_id: &str,
    integration_id: &str,
    install_directory: &str,
) -> Result<ProjectVersionInstallation, AppError> {
    ensure_installation(
        connection,
        project_id,
        install_directory,
        Some(integration_id),
    )
    .await
}

async fn ensure_installation(
    connection: &mut SqliteConnection,
    project_id: &str,
    directory: &str,
    integration_id: Option<&str>,
) -> Result<ProjectVersionInstallation, AppError> {
    let key = normalized_path(directory);
    let rows: Vec<ProjectVersionInstallation> = sqlx::query_as("SELECT * FROM project_version_installations WHERE project_id = ? ORDER BY CASE status WHEN 'present' THEN 0 ELSE 1 END, created_at DESC")
        .bind(project_id).fetch_all(&mut *connection).await?;
    if let Some(row) = rows
        .iter()
        .find(|row| normalized_path(&row.install_directory) == key)
    {
        return Ok(sqlx::query_as("UPDATE project_version_installations SET status = 'present', removed_at = NULL, engine_integration_id = COALESCE(?, engine_integration_id), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? RETURNING *")
            .bind(integration_id).bind(&row.id).fetch_one(connection).await?);
    }
    Ok(sqlx::query_as("INSERT INTO project_version_installations (id, project_id, install_directory, directory_name, engine_integration_id) VALUES (?, ?, ?, ?, ?) RETURNING *")
        .bind(Uuid::new_v4().to_string()).bind(project_id).bind(directory).bind(directory_name(directory)?)
        .bind(integration_id).fetch_one(connection).await?)
}

// Use the same lexical Windows/UNC comparison as installation synchronization.
async fn needs_integration_sync(pool: &SqlitePool, project_id: &str) -> Result<bool, AppError> {
    let integrations: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, engine_root FROM project_engine_integrations WHERE project_id = ?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    if integrations.is_empty() {
        return Ok(false);
    }
    let installations: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT install_directory, status, engine_integration_id FROM project_version_installations WHERE project_id = ?",
    ).bind(project_id).fetch_all(pool).await?;
    Ok(integrations.iter().any(|(id, directory)| {
        let key = normalized_path(directory);
        if installations
            .iter()
            .any(|(path, status, _)| status == "removed" && normalized_path(path) == key)
        {
            return false;
        }
        !installations
            .iter()
            .any(|(path, _, link)| normalized_path(path) == key && link.as_ref() == Some(id))
    }))
}

async fn sync_integrations(
    connection: &mut SqliteConnection,
    project_id: &str,
) -> Result<(), AppError> {
    let integrations: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, engine_root FROM project_engine_integrations WHERE project_id = ?",
    )
    .bind(project_id)
    .fetch_all(&mut *connection)
    .await?;
    for (id, directory) in integrations {
        // Explicitly removed installations stay removed even if unverified bridge files remain.
        let removed: Vec<String> = sqlx::query_scalar("SELECT install_directory FROM project_version_installations WHERE project_id = ? AND status = 'removed'")
            .bind(project_id).fetch_all(&mut *connection).await?;
        if removed
            .iter()
            .any(|path| normalized_path(path) == normalized_path(&directory))
        {
            continue;
        }
        ensure_bridge_installation(connection, project_id, &id, &directory).await?;
    }
    Ok(())
}

pub async fn bind_installation(
    pool: &SqlitePool,
    input: BindVersionInstallationInput,
) -> Result<ProjectVersionInstallation, AppError> {
    let validated_directory = if input.engine_integration_id.is_none() {
        let directory = input
            .install_directory
            .as_deref()
            .ok_or_else(|| AppError::Validation("请选择安装目录或引擎安装".into()))?;
        if !Path::new(directory).is_absolute() {
            return Err(AppError::Validation("安装目录必须为本地绝对路径".into()));
        }
        let metadata = tokio::fs::symlink_metadata(directory).await?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(AppError::Validation("请选择实际的安装目录".into()));
        }
        Some(capture_service::path_to_string(
            &tokio::fs::canonicalize(directory).await?,
        ))
    } else {
        None
    };
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    if let Some(id) = &input.project_version_id {
        require_version(&mut transaction, &input.project_id, id).await?;
    }
    let directory = if let Some(id) = &input.engine_integration_id {
        let root: String = sqlx::query_scalar(
            "SELECT engine_root FROM project_engine_integrations WHERE project_id = ? AND id = ?",
        )
        .bind(&input.project_id)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| AppError::Validation("引擎安装不属于当前项目".into()))?;
        if input
            .install_directory
            .as_deref()
            .is_some_and(|path| normalized_path(path) != normalized_path(&root))
        {
            return Err(AppError::Validation("安装目录与引擎安装不一致".into()));
        }
        root
    } else {
        validated_directory.expect("validated local installation")
    };
    let row = ensure_installation(
        &mut transaction,
        &input.project_id,
        &directory,
        input.engine_integration_id.as_deref(),
    )
    .await?;
    let departed_script = row.detected_script_version.clone();
    let previous_version_id = row.project_version_id;
    let version_changed = previous_version_id != input.project_version_id;
    let row: ProjectVersionInstallation = sqlx::query_as("UPDATE project_version_installations SET project_version_id = ?, metrics_inclusion = CASE WHEN ? THEN 'auto' ELSE metrics_inclusion END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? RETURNING *")
        .bind(&input.project_version_id).bind(version_changed).bind(row.id).fetch_one(&mut *transaction).await?;
    if version_changed {
        if let Some(id) = previous_version_id.as_deref() {
            install_metrics_service::recompute_version_metrics_with_departed_script(
                &mut transaction,
                &input.project_id,
                id,
                false,
                departed_script.as_deref(),
            )
            .await?;
        }
    }
    install_metrics_service::backfill_version(&mut transaction, &row).await?;
    if let Some(version_id) = row
        .project_version_id
        .as_deref()
        .filter(|_| version_changed)
    {
        assign_installation_captures(
            &mut transaction,
            &row.project_id,
            &row.install_directory,
            version_id,
            previous_version_id.is_some(),
        )
        .await?;
    }
    if input.add_capture_source {
        let source_norm = normalized_path(&directory);
        let destination: Option<String> =
            sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
                .bind(&input.project_id)
                .fetch_one(&mut *transaction)
                .await?;
        if destination.as_deref().is_some_and(|destination| {
            let destination = normalized_path(destination);
            inside(&source_norm, &destination) || inside(&destination, &source_norm)
        }) {
            return Err(AppError::Validation(
                "安装目录与归档目录不能互相包含，无法同时加入截图来源".into(),
            ));
        }
        let sources: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT id, directory, enabled FROM project_source_directories WHERE project_id = ?",
        )
        .bind(&input.project_id)
        .fetch_all(&mut *transaction)
        .await?;
        if let Some((id, _, enabled)) = sources
            .iter()
            .find(|(_, path, _)| normalized_path(path) == source_norm)
        {
            if *enabled == 0 {
                sqlx::query("UPDATE project_source_directories SET enabled = 1 WHERE id = ? AND project_id = ?")
                    .bind(id).bind(&input.project_id).execute(&mut *transaction).await?;
            }
        } else {
            sqlx::query("INSERT INTO project_source_directories (id, project_id, directory, enabled) VALUES (?, ?, ?, 1)")
                .bind(Uuid::new_v4().to_string()).bind(&input.project_id).bind(&directory).execute(&mut *transaction).await?;
        }
    }
    transaction.commit().await?;
    Ok(row)
}

async fn assign_installation_captures(
    connection: &mut SqliteConnection,
    project_id: &str,
    directory: &str,
    version_id: &str,
    rebind: bool,
) -> Result<(), AppError> {
    let root = normalized_path(directory);
    let installation_paths: Vec<String> = sqlx::query_scalar(
        "SELECT install_directory FROM project_version_installations WHERE project_id = ? AND status = 'present'",
    )
    .bind(project_id)
    .fetch_all(&mut *connection)
    .await?;
    let nested_roots: Vec<String> = installation_paths
        .iter()
        .map(|path| normalized_path(path))
        .filter(|path| path != &root && inside(path, &root))
        .collect();
    let candidates: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, source_path FROM capture_items WHERE project_id = ? AND project_version_id IS NOT ? AND (? OR project_version_id IS NULL)",
    )
    .bind(project_id)
    .bind(version_id)
    .bind(rebind)
    .fetch_all(&mut *connection)
    .await?;
    let ids: Vec<String> = candidates
        .into_iter()
        .filter_map(|(id, path)| {
            let path = normalized_path(&path);
            (inside(&path, &root) && !nested_roots.iter().any(|nested| inside(&path, nested)))
                .then_some(id)
        })
        .collect();
    for batch in ids.chunks(500) {
        let mut update =
            QueryBuilder::<Sqlite>::new("UPDATE capture_items SET project_version_id = ");
        update
            .push_bind(version_id)
            .push(", updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ")
            .push_bind(project_id)
            .push(" AND id IN (");
        let mut values = update.separated(", ");
        for id in batch {
            values.push_bind(id);
        }
        values.push_unseparated(")");
        update.build().execute(&mut *connection).await?;
    }
    Ok(())
}

pub async fn set_installation_metrics_inclusion(
    pool: &SqlitePool,
    input: SetInstallationMetricsInclusionInput,
) -> Result<ProjectVersion, AppError> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    require_version(
        &mut transaction,
        &input.project_id,
        &input.project_version_id,
    )
    .await?;
    match input.mode.as_str() {
        "exclusive" | "set" => {
            let id = input
                .installation_id
                .as_deref()
                .ok_or_else(|| AppError::Validation("请选择安装记录".into()))?;
            let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM project_version_installations WHERE project_id = ? AND project_version_id = ? AND id = ? AND status = 'present')")
                .bind(&input.project_id).bind(&input.project_version_id).bind(id)
                .fetch_one(&mut *transaction).await?;
            if !exists {
                return Err(AppError::Validation(
                    "安装记录不属于当前版本或已移除".into(),
                ));
            }
            if input.mode == "exclusive" {
                sqlx::query("UPDATE project_version_installations SET metrics_inclusion = CASE WHEN id = ? THEN 'included' ELSE 'excluded' END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND project_version_id = ? AND status = 'present'")
                    .bind(id).bind(&input.project_id).bind(&input.project_version_id)
                    .execute(&mut *transaction).await?;
            } else {
                let inclusion = input
                    .inclusion
                    .as_deref()
                    .filter(|value| ["auto", "included", "excluded"].contains(value))
                    .ok_or_else(|| AppError::Validation("无效的指标归属状态".into()))?;
                sqlx::query("UPDATE project_version_installations SET metrics_inclusion = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND project_version_id = ? AND id = ? AND status = 'present'")
                    .bind(inclusion).bind(&input.project_id).bind(&input.project_version_id).bind(id)
                    .execute(&mut *transaction).await?;
            }
        }
        "include_all" => {
            sqlx::query("UPDATE project_version_installations SET metrics_inclusion = 'included', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND project_version_id = ? AND status = 'present'")
                .bind(&input.project_id).bind(&input.project_version_id)
                .execute(&mut *transaction).await?;
        }
        _ => return Err(AppError::Validation("无效的指标归属模式".into())),
    }
    install_metrics_service::recompute_version_metrics(
        &mut transaction,
        &input.project_id,
        &input.project_version_id,
        true,
    )
    .await?;
    transaction.commit().await?;
    Ok(
        sqlx::query_as("SELECT * FROM project_versions WHERE project_id = ? AND id = ?")
            .bind(&input.project_id)
            .bind(&input.project_version_id)
            .fetch_one(pool)
            .await?,
    )
}

pub(crate) async fn session_version(
    pool: &SqlitePool,
    project_id: &str,
    explicit: Option<&str>,
) -> Result<Option<String>, AppError> {
    let mut connection = pool.acquire().await?;
    if let Some(id) = explicit {
        return Ok(Some(
            require_version(&mut connection, project_id, id).await?.id,
        ));
    }
    Ok(
        sqlx::query_scalar(
            "SELECT id FROM project_versions WHERE project_id = ? AND is_active = 1",
        )
        .bind(project_id)
        .fetch_optional(&mut *connection)
        .await?,
    )
}

pub(crate) async fn resolve_capture_version(
    connection: &mut SqliteConnection,
    project_id: &str,
    source_path: &str,
    session_version_id: Option<&str>,
) -> Result<Option<String>, AppError> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as("SELECT install_directory, project_version_id FROM project_version_installations WHERE project_id = ? AND status = 'present'")
        .bind(project_id).fetch_all(connection).await?;
    let path = normalized_path(source_path);
    let matches: Vec<_> = rows
        .iter()
        .map(|(root, id)| (normalized_path(root), id))
        .filter(|(root, _)| inside(&path, root))
        .collect();
    if let Some(longest) = matches.iter().map(|(root, _)| root.len()).max() {
        let versions: HashSet<&str> = matches
            .iter()
            .filter(|(root, _)| root.len() == longest)
            .filter_map(|(_, id)| id.as_deref())
            .collect();
        if versions.len() > 1 {
            return Ok(None);
        }
        if let Some(id) = versions.into_iter().next() {
            return Ok(Some(id.to_owned()));
        }
    }
    if let Some(id) = session_version_id {
        if !matches
            .iter()
            .any(|(_, version)| version.as_deref().is_some_and(|other| other != id))
        {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

pub async fn assign_captures_version(
    pool: &SqlitePool,
    input: AssignCapturesVersionInput,
) -> Result<u64, AppError> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut transaction, &input.project_id).await?;
    if let Some(id) = &input.project_version_id {
        require_version(&mut transaction, &input.project_id, id).await?;
    }
    let mut updated = 0;
    for id in input.capture_item_ids.iter().collect::<HashSet<_>>() {
        let result = sqlx::query("UPDATE capture_items SET project_version_id = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ?")
            .bind(&input.project_version_id).bind(&input.project_id).bind(id).execute(&mut *transaction).await?;
        if result.rows_affected() != 1 {
            return Err(AppError::Validation(
                "截图不属于当前项目或已删除，未更改任何归属".into(),
            ));
        }
        updated += 1;
    }
    transaction.commit().await?;
    Ok(updated)
}

#[derive(Default, sqlx::FromRow)]
struct CaptureTotals {
    project_version_id: Option<String>,
    total: i64,
    archived: i64,
    person: i64,
    scene: i64,
    private: i64,
    unclassified: i64,
    bytes: i64,
    bytes_known: i64,
}

#[derive(Default, sqlx::FromRow)]
struct PlayTotals {
    project_version_id: Option<String>,
    count: i64,
    raw: i64,
    idle: i64,
    effective: i64,
}

pub async fn get_overview(
    pool: &SqlitePool,
    project_id: &str,
) -> Result<ProjectVersionOverview, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?)")
        .bind(project_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("project".into()));
    }
    if needs_integration_sync(pool, project_id).await? {
        let mut sync = pool.begin_with("BEGIN IMMEDIATE").await?;
        require_project(&mut sync, project_id).await?;
        sync_integrations(&mut sync, project_id).await?;
        sync.commit().await?;
    }
    if let Err(error) = install_metrics_service::ingest_project_metrics(pool, project_id).await {
        log_service::warn("version.metrics", error.to_string());
    }
    install_metrics_service::repair_incomplete_version_metrics_if_needed(pool, project_id, None)
        .await?;
    let versions: Vec<ProjectVersion> = sqlx::query_as(
        "SELECT * FROM project_versions WHERE project_id = ? ORDER BY sort_order, created_at, id",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let dialogue_total_version_ids =
        dialogue_total_version_ids(&mut *pool.acquire().await?, project_id).await?;
    let installations: Vec<ProjectVersionInstallation> = sqlx::query_as(
        "SELECT * FROM project_version_installations WHERE project_id = ? ORDER BY created_at, id",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    // Archive usage is an indexed SQLite aggregate, never a filesystem traversal.
    let totals: Vec<CaptureTotals> = sqlx::query_as(
        r#"
        WITH captures AS (
            SELECT c.project_version_id, c.classification,
                (c.status = 'completed' AND c.destination_path IS NOT NULL
                    AND c.destination_file_state NOT IN ('missing', 'replaced')) AS archived,
                CAST(json_extract(f.destination_json, '$.bytes') AS INTEGER) AS bytes
            FROM capture_items c
            LEFT JOIN capture_image_facts f ON f.capture_item_id = c.id
            WHERE c.project_id = ?
        )
        SELECT project_version_id, COUNT(*) AS total, SUM(archived) AS archived,
            SUM(classification = 'person') AS person,
            SUM(classification = 'scene') AS scene,
            SUM(classification = 'private') AS private,
            SUM(classification = 'unclassified') AS unclassified,
            SUM(CASE WHEN archived THEN COALESCE(bytes, 0) ELSE 0 END) AS bytes,
            SUM(archived AND bytes IS NOT NULL) AS bytes_known
        FROM captures GROUP BY project_version_id
        "#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let play_totals: Vec<PlayTotals> = sqlx::query_as("SELECT project_version_id, COUNT(*) AS count, SUM(raw_duration_seconds) AS raw, SUM(idle_deduction_seconds) AS idle, SUM(effective_duration_seconds) AS effective FROM play_sessions WHERE project_id = ? GROUP BY project_version_id")
        .bind(project_id).fetch_all(pool).await?;
    let running: Vec<(String, Option<String>)> = sqlx::query_as("SELECT id, project_version_id FROM play_sessions WHERE project_id = ? AND status = 'running' ORDER BY started_at DESC, created_at DESC, id")
        .bind(project_id).fetch_all(pool).await?;
    let integration_details: Vec<(String, String, Option<String>, String)> = sqlx::query_as("SELECT id, engine, engine_version, bridge_version FROM project_engine_integrations WHERE project_id = ?")
        .bind(project_id).fetch_all(pool).await?;
    let notes: Vec<crate::models::project_note::ProjectNote> = sqlx::query_as(
        "SELECT * FROM project_notes WHERE project_id = ? AND project_version_id IS NOT NULL",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let active_version_id = versions
        .iter()
        .find(|row| row.is_active)
        .map(|row| row.id.clone());
    let total_version_count = versions.len() as i64;
    let total_archived_capture_count = totals.iter().map(|row| row.archived).sum();
    let total_archived_bytes = totals.iter().map(|row| row.bytes).sum();
    let empty = CaptureTotals::default();
    let unassigned = totals
        .iter()
        .find(|row| row.project_version_id.is_none())
        .unwrap_or(&empty);
    let mut views = Vec::new();
    for installation in &installations {
        let details = integration_details
            .iter()
            .find(|row| Some(&row.0) == installation.engine_integration_id.as_ref());
        views.push(ProjectVersionInstallationView {
            detected_script_version: installation.detected_script_version.clone(),
            detected_dialogue_count: installation.detected_dialogue_count,
            detected_dialogue_source: installation.detected_dialogue_source.clone(),
            metrics_detected_at: installation.metrics_detected_at.clone(),
            directory_exists: tokio::fs::metadata(&installation.install_directory)
                .await
                .is_ok_and(|metadata| metadata.is_dir()),
            engine: details.map(|row| row.1.clone()),
            engine_version: details.and_then(|row| row.2.clone()),
            bridge_version: details.map(|row| row.3.clone()),
            version_label: versions
                .iter()
                .find(|row| Some(&row.id) == installation.project_version_id.as_ref())
                .map(|row| row.version_label.clone()),
            installation: installation.clone(),
        });
    }
    let empty_play = PlayTotals::default();
    let unassigned_play = play_totals
        .iter()
        .find(|row| row.project_version_id.is_none())
        .unwrap_or(&empty_play);
    let summaries = versions
        .into_iter()
        .map(|version| {
            let total = totals
                .iter()
                .find(|row| row.project_version_id.as_ref() == Some(&version.id))
                .unwrap_or(&empty);
            let associated: Vec<_> = installations
                .iter()
                .filter(|row| row.project_version_id.as_ref() == Some(&version.id))
                .collect();
            let play = play_totals
                .iter()
                .find(|row| row.project_version_id.as_ref() == Some(&version.id))
                .unwrap_or(&empty_play);
            let note = notes
                .iter()
                .find(|row| row.project_version_id.as_ref() == Some(&version.id));
            let has_note_content = note.is_some_and(|row| !row.content.trim().is_empty());
            ProjectVersionSummary {
                has_note_content,
                has_unsynced_note: has_note_content
                    && note.is_some_and(|row| row.status != "synced"),
                note_remote_path: note.and_then(|row| row.remote_path.clone()),
                included_metrics_measured_count: associated
                    .iter()
                    .filter(|row| {
                        row.status == "present"
                            && row.metrics_inclusion == "included"
                            && row.detected_dialogue_count.is_some()
                    })
                    .count() as i64,
                play_session_count: play.count,
                total_raw_play_seconds: play.raw,
                total_idle_deduction_seconds: play.idle,
                total_effective_play_seconds: play.effective,
                active_play_session_id: running
                    .iter()
                    .find(|row| row.1.as_ref() == Some(&version.id))
                    .map(|row| row.0.clone()),
                total_capture_count: total.total,
                archived_capture_count: total.archived,
                person_capture_count: total.person,
                scene_capture_count: total.scene,
                private_capture_count: total.private,
                unclassified_capture_count: total.unclassified,
                unarchived_capture_count: total.total - total.archived,
                archived_bytes: total.bytes,
                archived_bytes_known_count: total.bytes_known,
                installation_count: associated.len() as i64,
                present_installation_count: associated
                    .iter()
                    .filter(|row| row.status == "present")
                    .count() as i64,
                included_metrics_installation_count: associated
                    .iter()
                    .filter(|row| row.status == "present" && row.metrics_inclusion == "included")
                    .count() as i64,
                version,
            }
        })
        .collect();
    Ok(ProjectVersionOverview {
        total_raw_play_seconds: play_totals.iter().map(|row| row.raw).sum(),
        total_idle_deduction_seconds: play_totals.iter().map(|row| row.idle).sum(),
        total_effective_play_seconds: play_totals.iter().map(|row| row.effective).sum(),
        unassigned_play_session_count: unassigned_play.count,
        unassigned_effective_play_seconds: unassigned_play.effective,
        active_play_session_id: running.first().map(|row| row.0.clone()),
        project_id: project_id.to_owned(),
        active_version_id,
        total_version_count,
        total_archived_capture_count,
        total_archived_bytes,
        unassigned_capture_count: unassigned.total,
        unassigned_archived_capture_count: unassigned.archived,
        unassigned_archived_bytes: unassigned.bytes,
        versions: summaries,
        installations: views,
        dialogue_total_version_ids,
    })
}

async fn require_installation(
    pool: &SqlitePool,
    project_id: &str,
    installation_id: &str,
) -> Result<ProjectVersionInstallation, AppError> {
    sqlx::query_as("SELECT * FROM project_version_installations WHERE project_id = ? AND id = ?")
        .bind(project_id)
        .bind(installation_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::Validation("安装记录不属于当前项目或已删除".into()))
}

#[derive(sqlx::FromRow)]
struct RemovalCapture {
    id: String,
    source_path: String,
    status: String,
    classification: String,
    destination_file_state: String,
    destination_path: Option<String>,
    operation_owner: Option<String>,
    content_hash: Option<String>,
}

impl RemovalCapture {
    fn summary(&self) -> BlockingCaptureSummary {
        BlockingCaptureSummary {
            id: self.id.clone(),
            source_path: self.source_path.clone(),
            status: self.status.clone(),
            classification: self.classification.clone(),
            destination_file_state: self.destination_file_state.clone(),
        }
    }
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points must not escape the installation tree.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

async fn scan_unregistered(
    pool: &SqlitePool,
    project_id: &str,
    directory: &str,
    known: &[RemovalCapture],
) -> Result<(u32, Vec<String>), AppError> {
    let ignored: Vec<String> = sqlx::query_scalar(
        "SELECT content_hash FROM ignored_capture_contents WHERE project_id = ?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let known_hashes: HashSet<&str> = known
        .iter()
        .filter_map(|row| row.content_hash.as_deref())
        .chain(ignored.iter().map(String::as_str))
        .collect();
    let root = normalized_path(directory);
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT directory FROM project_source_directories WHERE project_id = ? ORDER BY directory",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let mut directories = vec![directory.to_owned()];
    let mut seen = HashSet::from([root.clone()]);
    for source in sources {
        let key = normalized_path(&source);
        if inside(&key, &root) && seen.insert(key) {
            directories.push(source);
        }
    }
    let mut count = 0_u32;
    let mut samples = Vec::new();
    for directory in directories {
        let is_install_directory = normalized_path(&directory) == root;
        match tokio::fs::symlink_metadata(&directory).await {
            Ok(metadata) if is_link(&metadata) => continue,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) if !is_install_directory => {
                return Err(AppError::Validation(
                    "安装目录内的截图来源子目录无法完整读取，不能确认截图是否安全".into(),
                ))
            }
            Err(_) => {
                return Err(AppError::Validation(
                    "安装目录无法读取，请恢复访问后重试".into(),
                ))
            }
        }
        let mut entries = match tokio::fs::read_dir(&directory).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) if !is_install_directory => {
                return Err(AppError::Validation(
                    "安装目录内的截图来源子目录无法完整读取，不能确认截图是否安全".into(),
                ))
            }
            Err(_) => {
                return Err(AppError::Validation(
                    "安装目录无法完整读取，不能确认截图是否安全".into(),
                ))
            }
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) if !is_install_directory => {
                    return Err(AppError::Validation(
                        "安装目录内的截图来源子目录无法完整读取，不能确认截图是否安全".into(),
                    ))
                }
                Err(_) => {
                    return Err(AppError::Validation(
                        "安装目录枚举失败，请恢复访问后重试".into(),
                    ))
                }
            };
            let path = entry.path();
            if !capture_service::is_supported_image(&path) {
                continue;
            }
            let metadata = match tokio::fs::symlink_metadata(&path).await {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) if !is_install_directory => {
                    return Err(AppError::Validation(
                        "安装目录内的截图来源子目录无法完整读取，不能确认截图是否安全".into(),
                    ))
                }
                Err(_) => {
                    return Err(AppError::Validation(
                        "安装目录文件状态无法确认，请重试预检".into(),
                    ))
                }
            };
            if is_link(&metadata) || !metadata.is_file() {
                continue;
            }
            // Hash even known paths: a later screenshot can replace an archived source.
            let hash = match capture_service::sha256_file(&path).await {
                Ok(hash) => hash,
                Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                    continue
                }
                Err(_) if !is_install_directory => {
                    return Err(AppError::Validation(
                        "安装目录内的截图来源子目录无法完整读取，不能确认截图是否安全".into(),
                    ))
                }
                Err(_) => {
                    return Err(AppError::Validation(
                        "截图内容无法读取，不能确认安装移除安全".into(),
                    ))
                }
            };
            if !known_hashes.contains(hash.as_str()) {
                count = count.saturating_add(1);
                if samples.len() < 50 {
                    samples.push(capture_service::path_to_string(&path));
                }
            }
        }
    }
    Ok((count, samples))
}

pub async fn preflight_remove_installation(
    pool: &SqlitePool,
    project_id: &str,
    installation_id: &str,
) -> Result<InstallationRemovalPreflight, AppError> {
    let installation = require_installation(pool, project_id, installation_id).await?;
    let root = normalized_path(&installation.install_directory);
    let destination: Option<String> =
        sqlx::query_scalar("SELECT destination_directory FROM projects WHERE id = ?")
            .bind(project_id)
            .fetch_one(pool)
            .await?;
    let archive_destination_nested = destination
        .as_deref()
        .is_some_and(|path| inside(&normalized_path(path), &root));
    let known: Vec<RemovalCapture> = sqlx::query_as("SELECT id, source_path, status, classification, destination_file_state, destination_path, operation_owner, content_hash FROM capture_items WHERE project_id = ?")
        .bind(project_id).fetch_all(pool).await?;
    let mut in_progress_capture_items = Vec::new();
    let mut unarchived_capture_items = Vec::new();
    let mut archived_capture_count = 0_u32;
    for row in known
        .iter()
        .filter(|row| inside(&normalized_path(&row.source_path), &root))
    {
        if ["queued", "processing", "archive_pending"].contains(&row.status.as_str())
            || row.operation_owner.is_some()
        {
            in_progress_capture_items.push(row.summary());
        }
        if row.status != "completed"
            || row.destination_path.is_none()
            || row.destination_file_state != "available"
        {
            unarchived_capture_items.push(row.summary());
        } else {
            archived_capture_count = archived_capture_count.saturating_add(1);
        }
    }
    let mut warnings = Vec::new();
    let (unregistered_screenshot_count, unregistered_screenshot_samples) =
        match tokio::fs::symlink_metadata(&installation.install_directory).await {
            Ok(metadata) if is_link(&metadata) => {
                return Err(AppError::Validation("安装目录为链接，无法安全预检".into()))
            }
            Ok(metadata) if metadata.is_dir() => {
                scan_unregistered(pool, project_id, &installation.install_directory, &known).await?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                warnings.push("安装目录已不存在；版本和已归档截图仍会保留".into());
                (0, Vec::new())
            }
            _ => {
                return Err(AppError::Validation(
                    "安装目录不可访问，无法完成移除预检".into(),
                ))
            }
        };
    let mut blocking_reasons = Vec::new();
    if archive_destination_nested {
        blocking_reasons.push("归档目录位于安装目录内，必须先迁移归档目录，禁止移除此安装".into());
    }
    if !in_progress_capture_items.is_empty() {
        blocking_reasons.push(format!(
            "仍有 {} 张截图正在处理或被操作占用",
            in_progress_capture_items.len()
        ));
    }
    if !unarchived_capture_items.is_empty() {
        blocking_reasons.push(format!(
            "仍有 {} 张截图未安全归档",
            unarchived_capture_items.len()
        ));
    }
    if unregistered_screenshot_count > 0 {
        blocking_reasons.push(format!(
            "安装目录内有 {unregistered_screenshot_count} 张未登记截图"
        ));
    }
    Ok(InstallationRemovalPreflight {
        installation_id: installation.id,
        install_directory: installation.install_directory,
        can_remove_safely: blocking_reasons.is_empty(),
        archive_destination_nested,
        blocking_reasons,
        warnings,
        unregistered_screenshot_count,
        unregistered_screenshot_samples,
        unarchived_capture_items,
        in_progress_capture_items,
        archived_capture_count,
    })
}

pub async fn remove_installation(
    pool: &SqlitePool,
    app: &AppHandle,
    input: RemoveInstallationInput,
) -> Result<RemoveInstallationResult, AppError> {
    let preflight =
        preflight_remove_installation(pool, &input.project_id, &input.installation_id).await?;
    if preflight.archive_destination_nested
        || !preflight.in_progress_capture_items.is_empty()
        || (!preflight.can_remove_safely && !input.force)
    {
        return Err(AppError::Validation(format!(
            "无法移除安装：{}",
            preflight.blocking_reasons.join("；")
        )));
    }
    let installation =
        require_installation(pool, &input.project_id, &input.installation_id).await?;
    let mut removed_bridge_files = Vec::new();
    let mut kept_bridge_files = Vec::new();
    let mut bridge_uninstalled = false;
    if input.uninstall_bridge {
        if let Some(id) = installation.engine_integration_id.as_deref() {
            let result = renpy_bridge_service::uninstall(
                pool,
                Some(app),
                UninstallEngineBridgeInput {
                    project_id: input.project_id.clone(),
                    integration_id: Some(id.to_owned()),
                },
            )
            .await?;
            bridge_uninstalled = result.kept_files.is_empty();
            removed_bridge_files = result.removed_files;
            kept_bridge_files = result.kept_files;
        }
    }
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let installation =
        mark_installation_removed(&mut transaction, &input.project_id, &input.installation_id)
            .await?;
    let mut removed_source_directories = Vec::new();
    if input.remove_capture_source {
        let install_root_norm = normalized_path(&installation.install_directory);
        let sources: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, directory FROM project_source_directories WHERE project_id = ?",
        )
        .bind(&input.project_id)
        .fetch_all(&mut *transaction)
        .await?;
        for (id, directory) in sources {
            if inside(&normalized_path(&directory), &install_root_norm) {
                sqlx::query(
                    "DELETE FROM project_source_directories WHERE project_id = ? AND id = ?",
                )
                .bind(&input.project_id)
                .bind(id)
                .execute(&mut *transaction)
                .await?;
                removed_source_directories.push(directory);
            }
        }
    }
    transaction.commit().await?;
    Ok(RemoveInstallationResult {
        installation,
        bridge_uninstalled,
        removed_bridge_files,
        kept_bridge_files,
        removed_source_directories,
    })
}

async fn mark_installation_removed(
    connection: &mut SqliteConnection,
    project_id: &str,
    installation_id: &str,
) -> Result<ProjectVersionInstallation, AppError> {
    // Removing a local installation record never wipes or shrinks metrics already collected on the release version.
    let installation: ProjectVersionInstallation = sqlx::query_as("UPDATE project_version_installations SET status = 'removed', removed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), engine_integration_id = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ? RETURNING *")
        .bind(project_id).bind(installation_id).fetch_one(&mut *connection).await?;
    if let Some(version_id) = &installation.project_version_id {
        let dialogue_count_unknown: bool = sqlx::query_scalar(
            "SELECT dialogue_count IS NULL FROM project_versions WHERE project_id = ? AND id = ?",
        )
        .bind(project_id)
        .bind(version_id)
        .fetch_one(&mut *connection)
        .await?;
        if dialogue_count_unknown {
            install_metrics_service::backfill_version(connection, &installation).await?;
        }
    }
    Ok(installation)
}

#[cfg(test)]
mod dialogue_total_tests {
    use super::*;

    #[tokio::test]
    async fn offline_selection_replacement_and_deletion_use_stable_versions() {
        let pool = crate::db::test_pool().await;
        sqlx::query(
            "INSERT INTO projects (id, name) VALUES ('project', 'Game'), ('other', 'Other')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO project_versions (id, project_id, version_label, dialogue_count, dialogue_count_source) VALUES ('a', 'project', 'S1', 30, 'bridge'), ('b', 'project', 'S2', 0, 'manual'), ('unknown', 'project', 'S3', NULL, NULL), ('foreign', 'other', 'S4', 5, 'manual')")
            .execute(&pool).await.unwrap();
        let overview = get_overview(&pool, "project").await.unwrap();
        assert!(overview.dialogue_total_version_ids.is_none());

        let configure = |ids: &[&str]| SetProjectDialogueTotalInput {
            project_id: "project".into(),
            version_ids: Some(ids.iter().map(|id| (*id).into()).collect()),
        };
        set_dialogue_total(&pool, configure(&["a", "b", "unknown", "a"]))
            .await
            .unwrap();
        assert!(set_dialogue_total(&pool, configure(&["foreign"]))
            .await
            .is_err());
        sqlx::query("INSERT INTO project_version_installations (id, project_id, project_version_id, install_directory, directory_name, metrics_inclusion, detected_dialogue_count, detected_dialogue_source) VALUES ('i1', 'project', 'a', 'first', 'first', 'included', 10, 'bridge'), ('i2', 'project', 'a', 'second', 'second', 'included', 20, 'bridge')")
            .execute(&pool).await.unwrap();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        mark_installation_removed(&mut tx, "project", "i1")
            .await
            .unwrap();
        mark_installation_removed(&mut tx, "project", "i2")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let overview = get_overview(&pool, "project").await.unwrap();
        assert_eq!(
            overview.dialogue_total_version_ids.unwrap(),
            ["a", "b", "unknown"]
        );
        for (id, count) in [("a", Some(30)), ("b", Some(0)), ("unknown", None)] {
            assert_eq!(
                overview
                    .versions
                    .iter()
                    .find(|row| row.version.id == id)
                    .unwrap()
                    .version
                    .dialogue_count,
                count
            );
        }

        let create = |ids: &[&str]| CreateProjectVersionInput {
            project_id: "project".into(),
            version_label: "S1 + S2".into(),
            label_source: None,
            script_version: None,
            dialogue_count: Some(32),
            dialogue_count_source: Some("manual".into()),
            source_directory_name: None,
            sort_order: 0,
            set_active: false,
            replace_dialogue_total_version_ids: ids.iter().map(|id| (*id).into()).collect(),
        };
        assert!(create_version(&pool, create(&["a", "foreign"]))
            .await
            .is_err());
        let replacement = create_version(&pool, create(&["a", "b"])).await.unwrap();
        let overview = get_overview(&pool, "project").await.unwrap();
        assert_eq!(overview.versions.len(), 4);
        assert_eq!(
            overview.dialogue_total_version_ids.unwrap(),
            [replacement.id.as_str(), "unknown"]
        );

        let delete = |confirmed| DeleteProjectVersionInput {
            project_id: "project".into(),
            version_id: replacement.id.clone(),
            confirm_discard_unsynced_note: false,
            confirm_dialogue_total_change: confirmed,
        };
        assert!(delete_version(&pool, delete(false))
            .await
            .unwrap_err()
            .to_string()
            .contains("参与已选对话数合计"));
        delete_version(&pool, delete(true)).await.unwrap();
        let overview = get_overview(&pool, "project").await.unwrap();
        assert_eq!(overview.dialogue_total_version_ids.unwrap(), ["unknown"]);
    }
}
