use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ExternalConnectorProfile {
    pub id: String,
    pub name: String,
    pub environment_label: String,
    pub base_url: String,
    #[serde(skip_serializing)]
    pub credential_key: String,
    pub token_prefix: Option<String>,
    pub enabled: bool,
    pub is_default: bool,
    pub last_health_status: Option<String>,
    pub last_health_protocol_version: Option<i64>,
    pub last_health_message: Option<String>,
    pub last_health_checked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[sqlx(skip)]
    pub has_secret: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpsertExternalConnectorProfileInput {
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_environment")]
    pub environment_label: String,
    pub base_url: String,
    pub token: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub is_default: bool,
}
fn default_environment() -> String {
    "custom".into()
}
fn default_enabled() -> bool {
    true
}

#[derive(Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExternalBinding {
    pub id: String,
    pub project_id: String,
    pub profile_id: String,
    pub external_work_id: String,
    pub external_work_slug: Option<String>,
    pub external_work_title: Option<String>,
    pub editorial_status: Option<String>,
    pub bound_at: String,
    pub updated_at: String,
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct VersionExternalSync {
    pub id: String,
    pub project_id: String,
    pub project_version_id: String,
    pub profile_id: String,
    pub target_work_id: Option<String>,
    pub target_work_slug: Option<String>,
    pub target_work_title: Option<String>,
    pub uses_version_work: bool,
    pub external_version_id: Option<String>,
    pub last_redirected_from_version_id: Option<String>,
    pub sv_revision: i64,
    pub pending_snapshot_json: Option<String>,
    pub pending_content_fingerprint: Option<String>,
    pub pending_delivery_uncertain: bool,
    pub last_pushed_revision: Option<i64>,
    pub last_adopted_revision: Option<i64>,
    pub last_push_status: Option<String>,
    pub last_http_status: Option<i64>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub last_pushed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExternalSyncOverview {
    pub project_id: String,
    pub profile_id: String,
    pub bound_work: Option<ProjectExternalBinding>,
    pub versions: Vec<VersionExternalSync>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchExternalWorkInput {
    pub profile_id: String,
    pub work_id: Option<String>,
    pub slug: Option<String>,
    pub title: Option<String>,
    pub version_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalWorkMatchResult {
    pub work_id: String,
    pub work_slug: Option<String>,
    pub title_cn: Option<String>,
    pub title_original: Option<String>,
    pub editorial_status: Option<String>,
    // Informational only: a work-only match must never select a local version binding.
    pub canonical_version_id: Option<String>,
    pub redirected_from_version_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindProjectExternalWorkInput {
    pub project_id: String,
    pub profile_id: String,
    pub external_work_id: String,
    pub external_work_slug: Option<String>,
    pub external_work_title: Option<String>,
    pub editorial_status: Option<String>,
    // A remote version requires an explicit local version; null selects work-only binding.
    pub project_version_id: Option<String>,
    pub external_version_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetExternalVersionTargetInput {
    pub project_id: String,
    pub project_version_id: String,
    pub profile_id: String,
    // Null work ID inherits the project default. Null version ID leaves it for the inbox.
    pub external_work_id: Option<String>,
    pub external_work_slug: Option<String>,
    pub external_work_title: Option<String>,
    pub external_version_id: Option<String>,
    pub expected_project_default_work_id: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalNoteScope {
    #[default]
    Version,
    Project,
    None,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushExternalVersionInput {
    pub project_id: String,
    pub project_version_id: String,
    pub profile_id: String,
    #[serde(default)]
    pub note_scope: ExternalNoteScope,
    #[serde(default)]
    pub allow_create_draft_work: bool,
    pub draft_title_cn: Option<String>,
    pub draft_title_original: Option<String>,
    #[serde(default)]
    pub force_new_revision: bool,
    pub expected_content_fingerprint: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalDraftWork {
    pub title_cn: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalVersionPayload {
    pub sv_revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_draft_work: Option<ExternalDraftWork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialogue_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playtime_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_directory_name: Option<String>,
    pub pushed_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalVersionPushPreview {
    pub sv_version_id: String,
    pub payload: serde_json::Value,
    pub sanitization_warnings: Vec<String>,
    pub content_fingerprint: String,
    pub is_replay: bool,
    pub next_revision: i64,
    pub will_create_draft_work: bool,
    pub local_version_label: String,
    pub target_work_title: String,
    pub uses_version_work: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalVersionPushResult {
    pub sv_version_id: String,
    pub work_id: String,
    pub work_slug: Option<String>,
    pub version_history_id: Option<String>,
    pub redirected_from_version_id: Option<String>,
    pub sv_revision: i64,
    pub adopted_revision: Option<i64>,
    pub status: String,
    pub created_draft_work: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalConnectorHealth {
    pub protocol_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_prefix: Option<String>,
}
