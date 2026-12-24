//! One in-app conversation across project changes it initiates. Other
//! project transitions reset it. MCP shares the tools, never the chat.

use std::{
    collections::BTreeSet,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Context as _;
use koharu_agent::{Agent, AgentConfig, Tools, failed};
use koharu_llm::{Context, Size};
use koharu_pipeline::{
    GlossaryCandidate, GlossaryEntry, GlossaryReplacement, ProjectTranslationProfile,
};
use koharu_scene::{Change, PageId, Query, Revision, Session};
use rig_agent::tool::ToolSet;
use rig_core::{
    completion::ToolAnnotations,
    tool::{Tool, ToolContext, ToolExecutionError},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};
use specta::Type;
use tauri::{State, ipc::Channel};
use tokio_util::task::AbortOnDropHandle;
use tracing::Instrument as _;

use super::{Result, export::Export, import::Import};
use crate::app::{App, Lifecycle};

type ToolResult<T> = std::result::Result<T, ToolExecutionError>;

/// The agent's runs, numbered in the order they started.
static RUNS: AtomicU64 = AtomicU64::new(0);

/// The shared desktop tools for the in-app agent and MCP.
pub(crate) fn toolset() -> ToolSet {
    let mut toolset = Tools::toolset();
    toolset.add_tool(Import);
    toolset.add_tool(Export);
    toolset.add_tool(GetTranslationProfile);
    toolset.add_tool(SaveTranslationProfile);
    toolset.add_tool(DiscoverGlossary);
    toolset.add_tool(PreviewGlossary);
    toolset.add_tool(ApplyGlossary);
    toolset.add_tool(NormalizePunctuation);
    toolset.add_tool(RelayoutPage);
    toolset.add_tool(ListProjects);
    toolset.add_tool(CreateProject);
    toolset.add_tool(OpenProject);
    toolset.add_tool(GetOpenProject);
    toolset.add_tool(CloseProject);
    toolset.add_tool(DeleteProject);
    toolset.add_tool(GetMcpStatus);
    toolset
}

#[derive(Default)]
pub(crate) struct Chat {
    run: Option<(u64, AbortOnDropHandle<()>)>,
    conversation: Option<(String, Arc<tokio::sync::Mutex<Agent>>)>,
}

impl Chat {
    pub(crate) fn running(&self, id: u64) -> bool {
        self.run.as_ref().is_some_and(|(run, _)| *run == id)
    }
}

struct DesktopContext {
    app: Weak<App>,
    run: Option<u64>,
}

pub(crate) fn context(app: &Arc<App>, run: Option<u64>) -> ToolContext {
    let app = Arc::downgrade(app);
    let desktop = DesktopContext {
        app: app.clone(),
        run,
    };
    koharu_agent::tool_context(move || {
        let app = app.upgrade()?;
        let current = app.project.lock();
        let project = current.as_ref()?;
        if run.is_some_and(|id| !app.chat.lock().running(id)) {
            return None;
        }
        Some(Tools::new(
            Arc::clone(&project.session),
            app.pipeline.clone(),
            app.renderer.clone(),
        ))
    })
    .with_scope(Arc::new(desktop))
}

fn desktop(context: &ToolContext) -> ToolResult<(Arc<App>, Option<u64>)> {
    let scope = context
        .scope::<DesktopContext>()
        .ok_or_else(|| failed("Koharu desktop context is unavailable"))?;
    let app = scope
        .app
        .upgrade()
        .ok_or_else(|| failed("Koharu is closing"))?;
    Ok((app, scope.run))
}

async fn library<T: Send + 'static>(
    context: &ToolContext,
    action: impl FnOnce(&Lifecycle<'_>) -> anyhow::Result<T> + Send + 'static,
) -> ToolResult<T> {
    let (app, run) = desktop(context)?;
    tokio::task::spawn_blocking(move || action(&app.lifecycle(run)?))
        .await
        .map_err(failed)?
        .map_err(|error| failed(format!("{error:#}")))
}

async fn on_project<T: Send + 'static>(
    context: &ToolContext,
    expected: Option<Revision>,
    action: impl FnOnce(&mut Session) -> anyhow::Result<T> + Send + 'static,
) -> ToolResult<T> {
    let tools = koharu_agent::project(context)?;
    super::scene::with_session(Arc::clone(tools.session()), expected, action)
        .await
        .map_err(failed)
}

fn project_state(name: &str, session: &Session) -> anyhow::Result<Value> {
    Ok(json!({
        "name": name,
        "path": session.path(),
        "revision": session.revision(),
        "project": session.query(Query::GetProject)?,
    }))
}

fn change_output(session: &Session, change: Option<Change>) -> Value {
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
    json!({
        "project_id": session.id(),
        "revision": revision,
        "affected_pages": affected_pages,
        "affected_layers": affected_layers,
        "changed_layers": changed_layers,
        "warnings": [],
        "change": change,
    })
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProjectNameArgs {
    name: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeleteProjectArgs {
    name: String,
    confirm: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("properties" = {}))]
struct EmptyArgs {}

struct ListProjects;
impl Tool for ListProjects {
    const NAME: &'static str = "list_projects";
    type Args = EmptyArgs;
    type Output = Vec<String>;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "List projects in Koharu's library, newest first.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(&self, context: &mut ToolContext, _: EmptyArgs) -> ToolResult<Vec<String>> {
        library(context, |access| access.app.library.list()).await
    }
}

struct GetOpenProject;
impl Tool for GetOpenProject {
    const NAME: &'static str = "get_open_project";
    type Args = EmptyArgs;
    type Output = Option<Value>;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Return the current project's name, path, revision, and page progress, if one is open."
            .into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(&self, context: &mut ToolContext, _: EmptyArgs) -> ToolResult<Option<Value>> {
        library(context, |access| {
            let current = access.app.project.lock();
            current
                .as_ref()
                .map(|project| project_state(&project.name, &project.session.lock()))
                .transpose()
        })
        .await
    }
}

struct CreateProject;
impl Tool for CreateProject {
    const NAME: &'static str = "create_project";
    type Args = ProjectNameArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Create and open a new project by name.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<ProjectNameArgs>()
    }
    async fn call(&self, context: &mut ToolContext, args: ProjectNameArgs) -> ToolResult<Value> {
        library(context, move |access| {
            let session = access.open(&args.name, true)?;
            project_state(&args.name, &session.lock())
        })
        .await
    }
}

struct OpenProject;
impl Tool for OpenProject {
    const NAME: &'static str = "open_project";
    type Args = ProjectNameArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Close the current project and open a project from Koharu's library.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<ProjectNameArgs>()
    }
    async fn call(&self, context: &mut ToolContext, args: ProjectNameArgs) -> ToolResult<Value> {
        library(context, move |access| {
            let session = access.open(&args.name, false)?;
            project_state(&args.name, &session.lock())
        })
        .await
    }
}

struct CloseProject;
impl Tool for CloseProject {
    const NAME: &'static str = "close_project";
    type Args = EmptyArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Close the current project and stop its pipeline.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    async fn call(&self, context: &mut ToolContext, _: EmptyArgs) -> ToolResult<Value> {
        library(context, |access| {
            access.close();
            Ok(json!({"closed": true}))
        })
        .await
    }
}

struct DeleteProject;
impl Tool for DeleteProject {
    const NAME: &'static str = "delete_project";
    type Args = DeleteProjectArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Permanently delete the named project. Set confirm=true only with explicit user confirmation.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<DeleteProjectArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_destructive(true)
    }
    async fn call(&self, context: &mut ToolContext, args: DeleteProjectArgs) -> ToolResult<Value> {
        if !args.confirm {
            return Err(failed("delete_project requires confirm=true"));
        }
        library(context, move |access| {
            access.delete(&args.name)?;
            Ok(json!({"deleted": args.name}))
        })
        .await
    }
}

struct GetMcpStatus;
impl Tool for GetMcpStatus {
    const NAME: &'static str = "get_mcp_status";
    type Args = EmptyArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Return whether Koharu's local MCP server is starting, running, or unavailable.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(&self, context: &mut ToolContext, _: EmptyArgs) -> ToolResult<Value> {
        serde_json::to_value(desktop(context)?.0.mcp_status()).map_err(failed)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProfileArgs {
    profile: ProjectTranslationProfile,
    /// Checks the scene revision, not other changes to the profile.
    expected_revision: Option<Revision>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EntriesArgs {
    entries: Vec<GlossaryEntry>,
    /// Refuse the operation when the project has changed since this revision.
    expected_revision: Option<Revision>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PageArgs {
    page: PageId,
    /// Refuse the operation when the project has changed since this revision.
    expected_revision: Option<Revision>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NormalizeArgs {
    /// The page to normalize. All pages are normalized when this is omitted.
    page: Option<PageId>,
    /// Refuse the operation when the project has changed since this revision.
    expected_revision: Option<Revision>,
}

struct GetTranslationProfile;
impl Tool for GetTranslationProfile {
    const NAME: &'static str = "get_translation_profile";
    type Args = EmptyArgs;
    type Output = ProjectTranslationProfile;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Read the open project's translation profile.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(
        &self,
        c: &mut ToolContext,
        _: EmptyArgs,
    ) -> ToolResult<ProjectTranslationProfile> {
        on_project(c, None, |session| {
            koharu_pipeline::load_project_profile(session.path())
        })
        .await
    }
}
struct SaveTranslationProfile;
impl Tool for SaveTranslationProfile {
    const NAME: &'static str = "save_translation_profile";
    type Args = ProfileArgs;
    type Output = ProjectTranslationProfile;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Save the open project's translation profile.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<ProfileArgs>()
    }
    async fn call(
        &self,
        c: &mut ToolContext,
        a: ProfileArgs,
    ) -> ToolResult<ProjectTranslationProfile> {
        on_project(c, a.expected_revision, move |session| {
            koharu_pipeline::save_project_profile(session.path(), &a.profile)?;
            Ok(a.profile)
        })
        .await
    }
}
struct DiscoverGlossary;
impl Tool for DiscoverGlossary {
    const NAME: &'static str = "discover_glossary_candidates";
    type Args = EmptyArgs;
    type Output = Vec<GlossaryCandidate>;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Find glossary candidates from source text.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EmptyArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(&self, c: &mut ToolContext, _: EmptyArgs) -> ToolResult<Vec<GlossaryCandidate>> {
        on_project(c, None, super::translation::discover).await
    }
}
struct PreviewGlossary;
impl Tool for PreviewGlossary {
    const NAME: &'static str = "preview_glossary_apply";
    type Args = EntriesArgs;
    type Output = Vec<GlossaryReplacement>;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Preview glossary replacements.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EntriesArgs>()
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }
    async fn call(
        &self,
        c: &mut ToolContext,
        a: EntriesArgs,
    ) -> ToolResult<Vec<GlossaryReplacement>> {
        on_project(c, a.expected_revision, move |session| {
            Ok(koharu_pipeline::preview_glossary_apply(
                &session.project(),
                &a.entries,
            ))
        })
        .await
    }
}
struct ApplyGlossary;
impl Tool for ApplyGlossary {
    const NAME: &'static str = "apply_glossary";
    type Args = EntriesArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Apply glossary replacements as one undoable edit.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<EntriesArgs>()
    }
    async fn call(&self, c: &mut ToolContext, a: EntriesArgs) -> ToolResult<Value> {
        on_project(c, a.expected_revision, move |session| {
            let change = super::translation::apply_glossary_edit(session, &a.entries)?;
            Ok(change_output(session, change.map(|(change, _)| change)))
        })
        .await
    }
}
struct NormalizePunctuation;
impl Tool for NormalizePunctuation {
    const NAME: &'static str = "normalize_chinese_punctuation";
    type Args = NormalizeArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Normalize Chinese punctuation on one page, or every page when page is omitted.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<NormalizeArgs>()
    }
    async fn call(&self, c: &mut ToolContext, a: NormalizeArgs) -> ToolResult<Value> {
        on_project(c, a.expected_revision, move |session| {
            let change = super::translation::normalize_punctuation_edit(session, a.page)?;
            Ok(change_output(session, change.map(|(change, _)| change)))
        })
        .await
    }
}
struct RelayoutPage;
impl Tool for RelayoutPage {
    const NAME: &'static str = "relayout_page";
    type Args = PageArgs;
    type Output = Value;
    type Error = ToolExecutionError;
    fn description(&self) -> String {
        "Relayout translated blocks on one page.".into()
    }
    fn parameters(&self) -> Value {
        koharu_agent::schema::<PageArgs>()
    }
    async fn call(&self, c: &mut ToolContext, a: PageArgs) -> ToolResult<Value> {
        on_project(c, a.expected_revision, move |session| {
            let change = super::processing::relayout_edit(session, a.page)?;
            Ok(change_output(session, change.map(|(change, _)| change)))
        })
        .await
    }
}

/// What an agent run tells the panel: the agent's events as they come, then
/// how it ended. A cancelled run tells nothing more.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Event { event: koharu_agent::Event },
    Completed { answer: String },
    Failed { error: String },
}

/// Start a new run, replacing the current one. It may open its first project.
#[tauri::command]
#[specta::specta]
pub async fn run_agent(
    app: State<'_, Arc<App>>,
    prompt: String,
    on_event: Channel<AgentEvent>,
) -> Result<u64> {
    let config: AgentConfig = koharu_config::get()?;
    let model = config
        .model
        .clone()
        .context("no agent model is set in the preferences")?;
    let span = tracing::info_span!("agent run", sentry.op = "agent.run", model,);
    let id = RUNS.fetch_add(1, Ordering::Relaxed) + 1;
    let running = Arc::clone(&app);
    let mut chat = app.chat.lock();
    let task = tokio::spawn(
        async move {
            let events = on_event.clone();
            let result = async {
                let conversation = conversation(&running, &model, id).await?;
                let mut agent = conversation.lock().await;
                agent.set_config(config);
                anyhow::Ok(
                    agent
                        .run(&prompt, context(&running, Some(id)), move |event| {
                            let _ = events.send(AgentEvent::Event { event });
                        })
                        .await?,
                )
            }
            .await;
            let mut chat = running.chat.lock();
            if chat.running(id) {
                let _ = on_event.send(match result {
                    Ok(answer) => AgentEvent::Completed { answer },
                    Err(error) => AgentEvent::Failed {
                        error: format!("{error:#}"),
                    },
                });
                chat.run = None;
            }
        }
        .instrument(span),
    );
    chat.run = Some((id, AbortOnDropHandle::new(task)));
    Ok(id)
}

/// Returns the desktop MCP server's current lifecycle state.
#[tauri::command]
#[specta::specta]
pub fn get_mcp_status(app: State<'_, Arc<App>>) -> crate::events::McpStatus {
    app.mcp_status()
}

#[tauri::command]
#[specta::specta]
pub fn stop_agent(app: State<'_, Arc<App>>, run: u64) {
    let mut chat = app.chat.lock();
    if chat.running(run) {
        chat.run = None;
    }
}

#[tauri::command]
#[specta::specta]
pub fn reset_agent(app: State<'_, Arc<App>>) {
    *app.chat.lock() = Chat::default();
}

async fn conversation(
    app: &App,
    model: &str,
    id: u64,
) -> anyhow::Result<Arc<tokio::sync::Mutex<Agent>>> {
    {
        let chat = app.chat.lock();
        anyhow::ensure!(chat.running(id), "agent run stopped");
        if let Some((made, conversation)) = &chat.conversation
            && made == model
        {
            return Ok(Arc::clone(conversation));
        }
    }
    let connected = koharu_llm::connect(model, Size::AGENT).await?;
    let agent = Agent::new(toolset(), connected, Context::default());
    let conversation = Arc::new(tokio::sync::Mutex::new(agent));
    let mut chat = app.chat.lock();
    anyhow::ensure!(chat.running(id), "agent run stopped");
    chat.conversation = Some((model.to_owned(), Arc::clone(&conversation)));
    Ok(conversation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_tool_schemas_are_inline() {
        let tools = toolset().tool_definitions();
        for tool in tools {
            let schema = tool.parameters.to_string();
            assert!(!schema.contains(r#""$ref":"#), "{}", tool.name.as_str());
        }
    }

    fn app(folder: &std::path::Path) -> anyhow::Result<Arc<App>> {
        Ok(Arc::new(App::new(
            crate::library::Library::new(folder.join("projects"))?,
            koharu_renderer::Renderer::new(),
            koharu_pipeline::Pipeline::new(Default::default()),
        )))
    }

    #[tokio::test]
    async fn one_request_can_create_import_and_read_without_an_initial_project()
    -> anyhow::Result<()> {
        use rig_core::{
            catalog::ModelSpec,
            providers::registry::ProviderId,
            test_utils::{MockCompletionModel, MockStreamEvent},
        };
        let dir = tempfile::tempdir()?;
        let app = app(dir.path())?;
        let page = dir.path().join("page.png");
        image::RgbImage::new(32, 32).save(&page)?;
        let spec = ModelSpec::new(ProviderId::declare("mock").expect("vendor"), "mock")
            .with_tools(true)
            .with_context_window(64_000);
        let call = |id: &'static str, name: &'static str, args| {
            vec![
                MockStreamEvent::tool_call(id, name, args),
                MockStreamEvent::final_response_with_default_usage(),
            ]
        };
        let model = MockCompletionModel::from_stream_turns(vec![
            call("1", "create_project", json!({"name": "Chapter"})),
            call("2", "import", json!({"paths": [page]})),
            call("3", "get_project", json!({})),
            vec![
                MockStreamEvent::text("Done"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
        ])
        .priced_as(spec);
        let mut agent = Agent::new(toolset(), model.clone().erase(), Context::default());
        app.chat.lock().run = Some((
            1,
            AbortOnDropHandle::new(tokio::spawn(std::future::pending())),
        ));
        let ctx = context(&app, Some(1));
        let events = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let heard = Arc::clone(&events);
        agent
            .run("Create, import and inspect.", ctx.clone(), move |event| {
                if let koharu_agent::Event::ToolFinished { tool, error } = event {
                    heard.lock().push((tool, error));
                }
            })
            .await?;
        let results = events.lock().clone();
        assert!(
            results.len() == 3 && results.iter().all(|(_, error)| error.is_none()),
            "{results:?}"
        );
        let current = koharu_agent::project(&ctx)
            .expect("opened project")
            .context()?;
        assert_eq!(current["pages"].as_array().expect("pages").len(), 1);
        assert_eq!(current["revision"], json!(app.session()?.lock().revision()));
        assert!(
            format!("{:?}", model.requests()[3])
                .contains(current["revision"].as_str().expect("revision"))
        );
        app.lifecycle(None)?.close();
        Ok(())
    }

    #[tokio::test]
    async fn switching_projects_retires_pending_writes_and_invalidates_the_old_run()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = app(dir.path())?;
        app.chat.lock().run = Some((
            1,
            AbortOnDropHandle::new(tokio::spawn(std::future::pending())),
        ));
        let builtin = context(&app, Some(1));
        let mut external = context(&app, None);
        let first = app.lifecycle(Some(1))?.open("A", true)?;
        let stale = first.lock().revision();
        let old_tools = koharu_agent::project(&builtin).expect("A is open");
        let second = app.lifecycle(Some(1))?.open("B", true)?;
        assert!(Arc::ptr_eq(
            &second,
            koharu_agent::project(&builtin)
                .expect("B is open")
                .session()
        ));
        assert!(
            old_tools
                .apply(
                    koharu_scene::Edit {
                        label: "late".into(),
                        ops: vec![]
                    },
                    None
                )
                .is_err()
        );
        let no_op = EntriesArgs {
            entries: vec![],
            expected_revision: Some(stale),
        };
        assert!(ApplyGlossary.call(&mut external, no_op).await.is_err());
        assert!(second.lock().history().steps.is_empty());
        assert!(Arc::ptr_eq(
            &second,
            &app.lifecycle(None)?.open("B", false)?
        ));
        assert!(
            DeleteProject
                .call(
                    &mut external,
                    DeleteProjectArgs {
                        name: "B".into(),
                        confirm: false
                    }
                )
                .await
                .is_err()
        );
        assert!(app.library.exists("B")?);
        app.lifecycle(None)?.close();
        assert!(!app.chat.lock().running(1));
        assert!(app.lifecycle(Some(1)).is_err());
        // An outstanding tool still owns the old handle while the file reopens.
        assert!(second.lock().check_revision(None).is_err());
        app.lifecycle(None)?.open("B", false)?;
        assert!(koharu_agent::project(&builtin).is_err());
        DeleteProject
            .call(
                &mut external,
                DeleteProjectArgs {
                    name: "B".into(),
                    confirm: true,
                },
            )
            .await
            .expect("delete B");
        assert!(app.session().is_err() && !app.library.exists("B")?);
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_opens_each_report_the_project_they_selected() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = app(dir.path())?;
        let a = app.lifecycle(None)?.open("A", true)?;
        let b = app.lifecycle(None)?.open("B", true)?;
        let mut first = context(&app, None);
        let mut second = first.clone();
        let mut closing = first.clone();
        let (opened_a, opened_b, closed) = tokio::join!(
            OpenProject.call(&mut first, ProjectNameArgs { name: "A".into() }),
            OpenProject.call(&mut second, ProjectNameArgs { name: "B".into() }),
            CloseProject.call(&mut closing, EmptyArgs {}),
        );
        assert_eq!(
            opened_a.expect("open A")["project"]["id"],
            json!(a.lock().id())
        );
        assert_eq!(
            opened_b.expect("open B")["project"]["id"],
            json!(b.lock().id())
        );
        closed.expect("close");
        app.lifecycle(None)?.close();
        Ok(())
    }
}
