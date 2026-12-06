use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PlaySession {
    pub id: String,
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub installation_id: Option<String>,
    pub started_at: String,
    pub started_at_known: bool,
    pub ended_at: Option<String>,
    pub checkpoint_at: String,
    pub raw_duration_seconds: i64,
    pub idle_deduction_seconds: i64,
    pub auto_idle_seconds: i64,
    pub idle_manually_edited: bool,
    pub effective_duration_seconds: i64,
    pub source: String,
    pub tracking_mode: String,
    pub status: String,
    pub root_pid: Option<i64>,
    pub executable_name: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaySessionUpdatedEvent {
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub session_id: String,
    pub status: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPlaySessionsInput {
    pub project_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
    #[serde(default)]
    pub unassigned_only: bool,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPlayHistoryInput {
    pub project_id: Option<String>,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PlayHistoryEntry {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub version_label: Option<String>,
    pub started_at: String,
    pub started_at_known: bool,
    pub effective_duration_seconds: i64,
    pub source: String,
    pub status: String,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PlayHistoryPage {
    pub entries: Vec<PlayHistoryEntry>,
    pub total: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivityInput {
    pub project_id: Option<String>,
    pub boundaries_ms: Vec<i64>,
    #[serde(default)]
    pub include_project_breakdown: bool,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivityBucket {
    pub effective_seconds: i64,
    pub estimated: bool,
    pub segments: Vec<PlayActivitySegment>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivitySegment {
    /// None groups the remaining projects into one segment.
    pub project_id: Option<String>,
    pub effective_seconds: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivityProject {
    pub project_id: String,
    pub project_name: String,
    pub effective_seconds: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivitySpan {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub version_label: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub effective_seconds: i64,
    pub status: String,
    pub estimated: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayActivity {
    pub buckets: Vec<PlayActivityBucket>,
    pub projects: Vec<PlayActivityProject>,
    pub timeline: Vec<PlayActivitySpan>,
    pub session_count: usize,
    pub unknown_count: i64,
    pub unknown_seconds: i64,
}

fn nullable_patch<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlaySessionIdleInput {
    pub project_id: String,
    pub session_id: String,
    pub idle_deduction_seconds: i64,
    #[serde(default, deserialize_with = "nullable_patch")]
    pub note: Option<Option<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateManualPlaySessionInput {
    pub project_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
    pub duration_seconds: i64,
    #[serde(default)]
    pub idle_deduction_seconds: i64,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignPlaySessionVersionInput {
    pub project_id: String,
    pub session_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopPlaySessionTrackingInput {
    pub project_id: String,
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePlaySessionInput {
    pub project_id: String,
    pub session_id: String,
}
