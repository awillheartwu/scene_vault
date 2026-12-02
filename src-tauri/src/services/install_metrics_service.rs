//! Optional installation metrics never change the engine SDK version.
use std::{
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Mutex;

use super::log_service;
use crate::{
    error::AppError,
    models::version::{
        InstallationMetricsResult, ProjectVersion, ProjectVersionInstallation,
        ScanInstallationMetricsInput,
    },
};

pub const INSTALL_METRICS_FILE_NAME: &str = "install-metrics.scenevault.json";
static INGEST_LOCK: Mutex<()> = Mutex::const_new(());
const MAX_METRICS_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgeMetrics {
    schema_version: u32,
    project_id: String,
    integration_id: String,
    script_version: Option<String>,
    dialogue_count: Option<i64>,
}

fn nonempty(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Used on bind as well as ingest, so metrics collected before version creation
/// retain the same precedence as metrics collected after binding.
pub(crate) async fn backfill_version(
    connection: &mut SqliteConnection,
    installation: &ProjectVersionInstallation,
) -> Result<(), AppError> {
    if let Some(version_id) = installation.project_version_id.as_deref() {
        recompute_version_metrics(connection, &installation.project_id, version_id, false).await?;
    }
    Ok(())
}

pub(crate) async fn recompute_version_metrics(
    connection: &mut SqliteConnection,
    project_id: &str,
    version_id: &str,
    allow_override_manual: bool,
) -> Result<(), AppError> {
    recompute_version_metrics_with_departed_script(
        connection,
        project_id,
        version_id,
        allow_override_manual,
        None,
    )
    .await
}

pub(crate) async fn recompute_version_metrics_with_departed_script(
    connection: &mut SqliteConnection,
    project_id: &str,
    version_id: &str,
    allow_override_manual: bool,
    departed_script: Option<&str>,
) -> Result<(), AppError> {
    let version: Option<ProjectVersion> =
        sqlx::query_as("SELECT * FROM project_versions WHERE project_id = ? AND id = ?")
            .bind(project_id)
            .bind(version_id)
            .fetch_optional(&mut *connection)
            .await?;
    let Some(version) = version else {
        return Ok(());
    };
    let all_installations: Vec<ProjectVersionInstallation> = sqlx::query_as(
        "SELECT * FROM project_version_installations WHERE project_id = ? AND project_version_id = ? ORDER BY created_at ASC, id ASC",
    ).bind(project_id).bind(version_id).fetch_all(&mut *connection).await?;
    let installations: Vec<_> = all_installations
        .iter()
        .filter(|row| row.status == "present")
        .collect();
    if installations.is_empty() {
        return Ok(());
    }
    let manually_locked = version.dialogue_count_source.as_deref() == Some("manual");
    let mut participants: Vec<_> = installations
        .iter()
        .filter(|row| row.metrics_inclusion == "included")
        .collect();
    if participants.is_empty() {
        // Excluded rows never compete with auto rows or explicit representatives.
        let best = installations
            .iter()
            .filter(|row| {
                row.metrics_inclusion == "auto"
                    && (row.detected_dialogue_count.is_some()
                        || row
                            .detected_script_version
                            .as_deref()
                            .is_some_and(|script| !script.trim().is_empty()))
            })
            .max_by_key(|row| {
                (
                    row.detected_dialogue_source.as_deref() == Some("bridge"),
                    row.metrics_detected_at.as_deref(),
                    row.updated_at.as_str(),
                    row.id.as_str(),
                )
            });
        if let Some(best) = best {
            participants.push(best);
        }
    }
    let current_script = version
        .script_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut known_installation_scripts: Vec<&str> = all_installations
        .iter()
        .filter_map(|row| {
            row.detected_script_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .collect();
    if let Some(departed) = departed_script.map(str::trim).filter(|s| !s.is_empty()) {
        known_installation_scripts.push(departed);
    }
    let derived_script = current_script.is_some_and(|script| {
        let parts: Vec<&str> = script
            .split(" + ")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        !parts.is_empty()
            && parts
                .iter()
                .all(|part| known_installation_scripts.contains(part))
    });
    let clear_stale_script = derived_script;
    if participants.is_empty() {
        let clear_dialogue = !manually_locked || allow_override_manual;
        if clear_dialogue || clear_stale_script {
            sqlx::query("UPDATE project_versions SET dialogue_count = CASE WHEN ? THEN NULL ELSE dialogue_count END, dialogue_count_source = CASE WHEN ? THEN NULL ELSE dialogue_count_source END, script_version = CASE WHEN ? THEN NULL ELSE script_version END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ?")
                .bind(clear_dialogue).bind(clear_dialogue).bind(clear_stale_script).bind(project_id).bind(version_id).execute(&mut *connection).await?;
        }
        return Ok(());
    }
    let multiple = participants.len() >= 2;
    let (agg_script, agg_dialogue, agg_source) = if !multiple {
        let row = participants[0];
        (
            nonempty(row.detected_script_version.clone()),
            row.detected_dialogue_count,
            row.detected_dialogue_source.clone(),
        )
    } else {
        let counted: Vec<_> = participants
            .iter()
            .filter(|row| row.detected_dialogue_count.is_some())
            .collect();
        let (dialogue, source) = if counted.len() != participants.len() {
            (None, None)
        } else {
            let count = counted
                .iter()
                .filter_map(|row| row.detected_dialogue_count)
                .try_fold(0_i64, |total, value| total.checked_add(value))
                .ok_or_else(|| AppError::Validation("汇总对话块数量超出范围".into()))?;
            let source = if counted
                .iter()
                .all(|row| row.detected_dialogue_source.as_deref() == Some("bridge"))
            {
                "bridge"
            } else {
                "static_estimate"
            };
            (Some(count), Some(source.to_owned()))
        };
        let mut scripts = Vec::new();
        for row in &participants {
            if let Some(script) = row
                .detected_script_version
                .as_deref()
                .map(str::trim)
                .filter(|script| !script.is_empty())
            {
                if !scripts.contains(&script) {
                    scripts.push(script);
                }
            }
        }
        let script = match scripts.len() {
            0 => None,
            1 => Some(scripts[0].to_owned()),
            _ => Some(scripts.join(" + ").chars().take(120).collect()),
        };
        (script, dialogue, source)
    };
    let from_bridge = agg_source.as_deref() == Some("bridge");
    let update_script = agg_script.is_some()
        && (allow_override_manual
            || version
                .script_version
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            || from_bridge
            || multiple
            || !manually_locked)
        || (agg_script.is_none() && clear_stale_script);
    let update_dialogue = allow_override_manual || !manually_locked;
    if !update_script && !update_dialogue {
        return Ok(());
    }
    sqlx::query("UPDATE project_versions SET script_version = CASE WHEN ? THEN ? ELSE script_version END, dialogue_count = CASE WHEN ? THEN ? ELSE dialogue_count END, dialogue_count_source = CASE WHEN ? THEN ? ELSE dialogue_count_source END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ?")
        .bind(update_script).bind(agg_script)
        .bind(update_dialogue).bind(agg_dialogue)
        .bind(update_dialogue).bind(agg_source)
        .bind(project_id).bind(version_id).execute(connection).await?;
    Ok(())
}

pub(crate) async fn repair_incomplete_version_metrics_if_needed(
    pool: &SqlitePool,
    project_id: &str,
    version_id: Option<&str>,
) -> Result<(), AppError> {
    let stale: Vec<String> = sqlx::query_scalar(
        "SELECT v.id FROM project_versions v WHERE v.project_id = ? AND (? IS NULL OR v.id = ?) AND v.dialogue_count IS NOT NULL AND (v.dialogue_count_source IS NULL OR v.dialogue_count_source != 'manual') AND (SELECT COUNT(*) FROM project_version_installations i WHERE i.project_id = v.project_id AND i.project_version_id = v.id AND i.status = 'present' AND i.metrics_inclusion = 'included') >= 2 AND EXISTS(SELECT 1 FROM project_version_installations i WHERE i.project_id = v.project_id AND i.project_version_id = v.id AND i.status = 'present' AND i.metrics_inclusion = 'included' AND i.detected_dialogue_count IS NULL)",
    ).bind(project_id).bind(version_id).bind(version_id).fetch_all(pool).await?;
    if stale.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for id in stale {
        // Recompute from current rows under the lock; never apply a stale aggregate.
        recompute_version_metrics(&mut tx, project_id, &id, false).await?;
    }
    tx.commit().await?;
    Ok(())
}

// Permanent payload errors are discarded; IO/DB failures and missing installation
// rows retain the claimed file so a later visit can retry safely.
enum IngestError {
    Permanent(&'static str),
    Retry(AppError),
}
impl From<AppError> for IngestError {
    fn from(error: AppError) -> Self {
        Self::Retry(error)
    }
}
impl From<std::io::Error> for IngestError {
    fn from(error: std::io::Error) -> Self {
        Self::Retry(error.into())
    }
}
impl From<sqlx::Error> for IngestError {
    fn from(error: sqlx::Error) -> Self {
        Self::Retry(error.into())
    }
}

pub async fn ingest_project_metrics(pool: &SqlitePool, project_id: &str) -> Result<u32, AppError> {
    let _guard = INGEST_LOCK.lock().await;
    let integrations: Vec<(String, String)> = sqlx::query_as("SELECT id, metadata_directory FROM project_engine_integrations WHERE project_id = ? AND metadata_directory IS NOT NULL")
        .bind(project_id).fetch_all(pool).await?;
    let mut ingested = 0;
    for (integration_id, directory) in integrations {
        let path = PathBuf::from(directory).join(INSTALL_METRICS_FILE_NAME);
        // Claim a stable filename first. The bridge may publish the next launch's
        // metrics during our transaction; that new file must never be removed.
        let claimed = path.with_extension("json.ingesting");
        let fresh_exists = match tokio::fs::try_exists(&path).await {
            Ok(exists) => exists,
            Err(error) => {
                log_service::warn("install_metrics.read", error.to_string());
                continue;
            }
        };
        if fresh_exists {
            // Windows rename does not replace an existing target. Prefer the
            // newest published metrics over an interrupted or invalid old claim.
            match tokio::fs::remove_file(&claimed).await {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    log_service::warn("install_metrics.cleanup", error.to_string());
                    continue;
                }
            }
            if let Err(error) = tokio::fs::rename(&path, &claimed).await {
                log_service::warn(
                    "install_metrics.read",
                    format!("cannot claim metrics for integration {integration_id}: {error}"),
                );
                continue;
            }
        } else {
            match tokio::fs::try_exists(&claimed).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    log_service::warn("install_metrics.read", error.to_string());
                    continue;
                }
            }
        }
        match ingest_claimed(pool, project_id, &integration_id, &claimed).await {
            Ok(count) => {
                if let Err(error) = tokio::fs::remove_file(&claimed).await {
                    log_service::warn("install_metrics.cleanup", error.to_string());
                }
                ingested += count;
            }
            Err(IngestError::Permanent(message)) => {
                log_service::warn(
                    "install_metrics.payload",
                    format!("discarding metrics for integration {integration_id}: {message}"),
                );
                if let Err(error) = tokio::fs::remove_file(&claimed).await {
                    log_service::warn("install_metrics.cleanup", error.to_string());
                }
            }
            Err(IngestError::Retry(error)) => {
                log_service::warn(
                    "install_metrics.ingest",
                    format!("metrics for integration {integration_id}: {error}"),
                );
            }
        }
    }
    Ok(ingested)
}

async fn ingest_claimed(
    pool: &SqlitePool,
    project_id: &str,
    integration_id: &str,
    path: &Path,
) -> Result<u32, IngestError> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take(MAX_METRICS_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_METRICS_BYTES {
        return Err(IngestError::Permanent("安装指标文件过大"));
    }
    let metrics: BridgeMetrics = serde_json::from_slice(&bytes)
        .map_err(|_| IngestError::Permanent("安装指标 JSON 格式无效"))?;
    if metrics.schema_version > 1
        || metrics.project_id != project_id
        || metrics.integration_id != integration_id
        || metrics.dialogue_count.is_some_and(|count| count < 0)
    {
        return Err(IngestError::Permanent("安装指标协议或项目身份无效"));
    }
    let script = nonempty(metrics.script_version);
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let installations: Vec<ProjectVersionInstallation> = sqlx::query_as("UPDATE project_version_installations SET detected_script_version = COALESCE(?, detected_script_version), detected_dialogue_count = COALESCE(?, detected_dialogue_count), detected_dialogue_source = CASE WHEN ? IS NOT NULL THEN 'bridge' ELSE detected_dialogue_source END, metrics_detected_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND engine_integration_id = ? RETURNING *")
        .bind(&script).bind(metrics.dialogue_count).bind(metrics.dialogue_count).bind(project_id).bind(integration_id).fetch_all(&mut *transaction).await?;
    if installations.is_empty() {
        return Err(AppError::Validation("安装记录尚未建立，保留指标等待绑定".into()).into());
    }
    for installation in &installations {
        backfill_version(&mut transaction, installation).await?;
    }
    transaction.commit().await?;
    Ok(installations.len() as u32)
}

async fn installation(
    pool: &SqlitePool,
    project_id: &str,
    id: &str,
) -> Result<ProjectVersionInstallation, AppError> {
    sqlx::query_as("SELECT * FROM project_version_installations WHERE project_id = ? AND id = ?")
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::Validation("安装记录不属于当前项目或已删除".into()))
}

pub async fn scan_installation_static_metrics(
    pool: &SqlitePool,
    input: ScanInstallationMetricsInput,
) -> Result<InstallationMetricsResult, AppError> {
    installation(pool, &input.project_id, &input.installation_id).await?;
    ingest_project_metrics(pool, &input.project_id).await?;
    let old = installation(pool, &input.project_id, &input.installation_id).await?;
    if !input.force_static
        && old.detected_dialogue_source.as_deref() == Some("bridge")
        && old.detected_dialogue_count.is_some()
    {
        return Ok(result(old, StaticMetrics::default()));
    }
    let root = PathBuf::from(&old.install_directory).join("game");
    let scanned = tokio::task::spawn_blocking(move || scan_plaintext(&root))
        .await
        .map_err(|error| AppError::Validation(format!("脚本扫描中断：{error}")))??;
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let updated: ProjectVersionInstallation = sqlx::query_as("UPDATE project_version_installations SET detected_script_version = CASE WHEN detected_dialogue_source = 'bridge' AND detected_script_version IS NOT NULL THEN detected_script_version ELSE COALESCE(?, detected_script_version) END, detected_dialogue_count = CASE WHEN detected_dialogue_source = 'bridge' AND detected_dialogue_count IS NOT NULL THEN detected_dialogue_count ELSE COALESCE(?, detected_dialogue_count) END, detected_dialogue_source = CASE WHEN detected_dialogue_source = 'bridge' AND detected_dialogue_count IS NOT NULL THEN detected_dialogue_source WHEN ? IS NOT NULL THEN 'static_estimate' ELSE detected_dialogue_source END, metrics_detected_at = CASE WHEN detected_dialogue_source = 'bridge' AND detected_dialogue_count IS NOT NULL THEN metrics_detected_at ELSE strftime('%Y-%m-%dT%H:%M:%fZ', 'now') END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ? RETURNING *")
        .bind(&scanned.script).bind(scanned.count).bind(scanned.count).bind(&input.project_id).bind(&input.installation_id)
        .fetch_one(&mut *transaction).await?;
    backfill_version(&mut transaction, &updated).await?;
    transaction.commit().await?;
    Ok(result(updated, scanned))
}

fn result(
    installation: ProjectVersionInstallation,
    scanned: StaticMetrics,
) -> InstallationMetricsResult {
    let mut message = if scanned.rpa && installation.detected_dialogue_count.unwrap_or(0) == 0 {
        Some("检测到脚本已打包为 .rpa 归档，明文扫描无法统计完整对话；安装 Ren'Py 插件并启动一次游戏后即可精准采集对话块数。".to_owned())
    } else {
        None
    };
    if scanned.truncated {
        let limit = "明文扫描已达到文件数量或读取上限，结果仅为部分脚本估算。";
        message = Some(
            message
                .map(|text| format!("{text}{limit}"))
                .unwrap_or_else(|| limit.into()),
        );
    }
    InstallationMetricsResult {
        installation_id: installation.id,
        project_version_id: installation.project_version_id,
        script_version: installation.detected_script_version,
        dialogue_count: installation.detected_dialogue_count,
        dialogue_count_source: installation.detected_dialogue_source,
        rpa_archive_present: scanned.rpa,
        scanned_rpy_files: scanned.files,
        message,
    }
}

#[derive(Default)]
struct StaticMetrics {
    script: Option<String>,
    count: Option<i64>,
    rpa: bool,
    files: u32,
    truncated: bool,
}

fn scan_plaintext(root: &Path) -> Result<StaticMetrics, AppError> {
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let mut metrics = StaticMetrics::default();
    let missing = || {
        AppError::Validation(
            "未找到 Ren'Py 的 game/ 脚本目录，明文静态估算仅支持 Ren'Py 游戏安装目录".into(),
        )
    };
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(missing()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(missing()),
        Err(error) => return Err(error.into()),
    }
    let mut directories = vec![root.to_owned()];
    let mut bytes_read = 0u64;
    let mut visited = 0u32;
    let mut dialogue = 0i64;
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            visited += 1;
            if visited > 20_000 {
                metrics.truncated = true;
                break;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if kind.is_dir() {
                if !["renpy", "tl", "cache", "saves"].contains(&name.as_str()) {
                    directories.push(path);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            if extension.eq_ignore_ascii_case("rpa") {
                metrics.rpa = true;
            }
            if !extension.eq_ignore_ascii_case("rpy") || name == "00_scenevault_bridge.rpy" {
                continue;
            }
            if metrics.files >= 2000 || bytes_read >= MAX_BYTES {
                metrics.truncated = true;
                continue;
            }
            let mut bytes = Vec::new();
            let remaining = MAX_BYTES - bytes_read;
            let file = std::fs::File::open(path)?;
            if file.metadata()?.len() > remaining {
                metrics.truncated = true;
                continue;
            }
            file.take(remaining).read_to_end(&mut bytes)?;
            bytes_read += bytes.len() as u64;
            metrics.files += 1;
            let text = String::from_utf8_lossy(&bytes);
            let mut excluded_indent: Option<usize> = None;
            let mut triple_quote: Option<&str> = None;
            for raw in text.lines() {
                let line = raw.trim().trim_start_matches('\u{feff}');
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some(quote) = triple_quote {
                    if line.contains(quote) {
                        triple_quote = None;
                    }
                    continue;
                }
                if let Some(quote) = ["\"\"\"", "'''"]
                    .into_iter()
                    .find(|quote| line.contains(quote))
                {
                    if line.matches(quote).count() % 2 == 1 {
                        triple_quote = Some(quote);
                    }
                    continue;
                }
                if metrics.script.is_none() {
                    metrics.script = script_version(line);
                }
                let indent = raw.len() - raw.trim_start().len();
                if excluded_indent.is_some_and(|base| indent > base) {
                    continue;
                }
                excluded_indent = None;
                let keyword = line
                    .split(|ch: char| ch.is_whitespace() || ch == ':')
                    .next()
                    .unwrap_or("");
                if ["python", "screen", "style", "transform", "init"].contains(&keyword)
                    && line.ends_with(':')
                {
                    excluded_indent = Some(indent);
                }
                if dialogue_line(line, keyword) {
                    dialogue += 1;
                }
            }
        }
        if visited > 20_000 {
            break;
        }
    }
    metrics.count = (dialogue > 0).then_some(dialogue);
    Ok(metrics)
}

fn script_version(line: &str) -> Option<String> {
    let line = line
        .strip_prefix("define ")
        .map(str::trim_start)
        .unwrap_or(line);
    let assignment = line
        .strip_prefix("config.version")?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    quoted(assignment).and_then(|(text, _)| nonempty(Some(text)))
}

/// Parse one complete quoted string, honoring escaped quotes without executing script.
fn quoted(text: &str) -> Option<(String, &str)> {
    let quote = text.chars().next()?;
    if !['\'', '"'].contains(&quote) {
        return None;
    }
    let mut escaped = false;
    let mut value = String::new();
    for (index, ch) in text[quote.len_utf8()..].char_indices() {
        if escaped {
            value.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some((value, &text[index + 2..]));
        } else {
            value.push(ch);
        }
    }
    None
}

fn dialogue_line(line: &str, keyword: &str) -> bool {
    if line.starts_with('$')
        || [
            "python",
            "screen",
            "style",
            "transform",
            "init",
            "define",
            "default",
            "image",
            "label",
            "menu",
            "jump",
            "call",
            "return",
            "scene",
            "show",
            "hide",
            "play",
            "stop",
            "queue",
            "voice",
            "with",
            "window",
            "pause",
            "if",
            "elif",
            "else",
            "while",
            "for",
            "translate",
            "text",
            "textbutton",
            "add",
            "use",
            "on",
            "key",
        ]
        .contains(&keyword)
    {
        return false;
    }
    let Some(index) = line.find(['"', '\'']) else {
        return false;
    };
    let prefix = line[..index].trim();
    if !prefix
        .chars()
        .all(|ch| ch.is_alphanumeric() || ch.is_whitespace() || ['_', '.', '-', '@'].contains(&ch))
    {
        return false;
    }
    quoted(&line[index..]).is_some_and(|(_, tail)| {
        let tail = tail.trim_start();
        tail.is_empty()
            || tail.starts_with('#')
            || tail.starts_with("with ")
            || tail.starts_with("nointeract")
            || tail.starts_with("id ")
    })
}
