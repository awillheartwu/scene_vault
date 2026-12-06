use tauri::{AppHandle, State};

use crate::{db::AppState, error::AppError, models::version::*, services::project_version_service};

#[tauri::command]
pub async fn get_project_version_overview(
    state: State<'_, AppState>,
    input: ProjectVersionOverviewInput,
) -> Result<ProjectVersionOverview, AppError> {
    project_version_service::get_overview(&state.pool, &input.project_id).await
}

#[tauri::command]
pub async fn create_project_version(
    state: State<'_, AppState>,
    input: CreateProjectVersionInput,
) -> Result<ProjectVersion, AppError> {
    project_version_service::create_version(&state.pool, input).await
}

#[tauri::command]
pub async fn set_project_dialogue_total(
    state: State<'_, AppState>,
    input: SetProjectDialogueTotalInput,
) -> Result<(), AppError> {
    project_version_service::set_dialogue_total(&state.pool, input).await
}

#[tauri::command]
pub async fn update_project_version(
    state: State<'_, AppState>,
    input: UpdateProjectVersionInput,
) -> Result<ProjectVersion, AppError> {
    project_version_service::update_version(&state.pool, input).await
}

#[tauri::command]
pub async fn set_active_project_version(
    state: State<'_, AppState>,
    input: SetActiveProjectVersionInput,
) -> Result<(), AppError> {
    project_version_service::set_active_version(&state.pool, input).await
}

#[tauri::command]
pub async fn delete_project_version(
    state: State<'_, AppState>,
    input: DeleteProjectVersionInput,
) -> Result<(), AppError> {
    project_version_service::delete_version(&state.pool, input).await
}

#[tauri::command]
pub async fn bind_project_version_installation(
    state: State<'_, AppState>,
    input: BindVersionInstallationInput,
) -> Result<ProjectVersionInstallation, AppError> {
    project_version_service::bind_installation(&state.pool, input).await
}

#[tauri::command]
pub async fn set_version_installation_metrics_inclusion(
    state: State<'_, AppState>,
    input: SetInstallationMetricsInclusionInput,
) -> Result<ProjectVersion, AppError> {
    project_version_service::set_installation_metrics_inclusion(&state.pool, input).await
}

#[tauri::command]
pub async fn preflight_remove_project_version_installation(
    state: State<'_, AppState>,
    input: PreflightRemoveInstallationInput,
) -> Result<InstallationRemovalPreflight, AppError> {
    project_version_service::preflight_remove_installation(
        &state.pool,
        &input.project_id,
        &input.installation_id,
    )
    .await
}

#[tauri::command]
pub async fn remove_project_version_installation(
    app: AppHandle,
    state: State<'_, AppState>,
    input: RemoveInstallationInput,
) -> Result<RemoveInstallationResult, AppError> {
    project_version_service::remove_installation(&state.pool, &app, input).await
}

#[tauri::command]
pub async fn assign_captures_version(
    state: State<'_, AppState>,
    input: AssignCapturesVersionInput,
) -> Result<u64, AppError> {
    project_version_service::assign_captures_version(&state.pool, input).await
}

#[tauri::command]
pub fn suggest_project_version_label(input: SuggestVersionLabelInput) -> VersionLabelSuggestion {
    crate::services::version_label::suggest_version_label(
        input.directory_name.as_deref(),
        input.script_version.as_deref(),
    )
}

#[tauri::command]
pub async fn assign_unassigned_captures_version(
    state: State<'_, AppState>,
    input: AssignUnassignedCapturesInput,
) -> Result<u64, AppError> {
    project_version_service::assign_unassigned_captures(&state.pool, input).await
}

#[tauri::command]
pub async fn scan_installation_static_metrics(
    state: State<'_, AppState>,
    input: ScanInstallationMetricsInput,
) -> Result<InstallationMetricsResult, AppError> {
    crate::services::install_metrics_service::scan_installation_static_metrics(&state.pool, input)
        .await
}
