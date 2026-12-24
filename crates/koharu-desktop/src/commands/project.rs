//! The projects folder and the open project.

use std::sync::Arc;

use tauri::State;

use super::Result;
use crate::app::App;

#[tauri::command]
#[specta::specta]
pub fn list_projects(app: State<'_, Arc<App>>) -> Result<Vec<String>> {
    Ok(app.library.list()?)
}

/// Creates a project and opens it.
#[tauri::command]
#[specta::specta]
pub async fn create(app: State<'_, Arc<App>>, name: String) -> Result<()> {
    let app = Arc::clone(&app);
    tokio::task::spawn_blocking(move || app.lifecycle(None)?.open(&name, true)).await??;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn open(app: State<'_, Arc<App>>, name: String) -> Result<()> {
    let app = Arc::clone(&app);
    tokio::task::spawn_blocking(move || app.lifecycle(None)?.open(&name, false)).await??;
    Ok(())
}

/// Deletes a project, closing it first if it's the open one.
#[tauri::command]
#[specta::specta]
pub async fn delete_project(app: State<'_, Arc<App>>, name: String) -> Result<()> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || app.lifecycle(None)?.delete(&name)).await??)
}

#[tauri::command]
#[specta::specta]
pub async fn close(app: State<'_, Arc<App>>) -> Result<()> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || anyhow::Ok(app.lifecycle(None)?.close())).await??)
}

/// The open project's name, for an interface that loaded after it opened.
#[tauri::command]
#[specta::specta]
pub fn get_open_project(app: State<'_, Arc<App>>) -> Option<String> {
    app.project
        .lock()
        .as_ref()
        .map(|project| project.name.clone())
}
