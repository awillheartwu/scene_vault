use tauri::{AppHandle, State};

use crate::{
    db::AppState,
    error::AppError,
    models::project_note::{
        GetProjectNoteInput, ListProjectNotesInput, OpenProjectNoteResult, ProjectNote,
        ResolveProjectNoteConflictInput, UpdateProjectNoteInput,
    },
    services::notes_service,
};

#[tauri::command]
pub async fn get_project_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: GetProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    notes_service::get(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn update_project_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: UpdateProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    notes_service::update_content(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn list_project_notes(
    state: State<'_, AppState>,
    input: ListProjectNotesInput,
) -> Result<Vec<ProjectNote>, AppError> {
    notes_service::list(&state.pool, input).await
}

#[tauri::command]
pub async fn refresh_project_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: GetProjectNoteInput,
) -> Result<ProjectNote, AppError> {
    notes_service::refresh_from_disk(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn resolve_project_note_conflict(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ResolveProjectNoteConflictInput,
) -> Result<ProjectNote, AppError> {
    notes_service::resolve_conflict(&state.pool, Some(&app), input).await
}

#[tauri::command]
pub async fn open_project_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: GetProjectNoteInput,
) -> Result<OpenProjectNoteResult, AppError> {
    notes_service::open_note(&state.pool, &app, input, false).await
}

#[tauri::command]
pub async fn reveal_project_note(
    app: AppHandle,
    state: State<'_, AppState>,
    input: GetProjectNoteInput,
) -> Result<OpenProjectNoteResult, AppError> {
    notes_service::open_note(&state.pool, &app, input, true).await
}
