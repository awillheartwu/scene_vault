use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::{
    error::AppError,
    models::play_session::{
        PlayActivity, PlayActivityBucket, PlayActivityInput, PlayActivityProject,
        PlayActivitySegment, PlayActivitySpan,
    },
};

use super::timestamp;

const STACKED_PROJECT_LIMIT: usize = 5;

#[derive(sqlx::FromRow)]
struct SessionInterval {
    id: String,
    project_id: String,
    project_name: String,
    version_label: Option<String>,
    started_at: String,
    end_at: String,
    effective_duration_seconds: i64,
    status: String,
}

pub async fn get_activity(
    pool: &SqlitePool,
    input: PlayActivityInput,
) -> Result<PlayActivity, AppError> {
    let boundaries = input.boundaries_ms;
    let invalid_range = || AppError::Validation("无效的游玩统计时间范围".into());
    if !(2..=32).contains(&boundaries.len()) || boundaries.windows(2).any(|p| p[0] >= p[1]) {
        return Err(invalid_range());
    }
    let from_ms = boundaries[0];
    let until_ms = boundaries[boundaries.len() - 1];
    let from = DateTime::<Utc>::from_timestamp_millis(from_ms).ok_or_else(invalid_range)?;
    let until = DateTime::<Utc>::from_timestamp_millis(until_ms).ok_or_else(invalid_range)?;
    if (until - from).num_days() > 367 {
        return Err(invalid_range());
    }

    let mut snapshot = pool.begin().await?;
    let intervals: Vec<SessionInterval> = sqlx::query_as(
        r#"
        SELECT session.id, session.project_id, project.name AS project_name,
               version.version_label, session.started_at,
               COALESCE(session.ended_at, session.checkpoint_at) AS end_at,
               session.effective_duration_seconds, session.status
        FROM play_sessions session
        JOIN projects project ON project.id = session.project_id
        LEFT JOIN project_versions version ON version.id = session.project_version_id
            AND version.project_id = session.project_id
        WHERE session.started_at_known = 1
            AND (?1 IS NULL OR session.project_id = ?1)
            AND julianday(session.started_at) < julianday(?2)
            AND (julianday(COALESCE(session.ended_at, session.checkpoint_at)) > julianday(?3)
                 OR julianday(session.started_at) >= julianday(?3))
        ORDER BY session.started_at, session.id
        "#,
    )
    .bind(&input.project_id)
    .bind(timestamp(until))
    .bind(timestamp(from))
    .fetch_all(&mut *snapshot)
    .await?;
    let (unknown_count, unknown_seconds) = sqlx::query_as(
        r#"
        SELECT COUNT(*), COALESCE(SUM(effective_duration_seconds), 0)
        FROM play_sessions
        WHERE started_at_known = 0 AND (?1 IS NULL OR project_id = ?1)
        "#,
    )
    .bind(&input.project_id)
    .fetch_one(&mut *snapshot)
    .await?;
    snapshot.commit().await?;

    let mut activity = PlayActivity {
        buckets: boundaries
            .windows(2)
            .map(|_| PlayActivityBucket::default())
            .collect(),
        projects: Vec::new(),
        timeline: Vec::new(),
        session_count: 0,
        unknown_count,
        unknown_seconds,
    };
    let mut projects = HashMap::new();
    let mut bucket_projects = Vec::new();
    if input.include_project_breakdown {
        bucket_projects.resize_with(activity.buckets.len(), HashMap::<String, i64>::new);
    }
    for interval in intervals {
        let (Ok(start), Ok(end)) = (
            DateTime::parse_from_rfc3339(&interval.started_at),
            DateTime::parse_from_rfc3339(&interval.end_at),
        ) else {
            continue;
        };
        let start_ms = start.timestamp_millis();
        // A new session can have only its starting checkpoint. Keep it visible
        // as a marker, even before the first second of playtime is recorded.
        let end_ms = end.timestamp_millis().max(start_ms + 1);
        if end_ms <= from_ms || start_ms >= until_ms {
            continue;
        }
        activity.session_count += 1;
        let cumulative_seconds = |at_ms: i64| {
            let elapsed = i128::from(at_ms.clamp(start_ms, end_ms) - start_ms);
            let span = i128::from(end_ms - start_ms);
            // Subtract cumulative rounded amounts so adjacent periods add up
            // to the stored effective duration without rounding each slice twice.
            ((i128::from(interval.effective_duration_seconds) * elapsed + span / 2) / span) as i64
        };
        for (index, (bucket, limits)) in activity
            .buckets
            .iter_mut()
            .zip(boundaries.windows(2))
            .enumerate()
        {
            if limits[0] < end_ms && limits[1] > start_ms {
                let seconds = cumulative_seconds(limits[1]) - cumulative_seconds(limits[0]);
                bucket.effective_seconds += seconds;
                bucket.estimated |= limits[0] > start_ms || limits[1] < end_ms;
                if let Some(by_project) = bucket_projects.get_mut(index).filter(|_| seconds > 0) {
                    *by_project.entry(interval.project_id.clone()).or_default() += seconds;
                }
            }
        }
        let effective_seconds = cumulative_seconds(until_ms) - cumulative_seconds(from_ms);
        projects
            .entry(interval.project_id.clone())
            .or_insert_with(|| PlayActivityProject {
                project_id: interval.project_id.clone(),
                project_name: interval.project_name.clone(),
                effective_seconds: 0,
            })
            .effective_seconds += effective_seconds;
        if activity.buckets.len() == 1 {
            activity.timeline.push(PlayActivitySpan {
                id: interval.id,
                project_id: interval.project_id,
                project_name: interval.project_name,
                version_label: interval.version_label,
                start_ms,
                end_ms: end.timestamp_millis().max(start_ms),
                effective_seconds,
                status: interval.status,
                estimated: from_ms > start_ms || until_ms < end_ms,
            });
        }
    }
    activity.projects = projects.into_values().collect();
    activity.projects.sort_by(|a, b| {
        b.effective_seconds
            .cmp(&a.effective_seconds)
            .then_with(|| a.project_name.cmp(&b.project_name))
            .then_with(|| a.project_id.cmp(&b.project_id))
    });
    for (bucket, by_project) in activity.buckets.iter_mut().zip(bucket_projects) {
        let mut other_seconds = bucket.effective_seconds;
        for project in activity.projects.iter().take(STACKED_PROJECT_LIMIT) {
            if let Some(&seconds) = by_project.get(&project.project_id) {
                bucket.segments.push(PlayActivitySegment {
                    project_id: Some(project.project_id.clone()),
                    effective_seconds: seconds,
                });
                other_seconds -= seconds;
            }
        }
        if other_seconds > 0 {
            bucket.segments.push(PlayActivitySegment {
                project_id: None,
                effective_seconds: other_seconds,
            });
        }
    }
    Ok(activity)
}
