//! Per-project translation profile, glossary, and Chinese punctuation commands.

use std::sync::Arc;

use koharu_pipeline::{
    GlossaryCandidate, GlossaryEntry, GlossaryReplacement, ProjectTranslationProfile,
};
use koharu_scene::{Edit, PageId};
use tauri::State;

use super::Result;
use crate::app::App;

/// Reads the open project's sidecar translation profile (`<project>.khr.translation.json`).
#[tauri::command]
#[specta::specta]
pub async fn get_project_translation_profile(
    app: State<'_, Arc<App>>,
) -> Result<ProjectTranslationProfile> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || {
        let path = app.session()?.lock().path().to_path_buf();
        koharu_pipeline::load_project_profile(&path)
    })
    .await??)
}

/// Persists the open project's sidecar translation profile atomically.
#[tauri::command]
#[specta::specta]
pub async fn save_project_translation_profile(
    app: State<'_, Arc<App>>,
    profile: ProjectTranslationProfile,
) -> Result<ProjectTranslationProfile> {
    let app = Arc::clone(&app);
    Ok(
        tokio::task::spawn_blocking(move || -> anyhow::Result<ProjectTranslationProfile> {
            let path = app.session()?.lock().path().to_path_buf();
            koharu_pipeline::save_project_profile(&path, &profile)?;
            Ok(profile)
        })
        .await??,
    )
}

/// Scans the open project's source text for proper-noun glossary candidates.
#[tauri::command]
#[specta::specta]
pub async fn discover_glossary_candidates(
    app: State<'_, Arc<App>>,
) -> Result<Vec<GlossaryCandidate>> {
    let app = Arc::clone(&app);
    Ok(
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<GlossaryCandidate>> {
            let (project, path) = {
                let session = app.session()?;
                let guard = session.lock();
                (guard.project(), guard.path().to_path_buf())
            };
            let existing = koharu_pipeline::load_project_profile(&path)
                .unwrap_or_default()
                .glossary;
            Ok(koharu_pipeline::discover_glossary_candidates(
                &project, &existing,
            ))
        })
        .await??,
    )
}

/// Previews glossary replacements across visible, unlocked translated blocks.
#[tauri::command]
#[specta::specta]
pub async fn preview_glossary_apply(
    app: State<'_, Arc<App>>,
    entries: Vec<GlossaryEntry>,
) -> Result<Vec<GlossaryReplacement>> {
    let app = Arc::clone(&app);
    Ok(
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<GlossaryReplacement>> {
            let project = app.session()?.lock().project();
            Ok(koharu_pipeline::preview_glossary_apply(&project, &entries))
        })
        .await??,
    )
}

/// Applies glossary replacements as one undoable edit step.
#[tauri::command]
#[specta::specta]
pub async fn apply_glossary(
    app: State<'_, Arc<App>>,
    entries: Vec<GlossaryEntry>,
) -> Result<usize> {
    let app = Arc::clone(&app);
    Ok(
        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let project = app.session()?.lock().project();
            let ops = koharu_pipeline::build_glossary_apply_ops(&project, &entries);
            let count = ops.len();
            if !ops.is_empty() {
                app.edit(Edit {
                    label: "apply_glossary".to_owned(),
                    ops,
                })?;
            }
            Ok(count)
        })
        .await??,
    )
}

/// Normalizes Chinese manga punctuation on one page or all pages as one
/// undoable edit step using the project profile's punctuation rules.
#[tauri::command]
#[specta::specta]
pub async fn normalize_chinese_punctuation(
    app: State<'_, Arc<App>>,
    page: Option<PageId>,
) -> Result<usize> {
    let app = Arc::clone(&app);
    Ok(
        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let (project, path) = {
                let session = app.session()?;
                let guard = session.lock();
                (guard.project(), guard.path().to_path_buf())
            };
            let cfg = koharu_pipeline::load_project_profile(&path)?.punctuation;
            let ops = koharu_pipeline::normalize_punctuation_ops(&project, page, &cfg)?;
            let count = ops.len();
            if !ops.is_empty() {
                app.edit(Edit {
                    label: "normalize_punctuation".to_owned(),
                    ops,
                })?;
            }
            Ok(count)
        })
        .await??,
    )
}
