//! The app's state: the projects folder, the open project and what runs on
//! it, the renderer and the pipeline, and the window. The open project's
//! session tells every change, whichever writer made it, and the app shows
//! and tells each.

use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use koharu_agent::McpServer;
use koharu_canvas::{Canvas, Effect, Facing, Side, Snapshot};
use koharu_pipeline::{Area, Onto, Pipeline, PipelineConfig, Request, RunId, Stage, Target};
use koharu_renderer::Renderer;
use koharu_scene::{Change, EXTENSION, Edit, PageId, Session};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tauri_runtime_cef::CefRuntime;
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};
use tokio_util::task::AbortOnDropHandle;

use crate::{
    commands::{agent, import},
    events::{self, Event},
    library::Library,
    screen::{self, Screen},
};

pub struct App {
    pub library: Library,
    pub renderer: Renderer,
    pub pipeline: Pipeline,
    pub screen: Screen,
    pub project: Mutex<Option<Project>>,
    pub(crate) chat: Mutex<agent::Chat>,
    mcp_status: Mutex<events::McpStatus>,
    /// Serializes library operations and project transitions from all entry points.
    opening: Mutex<()>,
    /// Set once the window's app starts, before anything is told.
    handle: OnceLock<AppHandle<CefRuntime>>,
    /// Set once it listens; serves the open project.
    mcp: OnceLock<McpServer>,
    /// Kept from first use, as X11 serves copied text from the handle that
    /// copied it, and that text goes with the handle unless a clipboard
    /// manager takes it.
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

/// Keep project changes serialized through the result snapshot, including
/// the handoff to the UI thread and release of the previous file lock.
pub(crate) struct Lifecycle<'a> {
    pub app: &'a Arc<App>,
    keep_chat: bool,
    _guard: parking_lot::MutexGuard<'a, ()>,
}

impl Lifecycle<'_> {
    pub fn open(&self, name: &str, create: bool) -> Result<Arc<Mutex<Session>>> {
        let app = self.app;
        let session = if create {
            app.library.create(name)?
        } else {
            let path = app.library.path(name)?;
            if let Ok(session) = app.session()
                && session.lock().path() == path
            {
                return Ok(session);
            }
            app.library.load(&path)?
        };
        app.install(name.to_owned(), session, self.keep_chat)
    }

    pub fn close(&self) {
        let app = self.app;
        if app.detach() {
            if !self.keep_chat {
                *app.chat.lock() = agent::Chat::default();
            }
            app.emit(
                events::PROJECT,
                events::ProjectEvent {
                    name: None,
                    keep_chat: self.keep_chat,
                },
            );
            app.emit(events::PAGE, None);
        }
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let app = self.app;
        let path = app.library.path(name)?;
        if app
            .session()
            .is_ok_and(|session| session.lock().path() == path)
        {
            self.close();
        }
        app.library.delete(name)?;
        app.emit(events::PROJECTS, ());
        Ok(())
    }
}

/// The page facing the shown one in a two-page spread, and its side.
#[derive(Clone, Copy, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FacingPage {
    pub page: PageId,
    pub side: Side,
}

/// What the canvas shows of the open project: its session, its page, and
/// the page facing that one in a spread.
type Shown = (Arc<Mutex<Session>>, Option<PageId>, Option<FacingPage>);

/// The open project, and what runs on it, which go when it closes.
pub struct Project {
    pub name: String,
    pub session: Arc<Mutex<Session>>,
    /// The page the canvas shows; `None` when the project has none.
    pub page: Option<PageId>,
    /// The page facing it, while the reader shows a two-page spread.
    pub facing: Option<FacingPage>,
    /// An extension's chapter loading into it, which closing stops.
    pub loading: Option<AbortOnDropHandle<()>>,
    /// Shows and tells the session's changes.
    _relay: AbortOnDropHandle<()>,
}

impl App {
    pub fn new(library: Library, renderer: Renderer, pipeline: Pipeline) -> Self {
        Self {
            library,
            renderer,
            screen: Screen::default(),
            pipeline,
            project: Mutex::new(None),
            chat: Mutex::default(),
            mcp_status: Mutex::new(events::McpStatus::Starting),
            opening: Mutex::new(()),
            handle: OnceLock::new(),
            mcp: OnceLock::new(),
            clipboard: Mutex::new(None),
        }
    }

    /// Uses the clipboard, made on first use.
    fn clipboard<T>(
        &self,
        f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Result<T, arboard::Error> {
        let mut clipboard = self.clipboard.lock();
        let clipboard = match &mut *clipboard {
            Some(clipboard) => clipboard,
            none => none.insert(arboard::Clipboard::new()?),
        };
        f(clipboard)
    }

    /// Lets the clipboard go as Koharu quits, as X11 then hands its copied
    /// text to a clipboard manager. The app itself is never dropped: it
    /// holds the window's app, which holds it.
    pub fn let_go_of_clipboard(&self) {
        self.clipboard.lock().take();
    }

    /// Starts telling the interface every run's events and every download,
    /// starts the runtime, and starts serving MCP.
    pub fn start(self: &Arc<Self>, handle: AppHandle<CefRuntime>) {
        let _ = self.handle.set(handle);
        self.set_mcp_status(events::McpStatus::Starting);
        let app = Arc::clone(self);
        let mut runs = self.pipeline.events();
        tauri::async_runtime::spawn(async move {
            loop {
                match runs.recv().await {
                    Ok(event) => app.emit(events::PIPELINE, event),
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
        let app = Arc::clone(self);
        // Subscribed before the runtime starts, so its first download is told.
        let mut transfers = koharu_runtime::transfers();
        tauri::async_runtime::spawn(async move {
            while let Some(transfer) = transfers.next().await {
                app.emit(events::DOWNLOAD, transfer);
            }
        });
        // The runtime starts now rather than when a model first needs it, so
        // the interface can name the GPU from the start. A failed start is
        // tried again when a model or the interface next asks for the device.
        tauri::async_runtime::spawn(async {
            if let Err(error) = koharu_runtime::device().await {
                tracing::warn!("the runtime didn't start: {error:#}");
            }
        });
        let app = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            app.start_mcp(7878).await;
        });
    }

    async fn start_mcp(self: &Arc<Self>, port: u16) {
        let context = agent::context(self, None);
        match McpServer::start(port, agent::toolset(), context).await {
            Ok(server) => {
                let address = server.address().to_string();
                let _ = self.mcp.set(server);
                self.set_mcp_status(events::McpStatus::Running { address });
            }
            Err(error) => {
                let error = format!("127.0.0.1:{port} — {error:#}");
                tracing::warn!("couldn't serve MCP at {error}");
                self.set_mcp_status(events::McpStatus::Failed { error });
            }
        }
    }

    /// Tells the interface `payload`, once it can be told.
    pub fn emit<T: Serialize + Clone>(&self, event: Event<T>, payload: T) {
        if let Some(handle) = self.handle.get() {
            event.tell(handle, payload);
        }
    }

    /// The desktop MCP server's current lifecycle state.
    pub fn mcp_status(&self) -> events::McpStatus {
        self.mcp_status.lock().clone()
    }

    fn set_mcp_status(&self, status: events::McpStatus) {
        *self.mcp_status.lock() = status.clone();
        self.emit(events::MCP_STATUS, status);
    }

    /// Opens `files`, which the system asked Koharu to open with a
    /// double-click or Open With: the last project file where it is, unless
    /// it's open, as Photoshop opens a document; the rest into the open
    /// project, or the one named after the first. One request at a time, so
    /// pages asked for together go into one project. A failure is only
    /// logged: no command asked.
    pub fn opened(self: &Arc<Self>, files: impl IntoIterator<Item = PathBuf>) {
        let (projects, pages): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| {
            file.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
        });
        let app = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || {
            let _one_at_a_time = app.opening.lock();
            let stem = |path: &PathBuf| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            };
            let open = || -> Result<()> {
                if let Some(path) = projects.last()
                    && !app
                        .project
                        .lock()
                        .as_ref()
                        .is_some_and(|project| project.session.lock().path() == path)
                {
                    app.install(stem(path), app.library.load(path)?, false)?;
                }
                if let Some(first) = pages.first() {
                    if app.project.lock().is_none() {
                        let name = stem(first);
                        let session = app.library.open_or_create(&name)?;
                        app.install(name, session, false)?;
                    }
                    import::from_paths(app.session()?.as_ref(), pages)?;
                }
                Ok(())
            };
            if let Err(error) = open() {
                tracing::warn!("couldn't open what the system asked: {error:#}");
            }
        });
    }

    /// Brings the window forward, for Koharu launched again while it runs.
    pub fn bring_forward(&self) {
        if let Some(window) = self
            .handle
            .get()
            .and_then(|handle| handle.get_window(screen::MAIN))
        {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }

    /// A queued tool must still belong to the current run when its turn arrives.
    pub(crate) fn lifecycle(self: &Arc<Self>, run: Option<u64>) -> Result<Lifecycle<'_>> {
        let guard = self.opening.lock();
        if let Some(id) = run {
            anyhow::ensure!(self.chat.lock().running(id), "agent run stopped");
        }
        Ok(Lifecycle {
            app: self,
            keep_chat: run.is_some(),
            _guard: guard,
        })
    }

    /// Called with the lifecycle lock held. Publish one transition even on a switch.
    fn install(
        self: &Arc<Self>,
        name: String,
        session: Session,
        keep_chat: bool,
    ) -> Result<Arc<Mutex<Session>>> {
        self.detach();
        if !keep_chat {
            *self.chat.lock() = agent::Chat::default();
        }
        let page = session.project().pages().next().map(|page| page.id);
        let session = Arc::new(Mutex::new(session));
        let relay = self.relay(session.lock().subscribe(), Arc::downgrade(&session));
        if page.is_some() {
            self.screen
                .set_canvas(Canvas::new(Arc::clone(&session), self.renderer.clone()));
        }
        *self.project.lock() = Some(Project {
            name: name.clone(),
            session: Arc::clone(&session),
            page,
            facing: None,
            loading: None,
            _relay: relay,
        });
        self.emit(
            events::PROJECT,
            events::ProjectEvent {
                name: Some(name),
                keep_chat,
            },
        );
        self.emit(events::PAGE, page);
        self.refresh()?;
        Ok(session)
    }

    fn detach(&self) -> bool {
        let Some(project) = self.project.lock().take() else {
            return false;
        };
        self.screen.detach_canvas();
        let mut session = project.session.lock();
        session.close();
        self.pipeline.stop();
        self.pipeline.close(session.id());
        true
    }

    /// The open project's session.
    pub fn session(&self) -> Result<Arc<Mutex<Session>>> {
        self.project
            .lock()
            .as_ref()
            .map(|project| Arc::clone(&project.session))
            .context("no project is open")
    }

    /// Runs `stages` on `target` in the open project, with `config` in the
    /// pipeline's settings' place when given. The pipeline traces the run
    /// under whatever asked for it.
    pub fn process(
        &self,
        target: Target,
        stages: BTreeSet<Stage>,
        config: Option<PipelineConfig>,
    ) -> Result<RunId> {
        Ok(self.pipeline.run(
            self.session()?,
            Request {
                target,
                stages,
                config,
                expected_revision: None,
            },
        )?)
    }

    /// Runs `edit` on the open project as one undo step.
    pub fn edit(&self, edit: Edit) -> Result<Change> {
        tracing::info!(label = %edit.label, ops = edit.ops.len(), "edit");
        Ok(self.session()?.lock().apply(edit)?)
    }

    /// Shows the open project's page with `edit` made but not kept, or as it
    /// is without one. The renderer keeps nothing it draws for it.
    pub fn preview(&self, edit: Option<Edit>) -> Result<()> {
        let (session, page) = self.shown_page().context("no page is shown")?;
        let mut session = session.lock();
        let project = match &edit {
            Some(edit) => session.preview(edit)?,
            None => session.project(),
        };
        let snapshot = draw(&self.renderer.passing(), &session, project, page)?;
        self.screen.show(snapshot, None);
        Ok(())
    }

    /// The open project's session and the page it shows, when it shows one.
    fn shown_page(&self) -> Option<(Arc<Mutex<Session>>, PageId)> {
        let project = self.project.lock();
        let project = project.as_ref()?;
        Some((Arc::clone(&project.session), project.page?))
    }

    /// Tells the interface `session`'s changes, and shows them on the canvas
    /// one redraw at a time: a burst, and what comes during a redraw, shows
    /// once. The shown page settles before the interface hears of a change,
    /// as it reads the shown page again for one: a page the change removed
    /// would otherwise be the one it asks for.
    fn relay(
        self: &Arc<Self>,
        mut changes: Receiver<Change>,
        owner: std::sync::Weak<Mutex<Session>>,
    ) -> AbortOnDropHandle<()> {
        let app = Arc::clone(self);
        AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                let mut told = Vec::new();
                let mut lagged = match changes.recv().await {
                    Ok(change) => {
                        told.push(change);
                        false
                    }
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => return,
                };
                // Changes lost while draining count as lagged too: the
                // receiver skips past them, and no later recv tells of them.
                loop {
                    match changes.try_recv() {
                        Ok(change) => told.push(change),
                        Err(TryRecvError::Lagged(_)) => lagged = true,
                        Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                    }
                }
                let showing = Arc::clone(&app);
                let owner = owner.clone();
                let shown = tokio::task::spawn_blocking(move || {
                    let _guard = showing.opening.lock();
                    if !showing
                        .session()
                        .is_ok_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                    {
                        return Ok(());
                    }
                    let shown = showing.settle();
                    // The canvas draws again only for changes it may show:
                    // lost ones, one taking a page away, which may be one it
                    // showed, and one drawing a page it shows anew. During a
                    // run, the other pages' changes leave it as it was.
                    let removed = told.iter().any(|change| !change.pages.removed.is_empty());
                    let drawn: BTreeSet<PageId> = told
                        .iter()
                        .flat_map(|change| change.pages.added.iter().chain(&change.pages.changed))
                        .copied()
                        .collect();
                    let mut pages = shown
                        .iter()
                        .flat_map(|(_, page, facing)| [*page, facing.map(|facing| facing.page)])
                        .flatten();
                    let redraw = lagged || removed || pages.any(|page| drawn.contains(&page));
                    // The interface missed changes: it reads the project again.
                    if lagged {
                        let name = showing
                            .project
                            .lock()
                            .as_ref()
                            .map(|open| open.name.clone());
                        showing.emit(
                            events::PROJECT,
                            events::ProjectEvent {
                                name,
                                keep_chat: true,
                            },
                        );
                    }
                    for change in told {
                        showing.emit(events::CHANGE, change);
                    }
                    match shown {
                        Some(shown) if redraw => showing.show(shown),
                        _ => Ok(()),
                    }
                })
                .await;
                if let Err(error) = shown.map_err(anyhow::Error::from).and_then(|result| result) {
                    tracing::error!("failed to show the project: {error:#}");
                }
            }
        }))
    }

    /// Shows the open project's page as it is now. A page that went away
    /// gives its place to the first.
    pub fn refresh(self: &Arc<Self>) -> Result<()> {
        self.settle().map_or(Ok(()), |shown| self.show(shown))
    }

    /// The open project's session and the page it shows, which moves to the
    /// first when it went away, telling the interface so; a facing page
    /// that went away leaves the page on its own.
    fn settle(&self) -> Option<Shown> {
        let (session, page, facing, moved) = {
            let mut project = self.project.lock();
            let project = project.as_mut()?;
            let pages = project.session.lock().project();
            let moved = project.page.is_none_or(|page| pages.page(page).is_err());
            if moved {
                project.page = pages.pages().next().map(|page| page.id);
            }
            if moved
                || project
                    .facing
                    .is_some_and(|facing| pages.page(facing.page).is_err())
            {
                project.facing = None;
            }
            (
                Arc::clone(&project.session),
                project.page,
                project.facing,
                moved,
            )
        };
        if moved {
            self.emit(events::PAGE, page);
        }
        Some((session, page, facing))
    }

    /// Shows `page` of `session` on the canvas, with the page facing it, or
    /// an empty canvas when the project has no page.
    fn show(&self, (session, page, facing): Shown) -> Result<()> {
        match page {
            Some(page) => {
                let facing = facing
                    .map(|facing| {
                        anyhow::Ok(Facing {
                            snapshot: self.render(&session, facing.page)?,
                            side: facing.side,
                        })
                    })
                    .transpose()?;
                self.screen.show(self.render(&session, page)?, facing);
            }
            None => self
                .screen
                .set_canvas(Canvas::new(session, self.renderer.clone())),
        }
        Ok(())
    }

    /// `page` as `session` holds it now. The snapshot reads the project the
    /// frame drew, under the same lock, so the canvas never takes it.
    fn render(&self, session: &Mutex<Session>, page: PageId) -> Result<Snapshot> {
        let session = session.lock();
        draw(&self.renderer, &session, session.project(), page)
    }

    /// Carries out what a canvas gesture did, and gives back the page as its
    /// edits left it, so the redraw that ends the gesture shows them: the
    /// relay renders a change only later, on another thread, and the canvas
    /// would meanwhile draw the page from before the edit.
    pub fn handle(self: &Arc<Self>, effects: Vec<Effect>) -> Option<Snapshot> {
        let mut edited = false;
        for effect in effects {
            let result = match effect {
                Effect::Edit(edit) => self.edit(edit).map(|_| edited = true),
                Effect::Selection(layers) => {
                    tracing::info!(layers = layers.len(), "selection");
                    self.emit(events::SELECTION, layers);
                    Ok(())
                }
                // The screen tells the camera itself, the view's turn with it.
                Effect::Camera(_) | Effect::Turn(_) => Ok(()),
                Effect::Color(color) => {
                    tracing::info!(?color, "color picked");
                    self.emit(events::COLOR, color);
                    Ok(())
                }
                Effect::BrushDiameter(diameter) => {
                    self.emit(events::BRUSH_DIAMETER, diameter);
                    Ok(())
                }
                Effect::Tool(tool) => {
                    tracing::info!(?tool, "tool picked");
                    self.emit(events::TOOL, tool);
                    Ok(())
                }
                Effect::Notice(notice) => {
                    tracing::info!(?notice, "canvas notice");
                    self.emit(events::NOTICE, notice);
                    Ok(())
                }
                Effect::Copy(text) => self
                    .clipboard(|clipboard| clipboard.set_text(text))
                    .context("the clipboard took no text"),
                // Windows' clipboard ends lines with CR LF; text breaks
                // lines with LF.
                Effect::Paste => self
                    .clipboard(|clipboard| clipboard.get_text())
                    .map(|text| self.screen.insert(text.replace("\r\n", "\n")))
                    .context("the clipboard has no text"),
                Effect::Inpaint {
                    page,
                    layer,
                    rect,
                    mask,
                } => self
                    .process(
                        Target::Area {
                            page,
                            area: Area { rect, pixels: mask },
                            prompt: None,
                            onto: layer.map_or(Onto::Shown, Onto::Layer),
                        },
                        BTreeSet::from([Stage::Inpaint]),
                        None,
                    )
                    .map(drop),
            };
            if let Err(error) = result {
                tracing::error!("failed to carry out a canvas gesture: {error:#}");
            }
        }
        if !edited {
            return None;
        }
        let (session, page) = self.shown_page()?;
        self.render(&session, page)
            .inspect_err(|error| tracing::error!("failed to show a canvas edit: {error:#}"))
            .ok()
    }
}

/// `page` as `project` holds it, drawn by `renderer` with the pixels `session`
/// holds.
fn draw(
    renderer: &Renderer,
    session: &Session,
    project: koharu_scene::Project,
    page: PageId,
) -> Result<Snapshot> {
    let frame = renderer.render_project(session, &project, page)?;
    Snapshot::new(frame, session, project).context("the page is gone")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_reports_a_busy_port_and_the_bound_endpoint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let app = Arc::new(App::new(
            Library::new(dir.path().to_owned())?,
            Renderer::new(),
            Pipeline::new(Default::default()),
        ));
        let busy = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = busy.local_addr()?;
        app.start_mcp(address.port()).await;
        let events::McpStatus::Failed { error } = app.mcp_status() else {
            anyhow::bail!("port conflict went unreported")
        };
        assert!(error.contains(&address.to_string()));
        app.start_mcp(0).await;
        let events::McpStatus::Running { address } = app.mcp_status() else {
            anyhow::bail!("listener failed")
        };
        tokio::net::TcpStream::connect(address).await?;
        Ok(())
    }
}
