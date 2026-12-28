//! A run: what it works on, and its graph of jobs, a page's stage each, with
//! an edge for what each needs: detection before the page's other stages,
//! batch recognition before the first translation, and translation before its clean-up and
//! the next page's translation. A job is ready when nothing points at it,
//! and a finished job leaves the graph.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use koharu_runtime::{Awake, keep_awake};
use koharu_scene::{Content, LayerId, PageId, Project, ProjectId, Session};
use parking_lot::Mutex;
use petgraph::stable_graph::{NodeIndex, StableDiGraph};
use tokio_util::sync::CancellationToken;

use super::Mode;
use crate::{Error, PipelineConfig, Result, RunId, Stage, Target, stages::inpaint::AreaWork};

pub(crate) struct Run {
    pub(super) id: RunId,
    pub(super) mode: Mode,
    pub(super) session: Arc<Mutex<Session>>,
    pub(super) project: ProjectId,
    pub(super) config: Arc<PipelineConfig>,
    pub(super) area: Option<Arc<AreaWork>>,
    pub(super) glossary_pages: Vec<PageId>,
    pub(crate) baseline: Option<Project>,
    pub(super) graph: StableDiGraph<Job, ()>,
    pub(super) cancel: CancellationToken,
    _awake: Awake,
}

pub(super) struct Job {
    pub(super) page: PageId,
    /// The page's place in the run.
    pub(super) index: usize,
    pub(super) stage: Stage,
    pub(super) blocks: Option<Arc<[LayerId]>>,
    pub(super) running: bool,
    pub(super) require_translation: bool,
    pub(super) writes: Arc<Mutex<crate::stages::PageWrites>>,
}

/// What a run works on: its pages in order, each with the blocks it's
/// limited to.
pub(crate) struct Plan {
    mode: Mode,
    pages: Vec<(PageId, Option<Arc<[LayerId]>>)>,
    area: Option<Arc<AreaWork>>,
}

impl Plan {
    /// How many pages it works on.
    pub(crate) fn pages(&self) -> usize {
        self.pages.len()
    }

    /// What a run of `stages` on `target` works on, or why it can't run.
    pub(crate) fn new(
        project: &Project,
        target: &Target,
        stages: &BTreeSet<Stage>,
    ) -> Result<Self> {
        if stages.is_empty() {
            return Err(Error::invalid("a run needs a stage"));
        }
        let pages = |pages: Vec<PageId>| Self {
            mode: Mode::Batch,
            pages: pages.into_iter().map(|page| (page, None)).collect(),
            area: None,
        };
        Ok(match target {
            Target::Project => pages(project.pages().map(|page| page.id).collect()),
            Target::Pages(chosen) => {
                for page in chosen {
                    project.page(*page)?;
                }
                pages(
                    project
                        .pages()
                        .map(|page| page.id)
                        .filter(|page| chosen.contains(page))
                        .collect(),
                )
            }
            Target::Blocks(blocks) => {
                if stages.contains(&Stage::Detect) {
                    return Err(Error::invalid("detection doesn't run on blocks"));
                }
                let mut held = BTreeMap::<PageId, Vec<LayerId>>::new();
                for &block in blocks {
                    let page = match project.layer(block).map(|layer| &layer.content) {
                        Ok(Content::Block(_)) => project.parent(block)?.0.id,
                        _ => return Err(Error::invalid(format!("layer {block} isn't a block"))),
                    };
                    held.entry(page).or_default().push(block);
                }
                Self {
                    mode: Mode::Interactive,
                    pages: project
                        .pages()
                        .filter_map(|page| Some((page.id, Some(held.remove(&page.id)?.into()))))
                        .collect(),
                    area: None,
                }
            }
            Target::Area {
                page,
                area,
                prompt,
                onto,
            } => {
                if stages.iter().ne([Stage::Inpaint].iter()) {
                    return Err(Error::invalid("an area takes inpainting only"));
                }
                project.page(*page)?;
                if area.pixels.len() != area.rect.width as usize * area.rect.height as usize {
                    return Err(Error::invalid(format!(
                        "the area has {} pixels for a {}×{} rectangle",
                        area.pixels.len(),
                        area.rect.width,
                        area.rect.height
                    )));
                }
                let prompt = prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|prompt| !prompt.is_empty());
                Self {
                    mode: Mode::Interactive,
                    pages: vec![(*page, None)],
                    area: Some(Arc::new(AreaWork {
                        area: area.clone(),
                        prompt: prompt.map(str::to_owned),
                        onto: *onto,
                    })),
                }
            }
        })
    }
}

impl Run {
    pub(crate) fn new(
        id: RunId,
        session: Arc<Mutex<Session>>,
        project: ProjectId,
        config: PipelineConfig,
        plan: Plan,
        stages: &BTreeSet<Stage>,
    ) -> Self {
        let mut graph = StableDiGraph::new();
        let glossary_pages = if plan.mode == Mode::Batch
            && plan.pages.len() > 1
            && stages.contains(&Stage::Translate)
        {
            plan.pages.iter().map(|(page, _)| *page).collect()
        } else {
            Vec::new()
        };
        let mut first_translation = None;
        let mut translated = None;
        for (index, (page, blocks)) in plan.pages.into_iter().enumerate() {
            let writes = Arc::new(Mutex::new(crate::stages::PageWrites::default()));
            let jobs: BTreeMap<Stage, NodeIndex> = stages
                .iter()
                .map(|&stage| {
                    let job = Job {
                        page,
                        index,
                        stage,
                        blocks: blocks.clone(),
                        running: false,
                        writes: Arc::clone(&writes),
                        require_translation: stage == Stage::Inpaint
                            && stages.contains(&Stage::Translate),
                    };
                    (stage, graph.add_node(job))
                })
                .collect();
            if let Some(&detect) = jobs.get(&Stage::Detect) {
                for (_, &job) in jobs.range(Stage::Recognize..) {
                    graph.add_edge(detect, job, ());
                }
            }
            if let Some(&translate) = jobs.get(&Stage::Translate) {
                if let Some(&inpaint) = jobs.get(&Stage::Inpaint) {
                    graph.add_edge(translate, inpaint, ());
                }
                if let Some(&recognize) = jobs.get(&Stage::Recognize) {
                    // Later translations already depend on the first. It needs
                    // the entire selection's OCR to name recurring characters.
                    let next = if glossary_pages.is_empty() {
                        translate
                    } else {
                        *first_translation.get_or_insert(translate)
                    };
                    graph.add_edge(recognize, next, ());
                }
                if let Some(before) = translated.replace(translate) {
                    graph.add_edge(before, translate, ());
                }
            } else if let (Some(&recognize), Some(&inpaint)) =
                (jobs.get(&Stage::Recognize), jobs.get(&Stage::Inpaint))
            {
                graph.add_edge(recognize, inpaint, ());
            }
        }
        Self {
            id,
            mode: plan.mode,
            session,
            project,
            config: Arc::new(config),
            area: plan.area,
            glossary_pages,
            graph,
            baseline: None,
            cancel: CancellationToken::new(),
            _awake: keep_awake(),
        }
    }

    /// Only the blocks replaced by this turn may lose their original lettering.
    /// An empty or failed turn leaves nothing to clean, even on a retranslation.
    pub(super) fn finish(&mut self, job: NodeIndex, replacements: &[LayerId]) -> Option<Job> {
        if self.graph[job].stage == Stage::Translate
            && let Some(clean) = self
                .graph
                .neighbors(job)
                .find(|&next| self.graph[next].stage == Stage::Inpaint)
        {
            self.graph[clean].blocks = Some(replacements.into());
        }
        self.graph.remove_node(job)
    }
}

#[cfg(test)]
mod tests {
    use koharu_scene::{Created, Edit, Rect};
    use petgraph::Direction::Incoming;
    use serde_json::json;

    use super::*;
    use crate::{Area, Onto};

    /// A project of two pages, the second holding one block, in a folder
    /// removed with it.
    fn project() -> anyhow::Result<(tempfile::TempDir, Session, PageId, LayerId)> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())?;
        let ops = [
            json!({"op": "add_page", "index": 0, "size": {"width": 100, "height": 100}}),
            json!({"op": "add_page", "id": "$p", "index": 1, "size": {"width": 100, "height": 100}}),
            json!({"op": "add_layer", "page": "$p", "index": 0, "layer": {"kind": "block", "source": {}}}),
        ];
        let change = session.apply(Edit {
            label: "test".to_owned(),
            ops: ops
                .into_iter()
                .map(serde_json::from_value)
                .collect::<Result<_, _>>()?,
        })?;
        let Some(Created::Layer { id: block, .. }) = change.created.get(2).cloned() else {
            anyhow::bail!("no block");
        };
        let page = session
            .project()
            .pages()
            .nth(1)
            .map(|page| page.id)
            .expect("a page");
        Ok((dir, session, page, block))
    }

    fn stages(stages: &[Stage]) -> BTreeSet<Stage> {
        stages.iter().copied().collect()
    }

    #[test]
    fn a_target_refuses_stages_that_dont_run_on_it() -> anyhow::Result<()> {
        let (_dir, session, page, block) = project()?;
        let project = session.project();
        let blocks = Target::Blocks(vec![block]);
        assert!(Plan::new(&project, &blocks, &stages(&[Stage::Detect])).is_err());
        let found = Plan::new(&project, &blocks, &stages(&[Stage::Recognize]))?;
        assert_eq!(found.pages.len(), 1);
        assert_eq!(found.pages[0].0, page);

        let area = Target::Area {
            page,
            area: Area {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 1,
                },
                pixels: vec![255, 0],
            },
            prompt: None,
            onto: Onto::New,
        };
        assert!(Plan::new(&project, &area, &stages(&[Stage::Translate])).is_err());
        assert!(Plan::new(&project, &area, &stages(&[Stage::Inpaint])).is_ok());
        Ok(())
    }

    /// The ready jobs' pages and stages, as the scheduler sees them.
    fn ready(run: &Run) -> Vec<(usize, Stage)> {
        let mut ready: Vec<(usize, Stage)> = run
            .graph
            .externals(Incoming)
            .map(|job| (run.graph[job].index, run.graph[job].stage))
            .collect();
        ready.sort();
        ready
    }

    fn finish(run: &mut Run, index: usize, stage: Stage) {
        let job = run
            .graph
            .node_indices()
            .find(|&job| run.graph[job].index == index && run.graph[job].stage == stage)
            .expect("the job");
        run.finish(job, &[]);
    }

    #[test]
    fn cleanup_receives_only_its_own_pages_replacements() -> anyhow::Result<()> {
        let (_dir, session, _, block) = project()?;
        let project = session.project();
        let stages = stages(&[Stage::Inpaint, Stage::Translate]);
        let plan = Plan::new(&project, &Target::Project, &stages)?;
        let mut run = Run::new(
            RunId(0),
            Arc::new(Mutex::new(session)),
            project.id(),
            PipelineConfig::default(),
            plan,
            &stages,
        );
        assert_eq!(ready(&run), [(0, Stage::Translate)]);
        finish(&mut run, 0, Stage::Translate);
        assert_eq!(ready(&run), [(0, Stage::Inpaint), (1, Stage::Translate)]);
        let next = run
            .graph
            .node_indices()
            .find(|&job| run.graph[job].stage == Stage::Translate)
            .unwrap();
        assert!(run.graph[next].blocks.is_none());
        run.finish(next, &[block]);
        for job in run.graph.node_weights() {
            let expected: &[LayerId] = if job.index == 0 { &[] } else { &[block] };
            assert_eq!(job.blocks.as_deref(), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn glossary_waits_for_the_last_ocr_even_when_page_one_is_blank() -> anyhow::Result<()> {
        let (_dir, session, ..) = project()?;
        let project = session.project();
        let stages = stages(&[Stage::Detect, Stage::Recognize, Stage::Translate]);
        let plan = Plan::new(&project, &Target::Project, &stages)?;
        let mut run = Run::new(
            RunId(0),
            Arc::new(Mutex::new(session)),
            project.id(),
            PipelineConfig::default(),
            plan,
            &stages,
        );
        assert_eq!(ready(&run), [(0, Stage::Detect), (1, Stage::Detect)]);
        finish(&mut run, 0, Stage::Detect);
        finish(&mut run, 0, Stage::Recognize);
        assert_eq!(ready(&run), [(1, Stage::Detect)]);
        finish(&mut run, 1, Stage::Detect);
        assert_eq!(ready(&run), [(1, Stage::Recognize)]);
        finish(&mut run, 1, Stage::Recognize);
        assert_eq!(
            run.glossary_pages,
            project.pages().map(|p| p.id).collect::<Vec<_>>()
        );
        assert_eq!(ready(&run), [(0, Stage::Translate)]);
        finish(&mut run, 0, Stage::Translate);
        assert_eq!(ready(&run), [(1, Stage::Translate)]);
        Ok(())
    }
}
