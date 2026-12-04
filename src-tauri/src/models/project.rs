use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub cover_asset_id: Option<String>,
    /// Capture the user picked as the project cover, if any. Home shows it
    /// instead of the default first capture until cleared.
    pub cover_capture_item_id: Option<String>,
    /// Last capture source directory used for this project, if any.
    pub last_source_directory: Option<String>,
    /// Last capture destination (archive) directory used for this project, if any.
    pub last_destination_directory: Option<String>,
    /// Archive directory of the project; captures are archived here.
    pub destination_directory: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Project-level data needed by the home project library. Keeping this as a
/// single aggregate avoids one history/session query per project in Vue.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOverviewSummary {
    pub project_id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: String,
    pub source_count: i64,
    pub destination_configured: bool,
    pub session_count: i64,
    pub active_session_count: i64,
    pub capture_count: i64,
    pub awaiting_count: i64,
    pub processing_count: i64,
    pub completed_count: i64,
    pub failed_count: i64,
    /// Sum of the recorded source sizes of the listed captures. Private
    /// captures stay out of the totals, exactly like the counts above.
    /// Home displays the independent ProjectArchiveUsage directory snapshot.
    pub total_bytes: i64,
    /// Engine badge for the project home (currently only `renpy`).
    pub engine: Option<String>,
    /// Distinct engine versions of this project's installations, joined by
    /// commas; falls back to the python-major equivalent (7/8) when the exact
    /// version could not be read.
    pub engine_versions: Option<String>,
    /// Active release version label of this project, if one is marked active.
    pub active_version_label: Option<String>,
    /// All recorded effective playtime, including sessions without a release version.
    pub total_effective_play_seconds: Option<i64>,
    /// Local connector and remote work labels for the Home badge tooltip.
    pub external_binding_summary: Option<String>,
    /// Effective archive output size after inheritance from the global default.
    pub archive_output_size: String,
    /// Effective archive output format after inheritance.
    pub archive_output_format: String,
    /// Effective archive JPEG quality after inheritance.
    pub archive_output_quality: i64,
    pub last_activity_at: String,
    pub latest_capture_item_id: Option<String>,
    pub default_cover_capture_item_id: Option<String>,
    pub cover_capture_item_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectArchiveUsageState {
    Ready,
    Unconfigured,
    Unavailable,
    Missing,
    Partial,
    Error,
}

/// One read-only scan of the current archive directory, independent of capture
/// records. Main images include private captures; bytes also include avatars.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectArchiveUsage {
    pub project_id: String,
    pub state: ProjectArchiveUsageState,
    pub main_image_count: Option<u64>,
    pub avatar_image_count: Option<u64>,
    pub total_bytes: Option<u64>,
    pub scanned_at: String,
    pub message: Option<String>,
}

/// One source directory in a project's authoritative capture list.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSourceDirectory {
    pub id: String,
    pub project_id: String,
    pub directory: String,
    pub enabled: i64,
    pub created_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddProjectSourceDirectoryInput {
    pub project_id: String,
    pub directory: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveProjectSourceDirectoryInput {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProjectSourceDirectoryEnabledInput {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProjectDestinationInput {
    pub project_id: String,
    pub directory: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProjectCoverInput {
    pub project_id: String,
    /// NULL or empty clears the custom cover and falls back to the latest
    /// capture. Otherwise the capture must belong to the project.
    pub capture_item_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameProjectInput {
    pub project_id: String,
    pub name: String,
}

/// What deleting a project will remove. Shown to the user for confirmation;
/// on-disk source and archive files are never touched.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeletionPreview {
    pub capture_count: i64,
    pub character_count: i64,
    pub session_count: i64,
    pub has_active_session: bool,
    pub note_count: i64,
    pub collection_count: i64,
    pub orphan_asset_count: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectInput {
    pub name: String,
    pub description: Option<String>,
    pub cover_asset_id: Option<String>,
}
