//! The pipeline's runs on the open project.

use std::{collections::BTreeSet, sync::Arc};

use koharu_pipeline::{Area, Event, Inpainter, Onto, PipelineConfig, RunId, Stage, Target};
use koharu_scene::{PageId, Session};
use tauri::State;

use super::Result;
use crate::app::App;

pub(crate) fn relayout_edit(
    session: &mut Session,
    page: PageId,
) -> anyhow::Result<Option<(koharu_scene::Change, usize)>> {
    let default_target = koharu_config::get::<PipelineConfig>()?.translator.target;
    let ops = koharu_pipeline::relayout_page(&session.project(), page, None, &default_target)?;
    super::translation::apply_ops(session, "relayout_page", ops)
}

/// Runs `stages` on `target`; each run's events go out as `pipeline`.
#[tauri::command]
#[specta::specta]
pub fn run_pipeline(app: State<'_, Arc<App>>, target: Target, stages: Vec<Stage>) -> Result<RunId> {
    Ok(app.process(target, stages.into_iter().collect(), None)?)
}

/// Fills the area the marquee, the lasso, and the magic wand marked with
/// `model` after `prompt`, or the inpainter's own prompt when there's none, as
/// Photoshop's Generative Fill does with the model its bar shows; `None` while
/// no area is marked. The model is this run's only, in the settings' place.
#[tauri::command]
#[specta::specta]
pub async fn fill(
    app: State<'_, Arc<App>>,
    prompt: Option<String>,
    model: Inpainter,
) -> Result<Option<RunId>> {
    tracing::info!(prompted = prompt.is_some(), %model, "fill");
    let Some((page, rect, pixels)) = app.screen.area().await.ok().flatten() else {
        return Ok(None);
    };
    let mut config = koharu_config::get::<PipelineConfig>()?;
    config.inpainter.model = model;
    let target = Target::Area {
        page,
        area: Area { rect, pixels },
        prompt,
        onto: Onto::New,
    };
    Ok(Some(app.process(
        target,
        BTreeSet::from([Stage::Inpaint]),
        Some(config),
    )?))
}

/// Stops every run, running and queued; what they finished stays.
#[tauri::command]
#[specta::specta]
pub fn stop_pipeline(app: State<'_, Arc<App>>) {
    app.pipeline.stop();
}

/// Unloads every model the pipeline loaded once the GPU's current call ends,
/// freeing its memory as Photoshop's Edit → Purge frees memory; each loads
/// again when a stage next needs it.
#[tauri::command]
#[specta::specta]
pub fn unload(app: State<'_, Arc<App>>) {
    tracing::info!("unload");
    app.pipeline.unload();
}

/// The open project's history for an interface that loaded late.
#[tauri::command]
#[specta::specta]
pub fn get_pipeline_events(app: State<'_, Arc<App>>) -> Vec<Event> {
    let Ok(session) = app.session() else {
        return Vec::new();
    };
    let project = session.lock().id();
    app.pipeline.told(project)
}

/// Re-runs placement on every writable, visible translated block of `page`
/// using the current renderer preferences as one undoable step.
#[tauri::command]
#[specta::specta]
pub async fn relayout_page(app: State<'_, Arc<App>>, page: PageId) -> Result<usize> {
    Ok(
        super::scene::with_session(app.session()?, None, move |session| {
            Ok(relayout_edit(session, page)?.map_or(0, |(_, count)| count))
        })
        .await?,
    )
}
