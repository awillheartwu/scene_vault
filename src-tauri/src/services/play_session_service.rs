use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, Utc};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{error::AppError, models::play_session::*};

use super::{install_metrics_service, log_service, project_version_service};

#[path = "play_session_process.rs"]
mod process;

#[path = "play_session_activity.rs"]
mod activity;
pub use activity::get_activity;

const AUTO_IDLE_THRESHOLD_SECS: u64 = 300;

static TRACKERS: OnceLock<Mutex<HashMap<String, watch::Sender<bool>>>> = OnceLock::new();

fn trackers() -> &'static Mutex<HashMap<String, watch::Sender<bool>>> {
    TRACKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn timestamp(now: DateTime<Utc>) -> String {
    now.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn emit(app: Option<&AppHandle>, session: &PlaySession) {
    if let Some(app) = app {
        if let Err(error) = app.emit(
            "play-sessions:updated",
            PlaySessionUpdatedEvent {
                project_id: session.project_id.clone(),
                project_version_id: session.project_version_id.clone(),
                session_id: session.id.clone(),
                status: session.status.clone(),
            },
        ) {
            log_service::warn("play_session.event", error.to_string());
        }
    }
}

async fn get(pool: &SqlitePool, project_id: &str, id: &str) -> Result<PlaySession, AppError> {
    sqlx::query_as("SELECT * FROM play_sessions WHERE project_id = ? AND id = ?")
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("游玩会话不属于当前项目或已删除".into()))
}

pub async fn recover_interrupted(pool: &SqlitePool) -> Result<u64, AppError> {
    Ok(sqlx::query("UPDATE play_sessions SET status = 'recovered', ended_at = checkpoint_at, effective_duration_seconds = MAX(0, raw_duration_seconds - idle_deduction_seconds), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE status = 'running'")
        .execute(pool).await?.rows_affected())
}

pub async fn list_sessions(
    pool: &SqlitePool,
    input: ListPlaySessionsInput,
) -> Result<Vec<PlaySession>, AppError> {
    Ok(sqlx::query_as("SELECT * FROM play_sessions WHERE project_id = ? AND (? = 0 OR project_version_id IS NULL) AND (? IS NULL OR project_version_id = ?) ORDER BY started_at DESC, created_at DESC LIMIT ?")
        .bind(input.project_id).bind(input.unassigned_only).bind(&input.project_version_id).bind(&input.project_version_id)
        .bind(input.limit.unwrap_or(200).clamp(1, 500)).fetch_all(pool).await?)
}

pub async fn list_history(
    pool: &SqlitePool,
    input: ListPlayHistoryInput,
) -> Result<PlayHistoryPage, AppError> {
    let mut snapshot = pool.begin().await?;
    let total = sqlx::query_scalar(
        "SELECT COUNT(*) FROM play_sessions WHERE (?1 IS NULL OR project_id = ?1)",
    )
    .bind(&input.project_id)
    .fetch_one(&mut *snapshot)
    .await?;
    let entries = sqlx::query_as(
        r#"
        SELECT session.id, session.project_id, project.name AS project_name,
               version.version_label, session.started_at, session.started_at_known,
               session.effective_duration_seconds, session.source, session.status, session.note
        FROM play_sessions session
        JOIN projects project ON project.id = session.project_id
        LEFT JOIN project_versions version ON version.id = session.project_version_id
            AND version.project_id = session.project_id
        WHERE (?1 IS NULL OR session.project_id = ?1)
        ORDER BY session.started_at_known DESC,
                 CASE WHEN session.started_at_known = 1 THEN session.started_at ELSE session.created_at END DESC,
                 session.created_at DESC, session.id DESC
        LIMIT ?2 OFFSET ?3
        "#,
    )
    .bind(&input.project_id)
    .bind(input.limit.clamp(1, 200))
    .bind(input.offset.max(0))
    .fetch_all(&mut *snapshot)
    .await?;
    snapshot.commit().await?;
    Ok(PlayHistoryPage { entries, total })
}

pub async fn update_idle(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: UpdatePlaySessionIdleInput,
) -> Result<PlaySession, AppError> {
    get(pool, &input.project_id, &input.session_id).await?;
    // Validate and update in one statement: checkpoints can advance concurrently.
    let row: PlaySession = sqlx::query_as("UPDATE play_sessions SET idle_manually_edited = 1, idle_deduction_seconds = ?, effective_duration_seconds = raw_duration_seconds - ?, note = CASE WHEN ? THEN ? ELSE note END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ? AND ? BETWEEN 0 AND raw_duration_seconds RETURNING *")
        .bind(input.idle_deduction_seconds).bind(input.idle_deduction_seconds).bind(input.note.is_some()).bind(input.note.flatten())
        .bind(input.project_id).bind(input.session_id).bind(input.idle_deduction_seconds)
        .fetch_optional(pool).await?.ok_or_else(|| AppError::Validation("挂机扣减秒数必须在 0 与原始游玩秒数之间".into()))?;
    emit(app, &row);
    Ok(row)
}

pub async fn create_manual(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: CreateManualPlaySessionInput,
) -> Result<PlaySession, AppError> {
    if !(1..=86_400 * 365).contains(&input.duration_seconds) {
        return Err(AppError::Validation(
            "游玩时长必须大于 0 且不超过一年".into(),
        ));
    }
    if !(0..=input.duration_seconds).contains(&input.idle_deduction_seconds) {
        return Err(AppError::Validation(
            "挂机扣减秒数必须在 0 与原始游玩秒数之间".into(),
        ));
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?)")
        .bind(&input.project_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("project".into()));
    }
    if let Some(id) = input.project_version_id.as_deref() {
        project_version_service::session_version(pool, &input.project_id, Some(id)).await?;
    }
    let duration = chrono::Duration::seconds(input.duration_seconds);
    let started_at_known = input.started_at.is_some();
    let started = match input.started_at {
        Some(value) => DateTime::parse_from_rfc3339(value.trim())
            .map_err(|_| AppError::Validation("开始时间必须是有效的 RFC 3339 时间".into()))?
            .with_timezone(&Utc),
        None => Utc::now() - duration,
    };
    let ended = started
        .checked_add_signed(duration)
        .ok_or_else(|| AppError::Validation("游玩时间超出有效范围".into()))?;
    let row = sqlx::query_as("INSERT INTO play_sessions (id, project_id, project_version_id, started_at, ended_at, checkpoint_at, raw_duration_seconds, idle_deduction_seconds, effective_duration_seconds, source, tracking_mode, status, idle_manually_edited, note, started_at_known) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'manual', 'manual', 'completed', 1, ?, ?) RETURNING *")
        .bind(Uuid::new_v4().to_string()).bind(input.project_id).bind(input.project_version_id)
        .bind(timestamp(started)).bind(timestamp(ended)).bind(timestamp(ended))
        .bind(input.duration_seconds).bind(input.idle_deduction_seconds).bind(input.duration_seconds - input.idle_deduction_seconds)
        .bind(input.note).bind(started_at_known).fetch_one(pool).await?;
    emit(app, &row);
    Ok(row)
}

pub async fn assign_version(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: AssignPlaySessionVersionInput,
) -> Result<PlaySession, AppError> {
    if let Some(id) = input.project_version_id.as_deref() {
        project_version_service::session_version(pool, &input.project_id, Some(id)).await?;
    }
    let row = sqlx::query_as("UPDATE play_sessions SET project_version_id = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE project_id = ? AND id = ? RETURNING *")
        .bind(input.project_version_id).bind(&input.project_id).bind(&input.session_id)
        .fetch_optional(pool).await?.ok_or_else(|| AppError::NotFound("游玩会话".into()))?;
    emit(app, &row);
    Ok(row)
}

async fn checkpoint(
    pool: &SqlitePool,
    id: &str,
    raw: i64,
    auto_idle: i64,
    completed: bool,
) -> Result<Option<PlaySession>, AppError> {
    // Preserve persisted time and adopt automatic idle only until a manual edit.
    let now = timestamp(Utc::now());
    let auto_idle_clamped = auto_idle.clamp(0, raw.max(0));
    Ok(sqlx::query_as("UPDATE play_sessions
        SET raw_duration_seconds = MAX(raw_duration_seconds, ?1),
            auto_idle_seconds = MIN(MAX(raw_duration_seconds, ?1), MAX(auto_idle_seconds, ?2)),
            idle_deduction_seconds = CASE
                WHEN idle_manually_edited = 0 THEN MIN(MAX(raw_duration_seconds, ?1), MAX(auto_idle_seconds, ?2))
                ELSE MIN(idle_deduction_seconds, MAX(raw_duration_seconds, ?1))
            END,
            effective_duration_seconds = MAX(
                0,
                MAX(raw_duration_seconds, ?1) - CASE
                    WHEN idle_manually_edited = 0 THEN MIN(MAX(raw_duration_seconds, ?1), MAX(auto_idle_seconds, ?2))
                    ELSE MIN(idle_deduction_seconds, MAX(raw_duration_seconds, ?1))
                END
            ),
            checkpoint_at = ?3,
            ended_at = CASE WHEN ?4 THEN ?3 ELSE ended_at END,
            status = CASE WHEN ?4 THEN 'completed' ELSE status END,
            updated_at = ?3
        WHERE id = ?5 AND status = 'running' RETURNING *")
        .bind(raw).bind(auto_idle_clamped).bind(&now).bind(completed)
        .bind(id).fetch_optional(pool).await?)
}

async fn ingest_at_end(pool: &SqlitePool, project_id: &str) {
    if let Err(error) = install_metrics_service::ingest_project_metrics(pool, project_id).await {
        log_service::warn("play_session.metrics", error.to_string());
    }
}

pub async fn stop_tracking(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: StopPlaySessionTrackingInput,
) -> Result<PlaySession, AppError> {
    let old = get(pool, &input.project_id, &input.session_id).await?;
    let sender = trackers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&input.session_id)
        .cloned();
    if let Some(sender) = sender {
        let _ = sender.send(true);
        // The receiver is dropped only after final persistence and metrics ingestion.
        if tokio::time::timeout(Duration::from_secs(10), sender.closed())
            .await
            .is_err()
        {
            return Err(AppError::Validation(
                "已发送停止追踪信号，但终态落盘超时，后台仍在重试，请稍后刷新查看".into(),
            ));
        }
    }
    if let Some(row) = checkpoint(
        pool,
        &old.id,
        old.raw_duration_seconds,
        old.auto_idle_seconds,
        true,
    )
    .await?
    {
        ingest_at_end(pool, &row.project_id).await;
    }
    let row = get(pool, &input.project_id, &input.session_id).await?;
    emit(app, &row);
    Ok(row)
}

pub async fn delete_session(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    input: DeletePlaySessionInput,
) -> Result<(), AppError> {
    let row = get(pool, &input.project_id, &input.session_id).await?;
    if row.status == "running" {
        return Err(AppError::Validation(
            "当前游玩会话正在计时中，请先停止追踪后再删除".into(),
        ));
    }
    sqlx::query(
        "DELETE FROM play_sessions WHERE project_id = ? AND id = ? AND status != 'running'",
    )
    .bind(&input.project_id)
    .bind(&input.session_id)
    .execute(pool)
    .await?;
    emit(app, &row);
    Ok(())
}

pub async fn spawn_and_track(
    pool: &SqlitePool,
    app: Option<&AppHandle>,
    project_id: &str,
    version_id: Option<&str>,
    installation_id: Option<&str>,
    executable: &Path,
    engine_root: &Path,
) -> Result<PlaySession, AppError> {
    let mut process = process::TrackedGame::spawn(executable, engine_root)?;
    let now = Utc::now();
    let started_mono = Instant::now();
    let row: PlaySession = sqlx::query_as("INSERT INTO play_sessions (id, project_id, project_version_id, installation_id, started_at, checkpoint_at, root_pid, executable_name, tracking_mode) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *")
        .bind(Uuid::new_v4().to_string()).bind(project_id).bind(version_id).bind(installation_id)
        .bind(timestamp(now)).bind(timestamp(now)).bind(i64::from(process.pid()))
        .bind(executable.file_name().map(|name| name.to_string_lossy().into_owned())).bind(process.mode())
        .fetch_one(pool).await?;
    let (sender, mut stop) = watch::channel(false);
    trackers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(row.id.clone(), sender);
    emit(app, &row);
    let pool = pool.clone();
    let app = app.cloned();
    let session_id = row.id.clone();
    let project_id = row.project_id.clone();
    tauri::async_runtime::spawn(async move {
        let mut last_mono = started_mono;
        let mut last_wall = now;
        let mut last_checkpoint = started_mono;
        let mut elapsed = Duration::ZERO;
        let mut inactive_streak = Duration::ZERO;
        let mut in_idle = false;
        let mut auto_idle = Duration::ZERO;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
                _ = stop.changed() => {},
            }
            let stopped = *stop.borrow();
            let alive = if stopped {
                false
            } else {
                match process.is_alive() {
                    Ok(alive) => alive,
                    Err(error) => {
                        log_service::warn("play_session.liveness", error.to_string());
                        true // An OS query failure is not proof that the game exited.
                    }
                }
            };
            let now_mono = Instant::now();
            let now_wall = Utc::now();
            let step = now_mono.saturating_duration_since(last_mono);
            let mono_delta = step.as_secs() as i64;
            let wall_delta = (now_wall - last_wall).num_seconds().max(0);
            if wall_delta - mono_delta > 60 || mono_delta > 120 {
                elapsed += Duration::from_secs(step.as_secs().min(5));
                // A sleep gap is unknown activity: do not bridge idle streaks across it.
                inactive_streak = Duration::ZERO;
                in_idle = false;
                log_service::record_event(crate::models::diagnostics::LogRecord {
                    level: crate::models::diagnostics::LogLevel::Warn,
                    module: "play_session".into(),
                    event: Some("play_session.sleep_jump_clamped".into()),
                    message: format!("clamped sleep gap: wall={wall_delta}s mono={mono_delta}s"),
                    ..Default::default()
                });
            } else {
                elapsed += step;
                if let Some(sample) = process.sample_activity() {
                    if sample.system_idle_ms < 5_000 && sample.game_in_foreground {
                        inactive_streak = Duration::ZERO;
                        in_idle = false;
                    } else {
                        inactive_streak += step;
                        if !in_idle
                            && inactive_streak >= Duration::from_secs(AUTO_IDLE_THRESHOLD_SECS)
                        {
                            in_idle = true;
                            auto_idle = (auto_idle + inactive_streak).min(elapsed);
                        } else if in_idle {
                            auto_idle = (auto_idle + step).min(elapsed);
                        }
                    }
                } else {
                    // Failed/unsupported sampling must never imply inactivity.
                    inactive_streak = Duration::ZERO;
                    in_idle = false;
                }
            }
            last_mono = now_mono;
            last_wall = now_wall;
            if !alive {
                // Freeze the final elapsed value while retrying persistence.
                // A transient busy/IO error must not leave an orphan running row.
                let mut failures = 0usize;
                while !pool.is_closed() {
                    match checkpoint(
                        &pool,
                        &session_id,
                        elapsed.as_secs() as i64,
                        auto_idle.as_secs() as i64,
                        true,
                    )
                    .await
                    {
                        Ok(updated) => {
                            ingest_at_end(&pool, &project_id).await;
                            if let Some(updated) = updated {
                                emit(app.as_ref(), &updated);
                            }
                            break;
                        }
                        Err(error) => {
                            log_service::warn("play_session.finalize", error.to_string());
                            failures = failures.saturating_add(1);
                            if failures == 8 {
                                log_service::error("play_session.finalize", "final persistence still failing; retaining frozen checkpoint and retrying");
                            }
                            let delay = [2, 4, 8, 15, 30][(failures - 1).min(4)];
                            tokio::time::sleep(Duration::from_secs(delay)).await;
                        }
                    }
                }
                break;
            }
            if now_mono.duration_since(last_checkpoint) >= Duration::from_secs(15) {
                match checkpoint(
                    &pool,
                    &session_id,
                    elapsed.as_secs() as i64,
                    auto_idle.as_secs() as i64,
                    false,
                )
                .await
                {
                    Ok(Some(updated)) => emit(app.as_ref(), &updated),
                    Ok(None) => break,
                    Err(error) => log_service::warn("play_session.checkpoint", error.to_string()),
                }
                last_checkpoint = now_mono;
            }
        }
        trackers()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&session_id);
        drop(stop);
    });
    Ok(row)
}
