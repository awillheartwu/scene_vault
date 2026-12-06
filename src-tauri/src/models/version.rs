use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersion {
    pub id: String,
    pub project_id: String,
    pub version_label: String,
    pub normalized_key: String,
    pub label_source: String,
    pub script_version: Option<String>,
    pub dialogue_count: Option<i64>,
    pub dialogue_count_source: Option<String>,
    pub source_directory_name: Option<String>,
    pub status: String,
    pub is_active: bool,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersionSummary {
    pub has_note_content: bool,
    pub has_unsynced_note: bool,
    pub note_remote_path: Option<String>,
    pub included_metrics_measured_count: i64,
    pub version: ProjectVersion,
    pub total_capture_count: i64,
    pub archived_capture_count: i64,
    pub person_capture_count: i64,
    pub scene_capture_count: i64,
    pub private_capture_count: i64,
    pub unclassified_capture_count: i64,
    pub unarchived_capture_count: i64,
    pub archived_bytes: i64,
    pub archived_bytes_known_count: i64,
    pub installation_count: i64,
    pub present_installation_count: i64,
    pub included_metrics_installation_count: i64,
    pub play_session_count: i64,
    pub total_raw_play_seconds: i64,
    pub total_idle_deduction_seconds: i64,
    pub total_effective_play_seconds: i64,
    pub active_play_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersionInstallation {
    pub metrics_inclusion: String,
    pub detected_script_version: Option<String>,
    pub detected_dialogue_count: Option<i64>,
    pub detected_dialogue_source: Option<String>,
    pub metrics_detected_at: Option<String>,
    pub id: String,
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub install_directory: String,
    pub directory_name: String,
    pub engine_integration_id: Option<String>,
    pub status: String,
    pub removed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersionInstallationView {
    pub detected_script_version: Option<String>,
    pub detected_dialogue_count: Option<i64>,
    pub detected_dialogue_source: Option<String>,
    pub metrics_detected_at: Option<String>,
    pub installation: ProjectVersionInstallation,
    pub directory_exists: bool,
    pub engine: Option<String>,
    pub engine_version: Option<String>,
    pub bridge_version: Option<String>,
    pub version_label: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersionOverview {
    pub total_raw_play_seconds: i64,
    pub total_idle_deduction_seconds: i64,
    pub total_effective_play_seconds: i64,
    pub unassigned_play_session_count: i64,
    pub unassigned_effective_play_seconds: i64,
    pub active_play_session_id: Option<String>,
    pub project_id: String,
    pub active_version_id: Option<String>,
    pub total_version_count: i64,
    pub total_archived_capture_count: i64,
    pub total_archived_bytes: i64,
    pub unassigned_capture_count: i64,
    pub unassigned_archived_capture_count: i64,
    pub unassigned_archived_bytes: i64,
    pub versions: Vec<ProjectVersionSummary>,
    pub installations: Vec<ProjectVersionInstallationView>,
    pub dialogue_total_version_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct BlockingCaptureSummary {
    pub id: String,
    pub source_path: String,
    pub status: String,
    pub classification: String,
    pub destination_file_state: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationRemovalPreflight {
    pub installation_id: String,
    pub install_directory: String,
    pub can_remove_safely: bool,
    pub archive_destination_nested: bool,
    pub blocking_reasons: Vec<String>,
    pub warnings: Vec<String>,
    pub unregistered_screenshot_count: u32,
    pub unregistered_screenshot_samples: Vec<String>,
    pub unarchived_capture_items: Vec<BlockingCaptureSummary>,
    pub in_progress_capture_items: Vec<BlockingCaptureSummary>,
    pub archived_capture_count: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveInstallationResult {
    pub installation: ProjectVersionInstallation,
    pub bridge_uninstalled: bool,
    pub removed_bridge_files: Vec<String>,
    pub kept_bridge_files: Vec<String>,
    pub removed_source_directories: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVersionOverviewInput {
    pub project_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectVersionInput {
    pub project_id: String,
    pub version_label: String,
    pub label_source: Option<String>,
    pub script_version: Option<String>,
    pub dialogue_count: Option<i64>,
    pub dialogue_count_source: Option<String>,
    pub source_directory_name: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub set_active: bool,
    #[serde(default)]
    pub replace_dialogue_total_version_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProjectDialogueTotalInput {
    pub project_id: String,
    pub version_ids: Option<Vec<String>>,
}

// Missing fields retain their values; explicit JSON null clears nullable fields.
fn nullable_patch<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectVersionInput {
    pub project_id: String,
    pub version_id: String,
    pub version_label: Option<String>,
    #[serde(default, deserialize_with = "nullable_patch")]
    pub script_version: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch")]
    pub dialogue_count: Option<Option<i64>>,
    #[serde(default, deserialize_with = "nullable_patch")]
    pub dialogue_count_source: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch")]
    pub source_directory_name: Option<Option<String>>,
    pub status: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetActiveProjectVersionInput {
    pub project_id: String,
    pub version_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteProjectVersionInput {
    #[serde(default)]
    pub confirm_discard_unsynced_note: bool,
    #[serde(default)]
    pub confirm_dialogue_total_change: bool,
    pub project_id: String,
    pub version_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindVersionInstallationInput {
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub engine_integration_id: Option<String>,
    pub install_directory: Option<String>,
    #[serde(default)]
    pub add_capture_source: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetInstallationMetricsInclusionInput {
    pub project_id: String,
    pub project_version_id: String,
    /// "exclusive" | "set" | "include_all"
    pub mode: String,
    #[serde(default)]
    pub installation_id: Option<String>,
    /// Required when mode == "set": "auto" | "included" | "excluded"
    #[serde(default)]
    pub inclusion: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightRemoveInstallationInput {
    pub project_id: String,
    pub installation_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveInstallationInput {
    pub project_id: String,
    pub installation_id: String,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub uninstall_bridge: bool,
    #[serde(default = "default_true")]
    pub remove_capture_source: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignCapturesVersionInput {
    pub project_id: String,
    pub project_version_id: Option<String>,
    pub capture_item_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignUnassignedCapturesInput {
    pub project_id: String,
    pub project_version_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestVersionLabelInput {
    #[serde(default)]
    pub directory_name: Option<String>,
    #[serde(default)]
    pub script_version: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionLabelSuggestion {
    pub suggested_label: Option<String>,
    pub label_source: Option<String>,
    pub confidence: String,
    pub conflict: bool,
    pub directory_candidate: Option<String>,
    pub script_candidate: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInstallationMetricsInput {
    pub project_id: String,
    pub installation_id: String,
    #[serde(default)]
    pub force_static: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationMetricsResult {
    pub installation_id: String,
    pub project_version_id: Option<String>,
    pub script_version: Option<String>,
    pub dialogue_count: Option<i64>,
    pub dialogue_count_source: Option<String>,
    pub rpa_archive_present: bool,
    pub scanned_rpy_files: u32,
    pub message: Option<String>,
}
