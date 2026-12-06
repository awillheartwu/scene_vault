use tauri::{AppHandle, State};

use crate::{
    db::AppState, error::AppError, models::external_connector::*,
    services::external_connector_service,
};

#[tauri::command]
pub async fn list_external_connector_profiles(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ExternalConnectorProfile>, AppError> {
    external_connector_service::list_external_connector_profiles(&state.pool, Some(&app)).await
}

#[tauri::command]
pub async fn upsert_external_connector_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    input: UpsertExternalConnectorProfileInput,
) -> Result<ExternalConnectorProfile, AppError> {
    external_connector_service::upsert_external_connector_profile(&state.pool, Some(&app), input)
        .await
}

#[tauri::command]
pub async fn delete_external_connector_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), AppError> {
    external_connector_service::delete_external_connector_profile(
        &state.pool,
        Some(&app),
        &profile_id,
    )
    .await
}

#[tauri::command]
pub async fn test_external_connector_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ExternalConnectorHealth, AppError> {
    external_connector_service::test_external_connector_profile(
        &state.pool,
        Some(&app),
        &profile_id,
    )
    .await
}

#[tauri::command]
pub async fn get_project_external_sync_overview(
    state: State<'_, AppState>,
    project_id: String,
    profile_id: String,
) -> Result<ProjectExternalSyncOverview, AppError> {
    external_connector_service::get_project_external_sync_overview(
        &state.pool,
        &project_id,
        &profile_id,
    )
    .await
}

#[tauri::command]
pub async fn match_external_work(
    app: AppHandle,
    state: State<'_, AppState>,
    input: MatchExternalWorkInput,
) -> Result<ExternalWorkMatchResult, AppError> {
    external_connector_service::match_external_work(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn bind_project_external_work(
    state: State<'_, AppState>,
    input: BindProjectExternalWorkInput,
) -> Result<ProjectExternalBinding, AppError> {
    external_connector_service::bind_project_external_work(&state.pool, input).await
}

#[tauri::command]
pub async fn unbind_project_external_work(
    state: State<'_, AppState>,
    project_id: String,
    profile_id: String,
) -> Result<(), AppError> {
    external_connector_service::unbind_project_external_work(&state.pool, &project_id, &profile_id)
        .await
}

#[tauri::command]
pub async fn preview_external_version_push(
    app: AppHandle,
    state: State<'_, AppState>,
    input: PushExternalVersionInput,
) -> Result<ExternalVersionPushPreview, AppError> {
    external_connector_service::preview_external_version_push(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn set_external_version_target(
    state: State<'_, AppState>,
    input: SetExternalVersionTargetInput,
) -> Result<(), AppError> {
    external_connector_service::set_external_version_target(&state.pool, input).await
}

#[tauri::command]
pub async fn push_external_version(
    app: AppHandle,
    state: State<'_, AppState>,
    input: PushExternalVersionInput,
) -> Result<ExternalVersionPushResult, AppError> {
    external_connector_service::push_external_version(&state.pool, Some(&app), input).await
}
