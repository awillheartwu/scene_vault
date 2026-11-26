use tauri::{Manager, State};

use crate::{
    db::AppState,
    error::AppError,
    models::{
        diagnostics::{LogLevel, LogRecord},
        engine::{
            CapturePolicyView, ProjectIdInput, SetArchiveOutputSizeInput,
            SetProjectCapturePolicyInput,
        },
        project::{
            AddProjectSourceDirectoryInput, CreateProjectInput, Project, ProjectArchiveUsage,
            ProjectDeletionPreview, ProjectOverviewSummary, ProjectSourceDirectory,
            RemoveProjectSourceDirectoryInput, RenameProjectInput, SetProjectCoverInput,
            SetProjectDestinationInput, SetProjectSourceDirectoryEnabledInput,
        },
    },
    services::{
        archive_output_settings_service, log_service, project_archive_usage_service,
        project_cover_service, project_service,
    },
};

#[tauri::command]
pub async fn list_project_archive_usage(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    request_id: String,
    on_progress: tauri::ipc::Channel<ProjectArchiveUsage>,
) -> Result<Vec<ProjectArchiveUsage>, AppError> {
    project_archive_usage_service::list(&state.pool, window.label(), &request_id, |usage| {
        // A closed page no longer needs progress; the final result remains the
        // fallback for callers that do not consume individual updates.
        let _ = on_progress.send(usage);
    })
    .await
}

#[tauri::command]
pub fn cancel_project_archive_usage(
    window: tauri::WebviewWindow,
    request_id: String,
) -> Result<(), AppError> {
    project_archive_usage_service::cancel(window.label(), &request_id)
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    input: CreateProjectInput,
) -> Result<Project, AppError> {
    let project = project_service::create(&state.pool, input).await?;
    project_event("created", &project.id);
    Ok(project)
}

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, AppError> {
    project_service::list(&state.pool).await
}

#[tauri::command]
pub async fn rename_project(
    state: State<'_, AppState>,
    input: RenameProjectInput,
) -> Result<Project, AppError> {
    let project = project_service::rename(&state.pool, input).await?;
    project_event("renamed", &project.id);
    Ok(project)
}

#[tauri::command]
pub async fn preview_project_deletion(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectDeletionPreview, AppError> {
    project_service::preview_deletion(&state.pool, &project_id).await
}

#[tauri::command]
pub async fn delete_project(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectDeletionPreview, AppError> {
    let project_id = project_id.trim();
    let _guard = project_cover_service::lock(project_id).await;
    let result = project_service::delete_project(&state.pool, project_id).await?;
    match app.path().app_data_dir() {
        Ok(root) => project_cover_service::remove_cover(&root, project_id),
        Err(error) => log_service::warn(
            "project.cover",
            format!("cannot remove cover for {project_id}: {error}"),
        ),
    }
    project_event("deleted", project_id);
    Ok(result)
}

#[tauri::command]
pub async fn list_project_overviews(
    state: State<'_, AppState>,
) -> Result<Vec<ProjectOverviewSummary>, AppError> {
    project_service::list_overviews(&state.pool).await
}

#[tauri::command]
pub async fn list_project_source_directories(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectSourceDirectory>, AppError> {
    project_service::list_source_directories(&state.pool, &project_id).await
}

#[tauri::command]
pub async fn add_project_source_directory(
    state: State<'_, AppState>,
    input: AddProjectSourceDirectoryInput,
) -> Result<ProjectSourceDirectory, AppError> {
    let directory = project_service::add_source_directory(&state.pool, input).await?;
    project_event("source_directory_added", &directory.project_id);
    Ok(directory)
}

#[tauri::command]
pub async fn remove_project_source_directory(
    state: State<'_, AppState>,
    input: RemoveProjectSourceDirectoryInput,
) -> Result<(), AppError> {
    let operation_id = input.id.clone();
    project_service::remove_source_directory(&state.pool, input).await?;
    operation_event("source_directory_removed", &operation_id);
    Ok(())
}

#[tauri::command]
pub async fn set_project_source_directory_enabled(
    state: State<'_, AppState>,
    input: SetProjectSourceDirectoryEnabledInput,
) -> Result<ProjectSourceDirectory, AppError> {
    let directory = project_service::set_source_directory_enabled(&state.pool, input).await?;
    project_event("source_directory_updated", &directory.project_id);
    Ok(directory)
}

#[tauri::command]
pub async fn set_project_destination_directory(
    state: State<'_, AppState>,
    input: SetProjectDestinationInput,
) -> Result<Project, AppError> {
    let project = project_service::set_destination_directory(&state.pool, input).await?;
    project_event("destination_updated", &project.id);
    Ok(project)
}

#[tauri::command]
pub async fn set_project_cover(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    input: SetProjectCoverInput,
) -> Result<Project, AppError> {
    let app_data_root = app.path().app_data_dir();
    let project = {
        let _guard = project_cover_service::lock(input.project_id.trim()).await;
        let project = project_service::set_cover(&state.pool, input).await?;
        if let (None, Ok(root)) = (&project.cover_capture_item_id, &app_data_root) {
            project_cover_service::remove_cover(root, &project.id);
        }
        project
    };
    let cover_result = match (app_data_root, project.cover_capture_item_id.as_deref()) {
        (Ok(root), Some(id)) => {
            project_cover_service::refresh_cover(&state.pool, &root, &project.id, id).await
        }
        (Ok(_), None) => Ok(()),
        (Err(error), _) => Err(error.into()),
    };
    if let Err(error) = cover_result {
        log_service::record_event(LogRecord {
            level: LogLevel::Warn,
            module: "project.cover".to_owned(),
            event: Some("update_failed".to_owned()),
            project_id: Some(project.id.clone()),
            capture_item_id: project.cover_capture_item_id.clone(),
            message: format!("cannot update persisted cover: {error}"),
            ..Default::default()
        });
    }
    project_event("cover_updated", &project.id);
    Ok(project)
}

#[tauri::command]
pub async fn read_project_cover(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<tauri::ipc::Response, AppError> {
    let root = app.path().app_data_dir()?;
    let bytes =
        project_cover_service::read_or_ensure_cover(&state.pool, &root, &project_id).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn get_project_capture_policy(
    state: State<'_, AppState>,
    input: ProjectIdInput,
) -> Result<CapturePolicyView, AppError> {
    archive_output_settings_service::project_policy_view(&state.pool, input.project_id.trim()).await
}

#[tauri::command]
pub async fn set_project_archive_output_size(
    state: State<'_, AppState>,
    input: SetArchiveOutputSizeInput,
) -> Result<CapturePolicyView, AppError> {
    let project_id = input.project_id.trim().to_owned();
    let view = archive_output_settings_service::set_project_size(
        &state.pool,
        &project_id,
        &input.archive_output_size,
    )
    .await?;
    project_event("archive_output_size_updated", &project_id);
    Ok(view)
}

/// Saves size, format and quality for one project in a single call.
#[tauri::command]
pub async fn set_project_capture_policy(
    state: State<'_, AppState>,
    input: SetProjectCapturePolicyInput,
) -> Result<CapturePolicyView, AppError> {
    let project_id = input.project_id.trim().to_owned();
    let view =
        archive_output_settings_service::set_project_capture_policy(&state.pool, input).await?;
    project_event("archive_output_size_updated", &project_id);
    Ok(view)
}

fn project_event(event: &str, project_id: &str) {
    log_service::record_event(LogRecord {
        level: LogLevel::Info,
        module: "project.state".to_owned(),
        message: event.replace('_', " "),
        event: Some(event.to_owned()),
        project_id: Some(project_id.to_owned()),
        outcome: Some("succeeded".to_owned()),
        ..Default::default()
    });
}

fn operation_event(event: &str, operation_id: &str) {
    log_service::record_event(LogRecord {
        level: LogLevel::Info,
        module: "project.state".to_owned(),
        message: event.replace('_', " "),
        event: Some(event.to_owned()),
        operation_id: Some(operation_id.to_owned()),
        outcome: Some("succeeded".to_owned()),
        ..Default::default()
    });
}
