use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use koharu_scene::{ProjectId, Session};
use parking_lot::{Mutex, RwLock};
use tokio::sync::{broadcast, mpsc};

use crate::{
    Error, Event, PipelineConfig, Request, Result, RunId,
    event::Events,
    scheduler::{Command, Plan, Run, Scheduler},
};

/// Runs Koharu's models for the app, its canvas, and the agent alike: a
/// cheap handle to clone. The scheduler and the thread owning the models end
/// when the last handle drops.
#[derive(Clone)]
pub struct Pipeline(Arc<Shared>);

struct Shared {
    config: Arc<RwLock<PipelineConfig>>,
    events: Events,
    commands: mpsc::UnboundedSender<Command>,
    gpu: crate::gpu::Gpu,
    next: AtomicU64,
}

impl Pipeline {
    /// Starts the scheduler and the thread owning the models, so it needs a
    /// Tokio runtime. Models load on first use.
    #[must_use]
    pub fn new(config: PipelineConfig) -> Self {
        let config = Arc::new(RwLock::new(config));
        let events = Events::new();
        let (commands, gpu) = Scheduler::spawn(Arc::clone(&config), events.clone());
        Self(Arc::new(Shared {
            config,
            events,
            commands,
            gpu,
            next: AtomicU64::new(0),
        }))
    }

    /// Follows a changed `[pipeline]`. A model switched away from leaves
    /// memory once the work queued with it ends; runs already asked for keep
    /// the settings they started with.
    pub fn set_config(&self, config: PipelineConfig) {
        *self.0.config.write() = config;
        self.send(Command::Settle);
    }

    /// The current default configuration, cloned for a run-specific override.
    #[must_use]
    pub fn config(&self) -> PipelineConfig {
        self.0.config.read().clone()
    }

    /// Preview terms with the same translator and model cache as a page run.
    /// Release the session before inference, then reject a stale preview.
    pub async fn discover_glossary_candidates(
        &self,
        session: Arc<Mutex<Session>>,
    ) -> anyhow::Result<Vec<crate::GlossaryCandidate>> {
        let read = Arc::clone(&session);
        let (project, revision, profile) =
            tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                let session = read.lock();
                session.check_revision(None)?;
                Ok((
                    session.project(),
                    session.revision(),
                    crate::load_project_profile(session.path())?,
                ))
            })
            .await??;
        let terms = crate::stages::translate::glossary::discover(
            &project,
            &profile,
            &self.config(),
            &self.0.gpu,
        )
        .await?;
        session.lock().check_revision(Some(&revision))?;
        Ok(terms)
    }

    /// What every run tells the app from now on.
    #[must_use]
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    /// Queues `request` on the project `session` holds and returns its run.
    pub fn run(&self, session: Arc<Mutex<Session>>, request: Request) -> Result<RunId> {
        let guard = session.lock();
        guard.check_revision(request.expected_revision.as_ref())?;
        self.queue(&session, &guard, request, false)
    }

    /// Check the approved targets against the live scene under the same lock
    /// that admits the run. Another agent cannot queue the same work twice.
    pub fn resume(
        &self,
        session: Arc<Mutex<Session>>,
        request: Request,
        validate: impl FnOnce(&Session, &Request) -> anyhow::Result<()>,
    ) -> Result<RunId> {
        let guard = session.lock();
        let revision = request
            .expected_revision
            .as_ref()
            .ok_or_else(|| Error::invalid("resume requires expected_revision"))?;
        guard.check_revision(Some(revision))?;
        if request.stages.len() != 1 {
            return Err(Error::invalid("resume requires one stage per review"));
        }
        if self.0.events.active(guard.id()) {
            return Err(Error::invalid(
                "this project has active work; wait and review again",
            ));
        }
        validate(&guard, &request).map_err(|e| Error::invalid(e.to_string()))?;
        self.queue(&session, &guard, request, true)
    }

    fn queue(
        &self,
        session: &Arc<Mutex<Session>>,
        guard: &Session,
        request: Request,
        resume: bool,
    ) -> Result<RunId> {
        let config = request
            .config
            .unwrap_or_else(|| self.0.config.read().clone());
        let project = guard.project();
        let plan = Plan::new(&project, &request.target, &request.stages)?;
        let id = RunId(self.0.next.fetch_add(1, Ordering::Relaxed));
        // Told before the scheduler can tell anything of the run.
        self.0
            .events
            .queue(project.id(), id, plan.pages() * request.stages.len());
        let mut run = Run::new(
            id,
            Arc::clone(session),
            project.id(),
            config,
            plan,
            &request.stages,
        );
        run.baseline = resume.then_some(project);
        self.send(Command::Run(run));
        Ok(id)
    }

    /// What `run` told so far, its events in order, once it ended or `wait`
    /// is over, whichever comes first; its last event says how it ended, as
    /// ComfyUI's `/history/{prompt_id}` keeps a prompt's.
    pub async fn history(
        &self,
        project: ProjectId,
        run: RunId,
        wait: Duration,
    ) -> Result<Vec<Event>> {
        self.0
            .events
            .history(project, run, wait)
            .await
            .ok_or_else(|| Error::invalid(format!("there is no run {}", run.0)))
    }

    /// What this project's runs told so far, run by run, for a listener that came
    /// late, such as an interface that reloaded.
    #[must_use]
    pub fn told(&self, project: ProjectId) -> Vec<Event> {
        self.0.events.told(project)
    }

    /// Stops every run, running and queued. What they finished stays, and
    /// nothing more is written; a model call on the GPU finishes, but a
    /// local translation stops at its next token.
    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    /// Unloads every model once the GPU's current work ends, as ComfyUI's
    /// Unload Models does.
    pub fn unload(&self) {
        self.send(Command::Unload);
    }

    /// Forgets the translation conversation of a project that closed.
    pub fn close(&self, project: ProjectId) {
        self.send(Command::Close(project));
    }

    /// Tells the scheduler `command`, unless the runtime shutting down as
    /// Koharu quits ended it, which leaves nothing to tell; a panic closes
    /// Koharu, so nothing else ends it first.
    fn send(&self, command: Command) {
        let _ = self.0.commands.send(command);
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, time::Instant};

    use koharu_scene::Edit;
    use serde_json::json;

    use super::*;
    use crate::{Event, Outcome, Stage, Target};

    /// A project of one blank page, with no scan, so detection loads no
    /// model, in a folder removed with it.
    fn project() -> anyhow::Result<(tempfile::TempDir, Arc<Mutex<Session>>)> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())?;
        session.apply(Edit {
            label: "test".to_owned(),
            ops: vec![serde_json::from_value(json!({
                "op": "add_page", "index": 0, "size": {"width": 100, "height": 100},
            }))?],
        })?;
        Ok((dir, Arc::new(Mutex::new(session))))
    }

    #[tokio::test]
    async fn a_run_keeps_its_history_after_it_ended() {
        let (_dir, session) = project().expect("a project");
        let pipeline = Pipeline::new(PipelineConfig::default());
        let request = Request {
            target: Target::Project,
            stages: BTreeSet::from([Stage::Detect]),
            config: None,
            expected_revision: None,
        };
        let id = session.lock().id();
        let run = pipeline.run(session, request).expect("the run starts");
        let ended = Event::Ended {
            run,
            outcome: Outcome::Done,
        };
        for _ in 0..2 {
            let history = pipeline
                .history(id, run, Duration::from_secs(5))
                .await
                .expect("a history");
            assert_eq!(history.last(), Some(&ended));
        }
    }

    #[tokio::test]
    async fn an_unknown_run_fails_at_once() {
        let (_dir, session) = project().expect("a project");
        let id = session.lock().id();
        let pipeline = Pipeline::new(PipelineConfig::default());
        let asked = Instant::now();
        let error = pipeline
            .history(id, RunId(999), Duration::from_secs(30))
            .await
            .expect_err("no such run");
        assert!(error.to_string().contains("999"), "{error}");
        assert!(asked.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_run_refuses_a_stale_expected_revision() -> anyhow::Result<()> {
        let (_dir, session) = project()?;
        let stale = session.lock().revision();
        session.lock().apply(Edit {
            label: "change".to_owned(),
            ops: vec![serde_json::from_value(json!({
                "op": "add_page", "index": 1, "size": {"width": 100, "height": 100},
            }))?],
        })?;
        let pipeline = Pipeline::new(PipelineConfig::default());
        let error = pipeline
            .run(
                session,
                Request {
                    target: Target::Project,
                    stages: BTreeSet::from([Stage::Detect]),
                    config: None,
                    expected_revision: Some(stale),
                },
            )
            .expect_err("the revision is stale");
        assert!(
            error.to_string().contains("project revision changed"),
            "{error}"
        );
        Ok(())
    }
}
