//! Detection: the page's panels, balloons, and blocks in reading order, in
//! place of unprotected work. A block gets its source's
//! frame, tilt, and direction, and its mask.

mod layers;
mod model;
mod tree;

use std::collections::BTreeMap;

use koharu_ml::koharu_layout_highres::{Layout, Options, Typography};
use koharu_ml::yuzumarker_font_detection::Kernel;
use koharu_scene::{Content, Layer, LayerId, Op, PageId, Project};
use kurbo::{BezPath, Rect, Shape as _};
use rayon::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

pub use self::model::Detector;
use super::{Task, key};
use crate::{PipelineConfig, Stage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[derive(specta::Type)]
pub struct DetectorConfig {
    pub model: Detector,
    /// Whether onomatopoeia get blocks, as text does.
    pub onomatopoeia: bool,
    /// Whether YuzuMarker.FontDetection reads each lettering's style, which
    /// placement letters its translation in; antique without it.
    pub style: bool,
    /// How far a block's mask reaches past its glyphs, in pixels, or a few.
    pub dilation: Option<u8>,
    pub thresholds: Thresholds,
}

/// Each lettering class's lowest confidence a detection keeps, from 0 to 1,
/// or the model's own. Balloons and panels keep the model's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[derive(specta::Type)]
pub struct Thresholds {
    #[serde(deserialize_with = "threshold")]
    #[specta(type = Option<f32>)]
    pub text: Option<f32>,
    #[serde(deserialize_with = "threshold")]
    #[specta(type = Option<f32>)]
    pub onomatopoeia: Option<f32>,
}

fn threshold<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f32>, D::Error> {
    let threshold = Option::<f32>::deserialize(deserializer)?;
    match threshold {
        Some(value) if !(0.0..=1.0).contains(&value) => Err(D::Error::custom(format!(
            "a detection threshold of {value} isn't between 0 and 1"
        ))),
        _ => Ok(threshold),
    }
}

/// What detection records of a layer in its `koharu` namespace: its score,
/// and how likely each kernel is to be its face and its glyph stroke over
/// its size, which placement picks its style by. A block found before
/// kernels were read has neither, and one found without the font model no
/// kernels.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Detection {
    pub(crate) score: f32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) kernels: BTreeMap<Kernel, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stroke: Option<f64>,
}

/// An all-hidden page is existing work. Redetecting its empty-looking scan
/// would duplicate its panels and balloons even if every lettering was kept.
fn all_hidden(project: &Project, page: PageId) -> bool {
    project.blocks(page).is_ok_and(|blocks| {
        !blocks.is_empty() && blocks.iter().all(|(id, _)| project.opacity_at(*id) == 0.0)
    })
}

pub(crate) async fn detect(task: &Task, config: &PipelineConfig) -> anyhow::Result<()> {
    let member = &task.members[0];
    let read = member.clone();
    let scan = tokio::task::spawn_blocking(move || {
        let _span =
            tracing::info_span!("read", stage = %Stage::Detect, page = read.index + 1).entered();
        if all_hidden(&read.session.lock().project(), read.page) {
            return Ok(None);
        }
        read.scan()
    })
    .await??;
    let Some((before, scan)) = scan else {
        return Ok(());
    };
    // A resume can only detect an untouched scan, including at read time.
    if let Some(baseline) = &member.baseline
        && baseline.page(member.page)? != before.page(member.page)?
    {
        return Ok(());
    }
    let key = key(Stage::Detect, config).expect("a detector is Koharu's");
    let config = config.detector;
    let options = Options {
        text: config.thresholds.text,
        // The model keeps scores above a threshold, and none is above 1.
        onomatopoeia: match config.onomatopoeia {
            true => config.thresholds.onomatopoeia,
            false => Some(1.0),
        },
        ..Options::default()
    };
    let loading = key.clone();
    let (scan, detected) = task
        .inference(&[member], move |models| {
            let (detector, _) = models.get(&loading, |device| {
                model::load(config.model, config.style, device)
            })?;
            let detected = detector.inference(&scan, &options)?;
            Ok((scan, detected))
        })
        .await?;
    let page = member.page;
    let name = config.model.to_string();
    let (layout, typography, masks, crops) = tokio::task::spawn_blocking(move || {
        let pixels = scan.to_rgb8();
        let layout = {
            let _span = tracing::info_span!("layout").entered();
            detected.layout(&pixels)
        };
        let _span = tracing::info_span!("typography").entered();
        let typography: Vec<Option<Typography>> = layout
            .lettering
            .par_iter()
            .map(|lettering| lettering.typography(&pixels))
            .collect();
        let masks = layers::masks(&layout, &typography, config.dilation);
        let crops = config.style.then(|| layers::crops(&layout, &pixels));
        (layout, typography, masks, crops)
    })
    .await?;
    let letterings = layout.lettering.len();
    let kernels = match crops {
        None => vec![None; letterings],
        Some(crops) => {
            task.inference(&[member], move |models| {
                let (_, fonts) = models.get(&key, |device| {
                    model::load(config.model, config.style, device)
                })?;
                let fonts = fonts.as_ref().expect("reading fonts loads the font model");
                let (at, crops): (Vec<usize>, Vec<_>) = crops.into_iter().unzip();
                let _span = tracing::info_span!("fonts", crops = crops.len()).entered();
                // Each lettering's readings, one a crop, averaged.
                let mut sums: Vec<Option<(layers::Kernels, f32)>> = vec![None; letterings];
                for (at, read) in at.into_iter().zip(fonts.inference(&crops)?) {
                    let (sum, count) = sums[at].get_or_insert_with(Default::default);
                    for (kernel, probability) in read {
                        *sum.entry(kernel).or_default() += probability;
                    }
                    *count += 1.0;
                }
                Ok(sums
                    .into_iter()
                    .map(|sum| {
                        sum.map(|(sum, count)| {
                            sum.into_iter()
                                .map(|(kernel, total)| (kernel, total / count))
                                .collect()
                        })
                    })
                    .collect::<Vec<_>>())
            })
            .await?
        }
    };
    member
        .apply(Stage::Detect, move |session, _| {
            let project = session.project();
            ops(
                (&before, &project),
                page,
                &layout,
                &typography,
                &kernels,
                masks,
                &name,
            )
        })
        .await
}

/// The ops putting the layout's parts in place of the page's, but the blocks
/// kept, whose lettering takes no second one. They go where the page's first
/// part is, over what lay under its texts, or on a page with none, over its
/// bottom raster, which repairs to the scan are painted on.
fn ops(
    (before, project): (&Project, &Project),
    page: PageId,
    layout: &Layout,
    typography: &[Option<Typography>],
    kernels: &[Option<layers::Kernels>],
    masks: Vec<Option<layers::Grown>>,
    model: &str,
) -> anyhow::Result<Vec<Op>> {
    let Ok(found) = project.page(page) else {
        return Ok(Vec::new());
    };
    if before.page(page)? != found || all_hidden(project, page) {
        return Ok(Vec::new());
    }
    // Pixels live outside Page. A brush stroke on a mask or clean-up
    // during inference must also invalidate the replacement.
    let changed =
        |id| -> anyhow::Result<bool> { Ok(before.tiles_hash(id)? != project.tiles_hash(id)?) };
    for layer in project.layers_of(page)? {
        match &layer.content {
            Content::Block(block) if changed(block.mask.id)? || changed(block.cleanup.id)? => {
                return Ok(Vec::new());
            }
            Content::Raster(_) | Content::Mask(_) if changed(layer.id)? => return Ok(Vec::new()),
            _ => {}
        }
    }
    let mut ops = Vec::new();
    let mut kept = Kept::default();
    kept.removals(&found.layers, false, &mut ops);
    let at = (found.layers.iter().position(is_part))
        .unwrap_or_else(|| usize::from(found.bottom_raster().is_some()));
    ops.extend(layers::additions(
        layout,
        typography,
        kernels,
        masks,
        kept,
        (page, at),
        model,
    )?);
    if layout.lettering.is_empty()
        && found.background.is_some_and(|bg| bg.visible)
        && found.text_check.is_none()
        && !project
            .layers_of(page)?
            .iter()
            .any(|layer| matches!(layer.content, Content::Block(_) | Content::Text(_)))
    {
        ops.push(Op::SetTextCheck {
            page: page.into(),
            result: Some(koharu_scene::TextCheck::NoDetections),
        });
    }
    Ok(ops)
}

#[derive(Default)]
struct Kept {
    blocks: Vec<Rect>,
    panels: Vec<Container>,
    balloons: Vec<Container>,
}

struct Container {
    bounds: Rect,
    /// A protected container takes no new children. An editable ancestor
    /// takes replacements at its first removed child.
    insert: Option<(LayerId, usize)>,
}

impl Kept {
    fn removals(&mut self, layers: &[Layer], inherited: bool, ops: &mut Vec<Op>) -> usize {
        fn protected(layer: &Layer) -> bool {
            layer.locked
                || !layer.visible
                || f32::from(layer.opacity) == 0.0
                || layer.disposition().is_some()
                || matches!(&layer.content, Content::Block(block) if block.mask.locked || block.cleanup.locked)
        }
        fn removable(layer: &Layer) -> bool {
            !protected(layer) && layer.children.iter().all(removable)
        }
        let mut first = layers.len();
        for (index, layer) in layers.iter().enumerate() {
            if !inherited && is_part(layer) && removable(layer) {
                first = first.min(index);
                ops.push(Op::RemoveLayer {
                    layer: layer.id.into(),
                });
                continue;
            }
            let protected = inherited || protected(layer);
            let at = self.removals(&layer.children, protected, ops);
            let (containers, outline) = match &layer.content {
                Content::Panel(panel) => (&mut self.panels, &panel.outline),
                Content::Balloon(balloon) => (&mut self.balloons, &balloon.outline),
                Content::Block(block) => {
                    self.blocks.extend(block.source.bounds());
                    continue;
                }
                _ => continue,
            };
            containers.push(Container {
                bounds: BezPath::from(outline).bounding_box(),
                insert: (!protected).then_some((layer.id, at)),
            });
        }
        first
    }
}

/// Whether `layer` is a part of the page as detection finds them.
fn is_part(layer: &Layer) -> bool {
    matches!(
        layer.content,
        Content::Panel(_) | Content::Balloon(_) | Content::Block(_)
    )
}

#[cfg(test)]
mod tests {
    use anyhow::{Context as _, Result, bail};
    use koharu_ml::koharu_layout_highres::{Bubble, Kind, Lettering, Mask, Panel};
    use koharu_scene::{Edit, Session};
    use serde_json::json;

    use super::*;

    /// The new parts go over the bottom raster, where the old ones were.
    #[test]
    fn detecting_again_preserves_hidden_and_locked_work_without_duplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())?;
        let outline = "M0 0 L200 0 L200 160 L0 160 Z";
        let block = |x: f64| {
            json!({"kind": "block", "translation": {"content": "こんにちは"}, "source": {"frame": {"box": {
                "bounds": {"x": x, "y": 20.0, "width": 40.0, "height": 120.0},
            }}}})
        };
        session.apply(Edit {
            label: "test".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "page": "$p", "index": 0, "layer": {"kind": "raster"}},
                {"op": "add_layer", "id": "$panel", "page": "$p", "index": 1,
                    "layer": {"kind": "panel", "outline": outline}},
                {"op": "add_layer", "id": "$balloon", "page": "$p", "parent": "$panel", "index": 0,
                    "layer": {"kind": "balloon", "outline": outline}},
                {"op": "add_layer", "id": "$locked", "page": "$p", "parent": "$balloon", "index": 0,
                    "layer": block(20.0)},
                {"op": "write_pixels", "layer": "$locked.mask",
                    "rect": {"x": 20, "y": 20, "width": 1, "height": 1}, "pixels": [255]},
                {"op": "update_layer", "layer": "$locked", "patch": {"locked": true}},
                {"op": "add_layer", "page": "$p", "parent": "$balloon", "index": 1,
                    "layer": block(80.0)},
                {"op": "add_layer", "id": "$decided", "page": "$p", "parent": "$balloon", "index": 2,
                    "layer": block(140.0)},
                {"op": "set_attribute", "layer": "$decided", "namespace": "koharu",
                    "key": "disposition", "value": "review"},
                {"op": "add_layer", "id":"$hidden", "page": "$p", "index": 2,
                    "layer": {"kind":"balloon","visible":false,"outline":"M240 0 L320 0 L320 160 L240 160 Z"}},
                {"op":"add_layer","page":"$p","parent":"$hidden","index":0,
                    "layer":block(260.0)},
            ]))?,
        })?;
        let blocks = |project: &Project, page| -> Result<Vec<LayerId>> {
            let blocks = project.blocks(page)?;
            Ok(blocks.into_iter().map(|(id, _)| id).collect())
        };
        let project = session.project();
        let page = project.pages().next().context("a page")?.id;
        let &[kept, beside, decided, hidden] = &blocks(&project, page)?[..] else {
            bail!("four blocks");
        };
        // All four letterings are found again where they were.
        let lettering = |x: f32| Lettering {
            kind: Kind::Text,
            score: 0.9,
            bbox: [x, 20.0, x + 40.0, 140.0],
            mask: Mask {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                pixels: Vec::new(),
            },
            bubble: Some(usize::from(x > 200.0)),
            panel: (x < 200.0).then_some(0),
            room: None,
        };
        let bubble = |bbox: [f32; 4], lettering_ids, panel| {
            let [x0, y0, x1, y1] = bbox.map(f64::from);
            Bubble {
                score: 0.9,
                bbox,
                mask: lettering(20.0).mask,
                outline: Rect::new(x0, y0, x1, y1).to_path(0.1),
                lettering: lettering_ids,
                panel,
            }
        };
        let layout = Layout {
            width: 400,
            height: 400,
            lettering: vec![
                lettering(20.0),
                lettering(80.0),
                lettering(140.0),
                lettering(260.0),
            ],
            bubbles: vec![
                bubble([1.0, 0.0, 200.0, 160.0], vec![0, 1, 2], Some(0)),
                bubble([240.0, 0.0, 320.0, 160.0], vec![3], None),
            ],
            panels: vec![Panel {
                score: 0.9,
                bbox: [0.0, 0.0, 200.0, 160.0],
                mask: lettering(20.0).mask,
            }],
        };
        let panel = project.page(page)?.layers[1].id;
        let invisible = session.preview(&Edit {
            label: "hide remaining panel".into(),
            ops: vec![Op::UpdateLayer {
                layer: panel.into(),
                patch: json!({"visible": false}),
            }],
        })?;
        let detect = |before: &Project, current: &Project| {
            let typography = &[None, None, None, None];
            ops(
                (before, current),
                page,
                &layout,
                typography,
                &[None, None, None, None],
                layers::masks(&layout, typography, None),
                "test",
            )
        };
        assert!(detect(&invisible, &invisible)?.is_empty());
        let Content::Block(block) = &project.layer(beside)?.content else {
            bail!("ordinary block");
        };
        let painted = session.preview(&Edit {
            label: "paint while detecting".into(),
            ops: vec![Op::WritePixels {
                layer: block.mask.id.into(),
                rect: koharu_scene::Rect {
                    x: 80,
                    y: 20,
                    width: 1,
                    height: 1,
                },
                pixels: vec![255],
            }],
        })?;
        assert!(detect(&project, &painted)?.is_empty());
        let balloon = project.page(page)?.layers[1].children[0].id;
        let mut previous = beside;
        for _ in 0..2 {
            let before = session.project();
            let ops = detect(&before, &before)?;
            session.apply(Edit {
                label: "detect".to_owned(),
                ops,
            })?;
            let current = session.project();
            let layers = &current.page(page)?.layers;
            assert_eq!(layers.len(), 3);
            assert_eq!(layers[0], project.page(page)?.layers[0]);
            assert_eq!(layers[1].id, panel);
            assert_eq!(layers[1].children.len(), 1);
            assert_eq!(layers[1].children[0].id, balloon);
            assert_eq!(layers[2], project.page(page)?.layers[2]);
            let found = blocks(&current, page)?;
            let &[_, replaced, _, _] = &found[..] else {
                bail!("four blocks after detection");
            };
            assert_ne!(replaced, previous);
            assert_eq!(found, [kept, replaced, decided, hidden]);
            assert_eq!(current.parent(replaced)?.1.context("balloon")?.id, balloon);
            previous = replaced;
            for id in [kept, decided, hidden] {
                assert_eq!(current.layer(id)?, project.layer(id)?);
                assert_eq!(
                    current.parent(id)?.1.map(|l| l.id),
                    project.parent(id)?.1.map(|l| l.id)
                );
                let Content::Block(block) = &project.layer(id)?.content else {
                    bail!("protected block");
                };
                let mask = block.mask.id;
                assert_eq!(current.tiles_hash(mask)?, project.tiles_hash(mask)?);
            }
        }
        Ok(())
    }
}
