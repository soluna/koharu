//! Per-project translation profile, glossary, and Chinese punctuation commands.

use std::sync::Arc;

use koharu_pipeline::{
    GlossaryCandidate, GlossaryEntry, GlossaryReplacement, ProjectTranslationProfile,
};
use koharu_scene::{Change, Edit, Op, PageId, Session};
use tauri::State;

use super::{Result, scene::with_session};
use crate::app::App;

pub(crate) fn apply_ops(
    session: &mut Session,
    label: &str,
    ops: Vec<Op>,
) -> anyhow::Result<Option<(Change, usize)>> {
    if ops.is_empty() {
        return Ok(None);
    }
    let count = ops.len();
    Ok(Some((
        session.apply(Edit {
            label: label.to_owned(),
            ops,
        })?,
        count,
    )))
}

pub(crate) fn apply_glossary_edit(
    session: &mut Session,
    entries: &[GlossaryEntry],
) -> anyhow::Result<Option<(Change, usize)>> {
    let ops = koharu_pipeline::build_glossary_apply_ops(&session.project(), entries);
    apply_ops(session, "apply_glossary", ops)
}

pub(crate) fn normalize_punctuation_edit(
    session: &mut Session,
    page: Option<PageId>,
) -> anyhow::Result<Option<(Change, usize)>> {
    let cfg = koharu_pipeline::load_project_profile(session.path())?.punctuation;
    let ops = koharu_pipeline::normalize_punctuation_ops(&session.project(), page, &cfg)?;
    apply_ops(session, "normalize_punctuation", ops)
}

/// Reads the open project's sidecar translation profile (`<project>.khr.translation.json`).
#[tauri::command]
#[specta::specta]
pub async fn get_project_translation_profile(
    app: State<'_, Arc<App>>,
) -> Result<ProjectTranslationProfile> {
    Ok(with_session(app.session()?, None, move |session| {
        koharu_pipeline::load_project_profile(session.path())
    })
    .await?)
}

/// Persists the open project's sidecar translation profile atomically.
#[tauri::command]
#[specta::specta]
pub async fn save_project_translation_profile(
    app: State<'_, Arc<App>>,
    mut profile: ProjectTranslationProfile,
    known_ids: Vec<String>,
) -> Result<ProjectTranslationProfile> {
    Ok(with_session(app.session()?, None, move |session| {
        // A draft can predate an automatic glossary pass. Only the entries
        // the editor saw can have been deliberately deleted.
        for entry in koharu_pipeline::load_project_profile(session.path())?.glossary {
            if entry.language.is_some()
                && !known_ids.contains(&entry.id)
                && !profile.glossary.iter().any(|draft| {
                    draft.id == entry.id
                        || (draft.source.trim() == entry.source
                            && (draft.language.is_none() || draft.language == entry.language))
                })
            {
                profile.glossary.push(entry);
            }
        }
        koharu_pipeline::save_project_profile(session.path(), &profile)?;
        Ok(profile)
    })
    .await?)
}

/// Scans the open project's source text for proper-noun glossary candidates.
#[tauri::command]
#[specta::specta]
pub async fn discover_glossary_candidates(
    app: State<'_, Arc<App>>,
) -> Result<Vec<GlossaryCandidate>> {
    Ok(app
        .pipeline
        .discover_glossary_candidates(app.session()?)
        .await?)
}

/// Previews glossary replacements across visible, unlocked translated blocks.
#[tauri::command]
#[specta::specta]
pub async fn preview_glossary_apply(
    app: State<'_, Arc<App>>,
    entries: Vec<GlossaryEntry>,
) -> Result<Vec<GlossaryReplacement>> {
    Ok(with_session(app.session()?, None, move |session| {
        Ok(koharu_pipeline::preview_glossary_apply(
            &session.project(),
            &entries,
        ))
    })
    .await?)
}

/// Applies glossary replacements as one undoable edit step.
#[tauri::command]
#[specta::specta]
pub async fn apply_glossary(
    app: State<'_, Arc<App>>,
    entries: Vec<GlossaryEntry>,
) -> Result<usize> {
    Ok(with_session(app.session()?, None, move |session| {
        Ok(apply_glossary_edit(session, &entries)?.map_or(0, |(_, count)| count))
    })
    .await?)
}

/// Normalizes Chinese manga punctuation on one page or all pages as one
/// undoable edit step using the project profile's punctuation rules.
#[tauri::command]
#[specta::specta]
pub async fn normalize_chinese_punctuation(
    app: State<'_, Arc<App>>,
    page: Option<PageId>,
) -> Result<usize> {
    Ok(with_session(app.session()?, None, move |session| {
        Ok(normalize_punctuation_edit(session, page)?.map_or(0, |(_, count)| count))
    })
    .await?)
}
