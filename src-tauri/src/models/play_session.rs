use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PlaySession {
    pub id: String,
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub installation_id: Option<String>,
    pub started_at: String,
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
