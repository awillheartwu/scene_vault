mod outbound;
pub use outbound::{sanitize_directory_name, sanitize_outbound_notes};

use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};
use tauri::AppHandle;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{credential_store_service, install_metrics_service, notes_service};
use crate::{
    error::AppError,
    models::{external_connector::*, version::ProjectVersion},
};

// Serialize connector changes through HTTP completion so late replies cannot undo a rebind.
static OPERATIONS: Mutex<()> = Mutex::const_new(());

fn validation(message: &str) -> AppError {
    AppError::Validation(message.into())
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
fn json_error() -> AppError {
    validation("连接器返回的数据不符合 protocolVersion: 1 协议")
}
fn to_value<T: serde::Serialize>(value: &T) -> Result<Value, AppError> {
    serde_json::to_value(value).map_err(|_| json_error())
}
fn from_json<T: DeserializeOwned>(value: &str) -> Result<T, AppError> {
    serde_json::from_str(value).map_err(|_| json_error())
}
fn identifier(value: &str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 255
        || value.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | ':' | '?' | '#')
        })
    {
        return Err(validation(
            "远端标识不能为空、包含路径或控制字符，且不能超过 255 字符",
        ));
    }
    Ok(value.into())
}
fn optional_identifier(value: Option<&str>) -> Result<Option<String>, AppError> {
    trimmed(value).map(|value| identifier(&value)).transpose()
}

pub fn validate_base_url(value: &str) -> Result<String, AppError> {
    let value = value.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(value)
        .map_err(|_| validation("连接器地址必须是有效的 HTTP 或 HTTPS 地址"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || value.split_once("://").is_some_and(|(_, rest)| {
            rest.split('/')
                .next()
                .is_some_and(|authority| authority.contains('@'))
        })
    {
        return Err(validation(
            "连接器地址必须含主机，且不能含账号密码、查询参数或片段",
        ));
    }
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    };
    if url.scheme() == "http" && !loopback {
        return Err(validation("远端连接器地址必须使用 HTTPS，仅本机回环地址（localhost / 127.0.0.1 / [::1]）允许使用 HTTP"));
    }
    Ok(url.as_str().trim_end_matches('/').into())
}

fn client() -> Result<Client, AppError> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| validation("无法创建连接器 HTTP 客户端"))
}

async fn profile(pool: &SqlitePool, id: &str) -> Result<ExternalConnectorProfile, AppError> {
    sqlx::query_as("SELECT * FROM external_connector_profiles WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("连接器档案不存在".into()))
}

fn token(app: Option<&AppHandle>, profile: &ExternalConnectorProfile) -> Result<String, AppError> {
    if !profile.enabled {
        return Err(validation("连接器档案已停用，请先启用"));
    }
    let value = credential_store_service::get_secret(app, &profile.credential_key)?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| validation("连接器尚未保存访问令牌"))?;
    if value.chars().any(char::is_control) {
        return Err(validation("访问令牌不能包含控制字符"));
    }
    Ok(value)
}

fn display_prefix(secret: &str) -> Option<String> {
    (secret.chars().count() > 12).then(|| secret.chars().take(4).collect())
}

pub async fn list_external_connector_profiles(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
) -> Result<Vec<ExternalConnectorProfile>, AppError> {
    let mut profiles: Vec<ExternalConnectorProfile> = sqlx::query_as(
        "SELECT * FROM external_connector_profiles ORDER BY is_default DESC, name, id",
    )
    .fetch_all(pool)
    .await?;
    for profile in &mut profiles {
        profile.has_secret = credential_store_service::has_secret(app, &profile.credential_key)?;
    }
    Ok(profiles)
}

pub async fn upsert_external_connector_profile(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: UpsertExternalConnectorProfileInput,
) -> Result<ExternalConnectorProfile, AppError> {
    let _guard = OPERATIONS.lock().await;
    let base_url = validate_base_url(&input.base_url)?;
    let name = input.name.trim();
    let environment = input.environment_label.trim();
    if name.is_empty()
        || environment.is_empty()
        || name.chars().any(char::is_control)
        || environment.chars().any(char::is_control)
    {
        return Err(validation("档案名称与环境标签不能为空或包含控制字符"));
    }
    let existing = match input.id.as_deref() {
        Some(id) => Some(profile(pool, id).await?),
        None => None,
    };
    if existing
        .as_ref()
        .is_some_and(|old| old.base_url != base_url)
    {
        return Err(validation(
            "请为不同连接器地址新建独立档案，以隔离凭据、绑定和待发快照",
        ));
    }
    let id = existing
        .as_ref()
        .map_or_else(|| Uuid::new_v4().to_string(), |old| old.id.clone());
    let key = existing.as_ref().map_or_else(
        || format!("external_connector:{}", Uuid::new_v4()),
        |old| old.credential_key.clone(),
    );
    if let Some(secret) = input.token.as_deref() {
        if secret.trim().is_empty() || secret.chars().any(char::is_control) {
            return Err(validation("访问令牌不能为空或包含控制字符"));
        }
    }
    let old_secret = if input.token.is_some() {
        credential_store_service::get_secret(app, &key)?
    } else {
        None
    };
    let prefix = input
        .token
        .as_deref()
        .map(display_prefix)
        .unwrap_or_else(|| existing.as_ref().and_then(|old| old.token_prefix.clone()));
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if input.is_default {
        sqlx::query("UPDATE external_connector_profiles SET is_default = 0, updated_at = ? WHERE is_default = 1").bind(now()).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO external_connector_profiles (id, name, environment_label, base_url, credential_key, token_prefix, enabled, is_default) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET name = excluded.name, environment_label = excluded.environment_label, token_prefix = excluded.token_prefix, enabled = excluded.enabled, is_default = excluded.is_default, last_health_status = NULL, last_health_protocol_version = NULL, last_health_message = NULL, last_health_checked_at = NULL, updated_at = ?")
        .bind(&id).bind(name).bind(environment).bind(base_url).bind(&key).bind(prefix).bind(input.enabled).bind(input.is_default).bind(now()).execute(&mut *tx).await?;
    if let Some(secret) = input.token.as_deref() {
        credential_store_service::set_secret(app, &key, secret)?;
    }
    if let Err(error) = tx.commit().await {
        if input.token.is_some() {
            match old_secret {
                Some(secret) => credential_store_service::set_secret(app, &key, &secret)?,
                None => credential_store_service::delete_secret(app, &key)?,
            }
        }
        return Err(error.into());
    }
    let mut result = profile(pool, &id).await?;
    result.has_secret = credential_store_service::has_secret(app, &key)?;
    Ok(result)
}

pub async fn delete_external_connector_profile(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    profile_id: &str,
) -> Result<(), AppError> {
    let _guard = OPERATIONS.lock().await;
    let profile = profile(pool, profile_id).await?;
    // Delete the secret first: a failed database write leaves a recoverable, token-less profile.
    credential_store_service::delete_secret(app, &profile.credential_key)?;
    sqlx::query("DELETE FROM external_connector_profiles WHERE id = ?")
        .bind(profile_id)
        .execute(pool)
        .await?;
    Ok(())
}

fn http_failure(status: Option<u16>, code: Option<&str>) -> (String, String, String) {
    let code = code.unwrap_or(if status == Some(401) {
        "INTEGRATION_TOKEN_INVALID"
    } else {
        "EXTERNAL_CONNECTOR_ERROR"
    });
    let message = if status == Some(401) {
        "访问令牌无效或已过期，请更新令牌后重试"
    } else {
        match code {
            "SV_STALE_REVISION" => "远端已有更新的修订，请核对后强制生成新修订再推送",
            "SV_REVISION_CONFLICT" => "此修订号与远端内容冲突；请明确选择强制生成新修订后重试",
            "SV_BINDING_CONFLICT" => "远端作品或版本绑定冲突，请核对推送目标与远端记录",
            "SV_AMBIGUOUS_WORK" => "远端作品匹配不唯一，请明确绑定作品后重试",
            "SV_WORK_NOT_FOUND" => {
                "远端未找到匹配作品，可调整关键词重试、核对绑定，或先以「新游草稿」推送"
            }
            _ => match status {
                Some(401) => "访问令牌无效或已过期，请更新令牌后重试",
                Some(409) => "远端数据冲突，请核对绑定与修订后重试",
                Some(429) => "连接器请求过于频繁，请稍后重试",
                Some(408) => "连接器请求超时，待发快照已保留，请原样重放",
                Some(404) => "连接器接口或目标不存在，请核对地址与绑定",
                Some(400) => "连接器拒绝请求参数，请核对协议与推送预览",
                Some(300..=399) => "连接器返回了重定向；为保护令牌未跟随，请核对连接器地址",
                Some(500..=599) => "连接器服务暂时不可用，请稍后重试",
                None => "连接器请求失败或超时，请检查网络后重试；待发快照已保留",
                _ => "连接器返回了非预期状态，请核对服务配置",
            },
        }
    };
    let state = match status {
        Some(401) => "unauthorized",
        Some(409) => "conflict",
        _ => "error",
    };
    (state.into(), code.into(), message.into())
}

async fn response_code(response: reqwest::Response, secret: &str) -> Option<String> {
    // Never surface untrusted remote messages or echoed credentials in diagnostics.
    let value = response.json::<Value>().await.ok()?;
    let code = value.get("code")?.as_str()?;
    (code.len() <= 64
        && !code.is_empty()
        && !code.contains(secret)
        && code
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_'))
    .then(|| code.to_owned())
}

pub async fn test_external_connector_profile(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    profile_id: &str,
) -> Result<ExternalConnectorHealth, AppError> {
    let _guard = OPERATIONS.lock().await;
    let profile = profile(pool, profile_id).await?;
    validate_base_url(&profile.base_url)?;
    let secret = token(app, &profile)?;
    let mut http_status = None;
    let mut protocol = None;
    let result = async {
        let response = client()?
            .get(format!("{}/integrations/sv/health", profile.base_url))
            .bearer_auth(&secret)
            .send()
            .await
            .map_err(|_| validation(&http_failure(None, None).2))?;
        http_status = Some(response.status().as_u16());
        if response.status() != StatusCode::OK {
            return Err(validation(&http_failure(http_status, None).2));
        }
        let mut health: ExternalConnectorHealth =
            response.json().await.map_err(|_| json_error())?;
        protocol = Some(health.protocol_version);
        if health.protocol_version != 1 {
            return Err(validation(
                "连接器协议版本不兼容：仅支持 protocolVersion: 1",
            ));
        }
        // Only a short, actual prefix is safe to display, even if the server echoes a token.
        health.token_prefix = health
            .token_prefix
            .filter(|prefix| {
                !prefix.is_empty()
                    && prefix.len() <= 24
                    && prefix.len() * 2 <= secret.len()
                    && prefix.len() < secret.len()
                    && secret.starts_with(prefix.as_str())
                    && prefix.bytes().all(|c| c.is_ascii_graphic())
            })
            .or_else(|| display_prefix(&secret));
        Ok(health)
    }
    .await;
    let state = if result.is_ok() {
        "ok"
    } else if http_status == Some(401) {
        "unauthorized"
    } else {
        "error"
    };
    let message = result.as_ref().err().map(ToString::to_string);
    let prefix = result
        .as_ref()
        .ok()
        .and_then(|health| health.token_prefix.as_deref());
    sqlx::query("UPDATE external_connector_profiles SET last_health_status = ?, last_health_protocol_version = ?, last_health_message = ?, last_health_checked_at = ?, token_prefix = COALESCE(?, token_prefix), updated_at = ? WHERE id = ?")
        .bind(state).bind(protocol).bind(message).bind(now()).bind(prefix).bind(now()).bind(profile_id).execute(pool).await?;
    result
}

pub async fn match_external_work(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: MatchExternalWorkInput,
) -> Result<ExternalWorkMatchResult, AppError> {
    let _guard = OPERATIONS.lock().await;
    let profile = profile(pool, &input.profile_id).await?;
    validate_base_url(&profile.base_url)?;
    let secret = token(app, &profile)?;
    let mut query = Vec::new();
    for (key, value) in [
        ("workId", input.work_id),
        ("slug", input.slug),
        ("title", input.title),
        ("versionId", input.version_id),
    ] {
        if let Some(value) = trimmed(value.as_deref()) {
            let value = if key == "title" {
                let mut warnings = Vec::new();
                sanitize_outbound_notes(&value, &mut warnings)
                    .ok_or_else(|| validation("作品标题不能为空"))?
            } else {
                identifier(&value)?
            };
            query.push((key, value));
        }
    }
    if query.is_empty() {
        return Err(validation("请至少提供作品标识、短名、标题或版本标识之一"));
    }
    let response = client()?
        .get(format!("{}/integrations/sv/works/match", profile.base_url))
        .bearer_auth(&secret)
        .query(&query)
        .send()
        .await
        .map_err(|_| validation(&http_failure(None, None).2))?;
    if response.status() != StatusCode::OK {
        let status = response.status().as_u16();
        let code = response_code(response, &secret).await;
        return Err(validation(&http_failure(Some(status), code.as_deref()).2));
    }
    let result: ExternalWorkMatchResult = response.json().await.map_err(|_| json_error())?;
    identifier(&result.work_id)?;
    // Matching is read-only. canonicalVersionId is never persisted by this action.
    Ok(result)
}

async fn require_project(
    connection: &mut SqliteConnection,
    project_id: &str,
) -> Result<String, AppError> {
    sqlx::query_scalar("SELECT name FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(connection)
        .await?
        .ok_or_else(|| AppError::NotFound("项目不存在".into()))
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
        .ok_or_else(|| validation("版本不存在或不属于当前项目"))
}

async fn binding(
    connection: &mut SqliteConnection,
    project_id: &str,
    profile_id: &str,
) -> Result<Option<ProjectExternalBinding>, AppError> {
    Ok(sqlx::query_as(
        "SELECT * FROM project_external_bindings WHERE project_id = ? AND profile_id = ?",
    )
    .bind(project_id)
    .bind(profile_id)
    .fetch_optional(connection)
    .await?)
}

async fn sync_row(
    connection: &mut SqliteConnection,
    version_id: &str,
    profile_id: &str,
) -> Result<Option<VersionExternalSync>, AppError> {
    Ok(sqlx::query_as(
        "SELECT * FROM version_external_syncs WHERE project_version_id = ? AND profile_id = ?",
    )
    .bind(version_id)
    .bind(profile_id)
    .fetch_optional(connection)
    .await?)
}

async fn ensure_sync(
    connection: &mut SqliteConnection,
    project_id: &str,
    version_id: &str,
    profile_id: &str,
) -> Result<(), AppError> {
    sqlx::query("INSERT INTO version_external_syncs (id, project_id, project_version_id, profile_id) VALUES (?, ?, ?, ?) ON CONFLICT(project_version_id, profile_id) DO NOTHING")
        .bind(Uuid::new_v4().to_string()).bind(project_id).bind(version_id).bind(profile_id).execute(connection).await?;
    Ok(())
}

fn target_locked(row: &VersionExternalSync) -> bool {
    row.last_pushed_revision.is_some()
        || row.last_adopted_revision.is_some()
        || uncertain_pending(row)
}

async fn require_editable_target(
    connection: &mut SqliteConnection,
    version_id: &str,
    profile_id: &str,
) -> Result<(), AppError> {
    if sync_row(connection, version_id, profile_id)
        .await?
        .as_ref()
        .is_some_and(target_locked)
    {
        return Err(validation(
            "该发行版已在此连接器环境发送过，目标已锁定。结果未知时请原样重放待发快照",
        ));
    }
    Ok(())
}

async fn check_version_collision(
    connection: &mut SqliteConnection,
    profile_id: &str,
    version_id: &str,
    external_version_id: Option<&str>,
) -> Result<(), AppError> {
    let Some(external_version_id) = external_version_id else {
        return Ok(());
    };
    let source: Option<(String, String)> = sqlx::query_as(
        "SELECT p.name, v.version_label FROM version_external_syncs s JOIN project_versions v ON v.id = s.project_version_id JOIN projects p ON p.id = v.project_id WHERE s.profile_id = ? AND s.project_version_id != ? AND (s.external_version_id = ? OR s.last_redirected_from_version_id = ?) LIMIT 1",
    ).bind(profile_id).bind(version_id).bind(external_version_id).bind(external_version_id).fetch_optional(connection).await?;
    if let Some((project, version)) = source {
        return Err(AppError::Conflict(format!("远端版本「{external_version_id}」已由「{project} / {version}」绑定，已阻止覆盖累计时长。同一发行版的英文包和汉化包可关联到一个本地版本的多个安装目录。")));
    }
    Ok(())
}

pub async fn set_external_version_target(
    pool: &SqlitePool,
    input: SetExternalVersionTargetInput,
) -> Result<(), AppError> {
    let _guard = OPERATIONS.lock().await;
    profile(pool, &input.profile_id).await?;
    let work_id = optional_identifier(input.external_work_id.as_deref())?;
    let work_slug = optional_identifier(input.external_work_slug.as_deref())?;
    let external_version_id = optional_identifier(input.external_version_id.as_deref())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_version(&mut tx, &input.project_id, &input.project_version_id).await?;
    require_editable_target(&mut tx, &input.project_version_id, &input.profile_id).await?;
    if work_id.is_none() && external_version_id.is_some() {
        let bound = binding(&mut tx, &input.project_id, &input.profile_id)
            .await?
            .ok_or_else(|| validation("请先选择目标作品，再指定远端版本"))?;
        if input.expected_project_default_work_id.as_deref()
            != Some(bound.external_work_id.as_str())
        {
            return Err(validation("项目默认作品已变化，请刷新后重新核对目标版本"));
        }
    }
    check_version_collision(
        &mut tx,
        &input.profile_id,
        &input.project_version_id,
        external_version_id.as_deref(),
    )
    .await?;
    ensure_sync(
        &mut tx,
        &input.project_id,
        &input.project_version_id,
        &input.profile_id,
    )
    .await?;
    sqlx::query("UPDATE version_external_syncs SET target_work_id = ?, target_work_slug = ?, target_work_title = ?, uses_version_work = ?, external_version_id = ?, last_error_code = NULL, last_error_message = NULL, updated_at = ? WHERE project_version_id = ? AND profile_id = ?")
        .bind(&work_id).bind(work_slug.filter(|_| work_id.is_some()))
        .bind(trimmed(input.external_work_title.as_deref()).filter(|_| work_id.is_some()))
        .bind(work_id.is_some()).bind(external_version_id).bind(now()).bind(&input.project_version_id).bind(&input.profile_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn get_project_external_sync_overview(
    pool: &SqlitePool,
    project_id: &str,
    profile_id: &str,
) -> Result<ProjectExternalSyncOverview, AppError> {
    profile(pool, profile_id).await?;
    let mut tx = pool.begin().await?;
    require_project(&mut tx, project_id).await?;
    let bound_work = binding(&mut tx, project_id, profile_id).await?;
    let versions = sqlx::query_as("SELECT * FROM version_external_syncs WHERE project_id = ? AND profile_id = ? ORDER BY created_at, id").bind(project_id).bind(profile_id).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(ProjectExternalSyncOverview {
        project_id: project_id.into(),
        profile_id: profile_id.into(),
        bound_work,
        versions,
    })
}

async fn clear_unsent_default_versions(
    connection: &mut SqliteConnection,
    project_id: &str,
    profile_id: &str,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE version_external_syncs
        SET external_version_id = NULL,
            target_work_id = NULL,
            target_work_slug = NULL,
            target_work_title = NULL,
            last_error_code = NULL,
            last_error_message = NULL,
            updated_at = ?
        WHERE project_id = ? AND profile_id = ?
          AND uses_version_work = 0
          AND last_pushed_revision IS NULL
          AND last_adopted_revision IS NULL
          AND pending_delivery_uncertain = 0
          AND (external_version_id IS NOT NULL OR target_work_id IS NOT NULL)
        "#,
    )
    .bind(now())
    .bind(project_id)
    .bind(profile_id)
    .execute(connection)
    .await?;
    Ok(())
}

pub async fn bind_project_external_work(
    pool: &SqlitePool,
    input: BindProjectExternalWorkInput,
) -> Result<ProjectExternalBinding, AppError> {
    let _guard = OPERATIONS.lock().await;
    profile(pool, &input.profile_id).await?;
    let work_id = identifier(&input.external_work_id)?;
    let slug = optional_identifier(input.external_work_slug.as_deref())?;
    let version_id = optional_identifier(input.external_version_id.as_deref())?;
    if input.project_version_id.is_none() && version_id.is_some() {
        return Err(validation("绑定远端版本时必须明确选择本地版本"));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut tx, &input.project_id).await?;
    if let Some(id) = input.project_version_id.as_deref() {
        require_version(&mut tx, &input.project_id, id).await?;
        require_editable_target(&mut tx, id, &input.profile_id).await?;
        if sync_row(&mut tx, id, &input.profile_id)
            .await?
            .is_some_and(|row| row.uses_version_work)
        {
            return Err(validation("该版本已单独指定作品，请在版本目标设置中修改"));
        }
    }
    let old = binding(&mut tx, &input.project_id, &input.profile_id).await?;
    if old
        .as_ref()
        .is_none_or(|old| old.external_work_id != work_id)
    {
        clear_unsent_default_versions(&mut tx, &input.project_id, &input.profile_id).await?;
    }
    let result = sqlx::query_as("INSERT INTO project_external_bindings (id, project_id, profile_id, external_work_id, external_work_slug, external_work_title, editorial_status) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(project_id, profile_id) DO UPDATE SET external_work_id = excluded.external_work_id, external_work_slug = excluded.external_work_slug, external_work_title = excluded.external_work_title, editorial_status = excluded.editorial_status, bound_at = ?, updated_at = ? RETURNING *")
        .bind(Uuid::new_v4().to_string()).bind(&input.project_id).bind(&input.profile_id).bind(work_id).bind(slug).bind(trimmed(input.external_work_title.as_deref())).bind(trimmed(input.editorial_status.as_deref())).bind(now()).bind(now()).fetch_one(&mut *tx).await?;
    if let Some(id) = input.project_version_id.as_deref() {
        check_version_collision(&mut tx, &input.profile_id, id, version_id.as_deref()).await?;
        ensure_sync(&mut tx, &input.project_id, id, &input.profile_id).await?;
        sqlx::query("UPDATE version_external_syncs SET external_version_id = ?, last_error_code = NULL, last_error_message = NULL, updated_at = ? WHERE project_version_id = ? AND profile_id = ?")
            .bind(version_id).bind(now()).bind(id).bind(&input.profile_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(result)
}

pub async fn unbind_project_external_work(
    pool: &SqlitePool,
    project_id: &str,
    profile_id: &str,
) -> Result<(), AppError> {
    let _guard = OPERATIONS.lock().await;
    profile(pool, profile_id).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_project(&mut tx, project_id).await?;
    clear_unsent_default_versions(&mut tx, project_id, profile_id).await?;
    sqlx::query("DELETE FROM project_external_bindings WHERE project_id = ? AND profile_id = ?")
        .bind(project_id)
        .bind(profile_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn version_uuid(id: &str) -> Result<String, AppError> {
    let normalized = id.to_ascii_lowercase();
    let uuid =
        Uuid::parse_str(&normalized).map_err(|_| validation("本地版本标识必须是 UUID v4"))?;
    if uuid.get_version_num() != 4
        || uuid.get_variant() != uuid::Variant::RFC4122
        || uuid.to_string() != normalized
    {
        return Err(validation("本地版本标识必须是标准 UUID v4 字符串"));
    }
    Ok(normalized)
}

fn canonical_json(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let sorted: std::collections::BTreeMap<_, _> = object.into_iter().collect();
            Value::Object(
                sorted
                    .into_iter()
                    .map(|(key, value)| (key, canonical_json(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_json).collect()),
        other => other,
    }
}

fn content_fingerprint(payload: &ExternalVersionPayload) -> Result<String, AppError> {
    let mut content = to_value(payload)?;
    let object = content.as_object_mut().ok_or_else(json_error)?;
    object.remove("svRevision");
    object.remove("pushedAt");
    let canonical = serde_json::to_vec(&canonical_json(content)).map_err(|_| json_error())?;
    Ok(format!("{:x}", Sha256::digest(canonical)))
}

struct Prepared {
    preview: ExternalVersionPushPreview,
    raw_json: String,
}

fn uncertain_pending(row: &VersionExternalSync) -> bool {
    row.pending_delivery_uncertain
}

pub(super) async fn protect_unconfirmed_version_send(
    connection: &mut SqliteConnection,
    version_id: &str,
) -> Result<(), AppError> {
    let has_uncertain_delivery: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM version_external_syncs WHERE project_version_id = ? AND pending_delivery_uncertain = 1)",
    )
    .bind(version_id)
    .fetch_one(connection)
    .await?;
    if has_uncertain_delivery {
        return Err(validation(
            "该发行版另有发送结果未确认的快照，请原样重放并核实结果后再删除",
        ));
    }
    Ok(())
}

fn must_replay(row: &VersionExternalSync) -> bool {
    // A legacy snapshot can recover a missing target if it belongs to the accepted revision.
    uncertain_pending(row)
        || (row.last_pushed_revision == Some(row.sv_revision)
            && row.target_work_id.is_none()
            && row.pending_snapshot_json.is_some())
}

// Reconcile before opening the snapshot transaction; retries use their frozen body.
async fn reconcile_push_note(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: &PushExternalVersionInput,
) -> Result<Vec<String>, AppError> {
    let sync: Option<VersionExternalSync> = sqlx::query_as(
        "SELECT * FROM version_external_syncs WHERE project_version_id = ? AND profile_id = ?",
    )
    .bind(&input.project_version_id)
    .bind(&input.profile_id)
    .fetch_optional(pool)
    .await?;
    if sync.as_ref().is_some_and(must_replay) {
        return Ok(Vec::new());
    }
    install_metrics_service::repair_incomplete_version_metrics_if_needed(
        pool,
        &input.project_id,
        Some(&input.project_version_id),
    )
    .await?;
    let version_id = match input.note_scope {
        ExternalNoteScope::None => return Ok(Vec::new()),
        ExternalNoteScope::Project => None,
        ExternalNoteScope::Version => Some(input.project_version_id.as_str()),
    };
    let fallback = "归档目录暂不可达，本次随记取自本地数据库副本";
    match notes_service::refresh_for_external_push(pool, app, &input.project_id, version_id).await {
        Ok(Some(note)) if note.status == "conflict" => Err(AppError::Conflict(
            "所选随记存在未处理的外部编辑冲突，请先在随记面板解决冲突后再预览或推送".into(),
        )),
        Ok(Some(note))
            if matches!(note.status.as_str(), "pending" | "failed")
                && note.error_message.is_some() =>
        {
            Ok(vec![fallback.into()])
        }
        Err(AppError::Io(_)) => Ok(vec![fallback.into()]),
        Err(error) => Err(error),
        _ => Ok(Vec::new()),
    }
}

fn validate_frozen_privacy(payload: &ExternalVersionPayload) -> Result<(), AppError> {
    let mut warnings = Vec::new();
    for field in [
        payload.notes.as_deref(),
        payload.version_label.as_deref(),
        payload.script_version.as_deref(),
        payload
            .create_draft_work
            .as_ref()
            .map(|work| work.title_cn.as_str()),
        payload
            .create_draft_work
            .as_ref()
            .and_then(|work| work.title_original.as_deref()),
    ]
    .into_iter()
    .flatten()
    {
        let _ = sanitize_outbound_notes(field, &mut warnings);
    }
    if let Some(directory) = payload.source_directory_name.as_deref() {
        let _ = sanitize_directory_name(Some(directory), &mut warnings);
    }
    if !warnings.is_empty() {
        return Err(validation("待重放的旧冻结快照未通过当前隐私脱敏校验，请点击「强制新修订重推」以按最新脱敏规则生成新修订"));
    }
    Ok(())
}

async fn prepare(
    connection: &mut SqliteConnection,
    input: &PushExternalVersionInput,
) -> Result<Prepared, AppError> {
    let sv_version_id = version_uuid(&input.project_version_id)?;
    let project_name = require_project(connection, &input.project_id).await?;
    let version = require_version(connection, &input.project_id, &input.project_version_id).await?;
    let bound_work = binding(connection, &input.project_id, &input.profile_id).await?;
    let sync = sync_row(connection, &input.project_version_id, &input.profile_id).await?;
    let uses_version_work = sync.as_ref().is_some_and(|row| row.uses_version_work);
    if let Some(row) = &sync {
        match row.last_error_code.as_deref() {
            Some("EXTERNAL_VERSION_COLLISION") if row.last_http_status == Some(200) => {
                return Err(AppError::Conflict(
                    row.last_error_message
                        .clone()
                        .unwrap_or_else(|| "远端已收件，但返回的远端版本已绑定到另一发行版".into()),
                ));
            }
            Some("SV_BINDING_CONFLICT") if target_locked(row) => {
                return Err(AppError::Conflict(
                    "远端报告历史目标绑定冲突。已保留原目标及修订记录，请先核实远端收件箱或已采纳记录"
                        .into(),
                ));
            }
            _ => {}
        }
    }
    if let Some(row) = sync.as_ref().filter(|row| must_replay(row)) {
        if input.force_new_revision {
            return Err(validation(
                "上次发送的目标或结果尚未确认，请先原样重放待发快照",
            ));
        }
        let raw_json = row.pending_snapshot_json.clone().ok_or_else(json_error)?;
        let frozen: ExternalVersionPayload = from_json(&raw_json)?;
        let fingerprint = content_fingerprint(&frozen)?;
        if frozen.sv_revision != row.sv_revision
            || row.pending_content_fingerprint.as_deref() != Some(fingerprint.as_str())
            || (row.target_work_id.is_some() && frozen.work_id != row.target_work_id)
            || (frozen.work_id.is_none() && frozen.create_draft_work.is_none())
        {
            return Err(validation("本地待发快照的修订号或目标不一致，已停止发送"));
        }
        validate_frozen_privacy(&frozen)?;
        if row.external_version_id != frozen.version_id {
            check_version_collision(
                connection,
                &input.profile_id,
                &input.project_version_id,
                row.external_version_id.as_deref(),
            )
            .await?;
        }
        check_version_collision(
            connection,
            &input.profile_id,
            &input.project_version_id,
            frozen.version_id.as_deref(),
        )
        .await?;
        let title = frozen
            .create_draft_work
            .as_ref()
            .map(|draft| draft.title_cn.clone())
            .or_else(|| row.target_work_title.clone())
            .or_else(|| frozen.work_id.clone())
            .ok_or_else(json_error)?;
        let warning = format!(
            "将原样重放冻结待发快照（修订 #{}），确认原目标及发送结果后才能生成新修订",
            row.sv_revision
        );
        return Ok(Prepared {
            preview: ExternalVersionPushPreview {
                sv_version_id,
                will_create_draft_work: frozen.create_draft_work.is_some(),
                payload: from_json(&raw_json)?,
                sanitization_warnings: vec![warning],
                content_fingerprint: fingerprint,
                is_replay: true,
                next_revision: row.sv_revision,
                local_version_label: version.version_label,
                target_work_title: title,
                uses_version_work,
            },
            raw_json,
        });
    }
    let mut warnings = Vec::new();
    let (work_id, work_slug, title, create_draft_work) = if let Some(row) = sync
        .as_ref()
        .filter(|row| row.uses_version_work || target_locked(row))
    {
        let id = row.target_work_id.as_deref().ok_or_else(|| {
            validation(
                "无法从历史记录确认已发送版本的原目标，已保留该版本并停止发送。请核实原收件记录",
            )
        })?;
        (
            Some(identifier(id)?),
            optional_identifier(row.target_work_slug.as_deref())?,
            row.target_work_title
                .clone()
                .unwrap_or_else(|| id.to_owned()),
            None,
        )
    } else if let Some(work) = &bound_work {
        (
            Some(identifier(&work.external_work_id)?),
            optional_identifier(work.external_work_slug.as_deref())?,
            work.external_work_title
                .clone()
                .unwrap_or_else(|| work.external_work_id.clone()),
            None,
        )
    } else if input.allow_create_draft_work {
        let title = sanitize_outbound_notes(
            input
                .draft_title_cn
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&project_name),
            &mut warnings,
        )
        .ok_or_else(|| validation("远端草稿作品标题不能为空"))?
        .trim()
        .to_owned();
        let renpy: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_engine_integrations WHERE project_id = ? AND engine = 'renpy'").bind(&input.project_id).fetch_one(&mut *connection).await?;
        let original = input
            .draft_title_original
            .as_deref()
            .and_then(|text| sanitize_outbound_notes(text, &mut warnings))
            .map(|text| text.trim().to_owned());
        (
            None,
            None,
            title.clone(),
            Some(ExternalDraftWork {
                title_cn: title,
                title_original: original,
                engine: (renpy > 0).then(|| "RENPY".into()),
            }),
        )
    } else {
        return Err(validation("当前项目尚未在此连接器环境绑定远端作品；请先匹配绑定已有作品，或勾选允许新建远端草稿作品"));
    };
    let notes: Option<String> = match input.note_scope {
        ExternalNoteScope::None => None,
        ExternalNoteScope::Version => {
            sqlx::query_scalar(
                "SELECT content FROM project_notes WHERE project_id = ? AND project_version_id = ?",
            )
            .bind(&input.project_id)
            .bind(&input.project_version_id)
            .fetch_optional(&mut *connection)
            .await?
        }
        ExternalNoteScope::Project => sqlx::query_scalar(
            "SELECT content FROM project_notes WHERE project_id = ? AND project_version_id IS NULL",
        )
        .bind(&input.project_id)
        .fetch_optional(&mut *connection)
        .await?,
    };
    let playtime: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(effective_duration_seconds), 0) FROM play_sessions WHERE project_id = ? AND project_version_id = ?").bind(&input.project_id).bind(&input.project_version_id).fetch_one(&mut *connection).await?;
    if playtime < 0 || version.dialogue_count.is_some_and(|count| count < 0) {
        return Err(validation("对话总数与有效游玩秒数不能为负数"));
    }
    let mut payload = ExternalVersionPayload {
        sv_revision: 1,
        work_id,
        work_slug,
        version_id: optional_identifier(
            sync.as_ref()
                .and_then(|row| row.external_version_id.as_deref()),
        )?,
        create_draft_work,
        version_label: outbound::label(Some(&version.version_label), &mut warnings),
        script_version: outbound::label(version.script_version.as_deref(), &mut warnings),
        dialogue_count: version.dialogue_count,
        playtime_seconds: Some(playtime),
        notes: notes
            .as_deref()
            .and_then(|text| sanitize_outbound_notes(text, &mut warnings)),
        source_directory_name: sanitize_directory_name(
            version.source_directory_name.as_deref(),
            &mut warnings,
        ),
        pushed_at: "__PUSH_TIME_UTC__".into(),
    };
    let fingerprint = content_fingerprint(&payload)?;
    let revision = sync.as_ref().map_or(0, |row| row.sv_revision);
    let exact_fingerprint_match = sync.as_ref().is_some_and(|row| {
        row.pending_snapshot_json.is_some()
            && row.last_pushed_revision == Some(row.sv_revision)
            && row.pending_content_fingerprint.as_deref() == Some(fingerprint.as_str())
            && row.sv_revision >= 1
    });
    let replay = !input.force_new_revision && exact_fingerprint_match;
    let next_revision = if replay {
        revision
    } else {
        revision
            .checked_add(1)
            .ok_or_else(|| validation("修订号已达上限"))?
    };
    payload.sv_revision = next_revision;
    let raw_json = if replay {
        sync.as_ref()
            .and_then(|row| row.pending_snapshot_json.clone())
            .ok_or_else(json_error)?
    } else {
        serde_json::to_string(&payload).map_err(|_| json_error())?
    };
    let frozen: ExternalVersionPayload = from_json(&raw_json)?;
    let frozen_fingerprint = content_fingerprint(&frozen)?;
    let expected_fingerprint = if replay {
        sync.as_ref()
            .and_then(|row| row.pending_content_fingerprint.as_deref())
            .ok_or_else(json_error)?
    } else {
        fingerprint.as_str()
    };
    if frozen.sv_revision != next_revision || frozen_fingerprint != expected_fingerprint {
        return Err(validation("本地待发快照修订号不一致，已停止发送"));
    }
    if replay {
        validate_frozen_privacy(&frozen)?;
    }
    check_version_collision(
        connection,
        &input.profile_id,
        &input.project_version_id,
        frozen.version_id.as_deref(),
    )
    .await?;
    let preview = ExternalVersionPushPreview {
        sv_version_id,
        payload: from_json(&raw_json)?,
        sanitization_warnings: warnings,
        content_fingerprint: frozen_fingerprint,
        is_replay: replay,
        next_revision,
        will_create_draft_work: frozen.create_draft_work.is_some(),
        local_version_label: version.version_label,
        target_work_title: title,
        uses_version_work,
    };
    Ok(Prepared { preview, raw_json })
}

#[cfg(test)]
#[path = "external_connector_service/tests.rs"]
mod tests;

pub async fn preview_external_version_push(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: PushExternalVersionInput,
) -> Result<ExternalVersionPushPreview, AppError> {
    let _guard = OPERATIONS.lock().await;
    profile(pool, &input.profile_id).await?;
    let warnings = reconcile_push_note(pool, app, &input).await?;
    let mut tx = pool.begin().await?;
    let mut result = prepare(&mut tx, &input).await?;
    result.preview.sanitization_warnings.extend(warnings);
    tx.commit().await?;
    Ok(result.preview)
}

async fn record_failure(
    pool: &SqlitePool,
    input: &PushExternalVersionInput,
    preview: &ExternalVersionPushPreview,
    status: Option<u16>,
    code: Option<&str>,
    message_override: Option<&str>,
) -> Result<AppError, AppError> {
    let (state, code, message) = http_failure(status, code);
    let message = message_override.unwrap_or(&message);
    // A rejection on replay cannot resolve whether an earlier attempt was received.
    let delivery_uncertain = preview.is_replay
        || !status.is_some_and(|status| (300..500).contains(&status) && status != 408);
    sqlx::query("UPDATE version_external_syncs SET pending_delivery_uncertain = ?, last_push_status = ?, last_http_status = ?, last_error_code = ?, last_error_message = ?, updated_at = ? WHERE project_version_id = ? AND profile_id = ? AND sv_revision = ?")
        .bind(delivery_uncertain).bind(&state).bind(status.map(i64::from)).bind(code).bind(message).bind(now()).bind(&input.project_version_id).bind(&input.profile_id).bind(preview.next_revision).execute(pool).await?;
    Ok(if state == "conflict" {
        AppError::Conflict(message.into())
    } else {
        validation(message)
    })
}

fn validate_push_response(
    result: &ExternalVersionPushResult,
    version_id: &str,
    revision: i64,
    expected_work_id: Option<&str>,
    expected_version_id: Option<&str>,
) -> Result<(), AppError> {
    if expected_work_id.is_some_and(|expected| result.work_id != expected) {
        return Err(json_error());
    }
    match (
        expected_version_id,
        result.redirected_from_version_id.as_deref(),
    ) {
        (Some(expected), Some(from)) => {
            if from != expected
                || !result
                    .version_history_id
                    .as_deref()
                    .is_some_and(|id| id != from)
            {
                return Err(json_error());
            }
        }
        (Some(expected), None) => {
            if result
                .version_history_id
                .as_deref()
                .is_some_and(|id| id != expected)
            {
                return Err(json_error());
            }
        }
        (None, Some(_)) => return Err(json_error()),
        (None, None) => {}
    }
    if result.sv_version_id != version_id
        || result.sv_revision != revision
        || revision < 1
        || !matches!(result.status.as_str(), "created" | "updated" | "idempotent")
        || result.adopted_revision.is_some_and(|revision| revision < 0)
    {
        return Err(json_error());
    }
    identifier(&result.work_id)?;
    optional_identifier(result.work_slug.as_deref())?;
    optional_identifier(result.version_history_id.as_deref())?;
    optional_identifier(result.redirected_from_version_id.as_deref())?;
    if result
        .version_history_id
        .as_ref()
        .is_some_and(|id| id.trim().is_empty())
    {
        return Err(json_error());
    }
    Ok(())
}

pub async fn push_external_version(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: PushExternalVersionInput,
) -> Result<ExternalVersionPushResult, AppError> {
    let _guard = OPERATIONS.lock().await;
    let profile = profile(pool, &input.profile_id).await?;
    validate_base_url(&profile.base_url)?;
    let secret = token(app, &profile)?;
    send_version(pool, app, &input, &profile.base_url, &secret).await
}

async fn send_version(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: &PushExternalVersionInput,
    base_url: &str,
    secret: &str,
) -> Result<ExternalVersionPushResult, AppError> {
    let client = client()?;
    reconcile_push_note(pool, app, input).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_version(&mut tx, &input.project_id, &input.project_version_id).await?;
    ensure_sync(
        &mut tx,
        &input.project_id,
        &input.project_version_id,
        &input.profile_id,
    )
    .await?;
    let mut prepared = prepare(&mut tx, input).await?;
    if input
        .expected_content_fingerprint
        .as_ref()
        .is_some_and(|expected| expected != &prepared.preview.content_fingerprint)
    {
        return Err(validation("推送目标或内容已变化，请重新预览后发送"));
    }
    let mut frozen: ExternalVersionPayload = from_json(&prepared.raw_json)?;
    if !prepared.preview.is_replay {
        frozen.pushed_at = now();
        prepared.raw_json = serde_json::to_string(&frozen).map_err(|_| json_error())?;
    }
    if prepared.preview.is_replay {
        sqlx::query("UPDATE version_external_syncs SET target_work_id = COALESCE(target_work_id, ?), target_work_slug = COALESCE(target_work_slug, ?), target_work_title = COALESCE(target_work_title, ?), sv_revision = ?, pending_snapshot_json = ?, pending_content_fingerprint = ?, pending_delivery_uncertain = 1, last_push_status = 'pending', last_http_status = NULL, last_error_code = NULL, last_error_message = NULL, updated_at = ? WHERE project_version_id = ? AND profile_id = ?")
            .bind(&frozen.work_id).bind(&frozen.work_slug).bind(&prepared.preview.target_work_title)
            .bind(prepared.preview.next_revision).bind(&prepared.raw_json).bind(&prepared.preview.content_fingerprint).bind(now()).bind(&input.project_version_id).bind(&input.profile_id).execute(&mut *tx).await?;
    } else {
        sqlx::query("UPDATE version_external_syncs SET target_work_id = ?, target_work_slug = ?, target_work_title = ?, sv_revision = ?, pending_snapshot_json = ?, pending_content_fingerprint = ?, pending_delivery_uncertain = 1, last_push_status = 'pending', last_http_status = NULL, last_error_code = NULL, last_error_message = NULL, updated_at = ? WHERE project_version_id = ? AND profile_id = ?")
            .bind(&frozen.work_id).bind(&frozen.work_slug).bind(&prepared.preview.target_work_title)
            .bind(prepared.preview.next_revision).bind(&prepared.raw_json).bind(&prepared.preview.content_fingerprint).bind(now()).bind(&input.project_version_id).bind(&input.profile_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let revision = prepared.preview.next_revision;
    let request = client
        .put(format!(
            "{}/integrations/sv/playthroughs/{}",
            base_url, prepared.preview.sv_version_id
        ))
        .bearer_auth(secret)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(prepared.raw_json);
    let response = match request.send().await {
        Ok(response) => response,
        Err(_) => {
            return Err(record_failure(pool, input, &prepared.preview, None, None, None).await?)
        }
    };
    let status = response.status().as_u16();
    if status != 200 {
        let code = response_code(response, secret).await;
        return Err(record_failure(
            pool,
            input,
            &prepared.preview,
            Some(status),
            code.as_deref(),
            None,
        )
        .await?);
    }
    let result: ExternalVersionPushResult = match response.json().await {
        Ok(result) => result,
        Err(_) => {
            return Err(record_failure(
                pool,
                input,
                &prepared.preview,
                Some(200),
                None,
                Some("连接器成功响应格式不符合协议；待发快照已保留，可重试"),
            )
            .await?)
        }
    };
    if validate_push_response(
        &result,
        &prepared.preview.sv_version_id,
        revision,
        frozen.work_id.as_deref(),
        frozen.version_id.as_deref(),
    )
    .is_err()
    {
        return Err(record_failure(
            pool,
            input,
            &prepared.preview,
            Some(200),
            None,
            Some("连接器响应的版本标识、修订号或字段不符合协议；待发快照已保留"),
        )
        .await?);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut collision = None;
    let mut version_history_id = result.version_history_id.as_deref();
    let mut redirected_from_version_id = result.redirected_from_version_id.as_deref();
    for remote_version_id in [&mut version_history_id, &mut redirected_from_version_id] {
        match check_version_collision(
            &mut tx,
            &input.profile_id,
            &input.project_version_id,
            *remote_version_id,
        )
        .await
        {
            Ok(()) => {}
            Err(AppError::Conflict(message)) => {
                *remote_version_id = None;
                collision.get_or_insert_with(|| format!("远端已收件。{message}"));
            }
            Err(error) => return Err(error),
        }
    }
    // Keep the accepted receipt even when the remote IDs cannot be applied locally.
    let (mapped_version_id, error_code) = if collision.is_some() {
        (None, Some("EXTERNAL_VERSION_COLLISION"))
    } else {
        (version_history_id, None)
    };
    let canonical_work_slug = trimmed(result.work_slug.as_deref());
    let updated_at = now();
    let updated = sqlx::query(
        r#"
        UPDATE version_external_syncs
        SET target_work_id = ?,
            target_work_slug = COALESCE(?, target_work_slug),
            external_version_id = COALESCE(?, external_version_id),
            last_redirected_from_version_id = COALESCE(?, last_redirected_from_version_id),
            last_pushed_revision = ?,
            last_adopted_revision = COALESCE(?, last_adopted_revision),
            last_push_status = ?,
            last_http_status = 200,
            last_pushed_at = ?,
            pending_delivery_uncertain = 0,
            last_error_code = ?,
            last_error_message = ?,
            updated_at = ?
        WHERE project_version_id = ? AND profile_id = ? AND sv_revision = ?
        "#,
    )
    .bind(&result.work_id)
    .bind(&canonical_work_slug)
    .bind(mapped_version_id)
    .bind(redirected_from_version_id)
    .bind(result.sv_revision)
    .bind(result.adopted_revision)
    .bind(&result.status)
    .bind(&updated_at)
    .bind(error_code)
    .bind(&collision)
    .bind(&updated_at)
    .bind(&input.project_version_id)
    .bind(&input.profile_id)
    .bind(revision)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(validation(
            "推送已被远端接收，本地版本记录已不存在，请核实远端收件箱",
        ));
    }
    if frozen.create_draft_work.is_some() && !prepared.preview.uses_version_work {
        sqlx::query("INSERT INTO project_external_bindings (id, project_id, profile_id, external_work_id, external_work_slug, external_work_title) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(project_id, profile_id) DO NOTHING")
            .bind(Uuid::new_v4().to_string()).bind(&input.project_id).bind(&input.profile_id).bind(&result.work_id).bind(&canonical_work_slug).bind(&prepared.preview.target_work_title).execute(&mut *tx).await?;
    }
    if let Some(work_slug) = canonical_work_slug.as_deref() {
        sqlx::query(
            r#"
            UPDATE project_external_bindings
            SET external_work_slug = ?,
                updated_at = ?
            WHERE project_id = ?
              AND profile_id = ?
              AND external_work_id = ?
              AND (external_work_slug IS NULL OR external_work_slug <> ?)
            "#,
        )
        .bind(work_slug)
        .bind(&updated_at)
        .bind(&input.project_id)
        .bind(&input.profile_id)
        .bind(&result.work_id)
        .bind(work_slug)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"
            UPDATE version_external_syncs
            SET target_work_slug = ?,
                updated_at = ?
            WHERE project_id = ?
              AND profile_id = ?
              AND target_work_id = ?
              AND project_version_id <> ?
              AND (target_work_slug IS NULL OR target_work_slug <> ?)
            "#,
        )
        .bind(work_slug)
        .bind(&updated_at)
        .bind(&input.project_id)
        .bind(&input.profile_id)
        .bind(&result.work_id)
        .bind(&input.project_version_id)
        .bind(work_slug)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if let Some(message) = collision {
        return Err(AppError::Conflict(message));
    }
    Ok(result)
}
