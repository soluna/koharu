//! The open project through the scene's own protocol: the reads and edits the
//! agent and MCP make, and the History panel's steps. Each edit is one undo
//! step, labelled by a key the interface translates.

use std::sync::Arc;

use koharu_scene::{Answer, Change, Edit, Query, Revision, Session};
use parking_lot::Mutex;
use tauri::State;

use super::Result;
use crate::app::App;

/// Bind the command to its starting session. The revision check, plan, edit
/// and response must all describe the same state, including on a no-op.
pub(crate) async fn with_session<T: Send + 'static>(
    session: Arc<Mutex<Session>>,
    expected: Option<Revision>,
    command: impl FnOnce(&mut Session) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(move || {
        let mut session = session.lock();
        session.check_revision(expected.as_ref())?;
        command(&mut session)
    })
    .await?
}

#[tauri::command]
#[specta::specta]
pub async fn query(app: State<'_, Arc<App>>, query: Query) -> Result<Answer> {
    Ok(with_session(app.session()?, None, move |session| {
        Ok(session.query(query)?)
    })
    .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn edit(app: State<'_, Arc<App>>, edit: Edit) -> Result<Change> {
    Ok(with_session(app.session()?, None, move |session| {
        tracing::info!(label = %edit.label, ops = edit.ops.len(), "edit");
        Ok(session.apply(edit)?)
    })
    .await?)
}

/// Shows the page as `edit` would leave it, without making it, while its
/// value is still being chosen; or as it is without one.
#[tauri::command]
#[specta::specta]
pub async fn preview(app: State<'_, Arc<App>>, edit: Option<Edit>) -> Result<()> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || app.preview(edit)).await??)
}

#[tauri::command]
#[specta::specta]
pub async fn undo(app: State<'_, Arc<App>>) -> Result<()> {
    Ok(with_session(app.session()?, None, move |session| {
        session.undo()?;
        Ok(())
    })
    .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn redo(app: State<'_, Arc<App>>) -> Result<()> {
    Ok(with_session(app.session()?, None, move |session| {
        session.redo()?;
        Ok(())
    })
    .await?)
}

/// Goes to the project as it was after `step` steps, as a click in
/// Photoshop's History panel does; 0 is the project as it opened.
#[tauri::command]
#[specta::specta]
pub async fn go_to(app: State<'_, Arc<App>>, step: usize) -> Result<()> {
    Ok(with_session(app.session()?, None, move |session| {
        session.go_to(step)?;
        Ok(())
    })
    .await?)
}
