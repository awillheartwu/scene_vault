use tauri::{AppHandle, State};

use crate::{
    db::AppState, error::AppError, models::play_session::*, services::play_session_service,
};

#[tauri::command]
pub async fn list_play_sessions(
    state: State<'_, AppState>,
    input: ListPlaySessionsInput,
) -> Result<Vec<PlaySession>, AppError> {
    play_session_service::list_sessions(&state.pool, input).await
}

#[tauri::command]
pub async fn list_play_history(
    state: State<'_, AppState>,
    input: ListPlayHistoryInput,
) -> Result<PlayHistoryPage, AppError> {
    play_session_service::list_history(&state.pool, input).await
}

#[tauri::command]
pub async fn get_play_activity(
    state: State<'_, AppState>,
    input: PlayActivityInput,
) -> Result<PlayActivity, AppError> {
    play_session_service::get_activity(&state.pool, input).await
}

#[tauri::command]
pub async fn update_play_session_idle(
    app: AppHandle,
    state: State<'_, AppState>,
    input: UpdatePlaySessionIdleInput,
) -> Result<PlaySession, AppError> {
    play_session_service::update_idle(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn create_manual_play_session(
    app: AppHandle,
    state: State<'_, AppState>,
    input: CreateManualPlaySessionInput,
) -> Result<PlaySession, AppError> {
    play_session_service::create_manual(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn assign_play_session_version(
    app: AppHandle,
    state: State<'_, AppState>,
    input: AssignPlaySessionVersionInput,
) -> Result<PlaySession, AppError> {
    play_session_service::assign_version(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn stop_play_session_tracking(
    app: AppHandle,
    state: State<'_, AppState>,
    input: StopPlaySessionTrackingInput,
) -> Result<PlaySession, AppError> {
    play_session_service::stop_tracking(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn delete_play_session(
    app: AppHandle,
    state: State<'_, AppState>,
    input: DeletePlaySessionInput,
) -> Result<(), AppError> {
    play_session_service::delete_session(&state.pool, Some(&app), input).await
}
