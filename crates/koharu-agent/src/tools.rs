//! Koharu's tools on the open project, as rig's own tools: the scene's
//! queries but its undo history, which an agent can't act on, an edit of the
//! scene's ops, the pipeline's run, wait, stop, and unload, and a look at a
//! page. The in-app agent registers them with rig, and the MCP server serves
//! the same set to outside agents. A call finds the open project in the tool
//! context it runs with. The app adds its own tools to the set, which find
//! the project the same way.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    sync::Arc,
    time::Duration,
};

use base64::Engine as _;
use image::{
    DynamicImage, ImageFormat, Pixel as _, Rgba, RgbaImage,
    imageops::{self, FilterType},
};
use koharu_pipeline::{
    Detector, Event, Inpainter, Pipeline, PipelineConfig, Recognizer, Request, RunId, SfxPolicy,
    Stage, Target, TranslatorConfig, load_project_profile,
};
use koharu_renderer::Renderer;
use koharu_scene::{
    Answer, Bounds, Change, Content, Disposition, Edit as SceneEdit, LayerId, MaskMode, Op, PageId,
    Project, Query, Revision, Role, Session, TextCheck, Transform,
};
use kurbo::{BezPath, Shape as _};
use parking_lot::Mutex;
use rig_agent::tool::ToolSet;
use rig_core::{
    completion::{
        ToolAnnotations,
        message::{ImageMediaType, ToolResultContent},
    },
    tool::{Tool, ToolContext, ToolExecutionError, validate::validate},
};
use schemars::{
    JsonSchema, Schema,
    generate::SchemaSettings,
    transform::{RecursiveTransform, Transform as _},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How long `wait` waits for a run to end, so an agent following a run
/// doesn't spend a turn on every look, as Codex waits on a long command for
/// up to 30 seconds before it answers.
const WAIT: Duration = Duration::from_secs(30);

/// The longer side of what `view` shows, as translation's sight is.
const SIGHT: u32 = 1280;

/// What the tools work on: one open project, with the pipeline that runs its
/// stages and the renderer that draws its pages.
#[derive(Clone)]
pub struct Tools {
    session: Arc<Mutex<Session>>,
    pipeline: Pipeline,
    renderer: Renderer,
}

impl Tools {
    /// The tools on `session`, running stages on `pipeline` and drawing pages
    /// with `renderer`.
    pub fn new(session: Arc<Mutex<Session>>, pipeline: Pipeline, renderer: Renderer) -> Self {
        Self {
            session,
            pipeline,
            renderer,
        }
    }

    /// The agent's own tools, the same whichever project is open.
    pub fn toolset() -> ToolSet {
        let mut tools = ToolSet::default();
        tools.add_tool(GetProject);
        tools.add_tool(GetPage);
        tools.add_tool(GetLayer);
        tools.add_tool(GetTexts);
        tools.add_tool(Edit);
        tools.add_tool(Run);
        tools.add_tool(Wait);
        tools.add_tool(Stop);
        tools.add_tool(Unload);
        tools.add_tool(View);
        tools.add_tool(ReviewPage);
        tools.add_tool(ReviewProject);
        tools.add_tool(Relayout);
        tools
    }

    pub fn session(&self) -> &Arc<Mutex<Session>> {
        &self.session
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// Applies one scene edit when the project still has `expected` as its
    /// current revision. The check and edit share the session lock.
    pub fn apply(
        &self,
        edit: SceneEdit,
        expected: Option<&Revision>,
    ) -> Result<Change, ToolExecutionError> {
        let mut session = self.session.lock();
        session.check_revision(expected).map_err(failed)?;
        session.apply(edit).map_err(failed)
    }

    /// The context a call on this project runs with.
    pub fn tool_context(&self) -> ToolContext {
        let tools = self.clone();
        tool_context(move || Some(tools.clone()))
    }

    /// The project's outline, which goes with each of the agent's requests.
    pub fn context(&self) -> anyhow::Result<Value> {
        let mut project = self.query(Query::GetProject)?;
        outline(&mut project);
        Ok(project)
    }

    fn query(&self, query: Query) -> anyhow::Result<Value> {
        let session = self.session.lock();
        let mut answer = serde_json::to_value(session.query(query)?)?;
        answer["revision"] = json!(session.revision());
        Ok(answer)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PageArgs {
    page: PageId,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LayerArgs {
    layer: LayerId,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TextsArgs {
    /// Limit to these pages in project order. Defaults to all pages.
    pages: Option<Vec<PageId>>,
    /// Case-insensitive substring match against source or translation text.
    query: Option<String>,
    /// When true, return only blocks whose translation is missing or blank.
    untranslated: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReviewProjectArgs {
    /// Limit to these pages in project order. Defaults to all pages.
    pages: Option<Vec<PageId>>,
    /// When true, omit clean pages from the returned page list. Totals still cover all scoped pages.
    only_flagged: Option<bool>,
    /// Include per-page targets for guarded run calls, skip reasons and manual review.
    plan: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RelayoutArgs {
    target: RelayoutTarget,
    /// Require this project revision.
    expected_revision: Option<Revision>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum RelayoutTarget {
    Pages(Vec<PageId>),
    Blocks(Vec<LayerId>),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EditArgs {
    /// Undo menu label.
    label: String,
    /// In order. Use a page or layer ID, or the `$label` assigned as `id` by an earlier op.
    ops: Vec<Op>,
    /// Require this project revision.
    expected_revision: Option<Revision>,
    /// Preview without committing. Returns review_page for this page.
    preview_page: Option<PageId>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    target: Target,
    /// With translate, inpaint cleans only blocks replaced in this run.
    /// Inpaint alone cleans all selected masks.
    stages: BTreeSet<Stage>,
    /// Continue one planned stage on explicit IDs with expected_revision.
    resume: Option<bool>,
    /// This run only. Omitted fields inherit current settings.
    overrides: Option<RunOverrides>,
    /// Require this project revision.
    expected_revision: Option<Revision>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunOverrides {
    detector_model: Option<Detector>,
    detector_onomatopoeia: Option<bool>,
    detector_style: Option<bool>,
    recognizer_model: Option<Recognizer>,
    inpainter_model: Option<Inpainter>,
    inpainter_prompt: Option<String>,
    /// Model reference (prefix/id).
    translator_model: Option<String>,
    /// Target language tag, e.g. zh-Hans.
    translator_target: Option<String>,
    translator_instructions: Option<String>,
    translator_vision: Option<bool>,
}

impl RunOverrides {
    fn apply(self, pipeline: &Pipeline) -> Result<PipelineConfig, ToolExecutionError> {
        let mut config = pipeline.config();
        if let Some(model) = self.detector_model {
            config.detector.model = model;
        }
        if let Some(onomatopoeia) = self.detector_onomatopoeia {
            config.detector.onomatopoeia = onomatopoeia;
        }
        if let Some(style) = self.detector_style {
            config.detector.style = style;
        }
        if let Some(model) = self.recognizer_model {
            config.recognizer.model = model;
        }
        if let Some(model) = self.inpainter_model {
            config.inpainter.model = model;
        }
        if let Some(prompt) = self.inpainter_prompt {
            config.inpainter.prompt = prompt;
        }
        if let Some(model) = self.translator_model {
            if !model.contains('/')
                || model.split('/').any(str::is_empty)
                || model.contains(char::is_whitespace)
            {
                return Err(failed("translator_model must be a prefix/id reference"));
            }
            config.translator.model = model;
        }
        if let Some(target) = self.translator_target {
            // TranslatorConfig checks the tag against CLDR as well as parsing it.
            let parsed: TranslatorConfig =
                serde_json::from_value(json!({"target": target})).map_err(failed)?;
            config.translator.target = parsed.target;
        }
        if let Some(instructions) = self.translator_instructions {
            config.translator.instructions = instructions;
        }
        if let Some(vision) = self.translator_vision {
            config.translator.vision = vision;
        }
        Ok(config)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    /// ID from run. Omit to summarize all runs for recovery.
    run: Option<RunId>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ViewArgs {
    page: PageId,
    /// Defaults to rendered. Mask takes a block ID. Compare shows original, unlettered, rendered.
    #[serde(default)]
    mode: ViewMode,
    /// Crop in page pixels. Defaults to the whole page.
    region: Option<Bounds>,
    /// Require this project revision.
    expected_revision: Option<Revision>,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ViewMode {
    #[default]
    Rendered,
    Original,
    Unlettered,
    Compare,
    Mask(LayerId),
}

// schemars leaves `properties` out of a struct without fields, and LM Studio
// refuses a request when one of its tools has none.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("properties" = {}))]
struct NoArgs {}

struct GetProject;

impl Tool for GetProject {
    const NAME: &'static str = "get_project";
    type Args = NoArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List pages in order with total and translated block counts.".to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<NoArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(&self, context: &mut ToolContext, _: NoArgs) -> Result<Value, Self::Error> {
        query(context, Query::GetProject, outline).await
    }
}

struct GetPage;

impl Tool for GetPage {
    const NAME: &'static str = "get_page";
    type Args = PageArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Read page size, scan and nested layers in reading order with source and translation. \
         Use get_layer for paths beyond bounds, attributes, masks and cleanup."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<PageArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(&self, context: &mut ToolContext, args: PageArgs) -> Result<Value, Self::Error> {
        let page = Query::GetPage { page: args.page };
        query(context, page, |page| sparse(&mut page["layers"])).await
    }
}

struct GetLayer;

impl Tool for GetLayer {
    const NAME: &'static str = "get_layer";
    type Args = LayerArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Read a full layer with children as in get_page.".to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<LayerArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(&self, context: &mut ToolContext, args: LayerArgs) -> Result<Value, Self::Error> {
        let layer = Query::GetLayer { layer: args.layer };
        query(context, layer, |layer| sparse(&mut layer["children"])).await
    }
}

struct GetTexts;

impl Tool for GetTexts {
    const NAME: &'static str = "get_texts";
    type Args = TextsArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Search visible story texts across pages. Filter by pages, substring query, or untranslated blocks."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<TextsArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(&self, context: &mut ToolContext, args: TextsArgs) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        tokio::task::spawn_blocking(move || {
            let session = tools.session.lock();
            let selected = if let Some(pages) = args.pages {
                let project = session.project();
                let mut set = BTreeSet::new();
                for page in pages {
                    project.page(page).map_err(failed)?;
                    set.insert(page);
                }
                Some(set)
            } else {
                None
            };
            let Answer::Texts(texts) = session.query(Query::GetTexts).map_err(failed)? else {
                return Err(failed("unexpected query answer"));
            };
            let needle = args
                .query
                .as_deref()
                .map(str::trim)
                .filter(|query| !query.is_empty())
                .map(str::to_lowercase);
            let untranslated = args.untranslated == Some(true);
            let filtered: Vec<_> = texts
                .into_iter()
                .filter(|entry| {
                    selected
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&entry.page))
                })
                .filter(|entry| {
                    !untranslated
                        || (entry.source.is_some()
                            && entry
                                .lettering
                                .as_deref()
                                .is_none_or(|text| text.trim().is_empty()))
                })
                .filter(|entry| {
                    let Some(needle) = needle.as_deref() else {
                        return true;
                    };
                    entry
                        .source
                        .as_deref()
                        .is_some_and(|text| text.to_lowercase().contains(needle))
                        || entry
                            .lettering
                            .as_deref()
                            .is_some_and(|text| text.to_lowercase().contains(needle))
                })
                .collect();
            Ok(json!({"revision": session.revision(), "texts": filtered}))
        })
        .await
        .map_err(failed)?
    }
}

struct Edit;

impl Tool for Edit {
    const NAME: &'static str = "edit";
    type Args = EditArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Apply all ops as one undo step or none on failure. Set preview_page to inspect without committing."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<EditArgs>()
    }

    async fn call(&self, context: &mut ToolContext, args: EditArgs) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        let edit = koharu_scene::Edit {
            label: args.label,
            ops: args.ops,
        };
        // On a blocking thread, an edit already applying finishes even when
        // the call is dropped, and it applies whole or not at all.
        tokio::task::spawn_blocking(move || {
            if let Some(page) = args.preview_page {
                let mut session = tools.session.lock();
                session
                    .check_revision(args.expected_revision.as_ref())
                    .map_err(failed)?;
                let preview = session.preview(&edit).map_err(failed)?;
                let mut report = review_page_in(
                    &session,
                    &preview,
                    &tools.renderer.passing(),
                    page,
                    load_project_profile(session.path()).map_err(failed)?.sfx,
                )
                .map_err(failed)?
                .value;
                report["preview"] = json!(true);
                Ok(report)
            } else {
                let change = tools.apply(edit, args.expected_revision.as_ref())?;
                serde_json::to_value(change).map_err(failed)
            }
        })
        .await
        .map_err(failed)?
    }
}

struct Run;

impl Tool for Run {
    const NAME: &'static str = "run";
    type Args = RunArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Run stages in the background. Defaults to replacing results. For continuation use \
         resume=true with one stage and IDs from review_project(plan=true). Returns an ID for wait."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<RunArgs>()
    }

    async fn call(&self, context: &mut ToolContext, args: RunArgs) -> Result<String, Self::Error> {
        let tools = project(context)?;
        let config = args
            .overrides
            .map(|overrides| overrides.apply(&tools.pipeline))
            .transpose()?;
        let request = Request {
            target: args.target,
            stages: args.stages,
            config,
            expected_revision: args.expected_revision,
        };
        let run = if args.resume == Some(true) {
            tokio::task::spawn_blocking(move || {
                let renderer = tools.renderer.passing();
                tools
                    .pipeline
                    .resume(tools.session, request, |session, request| {
                        validate_resume(session, &renderer, request)
                    })
            })
            .await
            .map_err(failed)?
            .map_err(failed)?
        } else {
            tools.pipeline.run(tools.session, request).map_err(failed)?
        };
        Ok(run.0.to_string())
    }
}

struct Stop;

impl Tool for Stop {
    const NAME: &'static str = "stop";
    type Args = NoArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Stop every run, running and queued. What they finished stays.".to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<NoArgs>()
    }

    async fn call(&self, context: &mut ToolContext, _: NoArgs) -> Result<String, Self::Error> {
        project(context)?.pipeline.stop();
        Ok("Every run is stopped.".to_owned())
    }
}

struct Unload;

impl Tool for Unload {
    const NAME: &'static str = "unload";
    type Args = NoArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Free pipeline models after current GPU work. Later runs reload as needed.".to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<NoArgs>()
    }

    async fn call(&self, context: &mut ToolContext, _: NoArgs) -> Result<String, Self::Error> {
        project(context)?.pipeline.unload();
        Ok("The models unload once the GPU's current work ends.".to_owned())
    }
}

struct Wait;

impl Tool for Wait {
    const NAME: &'static str = "wait";
    type Args = WaitArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Wait up to 30s for ordered history. Omit run to summarize this project's runs for recovery. \
         Check failed events and block conflicts even on done runs."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<WaitArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(&self, context: &mut ToolContext, args: WaitArgs) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        if let Some(run) = args.run {
            let id = tools.session.lock().id();
            let events = tools
                .pipeline
                .history(id, run, WAIT)
                .await
                .map_err(failed)?;
            serde_json::to_value(events).map_err(failed)
        } else {
            let (project_id, revision, events) = {
                let session = tools.session.lock();
                (
                    session.id(),
                    session.revision(),
                    tools.pipeline.told(session.id()),
                )
            };
            Ok(
                json!({"project_id": project_id, "revision": revision, "runs": summarize_runs(events)}),
            )
        }
    }
}

struct View;

impl Tool for View {
    const NAME: &'static str = "view";
    type Args = ViewArgs;
    type Output = ToolResultContent;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "View composite, original scan, unlettered artwork, compare (original | unlettered | \
         rendered), or a block's raw mask in pink over the scan. Crop for small text (1280px)."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        schema::<ViewArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: ViewArgs,
    ) -> Result<ToolResultContent, Self::Error> {
        let tools = project(context)?;
        let jpeg = tokio::task::spawn_blocking(move || {
            let session = tools.session.lock();
            session
                .check_revision(args.expected_revision.as_ref())
                .map_err(failed)?;
            let frame = tools.renderer.render(&session, args.page).map_err(failed)?;
            let mut area = frame.area();
            if let Some(region) = args.region {
                area = area.intersect(region.into());
                if area.is_zero_area() {
                    return Err(failed("the region is outside the page"));
                }
            }
            let area = area.expand();
            let mask = if let ViewMode::Mask(id) = args.mode {
                let project = session.project();
                let Content::Block(block) = &project.layer(id).map_err(failed)?.content else {
                    return Err(failed("mask requires a block"));
                };
                if project.parent(id).map_err(failed)?.0.id != args.page {
                    return Err(failed("the block belongs to another page"));
                }
                let rect = koharu_scene::Rect {
                    x: area.x0 as i32,
                    y: area.y0 as i32,
                    width: area.width() as u32,
                    height: area.height() as u32,
                };
                Some(
                    session
                        .pixels(block.mask.id, rect.within(block.mask.content.offset))
                        .map_err(failed)?,
                )
            } else {
                None
            };
            drop(session);
            let image = match args.mode {
                ViewMode::Compare => {
                    let original = frame
                        .background()
                        .ok_or_else(|| failed("the page has no scan"))?
                        .cropped()
                        .rasterize_rect(area)
                        .map_err(failed)?;
                    let unlettered = frame.unlettered().rasterize_rect(area).map_err(failed)?;
                    let rendered = frame.rasterize_rect(area).map_err(failed)?;
                    let (width, height) = rendered.dimensions();
                    let divider = 2u32;
                    let mut strip = RgbaImage::from_pixel(
                        width * 3 + divider * 2,
                        height,
                        Rgba([128, 128, 128, 255]),
                    );
                    imageops::overlay(&mut strip, &original, 0, 0);
                    imageops::overlay(&mut strip, &unlettered, i64::from(width + divider), 0);
                    imageops::overlay(&mut strip, &rendered, i64::from((width + divider) * 2), 0);
                    strip
                }
                ViewMode::Rendered => frame.rasterize_rect(area).map_err(failed)?,
                ViewMode::Unlettered => frame.unlettered().rasterize_rect(area).map_err(failed)?,
                ViewMode::Original | ViewMode::Mask(_) => {
                    let mut image = frame
                        .background()
                        .ok_or_else(|| failed("the page has no scan"))?
                        .cropped()
                        .rasterize_rect(area)
                        .map_err(failed)?;
                    if let Some(mask) = mask {
                        for (pixel, coverage) in image.pixels_mut().zip(mask) {
                            pixel.blend(&Rgba([255, 0, 120, coverage - coverage / 3]));
                        }
                    }
                    image
                }
            };
            seen(&image)
        })
        .await
        .map_err(failed)??;
        Ok(ToolResultContent::image_base64(
            jpeg,
            Some(ImageMediaType::JPEG),
            None,
        ))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReviewPageArgs {
    page: PageId,
    /// Original lettering to check, marked inside each source frame in page pixels.
    #[serde(default)]
    scan_points: Vec<ScanPoint>,
    expected_revision: Option<Revision>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScanPoint {
    x: f64,
    y: f64,
    role: Role,
    /// Set only inside a stroke to erase. Require full mask coverage at this pixel.
    #[serde(default)]
    require_mask: bool,
}

impl ScanPoint {
    fn covered(&self, session: &Session, block: &koharu_scene::Block) -> anyhow::Result<bool> {
        let mask = &block.mask;
        if !mask.visible || mask.content.mode == MaskMode::Subtract {
            return Ok(false);
        }
        let offset = mask.content.offset;
        let local = |p: f64, delta: i32| i32::try_from(p.floor() as i64 - i64::from(delta));
        let (Ok(x), Ok(y)) = (local(self.x, offset.x), local(self.y, offset.y)) else {
            return Ok(false);
        };
        let pixel = koharu_scene::Rect {
            x,
            y,
            width: 1,
            height: 1,
        };
        Ok(session.pixels(mask.id, pixel)? == [255])
    }
}

struct ReviewPage;

impl Tool for ReviewPage {
    const NAME: &'static str = "review_page";
    type Args = ReviewPageArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Inspect block roles, masks, cleanup, rendered type sizes, missing glyphs, overflow and \
         possible overlaps. Optional scan_points flag missing, ambiguous or misclassified blocks \
         and, with require_mask, gaps in stroke coverage. Checks apply only to this report. Verify with view."
            .into()
    }

    fn parameters(&self) -> Value {
        schema::<ReviewPageArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: ReviewPageArgs,
    ) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let session = tools.session.lock();
            session.check_revision(args.expected_revision.as_ref())?;
            let project = session.project();
            let mut report = review_page_in(
                &session,
                &project,
                &tools.renderer,
                args.page,
                load_project_profile(session.path())?.sfx,
            )?
            .value;
            if !args.scan_points.is_empty() {
                let size = project.page(args.page)?.size;
                let blocks = project.blocks(args.page)?;
                let mut checks = Vec::new();
                for mark in args.scan_points {
                    let point = kurbo::Point::new(mark.x, mark.y);
                    anyhow::ensure!(
                        (0.0..f64::from(size.width)).contains(&mark.x)
                            && (0.0..f64::from(size.height)).contains(&mark.y),
                        "scan point ({}, {}) is outside the page",
                        mark.x,
                        mark.y
                    );
                    let mut hits = Vec::new();
                    for &(id, block) in &blocks {
                        let source = &block.source;
                        let Some(local) = source.transform.inverse().and_then(|map| map.map(point))
                        else {
                            continue;
                        };
                        // A rotated box or a concave path can enclose unrelated
                        // lettering in its axis-aligned bounds.
                        let inside = match &source.frame {
                            koharu_scene::Frame::Point => false,
                            koharu_scene::Frame::Box { bounds, .. } => {
                                kurbo::Rect::from(*bounds).contains(local)
                            }
                            koharu_scene::Frame::Path { path, .. } => {
                                BezPath::from(path).contains(local)
                            }
                        };
                        if inside {
                            hits.push((id, block));
                        }
                    }
                    let issue = match hits.as_slice() {
                        [] => Some("missing_block"),
                        [(_, block)] if block.role != mark.role => Some("role_mismatch"),
                        [(_, block)] if mark.require_mask => {
                            let covered = mark.covered(&session, block)?;
                            (!covered).then_some("mask_gap")
                        }
                        [_] => None,
                        _ => Some("multiple_blocks"),
                    };
                    if issue.is_some() {
                        report["state"] = json!("needs_review");
                    }
                    checks.push(json!({
                        "point": mark,
                        "blocks": hits.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                        "issue": issue,
                    }));
                }
                report["scan_checks"] = json!(checks);
            }
            Ok(report)
        })
        .await
        .map_err(failed)?
        .map_err(failed)
    }
}

struct ReviewProject;

impl Tool for ReviewProject {
    const NAME: &'static str = "review_project";
    type Args = ReviewProjectArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Summarize per-page readiness, recognition, translation, cleanup, flags and overlaps \
         across the project or selected pages. Use plan=true for continuation targets and skips."
            .into()
    }

    fn parameters(&self) -> Value {
        schema::<ReviewProjectArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: ReviewProjectArgs,
    ) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let session = tools.session.lock();
            let project = session.project();
            let selected = if let Some(pages) = args.pages {
                let mut set = BTreeSet::new();
                for page in pages {
                    project.page(page)?;
                    set.insert(page);
                }
                Some(set)
            } else {
                None
            };
            let renderer = tools.renderer.passing();
            let sfx_policy = load_project_profile(session.path())?.sfx;
            let only_flagged = args.only_flagged == Some(true);
            let plan = args.plan == Some(true);
            anyhow::ensure!(
                !(plan && only_flagged),
                "a continuation plan must include fresh and ready pages"
            );
            let mut totals = ProjectTotals::default();
            let mut pages = Vec::new();
            for page in project.pages() {
                if selected.as_ref().is_some_and(|ids| !ids.contains(&page.id)) {
                    continue;
                }
                let review = review_page_in(&session, &project, &renderer, page.id, sfx_policy)?;
                let counts = review.counts;
                totals.pages += 1;
                match counts.state {
                    "fresh" => totals.fresh += 1,
                    "needs_recognition" => totals.needs_recognition += 1,
                    "needs_review" => totals.needs_review += 1,
                    "in_progress" => totals.in_progress += 1,
                    "ready" => totals.ready += 1,
                    _ => {}
                }
                totals.blocks += counts.blocks;
                totals.translated += counts.translated;
                totals.cleaned += counts.cleaned;
                totals.pending += counts.pending;
                totals.preserved += counts.preserved;
                totals.annotated += counts.annotated;
                totals.unrecognized += counts.unrecognized;
                totals.flagged_blocks += counts.flagged_blocks;
                totals.overlaps += counts.overlaps;
                if !only_flagged || !matches!(counts.state, "ready" | "fresh") {
                    let mut summary = review.summary;
                    if plan {
                        summary["plan"] = json!(review.plan);
                    }
                    pages.push(summary);
                }
            }
            Ok(json!({
                "project_id": session.id(),
                "revision": session.revision(),
                "totals": {
                    "pages": totals.pages,
                    "fresh": totals.fresh,
                    "needs_recognition": totals.needs_recognition,
                    "in_progress": totals.in_progress,
                    "needs_review": totals.needs_review,
                    "ready": totals.ready,
                    "blocks": totals.blocks,
                    "translated": totals.translated,
                    "cleaned": totals.cleaned,
                    "pending": totals.pending,
                    "preserved": totals.preserved,
                    "annotated": totals.annotated,
                    "unrecognized": totals.unrecognized,
                    "flagged_blocks": totals.flagged_blocks,
                    "overlaps": totals.overlaps,
                },
                "pages": pages,
            }))
        })
        .await
        .map_err(failed)?
        .map_err(failed)
    }
}

struct Relayout;

impl Tool for Relayout {
    const NAME: &'static str = "relayout";
    type Args = RelayoutArgs;
    type Output = Value;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Re-run placement on selected pages or blocks as one undo step without changing text or calling models."
            .into()
    }

    fn parameters(&self) -> Value {
        schema::<RelayoutArgs>()
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: RelayoutArgs,
    ) -> Result<Value, Self::Error> {
        let tools = project(context)?;
        tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let default_target = tools.pipeline.config().translator.target;
            let mut session = tools.session.lock();
            session.check_revision(args.expected_revision.as_ref())?;
            let project = session.project();
            let plan: Vec<(PageId, Option<Vec<LayerId>>)> = match args.target {
                RelayoutTarget::Pages(pages) => {
                    if pages.is_empty() {
                        anyhow::bail!("relayout requires at least one page");
                    }
                    let mut set = BTreeSet::new();
                    for page in pages {
                        project.page(page)?;
                        set.insert(page);
                    }
                    project
                        .pages()
                        .filter(|page| set.contains(&page.id))
                        .map(|page| (page.id, None))
                        .collect()
                }
                RelayoutTarget::Blocks(blocks) => {
                    if blocks.is_empty() {
                        anyhow::bail!("relayout requires at least one block");
                    }
                    let mut by_page = BTreeMap::<PageId, Vec<LayerId>>::new();
                    for id in blocks {
                        if !matches!(project.layer(id)?.content, Content::Block(_)) {
                            anyhow::bail!("layer {id} isn't a block");
                        }
                        let page = project.parent(id)?.0.id;
                        by_page.entry(page).or_default().push(id);
                    }
                    project
                        .pages()
                        .filter_map(|page| Some((page.id, Some(by_page.remove(&page.id)?))))
                        .collect()
                }
            };
            let mut ops = Vec::new();
            for (page, blocks) in plan {
                ops.extend(koharu_pipeline::relayout_page(
                    &project,
                    page,
                    blocks.as_deref(),
                    &default_target,
                )?);
            }
            let change = if ops.is_empty() {
                None
            } else {
                Some(session.apply(SceneEdit {
                    label: "relayout".to_owned(),
                    ops,
                })?)
            };
            let mut affected_pages = BTreeSet::new();
            let (affected_layers, revision) = match &change {
                Some(change) => {
                    affected_pages.extend(change.pages.added.iter().copied());
                    affected_pages.extend(change.pages.removed.iter().copied());
                    affected_pages.extend(change.pages.changed.iter().copied());
                    (change.layers.clone(), change.revision.clone())
                }
                None => (BTreeSet::new(), session.revision()),
            };
            let changed_layers = affected_layers.len();
            Ok(json!({
                "project_id": session.id(),
                "revision": revision,
                "affected_pages": affected_pages,
                "affected_layers": affected_layers,
                "changed_layers": changed_layers,
                "change": change,
            }))
        })
        .await
        .map_err(failed)?
        .map_err(failed)
    }
}

struct PageCounts {
    state: &'static str,
    blocks: usize,
    translated: usize,
    cleaned: usize,
    pending: usize,
    preserved: usize,
    annotated: usize,
    unrecognized: usize,
    flagged_blocks: usize,
    overlaps: usize,
}

#[derive(Default)]
struct ProjectTotals {
    pages: usize,
    fresh: usize,
    needs_recognition: usize,
    in_progress: usize,
    needs_review: usize,
    ready: usize,
    blocks: usize,
    translated: usize,
    cleaned: usize,
    pending: usize,
    preserved: usize,
    annotated: usize,
    unrecognized: usize,
    flagged_blocks: usize,
    overlaps: usize,
}

struct PageReview {
    value: Value,
    summary: Value,
    counts: PageCounts,
    plan: PagePlan,
}

#[derive(Default, Serialize)]
struct PagePlan {
    detect: bool,
    recognize: Vec<LayerId>,
    translate: Vec<LayerId>,
    inpaint: Vec<LayerId>,
    annotate: Vec<LayerId>,
    review: Vec<LayerId>,
    skip: BTreeMap<&'static str, Vec<LayerId>>,
}

/// A model can narrow its approved list but cannot turn a resume into an
/// implicit rebuild. Resolve IDs again inside the pipeline's admission lock.
fn validate_resume(
    session: &Session,
    renderer: &Renderer,
    request: &Request,
) -> anyhow::Result<()> {
    let project = session.project();
    let sfx = load_project_profile(session.path())?.sfx;
    let stage = *request
        .stages
        .first()
        .ok_or_else(|| anyhow::anyhow!("missing stage"))?;
    let mut targets = BTreeMap::<PageId, BTreeSet<LayerId>>::new();
    match (&request.target, stage) {
        (Target::Pages(pages), Stage::Detect) => {
            for &page in pages {
                targets.entry(page).or_default();
            }
        }
        (Target::Blocks(blocks), Stage::Recognize | Stage::Translate | Stage::Inpaint) => {
            for &id in blocks {
                let page = project.parent(id)?.0.id;
                targets.entry(page).or_default().insert(id);
            }
        }
        _ => anyhow::bail!(
            "resume needs explicit fresh pages for detection or block IDs for other stages"
        ),
    }
    anyhow::ensure!(!targets.is_empty(), "no resume targets");
    for (page, ids) in targets {
        let plan = review_page_in(session, &project, renderer, page, sfx)?.plan;
        let allowed = match stage {
            Stage::Detect => {
                anyhow::ensure!(plan.detect, "page {page} is not an untouched scan");
                continue;
            }
            Stage::Recognize => plan.recognize,
            Stage::Translate => plan.translate,
            Stage::Inpaint => plan.inpaint,
        };
        for id in ids {
            anyhow::ensure!(
                allowed.contains(&id),
                "block {id} on page {page} is not eligible for {stage}; review again"
            );
        }
    }
    Ok(())
}

fn review_page_in(
    session: &Session,
    project: &Project,
    renderer: &Renderer,
    page: PageId,
    sfx_policy: SfxPolicy,
) -> anyhow::Result<PageReview> {
    session.check_revision(None)?;
    let frame = renderer.render_layers(session, project, page)?;
    let mut blocks = Vec::new();
    let mut plan = PagePlan::default();
    let sheet = project.page(page)?;
    let scan = sheet.background.is_some_and(|bg| bg.visible);
    let mut lines = Vec::new();
    let mut visible_blocks = 0usize;
    let mut sfx = 0usize;
    let mut locked = 0usize;
    let mut unrecognized = 0usize;
    let mut translated = 0usize;
    let mut cleaned = 0usize;
    let mut pending = 0usize;
    let mut preserved = 0usize;
    let mut annotated = 0usize;
    let mut flagged_blocks = 0usize;
    let mut flag_counts = BTreeMap::<String, usize>::new();

    let page_blocks = project.blocks(page)?;
    let block_count = page_blocks.len();
    let mut protected = Vec::new();
    for &(id, block) in &page_blocks {
        if let Some(bounds) = block.source.bounds()
            && (project.opacity_at(id) == 0.0
                || project.locked_at(id).is_some()
                || block.cleanup.locked
                || block.mask.locked
                || project.layer(id)?.disposition().is_some()
                || (block.role == Role::Sfx && sfx_policy != SfxPolicy::Translate))
        {
            protected.push((id, bounds));
        }
    }
    for &(id, block) in &page_blocks {
        let opacity = project.opacity_at(id);
        let visible = opacity > 0.0;
        let is_locked = project.locked_at(id).is_some();
        let repair = frame.layer(block.cleanup.id);
        let has_repair = repair.is_some_and(|drawn| drawn.visible() && drawn.bounds().is_some())
            && f32::from(block.cleanup.opacity) > 0.0;
        let coverage = repair.and_then(|drawn| drawn.cleanup_coverage(block.source.bounds()));
        let mask = coverage.as_ref().map(|c| c.bounds);
        let cleanup = coverage.as_ref().is_some_and(|c| c.repaired) && opacity == 1.0;
        let recognized = !block.source.content.text().trim().is_empty();
        let translation = frame.translation(id);
        let layout = translation.and_then(|drawn| drawn.text());
        let has_words = block
            .translation
            .as_ref()
            .is_some_and(|text| !text.content.text().trim().is_empty());
        let is_translated = visible
            && has_words
            && layout.is_some()
            && translation.and_then(|drawn| drawn.bounds()).is_some();
        let mut flags = Vec::new();
        let layer = project.layer(id)?;
        let decision = layer.disposition();
        let disposition = if !visible && decision == Some(Disposition::Preserve) {
            preserved += 1;
            "preserved"
        } else if !visible {
            "hidden"
        } else {
            visible_blocks += 1;
            let decision = decision.or_else(|| {
                (block.role == Role::Sfx && sfx_policy == SfxPolicy::KeepOriginal)
                    .then_some(Disposition::Preserve)
            });
            match decision {
                Some(Disposition::Invalid) => {
                    flags.push("invalid_disposition");
                    "review"
                }
                None if block.role == Role::Sfx && sfx_policy == SfxPolicy::Annotate => {
                    flags.push("missing_annotation");
                    if has_words || has_repair {
                        flags.push("original_modified");
                    }
                    "review"
                }
                Some(Disposition::Preserve | Disposition::Annotate(_))
                    if has_words || has_repair =>
                {
                    flags.push("original_modified");
                    "review"
                }
                Some(Disposition::Preserve) => {
                    preserved += 1;
                    "preserved"
                }
                Some(Disposition::Annotate(note)) => {
                    // An annotation is a separate, visible text layer on this page.
                    if let Some(drawn) = frame.layer(note)
                        && drawn.visible()
                        && project.opacity_at(note) > 0.0
                        && let Content::Text(text) = &project.layer(note)?.content
                        && !text.content.text().trim().is_empty()
                        && let Some(note_layout) = drawn.text()
                        && let Some(bounds) = drawn.bounds()
                        && bounds.overlaps(frame.area())
                    {
                        if note_layout.overflowed {
                            flags.push("annotation_overflow");
                        }
                        if !note_layout.uncovered.is_empty() {
                            flags.push("annotation_missing_glyphs");
                        }
                        if !frame.area().contains_rect(bounds) {
                            flags.push("annotation_outside_page");
                        }
                        let boxes: Vec<_> = note_layout
                            .lines
                            .iter()
                            .filter_map(|line| text.transform.map_rect(*line))
                            .collect();
                        if page_blocks
                            .iter()
                            .filter_map(|(_, other)| other.source.bounds())
                            .any(|source| boxes.iter().any(|line| line.overlaps(source)))
                        {
                            flags.push("annotation_over_original");
                        }
                        lines.push((id, boxes));
                        if flags.is_empty() {
                            annotated += 1;
                        }
                        "annotated"
                    } else {
                        flags.push("missing_annotation");
                        "review"
                    }
                }
                Some(Disposition::Review) => {
                    flags.push("manual_review");
                    "review"
                }
                None if !recognized => {
                    unrecognized += 1;
                    "needs_recognition"
                }
                None if !is_translated => {
                    pending += 1;
                    "pending"
                }
                None => "replaced",
            }
        };
        if block.role == Role::Sfx {
            sfx += 1;
        }
        if is_locked {
            locked += 1;
        }
        if is_translated {
            translated += 1;
        }
        if cleanup {
            cleaned += 1;
        }

        let mut entry = json!({
            "block": id,
            "role": block.role,
            "visible": visible,
            "locked": is_locked,
            "mask": mask,
            "mask_enabled": block.mask.visible,
            "cleanup": cleanup,
            "recognized": recognized,
            "translated": is_translated,
            "disposition": disposition,
        });
        if visible {
            if has_repair && !is_translated {
                flags.push("cleanup_without_translation");
            }
            if has_words && !is_translated {
                flags.push("invisible_translation");
            }
            if is_translated && !cleanup {
                flags.push("translation_without_cleanup");
                if let Some(mask) = mask
                    && protected
                        .iter()
                        .any(|&(other, bounds)| other != id && bounds.overlaps(mask.into()))
                {
                    flags.push("mask_over_protected_text");
                }
            }
            if has_repair && !block.mask.visible {
                flags.push("disabled_mask");
            }
            if let (Some(text), Some(layout)) = (&block.translation, layout) {
                if layout.overflowed {
                    flags.push("overflow");
                }
                if !layout.uncovered.is_empty() {
                    flags.push("missing_glyphs");
                    entry["uncovered"] = json!(layout.uncovered);
                }
                let boxes: Vec<_> = layout
                    .lines
                    .iter()
                    .filter_map(|line| text.transform.map_rect(*line))
                    .collect();
                if boxes.iter().any(|line| !frame.area().contains_rect(*line)) {
                    flags.push("outside_page");
                }
                entry["bounds"] = json!(translation.and_then(|drawn| drawn.bounds()).map(bounds));
                entry["min_size"] = json!(layout.runs.iter().map(|run| run.size).reduce(f32::min));
                lines.push((id, boxes));
            }
        }
        if !flags.is_empty() {
            entry["disposition"] = json!("review");
            flagged_blocks += 1;
            for &flag in &flags {
                *flag_counts.entry(flag.to_owned()).or_default() += 1;
            }
        }
        // An absent repair can be filled. An existing repair with bad
        // coverage, transparency or offsets belongs to the reviewer.
        let has_pixels = project.has_pixels(block.cleanup.id);
        if !visible {
            plan.skip.entry(disposition).or_default().push(id);
        } else if is_locked || block.cleanup.locked || block.mask.locked {
            plan.skip.entry("locked").or_default().push(id);
        } else if flags == ["missing_annotation"] && decision.is_none() && !has_pixels {
            plan.annotate.push(id);
        } else if flags == ["translation_without_cleanup"]
            && decision.is_none()
            && !has_pixels
            && scan
            && recognized
            && block.source.bounds().is_some()
            && coverage.is_some_and(|c| c.on_source)
            && block.mask.visible
            && block.mask.content.mode != MaskMode::Subtract
            && block.cleanup.visible
            && f32::from(block.cleanup.opacity) == 1.0
            && opacity == 1.0
        {
            plan.inpaint.push(id);
        } else if !flags.is_empty() {
            plan.review.push(id);
        } else {
            match disposition {
                "needs_recognition"
                    if scan
                        && block.translation.is_none()
                        && !has_pixels
                        && block
                            .source
                            .bounds()
                            .is_some_and(|bounds| bounds.overlaps(frame.area()))
                        && !layer
                            .attributes
                            .get("c2pa")
                            .is_some_and(|a| a.contains_key("ocr")) =>
                {
                    plan.recognize.push(id)
                }
                "pending"
                    if !has_pixels && block.cleanup.visible && block.translation.is_none() =>
                {
                    plan.translate.push(id)
                }
                "needs_recognition" | "pending" => plan.review.push(id),
                _ => plan.skip.entry(disposition).or_default().push(id),
            }
        }
        entry["flags"] = json!(flags);
        blocks.push(entry);
    }
    // Rotated line boxes can intersect without the glyphs touching.
    let mut overlaps = Vec::new();
    for (index, (id, own)) in lines.iter().enumerate() {
        for (other, nearby) in &lines[..index] {
            if own.iter().any(|a| nearby.iter().any(|b| a.overlaps(*b))) {
                overlaps.push([*other, *id]);
            }
        }
    }
    for id in overlaps.iter().flatten() {
        plan.inpaint.retain(|block| block != id);
        if !plan.review.contains(id) {
            plan.review.push(*id);
        }
        for ids in plan.skip.values_mut() {
            ids.retain(|block| block != id);
        }
    }
    plan.skip.retain(|_, ids| !ids.is_empty());
    let overlap_count = overlaps.len();
    let state = if scan && block_count == 0 && sheet.text_check == Some(TextCheck::NoText) {
        "ready"
    } else if sheet.text_check == Some(TextCheck::NoDetections) {
        "needs_review"
    } else if block_count > 0 && preserved == block_count {
        "ready"
    } else if visible_blocks == 0 {
        if sheet.layers.is_empty() {
            "fresh"
        } else {
            "needs_review"
        }
    } else if flagged_blocks > 0 || overlap_count > 0 || plan.skip.contains_key("hidden") {
        "needs_review"
    } else if unrecognized > 0 {
        "needs_recognition"
    } else if pending > 0 {
        "in_progress"
    } else {
        "ready"
    };
    plan.detect = scan && state == "fresh";
    let value = json!({
        "page": page,
        "revision": frame.revision(),
        "text_check": sheet.text_check,
        "state": state,
        "pending": pending,
        "blocks": blocks,
        "overlaps": overlaps,
    });
    let summary = json!({
        "page": page,
        "state": state,
        "text_check": sheet.text_check,
        "blocks": block_count,
        "visible_blocks": visible_blocks,
        "sfx": sfx,
        "locked": locked,
        "unrecognized": unrecognized,
        "translated": translated,
        "cleaned": cleaned,
        "pending": pending,
        "preserved": preserved,
        "annotated": annotated,
        "flagged_blocks": flagged_blocks,
        "flags": flag_counts,
        "overlaps": overlap_count,
    });
    let counts = PageCounts {
        state,
        blocks: block_count,
        translated,
        cleaned,
        pending,
        preserved,
        annotated,
        unrecognized,
        flagged_blocks,
        overlaps: overlap_count,
    };
    Ok(PageReview {
        value,
        summary,
        counts,
        plan,
    })
}

fn summarize_runs(events: Vec<Event>) -> Vec<Value> {
    #[derive(Default)]
    struct Summary {
        steps: usize,
        active: bool,
        started: usize,
        finished: usize,
        failed: Vec<Value>,
        conflicts: Vec<Value>,
        outcome: Option<Value>,
    }

    let mut runs = BTreeMap::<RunId, Summary>::new();
    for event in events {
        match event {
            Event::Queued { run, steps } => {
                let entry = runs.entry(run).or_default();
                entry.steps = steps;
                entry.active = true;
            }
            Event::Started { run, .. } => {
                let entry = runs.entry(run).or_default();
                entry.started += 1;
            }
            Event::Finished {
                run,
                page,
                stage,
                conflicts,
            } => {
                let entry = runs.entry(run).or_default();
                entry.finished += 1;
                if !conflicts.is_empty() {
                    entry
                        .conflicts
                        .push(json!({"page":page,"stage":stage,"blocks":conflicts}));
                }
            }
            Event::Failed {
                run,
                page,
                stage,
                reason,
            } => {
                let entry = runs.entry(run).or_default();
                entry.failed.push(json!({
                    "page": page,
                    "stage": stage,
                    "reason": reason,
                }));
            }
            Event::Ended { run, outcome } => {
                let entry = runs.entry(run).or_default();
                entry.active = false;
                entry.outcome = Some(json!(outcome));
            }
        }
    }
    runs.into_iter()
        .map(|(run, summary)| {
            json!({
                "run": run,
                "steps": summary.steps,
                "active": summary.active,
                "started": summary.started,
                "finished": summary.finished,
                "failed": summary.failed,
                "conflicts": summary.conflicts,
                "outcome": summary.outcome,
            })
        })
        .collect()
}

struct ProjectSource(Box<dyn Fn() -> Option<Tools> + Send + Sync>);

/// Resolve at each tool call. A single model request can open a project and
/// then use it, without keeping a previous project's file locked.
pub fn tool_context(current: impl Fn() -> Option<Tools> + Send + Sync + 'static) -> ToolContext {
    ToolContext::default().with_scope(Arc::new(ProjectSource(Box::new(current))))
}

pub(crate) fn current(context: &ToolContext) -> Option<Tools> {
    (context.scope::<ProjectSource>()?.0)()
}

pub fn project(context: &ToolContext) -> Result<Tools, ToolExecutionError> {
    current(context).ok_or_else(|| ToolExecutionError::other("no project is open"))
}

/// `query`'s answer, the project's own values, cut by `cut` to what a model
/// reads them for.
async fn query(
    context: &ToolContext,
    query: Query,
    cut: fn(&mut Value),
) -> Result<Value, ToolExecutionError> {
    let tools = project(context)?;
    tokio::task::spawn_blocking(move || {
        let mut answer = tools.query(query).map_err(failed)?;
        cut(&mut answer);
        Ok(answer)
    })
    .await
    .map_err(failed)?
}

/// Takes each page's size and scan out of a project, which the page's own
/// answer has: a scan's hash is half of what a page takes in every request.
fn outline(project: &mut Value) {
    for page in project["pages"].as_array_mut().into_iter().flatten() {
        if let Value::Object(page) = page {
            page.retain(|key, _| !matches!(key.as_str(), "size" | "background"));
        }
    }
}

fn bounds(rect: kurbo::Rect) -> Bounds {
    let rect = rect.expand();
    Bounds {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

/// Cuts layers to what each is, where it is, and what it says, as Figma's
/// `get_metadata` answers a layer tree: whole, one page's can take more than a
/// small model's context.
fn sparse(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for key in ["outline", "path"] {
                let path = fields.get(key).and_then(Value::as_str);
                if let Some(Ok(path)) = path.map(BezPath::from_svg) {
                    fields.remove(key);
                    fields.insert("bounds".to_owned(), json!(bounds(path.bounding_box())));
                }
            }
            // A span's attributes are its marks, so only a layer's go.
            let layer = fields.contains_key("kind");
            fields.retain(|key, value| match key.as_str() {
                "attributes" | "mask" | "cleanup" if layer => false,
                "transform" => *value != json!(Transform::default()),
                _ => !value.is_null(),
            });
            fields.values_mut().for_each(sparse);
        }
        Value::Array(values) => values.iter_mut().for_each(sparse),
        _ => {}
    }
}

/// `error` as the model sees it, word for word: rig shows a model only the
/// kind of an error it wasn't handed as a tool error.
pub fn failed(error: impl ToString) -> ToolExecutionError {
    ToolExecutionError::other(error.to_string())
}

/// What the model is told when `arguments` don't fit `schema`.
pub(crate) fn refusal(schema: &Value, arguments: &Value) -> Option<String> {
    let problems = validate(schema, arguments).err()?;
    let problems = problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    Some(format!(
        "the arguments don't fit the tool's schema: {problems}"
    ))
}

/// `T`'s schema with every subschema inlined: some providers refuse a tool
/// schema that refers to definitions. It names no meta-schema, which a model
/// has no use for and every tool would repeat.
pub fn schema<T: JsonSchema>() -> Value {
    let mut schema = SchemaSettings::draft2020_12()
        .with(|settings| {
            settings.inline_subschemas = true;
            settings.meta_schema = None;
        })
        .into_generator()
        .into_root_schema_for::<T>();
    schema.remove("title");
    // Inlining repeats the same guidance at every use of a type, especially edit's IDs.
    let mut descriptions = BTreeSet::new();
    RecursiveTransform(|part: &mut Schema| {
        if let Some(text) = part.get("description").and_then(Value::as_str)
            && !descriptions.insert(text.to_owned())
        {
            part.remove("description");
        }
    })
    .transform(&mut schema);
    schema.to_value()
}

/// `drawn` as the model sees it: over white, scaled to `SIGHT`, as a JPEG in
/// base 64.
fn seen(drawn: &RgbaImage) -> Result<String, ToolExecutionError> {
    let (width, height) = drawn.dimensions();
    let mut view = RgbaImage::from_pixel(width, height, Rgba([255; 4]));
    imageops::overlay(&mut view, drawn, 0, 0);
    let view = DynamicImage::ImageRgba8(view);
    let view = if width.max(height) > SIGHT {
        view.thumbnail(SIGHT, SIGHT)
    } else {
        view.resize(SIGHT, SIGHT, FilterType::CatmullRom)
    };
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(view.to_rgb8())
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .map_err(failed)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use image::Rgb;
    use koharu_pipeline::PipelineConfig;
    use koharu_scene::{Background, Created, Hash, Ref};
    use rig_core::completion::message::DocumentSourceKind;
    use serde_json::json;

    use super::*;

    /// Tools on an empty project, with the pipeline and renderer at their
    /// defaults.
    fn open() -> (tempfile::TempDir, Tools) {
        let dir = tempfile::tempdir().expect("a folder");
        let session = Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())
            .expect("a project");
        let tools = Tools::new(
            Arc::new(Mutex::new(session)),
            Pipeline::new(PipelineConfig::default()),
            Renderer::new(),
        );
        (dir, tools)
    }

    fn add_page(tools: &Tools, width: u32, height: u32) -> PageId {
        let op = json!({"op": "add_page", "index": 0, "size": {"width": width, "height": height}});
        let change = tools
            .session
            .lock()
            .apply(koharu_scene::Edit {
                label: "test".to_owned(),
                ops: vec![serde_json::from_value(op).expect("an op")],
            })
            .expect("a page");
        match change.created.first() {
            Some(Created::Page { id, .. }) => *id,
            _ => panic!("{change:?}"),
        }
    }

    /// Some providers refuse a tool schema that refers to definitions.
    #[test]
    fn every_tool_schema_is_inlined() {
        for definition in Tools::toolset().tool_definitions() {
            let schema = definition.parameters.to_string();
            assert!(
                !schema.contains(r#""$ref":"#),
                "{}",
                definition.name.as_str()
            );
        }
    }

    /// They go with every request, and with a layer's types inlined they took
    /// more than a local model's whole context.
    #[test]
    fn the_tools_leave_a_small_context_room() {
        let definitions = Tools::toolset().tool_definitions();
        let taken: usize = definitions
            .iter()
            .map(|tool| tool.description.len() + tool.parameters.to_string().len())
            .sum();
        assert!(taken < 36_000, "{taken} characters");
    }

    #[tokio::test]
    async fn overrides_merge_with_current_settings_for_one_run() {
        let mut defaults = PipelineConfig::default();
        defaults.detector.dilation = Some(6);
        defaults.translator.instructions = "Keep names".into();
        defaults.translator.vision = true;
        let pipeline = Pipeline::new(defaults.clone());
        let input = json!({
            "target": "project", "stages": ["translate"],
            "overrides": {
                "detector_model": "koharu-layout-highres",
                "detector_onomatopoeia": true, "detector_style": true,
                "recognizer_model": "manga-ocr-ar",
                "inpainter_model": "flux3-klein", "inpainter_prompt": "Paper",
                "translator_model": "profile/editor", "translator_target": "zh-Hans",
                "translator_vision": false
            }
        });
        assert_eq!(refusal(&Run.parameters(), &input), None);
        let args: RunArgs = serde_json::from_value(input).unwrap();
        let config = args.overrides.unwrap().apply(&pipeline).unwrap();
        let mut expected = defaults.clone();
        expected.detector.onomatopoeia = true;
        expected.detector.style = true;
        expected.recognizer.model = Recognizer::MangaOcrAr;
        expected.inpainter.model = Inpainter::Flux3Klein;
        expected.inpainter.prompt = "Paper".into();
        expected.translator.model = "profile/editor".into();
        expected.translator.target = "zh-Hans".parse().unwrap();
        expected.translator.vision = false;
        assert_eq!(config, expected);
        assert_eq!(pipeline.config(), defaults);
    }

    #[test]
    fn overrides_reject_unknown_settings_and_invalid_types() {
        let schema = Run.parameters();
        for overrides in [
            json!({"api_key": "secret"}),
            json!({"translator_endpoint": "https://example.org"}),
            json!({"recognizer_model": "unknown"}),
            json!({"translator_vision": "false"}),
        ] {
            let input =
                json!({"target": "project", "stages": ["translate"], "overrides": overrides});
            assert!(refusal(&schema, &input).is_some(), "{input}");
            assert!(serde_json::from_value::<RunArgs>(input).is_err());
        }
    }

    #[tokio::test]
    async fn invalid_translation_settings_leave_defaults_intact() {
        let defaults = PipelineConfig::default();
        let pipeline = Pipeline::new(defaults.clone());
        for input in [
            json!({"detector_style": true, "translator_target": "xx"}),
            json!({"translator_model": "model"}),
            json!({"translator_model": "/model"}),
            json!({"translator_model": "profile/ "}),
            json!({"translator_model": "profile/"}),
        ] {
            let overrides: RunOverrides = serde_json::from_value(input).unwrap();
            assert!(overrides.apply(&pipeline).is_err());
            assert_eq!(pipeline.config(), defaults);
        }
    }

    /// What agents never send is skipped by schemars attributes on `Op`.
    #[test]
    fn edit_offers_the_ops_agents_send() {
        let schema = Edit.parameters().to_string();
        for op in [
            "update_layer",
            "set_rich_text",
            "set_attribute",
            "translation",
        ] {
            assert!(schema.contains(op), "{op}");
        }
        for op in ["add_file", "write_pixels", "\"add_page\""] {
            assert!(!schema.contains(op), "{op}");
        }
    }

    #[tokio::test]
    async fn a_page_is_read_without_the_paths_its_layers_are_read_with() {
        let (_dir, tools) = open();
        let page = add_page(&tools, 100, 100);
        let block = json!({"kind": "block", "source": {
            "content": [{"insert": "a", "attributes": {"stroke_width": 8.0}}],
        }});
        let ops = json!([
            {"op": "add_layer", "id": "$balloon", "page": page, "index": 0,
             "layer": {"kind": "balloon", "outline": "M10 20 H50 V40 H10 Z"}},
            {"op": "add_layer", "page": page, "parent": "$balloon", "index": 0, "layer": block},
        ]);
        let change = tools
            .session
            .lock()
            .apply(koharu_scene::Edit {
                label: "test".to_owned(),
                ops: serde_json::from_value(ops).expect("ops"),
            })
            .expect("a balloon and its block");
        let Some(Created::Layer { id: layer, .. }) = change.created.first() else {
            panic!("{change:?}");
        };

        let mut context = tools.tool_context();
        let read = GetPage
            .call(&mut context, PageArgs { page })
            .await
            .expect("the page");
        let balloon = &read["layers"][0];
        let bounds = json!({"x": 10.0, "y": 20.0, "width": 40.0, "height": 20.0});
        assert_eq!(balloon["bounds"], bounds);
        assert!(balloon.get("outline").is_none(), "{balloon}");
        let inside = &balloon["children"][0];
        assert!(inside.get("attributes").is_none(), "{inside}");
        // A span's marks share their name with a layer's attributes.
        let marks = &inside["source"]["content"][0]["attributes"];
        assert_eq!(*marks, json!({"stroke_width": 8.0}));

        let whole = GetLayer
            .call(&mut context, LayerArgs { layer: *layer })
            .await
            .expect("the balloon");
        assert_eq!(whole["outline"], "M10 20 H50 V40 H10 Z");
        assert_eq!(whole["children"][0], *inside);
    }

    #[tokio::test]
    async fn rich_text_is_written_as_the_schema_offers_it_and_read_back() {
        let (_dir, tools) = open();
        let page = add_page(&tools, 100, 100);
        let spans = json!([
            {"insert": "The "},
            {"insert": "Holy Sword", "ruby": "Excalibur", "attributes": {"weight": 700}},
            {"insert": " rises"},
        ]);
        let args = json!({"label": "Letter", "ops": [
            {"op": "add_layer", "id": "$block", "page": page, "index": 0,
             "layer": {"kind": "block", "source": {}}},
            {"op": "set_rich_text", "layer": "$block", "spans": spans},
        ]});
        assert_eq!(refusal(&Edit.parameters(), &args), None);
        let mut context = tools.tool_context();
        Edit.call(&mut context, serde_json::from_value(args).expect("an edit"))
            .await
            .expect("the block is lettered");
        let read = GetPage
            .call(&mut context, PageArgs { page })
            .await
            .expect("the page");
        let content = &read["layers"][0]["translation"]["content"];
        assert_eq!(*content, spans, "{read}");
    }

    #[tokio::test]
    async fn an_edit_is_one_undo_step_under_its_label() {
        let (_dir, tools) = open();
        let page = add_page(&tools, 100, 100);
        let before = tools.session.lock().history().steps.len();
        let layer =
            json!({"op": "add_layer", "page": page, "index": 0, "layer": {"kind": "raster"}});
        let args = json!({"label": "Add rasters", "ops": [layer, layer]});
        Edit.call(
            &mut tools.tool_context(),
            serde_json::from_value(args).expect("an edit"),
        )
        .await
        .expect("the layers are added");
        let history = tools.session.lock().history();
        assert_eq!(history.steps.len(), before + 1);
        assert_eq!(
            history.steps.last().map(String::as_str),
            Some("Add rasters")
        );
    }

    #[tokio::test]
    async fn an_edit_refuses_a_stale_expected_revision() {
        let (_dir, tools) = open();
        let page = add_page(&tools, 100, 100);
        let stale = tools.session.lock().revision();
        add_page(&tools, 100, 100);
        let args = json!({
            "label": "stale edit",
            "expected_revision": stale,
            "ops": [{"op": "add_layer", "page": page, "index": 0, "layer": {"kind": "raster"}}]
        });
        let error = Edit
            .call(
                &mut tools.tool_context(),
                serde_json::from_value(args).expect("an edit"),
            )
            .await
            .expect_err("the revision is stale");
        assert!(
            error.to_string().contains("project revision changed"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_run_is_waited_for_to_its_end() {
        // The project has no pages, so detection loads no model.
        let (_dir, tools) = open();
        let args = json!({"target": "project", "stages": ["detect"]});
        let started = Run
            .call(
                &mut tools.tool_context(),
                serde_json::from_value(args).expect("a run"),
            )
            .await
            .expect("the run starts");
        let run = RunId(started.parse().expect("the run's id"));
        let events = Wait
            .call(&mut tools.tool_context(), WaitArgs { run: Some(run) })
            .await
            .expect("the run's events");
        assert_eq!(
            events.as_array().and_then(|items| items.last()).cloned(),
            Some(json!({"kind": "ended", "run": run, "outcome": {"kind": "done"}}))
        );
        let summary = Wait
            .call(&mut tools.tool_context(), WaitArgs { run: None })
            .await
            .expect("run summary");
        assert_eq!(summary["runs"][0]["run"], json!(run));
        assert_eq!(summary["runs"][0]["active"], false);
        assert_eq!(summary["runs"][0]["outcome"], json!({"kind": "done"}));
        assert_eq!(summary["project_id"], json!(tools.session.lock().id()));
        let (_other_dir, mut other) = open();
        other.pipeline = tools.pipeline.clone();
        let mut context = other.tool_context();
        let summary = Wait
            .call(&mut context, WaitArgs { run: None })
            .await
            .unwrap();
        assert_eq!(summary["runs"], json!([]));
        assert!(
            Wait.call(&mut context, WaitArgs { run: Some(run) })
                .await
                .is_err()
        );
    }

    async fn view(tools: &Tools, args: Value) -> Result<DynamicImage, ToolExecutionError> {
        let args = serde_json::from_value(args).expect("a view's arguments");
        let view = View.call(&mut tools.tool_context(), args).await?;
        let ToolResultContent::Image(image) = view else {
            panic!("{view:?}");
        };
        assert_eq!(image.media_type, Some(ImageMediaType::JPEG));
        let DocumentSourceKind::Base64(data) = &image.data else {
            panic!("{:?}", image.data);
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .expect("base 64");
        Ok(image::load_from_memory(&bytes).expect("a JPEG"))
    }

    #[tokio::test]
    async fn a_review_distinguishes_preserved_lettering_from_an_explicit_clean_plate()
    -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let mut bytes = Vec::new();
        image::RgbImage::from_fn(80, 40, |x, y| {
            if (15..25).contains(&y) && ((15..25).contains(&x) || (55..65).contains(&x)) {
                Rgb([0u8; 3])
            } else {
                Rgb([255; 3])
            }
        })
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
        let scan = Hash::of(&bytes);
        let mut ops = vec![Op::AddFile { bytes }];
        for op in [
            json!({"op":"add_page","index":0,"id":"$p","background":scan}),
            json!({"op":"add_layer","id":"$s","page":"$p","index":0,"layer":{
                "kind":"block","role":"sfx","source":{"content":"Bang"}
            }}),
            json!({"op":"update_layer","layer":"$s","patch":{"mask":{"offset":{"x":15,"y":15}}}}),
            json!({"op":"write_pixels","layer":"$s.mask","rect":{"x":0,"y":0,"width":10,"height":10},"pixels":vec![255;100]}),
            json!({"op":"add_layer","id":"$b","page":"$p","index":1,"layer":{"kind":"block","source":{}}}),
            json!({"op":"write_pixels","layer":"$b.mask","rect":{"x":55,"y":15,"width":10,"height":10},"pixels":vec![255;100]}),
        ] {
            ops.push(serde_json::from_value(op)?);
        }
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed".into(),
            ops,
        })?;
        let page = change.pages.added[0];
        let block = tools.session.lock().project().blocks(page)?[0].0;
        koharu_pipeline::save_project_profile(
            tools.session.lock().path(),
            &koharu_pipeline::ProjectTranslationProfile {
                sfx: koharu_pipeline::SfxPolicy::KeepOriginal,
                ..Default::default()
            },
        )?;
        let mut context = tools.tool_context();
        for (stages, clean) in [
            (vec!["inpaint", "translate"], false),
            (vec!["inpaint"], true),
        ] {
            let run = Run
                .call(
                    &mut context,
                    serde_json::from_value(json!({"target":"project","stages":stages}))?,
                )
                .await?;
            let events = Wait
                .call(
                    &mut context,
                    WaitArgs {
                        run: Some(RunId(run.parse()?)),
                    },
                )
                .await?;
            assert_eq!(
                events
                    .as_array()
                    .and_then(|items| items.last())
                    .and_then(|e| e["outcome"]["kind"].as_str()),
                Some("done"),
                "{events:?}"
            );
            let report = ReviewPage
                .call(&mut context, serde_json::from_value(json!({"page":page}))?)
                .await?;
            for entry in report["blocks"].as_array().unwrap() {
                assert_eq!(entry["cleanup"], clean);
                assert_eq!(
                    entry["flags"],
                    if clean && entry["role"] == "sfx" {
                        json!(["original_modified", "cleanup_without_translation"])
                    } else if clean {
                        json!(["cleanup_without_translation"])
                    } else {
                        json!([])
                    }
                );
            }
            let image = view(&tools, json!({"page":page,"mode":"unlettered"}))
                .await?
                .to_rgb8();
            for x in [320, 960] {
                assert_eq!(image.get_pixel(x, 320)[0] > 128, clean);
            }
        }
        let mask = view(
            &tools,
            json!({"page":page,"mode":{"mask":block},
            "region":{"x":10,"y":10,"width":20,"height":20}}),
        )
        .await?
        .to_rgb8();
        let pixel = mask.get_pixel(640, 640);
        assert!(pixel[0] > 130 && pixel[1] < 30, "{pixel:?}");
        assert!(
            view(
                &tools,
                json!({"page":page,"expected_revision":change.revision})
            )
            .await
            .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn review_page_flags_layout_issues_and_view_checks_modes() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(120, 80, Rgb([255; 3]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
        let scan = Hash::of(&bytes);
        let ops: Vec<Op> = vec![
            Op::AddFile { bytes },
            serde_json::from_value(
                json!({"op":"add_page","id":"$p1","index":0,"background":scan}),
            )?,
            serde_json::from_value(
                json!({"op":"add_page","id":"$p2","index":1,"size":{"width":80,"height":80}}),
            )?,
            serde_json::from_value(
                json!({"op":"add_layer","id":"$group","page":"$p1","index":0,"layer":{"kind":"group"}}),
            )?,
            // Visible translated block with mask and no cleanup -> translation_without_cleanup.
            serde_json::from_value(json!({
                "op":"add_layer","id":"$no_clean","page":"$p1","index":1,
                "layer":{"kind":"block","source":{"content":"hi"},"translation":{
                    "content":"你好",
                    "frame":{"box":{"bounds":{"x":10.0,"y":10.0,"width":80.0,"height":40.0}}},
                    "style":{"chars":{"size":20.0,"fill":[0.0,0.0,0.0,1.0]}}
                }}
            }))?,
            serde_json::from_value(
                json!({"op":"write_pixels","layer":"$no_clean.mask","rect":{"x":10,"y":10,"width":8,"height":8},"pixels":vec![255;64]}),
            )?,
            // Visible block with cleanup, disabled mask, overflow, outside_page, and overlap with $no_clean.
            serde_json::from_value(json!({
                "op":"add_layer","id":"$bad","page":"$p1","index":2,
                "layer":{"kind":"block","source":{"content":"long"},"translation":{
                    "content":"OVERFLOWING_TEXT_LINE",
                    "frame":{"box":{"bounds":{"x":95.0,"y":10.0,"width":20.0,"height":14.0}}},
                    "style":{"chars":{"size":20.0,"fill":[0.0,0.0,0.0,1.0]}}
                }}
            }))?,
            serde_json::from_value(
                json!({"op":"update_layer","layer":"$bad","patch":{"mask":{"visible":false}}}),
            )?,
            serde_json::from_value(
                json!({"op":"write_pixels","layer":"$bad.mask","rect":{"x":95,"y":10,"width":8,"height":8},"pixels":vec![255;64]}),
            )?,
            serde_json::from_value(
                json!({"op":"write_pixels","layer":"$bad.cleanup","rect":{"x":95,"y":10,"width":8,"height":8},"pixels": vec![255; 256]}),
            )?,
            // Overlap target touching $no_clean's line box.
            serde_json::from_value(json!({
                "op":"add_layer","id":"$overlap","page":"$p1","index":3,
                "layer":{"kind":"block","source":{"content":"x"},"translation":{
                    "content":"你好",
                    "frame":{"box":{"bounds":{"x":20.0,"y":10.0,"width":80.0,"height":40.0}}},
                    "style":{"chars":{"size":20.0,"fill":[0.0,0.0,0.0,1.0]}}
                }}
            }))?,
            serde_json::from_value(
                json!({"op":"write_pixels","layer":"$overlap.cleanup","rect":{"x":20,"y":10,"width":8,"height":8},"pixels": vec![255; 256]}),
            )?,
            serde_json::from_value(
                json!({"op":"add_layer","id":"$other","page":"$p2","index":0,"layer":{"kind":"block","source":{}}}),
            )?,
        ];
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed review".into(),
            ops,
        })?;
        let p1 = change.pages.added[0];
        let (group, no_clean, bad, overlap, other) = {
            let session = tools.session.lock();
            let project = session.project();
            let p1_layers = &project.page(p1)?.layers;
            let p2_layers = &project.page(change.pages.added[1])?.layers;
            (
                p1_layers[0].id,
                p1_layers[1].id,
                p1_layers[2].id,
                p1_layers[3].id,
                p2_layers[0].id,
            )
        };

        let schema = View.parameters();
        for valid in [
            json!({"page": p1}),
            json!({"page": p1, "mode": "rendered"}),
            json!({"page": p1, "mode": "original"}),
            json!({"page": p1, "mode": "unlettered"}),
            json!({"page": p1, "mode": {"mask": no_clean}}),
        ] {
            assert_eq!(refusal(&schema, &valid), None, "{valid}");
        }
        for invalid in [
            json!({"page": p1, "original": true}),
            json!({"page": p1, "mode": "heatmap"}),
        ] {
            assert!(refusal(&schema, &invalid).is_some(), "{invalid}");
        }

        let err = view(&tools, json!({"page": p1, "mode": {"mask": group}}))
            .await
            .expect_err("group is not a block");
        assert_eq!(err.message(), "mask requires a block");
        let err = view(&tools, json!({"page": p1, "mode": {"mask": other}}))
            .await
            .expect_err("block on another page");
        assert_eq!(err.message(), "the block belongs to another page");

        // Rendered includes dark translation glyphs; unlettered hides them over white paper.
        let region = json!({"x": 10, "y": 10, "width": 80, "height": 40});
        let rendered = view(
            &tools,
            json!({"page": p1, "mode": "rendered", "region": region}),
        )
        .await?
        .to_rgb8();
        let unlettered = view(
            &tools,
            json!({"page": p1, "mode": "unlettered", "region": region}),
        )
        .await?
        .to_rgb8();
        assert!(
            rendered
                .pixels()
                .any(|p| p[0] < 100 && p[1] < 100 && p[2] < 100)
        );
        assert!(
            unlettered
                .pixels()
                .all(|p| p[0] > 240 && p[1] > 240 && p[2] > 240)
        );

        let mut context = tools.tool_context();
        let report = ReviewPage
            .call(&mut context, serde_json::from_value(json!({"page":p1}))?)
            .await?;
        let flags = |id: LayerId| -> Vec<String> {
            report["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["block"] == json!(id))
                .unwrap()["flags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|flag| flag.as_str().unwrap().to_owned())
                .collect()
        };
        assert!(
            flags(no_clean).contains(&"translation_without_cleanup".to_owned()),
            "{report}"
        );
        let bad_flags = flags(bad);
        for expected in ["disabled_mask", "overflow", "outside_page"] {
            assert!(
                bad_flags.contains(&expected.to_owned()),
                "{expected}: {report}"
            );
        }
        let overlaps = report["overlaps"].as_array().unwrap();
        assert!(
            overlaps
                .iter()
                .any(|pair| pair == &json!([no_clean, overlap])
                    || pair == &json!([overlap, no_clean])),
            "{report}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn edit_preview_checks_layout_without_mutating_project() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let page = add_page(&tools, 100, 80);
        let initial_rev = tools.session.lock().revision();
        let initial_steps = tools.session.lock().history().steps.len();

        let args = json!({
            "label": "preview block",
            "preview_page": page,
            "expected_revision": initial_rev,
            "ops": [{
                "op": "add_layer",
                "page": page,
                "index": 0,
                "layer": {
                    "kind": "block",
                    "source": {"content": "hello"},
                    "translation": {
                        "content": "VERY_LONG_OVERFLOWING_TEXT",
                        "frame": {"box": {"bounds": {"x": 80.0, "y": 10.0, "width": 15.0, "height": 14.0}}},
                        "style": {"chars": {"size": 20.0, "fill": [0.0, 0.0, 0.0, 1.0]}}
                    }
                }
            }]
        });
        let preview = Edit
            .call(&mut tools.tool_context(), serde_json::from_value(args)?)
            .await?;
        assert_eq!(preview["preview"], true);
        let flags: Vec<&str> = preview["blocks"][0]["flags"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(flags.contains(&"overflow"), "{preview}");
        assert!(flags.contains(&"outside_page"), "{preview}");
        assert_eq!(tools.session.lock().revision(), initial_rev);
        assert_eq!(tools.session.lock().history().steps.len(), initial_steps);
        assert!(tools.session.lock().project().page(page)?.layers.is_empty());

        add_page(&tools, 50, 50);
        let stale = json!({
            "label": "stale preview",
            "preview_page": page,
            "expected_revision": initial_rev,
            "ops": []
        });
        assert!(
            Edit.call(&mut tools.tool_context(), serde_json::from_value(stale)?)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn view_compare_stitches_original_unlettered_and_rendered() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let blank_page = add_page(&tools, 40, 40);
        let err = view(&tools, json!({"page": blank_page, "mode": "compare"}))
            .await
            .expect_err("no scan");
        assert_eq!(err.message(), "the page has no scan");

        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(60, 40, Rgb([20, 180, 20]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
        let scan = Hash::of(&bytes);
        let ops: Vec<Op> = vec![
            Op::AddFile { bytes },
            serde_json::from_value(json!({"op":"add_page","id":"$p","index":0,"background":scan}))?,
            serde_json::from_value(json!({
                "op":"add_layer","id":"$b","page":"$p","index":0,
                "layer":{"kind":"block","source":{"content":"a"},"translation":{
                    "content":"■■■",
                    "frame":{"box":{"bounds":{"x":5.0,"y":5.0,"width":50.0,"height":30.0}}},
                    "style":{"chars":{"size":24.0,"fill":[0.0,0.0,0.0,1.0]}}
                }}
            }))?,
            serde_json::from_value(json!({
                "op":"write_pixels","layer":"$b.mask","rect":{"x":0,"y":0,"width":60,"height":40},"pixels":vec![255;2400]
            }))?,
            serde_json::from_value(json!({
                "op":"write_pixels","layer":"$b.cleanup","rect":{"x":0,"y":0,"width":60,"height":40},"pixels":vec![255;9600]
            }))?,
        ];
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed compare".into(),
            ops,
        })?;
        let page = change.pages.added[0];
        let strip = view(&tools, json!({"page": page, "mode": "compare"}))
            .await?
            .to_rgb8();
        let w = strip.width();
        let h = strip.height();
        let orig = strip.get_pixel(w / 6, h / 2);
        assert!(orig[1] > orig[0] + 60 && orig[1] > orig[2] + 60, "{orig:?}");
        let middle_all_white = (w / 3 + 30..2 * w / 3 - 30).step_by(8).all(|x| {
            let p = strip.get_pixel(x, h / 2);
            p[0] > 235 && p[1] > 235 && p[2] > 235
        });
        assert!(middle_all_white, "unlettered panel should be clean white");
        let right_has_dark = (2 * w / 3 + 10..w - 10).step_by(4).any(|x| {
            (h / 4..3 * h / 4)
                .step_by(4)
                .any(|y| strip.get_pixel(x, y)[0] < 80)
        });
        assert!(right_has_dark, "rendered panel should contain dark text");
        Ok(())
    }

    #[tokio::test]
    async fn review_page_flags_missing_glyphs_and_review_project_summarizes_pages()
    -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let ops: Vec<Op> = serde_json::from_value(json!([
            {"op":"add_page","id":"$fresh","index":0,"size":{"width":100,"height":100}},
            {"op":"add_page","id":"$unrec","index":1,"size":{"width":100,"height":100}},
            {"op":"add_layer","page":"$unrec","index":0,"layer":{"kind":"block","role":"sfx","source":{"content":""}}},
            {"op":"add_page","id":"$flagged","index":2,"size":{"width":100,"height":100}},
            {"op":"add_layer","id":"$miss","page":"$flagged","index":0,"layer":{
                "kind":"block","source":{"content":"x"},
                "translation":{
                    "content":"\u{E000}",
                    "frame":{"box":{"bounds":{"x":10.0,"y":10.0,"width":60.0,"height":40.0}}},
                    "style":{"chars":{"size":18.0,"fill":[0.0,0.0,0.0,1.0]}}
                }
            }},
            {"op":"write_pixels","layer":"$miss.mask","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;16]},
            {"op":"write_pixels","layer":"$miss.cleanup","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;64]},
            {"op":"add_page","id":"$ready","index":3,"size":{"width":100,"height":100}},
            {"op":"add_layer","id":"$ok","page":"$ready","index":0,"layer":{
                "kind":"block","source":{"content":"hi"},
                "translation":{
                    "content":"你好",
                    "frame":{"box":{"bounds":{"x":10.0,"y":10.0,"width":60.0,"height":40.0}}},
                    "style":{"chars":{"size":18.0,"fill":[0.0,0.0,0.0,1.0]}}
                }
            }},
            {"op":"write_pixels","layer":"$ok.mask","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;16]},
            {"op":"write_pixels","layer":"$ok.cleanup","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;64]}
        ]))?;
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed project".into(),
            ops,
        })?;
        let [fresh, unrec, flagged, ready] = [
            change.pages.added[0],
            change.pages.added[1],
            change.pages.added[2],
            change.pages.added[3],
        ];
        let mut context = tools.tool_context();
        let page_report = ReviewPage
            .call(
                &mut context,
                serde_json::from_value(json!({"page":flagged}))?,
            )
            .await?;
        let block = &page_report["blocks"][0];
        assert_eq!(block["role"], "text");
        assert_eq!(block["translated"], true);
        assert!(
            block["flags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "missing_glyphs"),
            "{page_report}"
        );
        assert!(
            block["uncovered"]
                .as_array()
                .unwrap()
                .contains(&json!("\u{E000}"))
        );

        let all = ReviewProject
            .call(
                &mut context,
                ReviewProjectArgs {
                    plan: None,
                    pages: None,
                    only_flagged: None,
                },
            )
            .await?;
        assert_eq!(all["totals"]["pages"], 4);
        assert_eq!(all["totals"]["fresh"], 1);
        assert_eq!(all["totals"]["needs_recognition"], 1);
        assert_eq!(all["totals"]["needs_review"], 1);
        assert_eq!(all["totals"]["ready"], 1);
        let state_of = |page: PageId| -> &str {
            all["pages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["page"] == json!(page))
                .unwrap()["state"]
                .as_str()
                .unwrap()
        };
        assert_eq!(state_of(fresh), "fresh");
        assert_eq!(state_of(unrec), "needs_recognition");
        assert_eq!(state_of(flagged), "needs_review");
        assert_eq!(state_of(ready), "ready");

        let only = ReviewProject
            .call(
                &mut context,
                ReviewProjectArgs {
                    plan: None,
                    pages: None,
                    only_flagged: Some(true),
                },
            )
            .await?;
        assert_eq!(only["totals"]["pages"], 4);
        assert_eq!(only["pages"].as_array().unwrap().len(), 2);

        let subset = ReviewProject
            .call(
                &mut context,
                ReviewProjectArgs {
                    plan: None,
                    pages: Some(vec![ready, ready]),
                    only_flagged: None,
                },
            )
            .await?;
        assert_eq!(subset["totals"]["pages"], 1);
        assert_eq!(subset["pages"][0]["page"], json!(ready));

        let missing = PageId(koharu_scene::Uuid::nil());
        assert!(
            ReviewProject
                .call(
                    &mut context,
                    ReviewProjectArgs {
                        plan: None,
                        pages: Some(vec![missing]),
                        only_flagged: None,
                    },
                )
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn chapter_resume_reopens_and_only_repairs_approved_translations() -> anyhow::Result<()> {
        let (dir, tools) = open();
        let mut bytes = Vec::new();
        image::RgbImage::from_fn(320, 200, |x, y| {
            if (45..55).contains(&y) && (45..55).contains(&x) {
                Rgb([0u8; 3])
            } else {
                Rgb([255; 3])
            }
        })
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
        let scan = Hash::of(&bytes);
        let mut ops = vec![Op::AddFile { bytes }];
        let frame = json!({"box":{"bounds":{"x":20,"y":20,"width":100,"height":70}}});
        let seed: Vec<Op> = serde_json::from_value(json!([
            {"op":"add_page","id":"$p","index":0,"background":scan},
            {"op":"add_layer","id":"$done","page":"$p","index":0,"layer":{"kind":"block",
                "source":{"content":"猫","frame":frame},"translation":{"content":"Cat","frame":frame}}},
            {"op":"write_pixels","layer":"$done.mask","rect":{"x":45,"y":45,"width":10,"height":10},"pixels":vec![255;100]},
            {"op":"add_layer","page":"$p","index":1,"layer":{"kind":"block","source":{"content":"犬"}}},
            {"op":"add_layer","page":"$p","index":2,"layer":{"kind":"block","source":{"frame":frame}}},
            {"op":"add_layer","page":"$p","index":3,"layer":{"kind":"block","source":{"content":"Title"},"visible":false,
                "attributes":{"koharu":{"disposition":"preserve"}}}},
            {"op":"add_layer","page":"$p","index":4,"layer":{"kind":"block","source":{"content":"Hidden"},"visible":false}},
            {"op":"add_layer","page":"$p","index":5,"layer":{"kind":"block","source":{"content":"Locked"},"locked":true}},
            {"op":"add_layer","page":"$p","index":6,"layer":{"kind":"block","source":{"content":"Review"},
                "attributes":{"koharu":{"disposition":"review"}}}},
            {"op":"add_page","id":"$empty","index":1,"background":scan},
            {"op":"set_text_check","page":"$empty","result":"no_detections"},
            {"op":"add_page","index":2,"background":scan}
        ]))?;
        ops.extend(seed);
        let change = tools.session.lock().apply(SceneEdit {
            label: "partial chapter".into(),
            ops,
        })?;
        let page = change.pages.added[0];
        let before = tools.session.lock().project();
        let ids: Vec<_> = before.blocks(page)?.iter().map(|(id, _)| *id).collect();
        let plan = || serde_json::from_value::<ReviewProjectArgs>(json!({"plan":true}));
        let mut context = tools.tool_context();
        let start = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(start["revision"], json!(change.revision));
        assert_eq!(
            start["pages"][0]["plan"],
            json!({
                "detect":false,"inpaint":[ids[0]],"translate":[ids[1]],"recognize":[ids[2]],"annotate":[],
                "skip":{"preserved":[ids[3]],"hidden":[ids[4]],"locked":[ids[5]]},"review":[ids[6]]
            }),
            "{start}"
        );
        assert_eq!(start["pages"][1]["state"], "needs_review");
        assert_eq!(start["pages"][1]["plan"]["detect"], false);
        assert_eq!(start["pages"][2]["plan"]["detect"], true);
        let run = |target: Value, stages: Value, revision: &Value| {
            serde_json::from_value::<RunArgs>(
                json!({"resume":true,"target":target,"stages":stages,"expected_revision":revision}),
            )
        };
        let approved = json!({"blocks":[ids[0]]});
        for (target, stages) in [
            (json!("project"), json!(["inpaint"])),
            (json!({"pages":[page]}), json!(["detect"])),
            (json!({"blocks":[ids[0],ids[1]]}), json!(["inpaint"])),
            (json!({"blocks":[ids[1],ids[5]]}), json!(["translate"])),
            (approved.clone(), json!(["translate", "inpaint"])),
        ] {
            assert!(
                Run.call(&mut context, run(target, stages, &start["revision"])?)
                    .await
                    .is_err()
            );
        }
        let repair = |revision: &Value| run(approved.clone(), json!(["inpaint"]), revision);
        assert!(Run.call(&mut context, repair(&Value::Null)?).await.is_err());
        // No await between queueing and the correction on this single-thread
        // runtime. The first read must still honor the approved snapshot.
        let queue = || {
            tools.pipeline.resume(
                Arc::clone(&tools.session),
                Request {
                    target: Target::Blocks(vec![ids[0]]),
                    stages: BTreeSet::from([Stage::Inpaint]),
                    config: None,
                    expected_revision: Some(change.revision.clone()),
                },
                |session, request| validate_resume(session, &tools.renderer, request),
            )
        };
        let queued = queue()?;
        assert!(queue().is_err());
        let empty = change.pages.added[1];
        let check = tools.session.lock().apply(SceneEdit {
            label: "check".into(),
            ops: serde_json::from_value(
                json!([{"op":"set_text_check","page":empty,"result":"no_text"},
                    {"op":"set_text","layer":ids[0],"text":"Kitty"}]),
            )?,
        })?;
        let history = Wait
            .call(&mut context, WaitArgs { run: Some(queued) })
            .await?;
        assert!(
            history
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["conflicts"] == json!([ids[0]])),
            "{history}"
        );
        let status = Wait.call(&mut context, WaitArgs { run: None }).await?;
        assert_eq!(status["runs"][0]["conflicts"][0]["blocks"], json!([ids[0]]));
        let before = tools.session.lock().project();
        assert_eq!(
            before.blocks(page)?[0]
                .1
                .translation
                .as_ref()
                .unwrap()
                .content
                .text(),
            "Kitty"
        );
        assert!(!before.has_pixels(before.blocks(page)?[0].1.cleanup.id));
        assert!(
            Run.call(&mut context, repair(&start["revision"])?)
                .await
                .is_err()
        );
        tools.session.lock().close();
        drop(context);
        drop(tools);

        let session = Session::open(dir.path().join("test.khr"), Default::default())?;
        let tools = Tools::new(
            Arc::new(Mutex::new(session)),
            Pipeline::new(PipelineConfig::default()),
            Renderer::new(),
        );
        let mut context = tools.tool_context();
        let resumed = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(resumed["project_id"], start["project_id"]);
        assert_ne!(resumed["revision"], json!(check.revision));
        assert_eq!(resumed["pages"][1]["state"], "ready");
        assert_eq!(resumed["pages"][1]["plan"]["detect"], false);
        assert!(
            Run.call(&mut context, repair(&json!(check.revision))?)
                .await
                .is_err()
        );
        let trial = Edit.call(&mut context, serde_json::from_value(json!({
            "preview_page":page,"label":"overlap","ops":[{"op":"update_layer","layer":ids[3],
                "patch":{"source":{"frame":frame}}}]
        }))?).await?;
        assert!(
            trial["blocks"][0]["flags"]
                .as_array()
                .unwrap()
                .contains(&json!("mask_over_protected_text"))
        );
        let run = Run
            .call(&mut context, repair(&resumed["revision"])?)
            .await?;
        let events = Wait
            .call(
                &mut context,
                WaitArgs {
                    run: Some(RunId(run.parse()?)),
                },
            )
            .await?;
        assert_eq!(
            events.as_array().unwrap().last().unwrap()["outcome"]["kind"],
            "done",
            "{events}"
        );
        let after = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(after["pages"][0]["plan"]["inpaint"], json!([]), "{after}");
        assert_eq!(
            after["pages"][0]["plan"]["skip"]["replaced"],
            json!([ids[0]])
        );
        assert_eq!(after["totals"]["cleaned"], 1);
        assert!(
            Run.call(&mut context, repair(&after["revision"])?)
                .await
                .is_err()
        );
        let project = tools.session.lock().project();
        assert_eq!(
            before.blocks(page)?[0].1.translation,
            project.blocks(page)?[0].1.translation
        );
        for &id in &ids[1..] {
            assert_eq!(before.layer(id)?, project.layer(id)?);
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_annotation_is_one_edit_and_a_missing_note_goes_to_review() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let page = add_page(&tools, 320, 200);
        koharu_pipeline::save_project_profile(
            tools.session.lock().path(),
            &koharu_pipeline::ProjectTranslationProfile {
                sfx: SfxPolicy::Annotate,
                ..Default::default()
            },
        )?;
        let mut context = tools.tool_context();
        tools.session.lock().apply(SceneEdit {
            label: "sound".into(),
            ops: serde_json::from_value(json!([
                {"op":"add_layer","page":page,"index":0,"layer":{"kind":"block","role":"sfx","source":{"content":"ドン"}}}
            ]))?,
        })?;
        let block = tools.session.lock().project().blocks(page)?[0].0;
        let plan = || serde_json::from_value::<ReviewProjectArgs>(json!({"plan":true}));
        let start = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(start["pages"][0]["plan"]["annotate"], json!([block]));
        let note = |link: &str, preview: bool| {
            serde_json::from_value::<EditArgs>(json!({
            "label":"add note","expected_revision":start["revision"],"preview_page":preview.then_some(page),"ops":[
                {"op":"add_layer","id":"$note","page":page,"index":1,"layer":{"kind":"text","content":"Boom",
                    "frame":{"box":{"bounds":{"x":40,"y":20,"width":140,"height":80}}}}},
                {"op":"set_attribute","layer":block,"namespace":"koharu","key":"disposition","value":{"annotate":link}}
            ]}))
        };
        assert!(
            Edit.call(&mut context, note("$missing", false)?)
                .await
                .is_err()
        );
        let mut overlapping = note("$note", true)?;
        overlapping.ops.push(Op::UpdateLayer{
            layer:block.into(),patch:json!({"source":{"frame":{"box":{"bounds":{"x":40,"y":20,"width":140,"height":80}}}}})
        });
        let preview = Edit.call(&mut context, overlapping).await?;
        assert_eq!(
            preview["blocks"][0]["flags"],
            json!(["annotation_over_original"])
        );
        let preview = Edit.call(&mut context, note("$note", true)?).await?;
        assert_eq!(preview["state"], "ready", "{preview}");
        assert_eq!(tools.session.lock().project().layers_of(page)?.len(), 1);
        Edit.call(&mut context, note("$note", false)?).await?;
        assert!(
            Edit.call(&mut context, note("$note", false)?)
                .await
                .is_err()
        );
        let done = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(done["pages"][0]["plan"]["annotate"], json!([]));
        assert_eq!(done["totals"]["annotated"], 1);
        let project = tools.session.lock().project();
        assert_eq!(project.layers_of(page)?.len(), 2);
        let Some(Disposition::Annotate(id)) = project.layer(block)?.disposition() else {
            panic!("missing binding")
        };
        tools.session.lock().apply(SceneEdit {
            label: "remove note".into(),
            ops: vec![Op::RemoveLayer { layer: id.into() }],
        })?;
        let broken = ReviewProject.call(&mut context, plan()?).await?;
        assert_eq!(broken["pages"][0]["plan"]["review"], json!([block]));
        assert_eq!(broken["pages"][0]["flags"]["missing_annotation"], 1);
        assert_eq!(broken["pages"][0]["plan"]["annotate"], json!([]));
        Ok(())
    }

    #[tokio::test]
    async fn a_scan_check_finds_missed_and_misclassified_lettering_without_changing_the_plan()
    -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let mut context = tools.tool_context();
        let change = tools.session.lock().apply(SceneEdit {
            label: "review".into(),
            ops: serde_json::from_value(json!([
                {"op":"add_page","id":"$p","index":0,"size":{"width":200,"height":100}},
                {"op":"add_layer","page":"$p","index":0,"id":"$a","layer":{
                    "kind":"block","source":{"frame":{"box":{"bounds":{"x":0,"y":0,"width":40,"height":40}}},
                        "transform":[[1,0,10],[0,1,10]]}
                }},
                {"op":"add_layer","page":"$p","index":1,"id":"$b","layer":{
                    "kind":"block","role":"sfx","source":{"frame":{"path":{"path":"M30 10 L90 10 L30 70 Z"}}}
                }},
                {"op":"set_attribute","layer":"$a","namespace":"koharu","key":"disposition","value":"preserve"},
                {"op":"set_attribute","layer":"$b","namespace":"koharu","key":"disposition","value":"preserve"}
            ]))?,
        })?;
        let page = change.pages.added[0];
        let args = |points: Value| {
            serde_json::from_value(json!({
                "page":page, "scan_points":points, "expected_revision":change.revision,
            }))
        };
        let check = ReviewPage
            .call(
                &mut context,
                args(json!([
                    {"x":15,"y":15,"role":"sfx"},
                    {"x":35,"y":15,"role":"text"},
                    {"x":75,"y":60,"role":"sfx"},
                    {"x":60,"y":15,"role":"sfx"},
                    {"x":5,"y":5,"role":"text"}
                ]))?,
            )
            .await?;
        assert_eq!(check["state"], "needs_review");
        let checks = &check["scan_checks"];
        assert_eq!(checks[0]["issue"], "role_mismatch");
        assert_eq!(checks[1]["issue"], "multiple_blocks");
        assert_eq!(checks[1]["blocks"].as_array().unwrap().len(), 2);
        assert_eq!(checks[2]["issue"], "missing_block");
        assert!(checks[3]["issue"].is_null());
        assert_eq!(checks[4]["issue"], "missing_block");
        let plan = ReviewProject
            .call(&mut context, serde_json::from_value(json!({"plan":true}))?)
            .await?;
        assert_eq!(plan["revision"], json!(change.revision));
        assert_eq!(plan["pages"][0]["state"], "ready");
        assert_eq!(
            plan["pages"][0]["plan"]["skip"]["preserved"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            ReviewPage
                .call(&mut context, args(json!([{"x":200,"y":20,"role":"text"}]))?)
                .await
                .is_err()
        );
        add_page(&tools, 10, 10);
        assert!(
            ReviewPage
                .call(&mut context, args(json!([{"x":20,"y":20,"role":"text"}]))?)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn scan_points_require_full_mask_coverage_only_for_marked_strokes() -> anyhow::Result<()>
    {
        let (_dir, tools) = open();
        let mut context = tools.tool_context();
        let change = tools.session.lock().apply(SceneEdit {
            label: "offset mask".into(),
            ops: serde_json::from_value(json!([
                {"op":"add_page","id":"$p","index":0,"size":{"width":100,"height":100}},
                {"op":"add_layer","page":"$p","index":0,"id":"$b","layer":{
                    "kind":"block","source":{"frame":{"box":{"bounds":{"x":0,"y":0,"width":40,"height":40}}}}
                }},
                {"op":"update_layer","layer":"$b","patch":{"mask":{"offset":{"x":10,"y":20}}}},
                {"op":"write_pixels","layer":"$b.mask","rect":{"x":1,"y":2,"width":3,"height":1},"pixels":[255,0,254]}
            ]))?,
        })?;
        let page = change.pages.added[0];
        let args = || {
            serde_json::from_value(json!({"page":page, "scan_points":[
                {"x":11.9,"y":22.8,"role":"text","require_mask":true},
                {"x":12,"y":22,"role":"text","require_mask":true},
                {"x":13,"y":22,"role":"text","require_mask":true},
                {"x":12,"y":22,"role":"text"},
                {"x":1,"y":2,"role":"text","require_mask":true},
                {"x":12,"y":22,"role":"sfx","require_mask":true}
            ]}))
        };
        let report = ReviewPage.call(&mut context, args()?).await?;
        let checks = &report["scan_checks"];
        assert_eq!(checks[0]["issue"], Value::Null);
        assert_eq!(checks[1]["issue"], "mask_gap");
        assert_eq!(checks[2]["issue"], "mask_gap");
        assert_eq!(checks[3]["issue"], Value::Null);
        assert_eq!(checks[4]["issue"], "mask_gap");
        assert_eq!(checks[5]["issue"], "role_mismatch");

        let id = tools.session.lock().project().blocks(page)?[0].0;
        for mask in [
            json!({"visible":false}),
            json!({"visible":true,"mode":"subtract"}),
        ] {
            tools.session.lock().apply(SceneEdit {
                label: "disable coverage".into(),
                ops: vec![Op::UpdateLayer {
                    layer: id.into(),
                    patch: json!({"mask":mask}),
                }],
            })?;
            let report = ReviewPage.call(&mut context, args()?).await?;
            assert_eq!(report["scan_checks"][0]["issue"], "mask_gap");
        }
        Ok(())
    }

    #[tokio::test]
    async fn recovery_requires_a_decision_for_every_visible_block() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let mut context = tools.tool_context();
        let change = tools.session.lock().apply(SceneEdit {
            label: "partially translated".into(),
            ops: serde_json::from_value(json!([
                {"op":"add_page","id":"$p","index":0,"size":{"width":200,"height":100}},
                {"op":"add_layer","page":"$p","index":0,"id":"$done","layer":{
                    "kind":"block","source":{"content":"猫"},"translation":{
                        "content":"Cat","frame":{"box":{"bounds":{"x":10,"y":10,"width":80,"height":60}}}
                    }
                }},
                {"op":"write_pixels","layer":"$done.mask","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;16]},
                {"op":"write_pixels","layer":"$done.cleanup","rect":{"x":10,"y":10,"width":4,"height":4},"pixels":vec![255;64]},
                {"op":"add_layer","page":"$p","index":1,"layer":{"kind":"block","source":{"content":"犬"}}}
            ]))?,
        })?;
        let page = change.pages.added[0];
        let project = tools.session.lock().project();
        let blocks = project.blocks(page)?;
        let (done, other) = (blocks[0].0, blocks[1].0);
        let review = |ops: Value| -> anyhow::Result<Value> {
            let mut session = tools.session.lock();
            session.apply(SceneEdit {
                label: "review".into(),
                ops: serde_json::from_value(ops)?,
            })?;
            Ok(review_page_in(
                &session,
                &session.project(),
                &tools.renderer,
                page,
                SfxPolicy::Translate,
            )?
            .value)
        };
        let flagged = ReviewProject
            .call(
                &mut context,
                ReviewProjectArgs {
                    plan: None,
                    pages: None,
                    only_flagged: Some(true),
                },
            )
            .await?;
        assert_eq!(flagged["pages"][0]["state"], "in_progress");
        assert_eq!(flagged["totals"]["pending"], 1);
        let preserve = json!({"op":"set_attribute","layer":other,"namespace":"koharu","key":"disposition","value":"preserve"});
        assert_eq!(review(json!([preserve]))?["state"], "ready");
        let hidden = review(
            json!([{"op":"update_layer","layer":done,"patch":{"visible":false}},
            {"op":"update_layer","layer":other,"patch":{"visible":false}}]),
        )?;
        assert_eq!(hidden["state"], "needs_review");
        assert_eq!(hidden["blocks"][0]["translated"], false);
        let hold = review(
            json!([{"op":"update_layer","layer":other,"patch":{"visible":true}},
            {"op":"set_attribute","layer":other,"namespace":"koharu","key":"disposition","value":"review"}]),
        )?;
        assert_eq!(hold["state"], "needs_review");
        Ok(())
    }

    #[tokio::test]
    async fn preview_and_commit_check_actual_mask_and_cleanup_pixels() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed".into(),
            ops: serde_json::from_value(json!([
                {"op":"add_page","id":"$p","index":0,"size":{"width":160,"height":100}},
                {"op":"add_layer","page":"$p","index":0,"id":"$b","layer":{
                    "kind":"block","source":{"content":"猫"},"translation":{
                        "content":"Cat","frame":{"box":{"bounds":{"x":10,"y":10,"width":80,"height":60}}}
                    }
                }},
                {"op":"write_pixels","layer":"$b.mask","rect":{"x":10,"y":10,"width":3,"height":1},"pixels":[255,255,255]},
                {"op":"write_pixels","layer":"$b.cleanup","rect":{"x":10,"y":10,"width":3,"height":1},"pixels":vec![255;12]}
            ]))?,
        })?;
        let page = change.pages.added[0];
        let project = tools.session.lock().project();
        let (id, block) = project.blocks(page)?[0];
        let mut context = tools.tool_context();
        let args = |ops: Value| {
            serde_json::from_value(json!({"preview_page":page, "label":"preview", "ops":ops}))
        };
        let normal = ReviewPage
            .call(&mut context, serde_json::from_value(json!({"page":page}))?)
            .await?;
        assert_eq!(normal["state"], "ready", "{normal}");
        for patch in [
            json!({"cleanup":{"opacity":0.0}}),
            json!({"cleanup":{"offset":{"x":1,"y":0}}}),
            json!({"mask":{"offset":{"x":300,"y":0}}}),
            json!({"mask":{"mode":"subtract"}}),
        ] {
            let trial = Edit
                .call(
                    &mut context,
                    args(json!([{"op":"update_layer","layer":id,"patch":patch}]))?,
                )
                .await?;
            assert_eq!(trial["state"], "needs_review", "{trial}");
            assert_eq!(trial["blocks"][0]["cleanup"], false);
        }
        tools.session.lock().apply(SceneEdit {
            label: "hole".into(),
            ops: vec![Op::WritePixels {
                layer: block.cleanup.id.into(),
                rect: koharu_scene::Rect {
                    x: 11,
                    y: 10,
                    width: 1,
                    height: 1,
                },
                pixels: vec![0; 4],
            }],
        })?;
        let trial = ReviewPage
            .call(&mut context, serde_json::from_value(json!({"page":page}))?)
            .await?;
        assert_eq!(trial["blocks"][0]["cleanup"], false);
        let ops = json!([
            {"op":"duplicate_layer","layer":id,"id":"$copy"},
            {"op":"update_layer","layer":"$copy","patch":{"mask":{"offset":{"x":20,"y":0}}}},
            {"op":"update_layer","layer":id,"patch":{"visible":false}}
        ]);
        let trial = Edit.call(&mut context, args(ops.clone())?).await?;
        tools.session.lock().apply(SceneEdit {
            label: "copy".into(),
            ops: serde_json::from_value(ops)?,
        })?;
        let committed = ReviewPage
            .call(&mut context, serde_json::from_value(json!({"page":page}))?)
            .await?;
        let copy = &trial["blocks"][1];
        assert_eq!(copy["mask"]["x"], 30);
        assert_eq!(copy["mask"], committed["blocks"][1]["mask"]);
        assert_eq!(copy["flags"], json!(["translation_without_cleanup"]));
        assert_eq!(copy["flags"], committed["blocks"][1]["flags"]);
        Ok(())
    }

    #[tokio::test]
    async fn get_texts_filters_by_page_query_and_untranslated() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let ops: Vec<Op> = serde_json::from_value(json!([
            {"op":"add_page","id":"$p1","index":0,"size":{"width":100,"height":100}},
            {"op":"add_layer","page":"$p1","index":0,"layer":{"kind":"block","source":{"content":"Hello Hero"},"translation":{"content":"你好勇者"}}},
            {"op":"add_layer","page":"$p1","index":1,"layer":{"kind":"block","source":{"content":"Open text"}}},
            {"op":"add_page","id":"$p2","index":1,"size":{"width":100,"height":100}},
            {"op":"add_layer","page":"$p2","index":0,"layer":{"kind":"block","source":{"content":"Another hero"}}}
        ]))?;
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed texts".into(),
            ops,
        })?;
        let (p1, p2) = (change.pages.added[0], change.pages.added[1]);
        let mut context = tools.tool_context();

        let matched = GetTexts
            .call(
                &mut context,
                TextsArgs {
                    pages: None,
                    query: Some("HERO".into()),
                    untranslated: None,
                },
            )
            .await?;
        assert_eq!(matched["texts"].as_array().unwrap().len(), 2);

        let scoped = GetTexts
            .call(
                &mut context,
                TextsArgs {
                    pages: Some(vec![p1]),
                    query: None,
                    untranslated: Some(true),
                },
            )
            .await?;
        assert_eq!(scoped["texts"].as_array().unwrap().len(), 1);
        assert_eq!(scoped["texts"][0]["source"], "Open text");

        assert!(
            GetTexts
                .call(
                    &mut context,
                    TextsArgs {
                        pages: Some(vec![PageId(koharu_scene::Uuid::nil())]),
                        query: None,
                        untranslated: None,
                    },
                )
                .await
                .is_err()
        );
        let both = GetTexts
            .call(
                &mut context,
                TextsArgs {
                    pages: Some(vec![p2]),
                    query: Some("hero".into()),
                    untranslated: Some(true),
                },
            )
            .await?;
        assert_eq!(both["texts"].as_array().unwrap().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn relayout_targets_selected_blocks_or_pages_atomically() -> anyhow::Result<()> {
        let (_dir, tools) = open();
        let block = |text: &str, x: f64| {
            json!({
                "kind":"block",
                "source":{"content":"猫","language":"ja","frame":{"box":{"bounds":{"x":x,"y":20.0,"width":60.0,"height":80.0}}}},
                "translation":{"content":text,"language":"en","frame":{"box":{"bounds":{"x":x,"y":20.0,"width":60.0,"height":80.0}}}}
            })
        };
        let ops: Vec<Op> = serde_json::from_value(json!([
            {"op":"add_page","id":"$p1","index":0,"size":{"width":400,"height":400}},
            {"op":"add_layer","page":"$p1","index":0,"layer":block("Cat", 20.0)},
            {"op":"add_layer","page":"$p1","index":1,"layer":block("Dog", 120.0)},
            {"op":"add_layer","page":"$p1","index":2,"layer":{"kind":"group"}},
            {"op":"add_page","id":"$p2","index":1,"size":{"width":400,"height":400}}
        ]))?;
        let change = tools.session.lock().apply(SceneEdit {
            label: "seed relayout".into(),
            ops,
        })?;
        let (p1, p2) = (change.pages.added[0], change.pages.added[1]);
        let (b1, b2, group) = {
            let session = tools.session.lock();
            let project = session.project();
            let layers = &project.page(p1)?.layers;
            (layers[0].id, layers[1].id, layers[2].id)
        };
        let mut context = tools.tool_context();

        let res = Relayout
            .call(
                &mut context,
                RelayoutArgs {
                    target: RelayoutTarget::Blocks(vec![b1]),
                    expected_revision: Some(change.revision.clone()),
                },
            )
            .await?;
        assert_eq!(res["changed_layers"], 1);
        assert_eq!(res["affected_layers"], json!([b1]));
        assert_ne!(res["affected_layers"], json!([b2]));
        let rev_after = res["revision"].clone();

        // Stale revision fails.
        assert!(
            Relayout
                .call(
                    &mut context,
                    RelayoutArgs {
                        target: RelayoutTarget::Pages(vec![p1]),
                        expected_revision: Some(change.revision),
                    },
                )
                .await
                .is_err()
        );
        // Empty and non-block fail.
        assert!(
            Relayout
                .call(
                    &mut context,
                    RelayoutArgs {
                        target: RelayoutTarget::Pages(vec![]),
                        expected_revision: None,
                    },
                )
                .await
                .is_err()
        );
        assert!(
            Relayout
                .call(
                    &mut context,
                    RelayoutArgs {
                        target: RelayoutTarget::Blocks(vec![group]),
                        expected_revision: None,
                    },
                )
                .await
                .is_err()
        );
        // No-op on empty page returns change: null.
        let noop = Relayout
            .call(
                &mut context,
                RelayoutArgs {
                    target: RelayoutTarget::Pages(vec![p2]),
                    expected_revision: Some(serde_json::from_value(rev_after)?),
                },
            )
            .await?;
        assert!(noop["change"].is_null());
        assert_eq!(noop["changed_layers"], 0);
        // Whole-page relayout touches both translated blocks in one step.
        let page_res = Relayout
            .call(
                &mut context,
                RelayoutArgs {
                    target: RelayoutTarget::Pages(vec![p1]),
                    expected_revision: None,
                },
            )
            .await?;
        assert_eq!(page_res["changed_layers"], 2);
        Ok(())
    }

    #[tokio::test]
    async fn a_page_view_fits_in_1280_pixels() {
        let (_dir, tools) = open();
        let page = add_page(&tools, 2000, 3000);
        let view = view(&tools, json!({"page": page})).await.expect("a view");
        assert_eq!(view.width().max(view.height()), 1280);
    }

    /// A block's source is read off the scan, whatever was drawn over it
    /// since.
    #[tokio::test]
    async fn a_view_shows_a_region_of_the_scan_under_the_layers() {
        // Under a red layer, a scan whose left half is green and right blue.
        let (_dir, tools) = open();
        let page = add_page(&tools, 200, 100);
        let region = json!({"x": 100, "y": 20, "width": 60, "height": 120});
        let original = json!({"page": page, "mode": "original", "region": region});
        let error = view(&tools, original.clone()).await.expect_err("no scan");
        assert_eq!(error.message(), "the page has no scan");
        let scan = image::RgbImage::from_fn(200, 100, |x, _| match x < 100 {
            true => Rgb([0, 255, 0]),
            false => Rgb([0, 0, 255]),
        });
        let mut bytes = Vec::new();
        scan.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("a PNG");
        let background = Background {
            file: Hash::of(&bytes),
            visible: true,
            region: None,
        };
        let layer = json!({"op": "add_layer", "page": page, "index": 0, "layer": {
            "kind": "shape", "path": "M0 0 H200 V100 H0 Z", "fill": [1.0, 0.0, 0.0, 1.0],
        }});
        let ops = vec![
            Op::AddFile { bytes },
            Op::SetBackground {
                page: Ref::from(page),
                background: Some(background),
            },
            serde_json::from_value(layer).expect("an op"),
        ];
        tools
            .session
            .lock()
            .apply(koharu_scene::Edit {
                label: "test".to_owned(),
                ops,
            })
            .expect("a scan under a layer");
        // The middle's strongest channel, as a JPEG keeps it.
        let strongest = |view: &DynamicImage| {
            let pixel = view
                .to_rgb8()
                .get_pixel(view.width() / 2, view.height() / 2)
                .0;
            (0..3).max_by_key(|&channel| pixel[channel])
        };
        let scan = view(&tools, original).await.expect("a view");
        // 60 by the 80 of its 120 the page has.
        assert_eq!((scan.width(), scan.height()), (960, 1280));
        assert_eq!(strongest(&scan), Some(2));
        let drawn = view(&tools, json!({"page": page, "region": region}))
            .await
            .expect("a view");
        assert_eq!(strongest(&drawn), Some(0));
        let outside = json!({"x": 200.5, "y": 0, "width": 10, "height": 10});
        let error = view(&tools, json!({"page": page, "region": outside}))
            .await
            .expect_err("outside");
        assert_eq!(error.message(), "the region is outside the page");
    }
}
