use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectNote {
    pub id: String,
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub destination_directory: Option<String>,
    pub remote_path: Option<String>,
    pub content: String,
    pub content_revision: i64,
    pub status: String,
    pub attempt_count: i64,
    pub next_retry_at: Option<String>,
    pub last_synced_content: Option<String>,
    pub conflict_backup_path: Option<String>,
    pub error_message: Option<String>,
    pub synced_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetProjectNoteInput {
    pub project_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectNoteInput {
    pub project_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
    pub content: String,
    #[serde(default)]
    pub expected_revision: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenProjectNoteResult {
    pub opened: bool,
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListProjectNotesInput {
    pub project_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveProjectNoteConflictInput {
    pub project_id: String,
    #[serde(default)]
    pub project_version_id: Option<String>,
    pub strategy: String,
}
