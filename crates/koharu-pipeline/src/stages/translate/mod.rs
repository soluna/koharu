//! Translation: a turn per page in page order, after a history of the
//! project's earlier pages as they are now, so a fix the user made to a name is
//! what the model reads next, and closing the project loses nothing. A page is
//! its texts as a JSON object numbered in reading order, and its answer must
//! keep the keys, held to a schema; an answer echoing the page before's is
//! asked again without the history it copied. A text given back unchanged, such
//! as a copyright line or a "!?", is in the target's script already, so it
//! keeps its own lettering.

mod conversation;
pub(crate) mod glossary;
mod model;
pub(crate) mod normalize;
mod placement;
pub(crate) mod project_profile;
mod turn;

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail, ensure};
use base64::Engine as _;
use icu_experimental::displaynames::{
    DisplayNamesOptions, DisplayNamesPreferences,
    multi::{LanguageDisplayNames, LocaleDisplayNamesFormatter},
};
use icu_locale::LocaleExpander;
use icu_locale_core::{LanguageIdentifier, Locale, langid, subtags::language};
use indoc::formatdoc;
use koharu_llm::rig::{completion::Reasoning, driver::DynModel};
use koharu_scene::{Block, Content, Layer, LayerId, Op, PageId, Project, Role};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::{Value, json};
use tokio::sync::OwnedMutexGuard;
use tracing::{Instrument as _, info_span};

pub(crate) use self::conversation::{Conversation, Conversations};
use self::{conversation::Exchange, turn::Turn};
pub use self::{
    glossary::{
        GlossaryCandidate, GlossaryEvidence, GlossaryReplacement, build_glossary_apply_ops,
        preview_glossary_apply,
    },
    normalize::{normalize_chinese_text, normalize_punctuation_ops},
    project_profile::{
        ChinesePunctuationConfig, GlossaryCategory, GlossaryEntry, HonorificsPolicy,
        ProjectTranslationProfile, SfxPolicy, TranslationStyle, load_project_profile,
        save_project_profile, sidecar_path,
    },
};
use super::{Member, Stopped, Task, action, key, unchanged as unchanged_block};
use crate::{PipelineConfig, Stage};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[derive(specta::Type)]
pub struct TranslatorConfig {
    /// A `vendor/model` reference, as koharu-llm connects one.
    pub model: String,
    /// A language CLDR names in English.
    #[serde(deserialize_with = "target")]
    #[specta(type = String)]
    pub target: LanguageIdentifier,
    /// The user's own instructions to the model, in any language and form,
    /// such as a name's spelling or the tone; they follow Koharu's own system
    /// prompt as written, and can't replace it.
    pub instructions: String,
    /// Whether each page's turn shows the model the page itself beside its
    /// texts, as an image goes with a chat message to OpenAI's and Gemini's
    /// models; a model that reads no images goes without it.
    pub vision: bool,
    /// How much the model reasons before it answers: off, or one of rig's
    /// portable levels after OpenAI's `reasoning_effort`, written as one word;
    /// the model's own default when unset. rig refuses off for a model that
    /// can't stop reasoning.
    #[serde(with = "koharu_llm::reasoning")]
    #[specta(type = Option<String>)]
    pub reasoning: Option<Reasoning>,
}

impl Default for TranslatorConfig {
    fn default() -> Self {
        Self {
            // On 16 Blue Archive pages 9B read names and meaning that 2B
            // missed, such as Shale for シャーレ where 2B wrote "tray", at
            // about twice the decoding time.
            model: "koharu/index-translate-9b".to_owned(),
            target: langid!("en"),
            instructions: String::new(),
            vision: false,
            reasoning: None,
        }
    }
}

/// The system prompt: Index-Translate's structured-data template in English,
/// as bilibili/Index-Translate's `docs/prompts.md` gives it
/// (93ac63774d1c6939aec05e6f0f191bf90f225365, Apache-2.0), for the JSON the
/// answer is parsed by; then global instructions, project profile guidance,
/// and page-prioritized glossary entries.
#[cfg(test)]
fn system(config: &TranslatorConfig) -> Result<String> {
    system_with_profile(config, &ProjectTranslationProfile::default(), &[])
}

fn system_with_profile(
    config: &TranslatorConfig,
    profile: &ProjectTranslationProfile,
    page_texts: &[String],
) -> Result<String> {
    let mut sections = vec![formatdoc! {"
        Translate the manga text in each message into {target}. Each message is a page's texts as a JSON object, numbered in reading order: translate only the values, and never alter the structure or the keys. Output only the translated JSON, without any explanation.",
        target = name(&config.target)?,
    }];
    let global = config.instructions.trim();
    if !global.is_empty() {
        sections.push(global.to_owned());
    }
    if let Some(style) = match profile.style {
        TranslationStyle::Default => None,
        TranslationStyle::Natural => Some(
            "Translation style: write natural, idiomatic manga dialogue that matches each character's voice and pacing.",
        ),
        TranslationStyle::Faithful => Some(
            "Translation style: stay faithful to the source wording, nuance, tone, and sentence structure.",
        ),
        TranslationStyle::LightNovel => Some(
            "Translation style: use expressive light-novel prose with vivid rhythm and clear character nuance.",
        ),
    } {
        sections.push(style.to_owned());
    }
    if let Some(honorifics) = match profile.honorifics {
        HonorificsPolicy::Auto => None,
        HonorificsPolicy::Keep => Some(
            "Honorifics policy: keep Japanese honorifics and titles (such as -san, -kun, -chan, -sama, -sensei, -senpai) appropriately.",
        ),
        HonorificsPolicy::Localize => Some(
            "Honorifics policy: localize honorifics naturally into target-language equivalents rather than keeping raw Japanese suffixes.",
        ),
    } {
        sections.push(honorifics.to_owned());
    }
    let project_instructions = profile.instructions.trim();
    if !project_instructions.is_empty() {
        sections.push(project_instructions.to_owned());
    }
    if let Some(glossary) =
        glossary::format_glossary_prompt(&profile.glossary, page_texts, &config.target)
    {
        sections.push(glossary);
    }
    Ok(sections.join("\n\n"))
}

fn load_profile(member: &Member) -> Result<ProjectTranslationProfile> {
    let project_path = member.session.lock().path().to_path_buf();
    project_profile::load_project_profile(&project_path).with_context(|| {
        format!(
            "failed to load project translation profile {}",
            project_path.display()
        )
    })
}

fn target<'de, D: Deserializer<'de>>(deserializer: D) -> Result<LanguageIdentifier, D::Error> {
    let target = LanguageIdentifier::deserialize(deserializer)?;
    name(&target).map_err(D::Error::custom)?;
    Ok(target)
}

/// A page's texts, the page as a JPEG in base 64 when the model sees it, and
/// the pages before it.
struct Page {
    before: Project,
    blocks: Vec<LayerId>,
    texts: Vec<String>,
    image: Option<String>,
    history: Vec<Exchange>,
}

pub(crate) async fn translate(
    task: &Task,
    config: &PipelineConfig,
    mut conversation: OwnedMutexGuard<Conversation>,
    glossary_pages: Vec<PageId>,
) -> Result<Vec<LayerId>> {
    let member = &task.members[0];
    let translator = config.translator.clone();
    let (read, vision, target) = (member.clone(), translator.vision, translator.target.clone());
    let (mut profile, page, glossary) = tokio::task::spawn_blocking(move || -> Result<_> {
        let _span = info_span!("read", stage = %Stage::Translate, page = read.index + 1).entered();
        let profile = load_profile(&read)?;
        let page = page(&read, vision, &target, &profile)?;
        let glossary = if glossary_pages.is_empty() {
            None
        } else {
            let (revision, project) = {
                let session = read.session.lock();
                (session.revision(), session.project())
            };
            let sources = glossary::sources(&project, Some(&glossary_pages), &target);
            (!sources.is_empty()).then_some((revision, sources))
        };
        Ok((profile, page, glossary))
    })
    .await??;
    if page.is_none() && glossary.is_none() {
        return Ok(Vec::new());
    }
    let conversation = &mut *conversation;
    let model = match key(Stage::Translate, config) {
        // A local model loads on the GPU thread, which only hands it over:
        // its engine runs on a thread of its own, so the turn waits off the
        // GPU thread, and the other stages go on.
        Some(key) => {
            let (reference, images) = (translator.model.clone(), translator.vision);
            task.inference(&[member], move |models| {
                let model = models.get(&key, |_| model::load(&reference, images))?;
                Ok(DynModel::clone(model))
            })
            .await?
        }
        None => {
            task.started(&[member]);
            conversation.hosted(&translator).await?
        }
    };
    if let Some((revision, sources)) = glossary {
        let prepare = glossary::prepare(member, revision, sources, &translator, profile, &model);
        profile = tokio::select! {
            result = prepare => result?,
            () = member.cancel.cancelled() => return Err(Stopped.into()),
        };
    }
    let Some(page) = page else {
        return Ok(Vec::new());
    };
    let system = system_with_profile(&translator, &profile, &page.texts)?;
    // A scoped character rule can also cover an inline mention. For
    // unscoped rules, only insist on a direct call or an honorific.
    let mut names = Vec::new();
    for entry in &profile.glossary {
        let source = entry.source.trim();
        let target = entry.target.trim();
        if entry.category != GlossaryCategory::Character
            || !entry.applies_to(&translator.target)
            || source.is_empty()
            || target.is_empty()
        {
            continue;
        }
        for (index, text) in page.texts.iter().enumerate() {
            if text.trim_matches(glossary::is_edge_punctuation) == source
                || (entry.language.is_some() && glossary::mentions(text, source))
                || text.match_indices(source).any(|(start, _)| {
                    glossary::honorific_byte_len(&text[start + source.len()..]).is_some()
                })
            {
                names.push((index, target));
            }
        }
    }
    let turn = Turn::new(
        system,
        target_lang(&translator.target),
        &page.texts,
        page.image.as_deref(),
        translator.reasoning,
    );
    let answer = turn
        .take(conversation, &page.history, &model, &names)
        .instrument(info_span!("llm", texts = page.texts.len()));
    let translations = tokio::select! {
        answer = answer => answer?,
        () = member.cancel.cancelled() => return Err(Stopped.into()),
    };
    let normalize_zh = translator.target.language == language!("zh") && profile.punctuation.enabled;
    let translated = page
        .blocks
        .into_iter()
        .zip(page.texts)
        .zip(translations)
        .map(|((block, source_text), text)| {
            let text = if normalize_zh && text.trim() != source_text.trim() {
                normalize::normalize_chinese_text(&text, &profile.punctuation)
            } else {
                text
            };
            Translated {
                block,
                text,
                placed: None,
            }
        })
        .collect();
    // Placing measures the texts, which waits for a font that isn't in yet,
    // so it's done before the project is held to write them.
    let (read, target) = (member.clone(), translator.target.clone());
    let before = page.before;
    let (before, translated) = tokio::task::spawn_blocking(move || -> Result<_> {
        let _span = info_span!("place", stage = %Stage::Translate, page = read.index + 1).entered();
        let project = read.session.lock().project();
        let placed = placed(&before, &project, read.page, translated, &target)?;
        Ok((before, placed))
    })
    .await??;
    member
        .apply_with_result(Stage::Translate, move |session, conflicts| {
            let sfx = load_project_profile(session.path())?.sfx;
            Ok(written(
                &before,
                &session.project(),
                translated,
                &translator,
                sfx,
                conflicts,
            ))
        })
        .await
}

pub(super) fn replaceable(block: &Block, sfx: SfxPolicy) -> bool {
    block.role != Role::Sfx || sfx == SfxPolicy::Translate
}

/// The page's texts the task works on, the page itself when the model sees
/// it, and the pages before it translated into `target`; `None` when it has
/// no text.
fn page(
    member: &Member,
    vision: bool,
    target: &LanguageIdentifier,
    profile: &ProjectTranslationProfile,
) -> Result<Option<Page>> {
    // A page with no scan, such as a blank one with typed text, goes
    // without its image.
    let seen = if vision { member.scan()? } else { None };
    let (project, image) = match seen {
        Some((project, scan)) => (project, Some(sight(&scan)?)),
        None => (member.session.lock().project(), None),
    };
    let (blocks, texts): (Vec<_>, Vec<_>) = member
        .blocks(&project)
        .into_iter()
        .filter(|(id, block)| {
            let eligible = replaceable(block, profile.sfx);
            if !eligible && member.baseline.is_some() {
                member.writes.lock().conflicts.insert(*id);
            }
            eligible
        })
        .map(|(id, block)| (id, block.source.content.text()))
        .filter(|(_, text)| !text.trim().is_empty())
        .unzip();
    Ok((!texts.is_empty()).then(|| Page {
        blocks,
        texts,
        image,
        history: conversation::history(&project, member.page, target, profile.sfx),
        before: project,
    }))
}

/// The longest side of the page a model sees, in pixels: about 1,120 image
/// tokens to Index-Translate, above the 1,024 llama.cpp asks of Qwen-VL
/// models, where the whole scan took 4,050 and read no better.
const SIGHT: u32 = 1280;

/// `scan` at `SIGHT` as a JPEG in base 64. Each pixel averages the scan's
/// under it: a fraction of Lanczos's time, and the page is on the
/// translation's critical path.
fn sight(scan: &image::DynamicImage) -> Result<String> {
    let page = scan.thumbnail(SIGHT, SIGHT).to_rgb8();
    let mut bytes = Vec::new();
    page.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Jpeg,
    )?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A block's new translation.
struct Translated {
    block: LayerId,
    text: String,
    /// The patch placing it, unless it isn't written.
    placed: Option<Value>,
}

/// Whether `text` is `block`'s source given back: its clean-up would erase
/// the lettering for the translation to redraw it in another hand.
fn unchanged(block: &Block, text: &str) -> bool {
    text.trim() == block.source.content.text().trim()
}

/// `translated` placed on `page`, as it is now.
fn placed(
    before: &Project,
    project: &Project,
    page: PageId,
    mut translated: Vec<Translated>,
    target: &LanguageIdentifier,
) -> Result<Vec<Translated>> {
    let texts: Vec<(LayerId, String)> = translated
        .iter()
        .filter(|each| {
            !each.text.trim().is_empty()
                && unchanged_block(before, project, each.block)
                    .is_some_and(|block| !unchanged(block, &each.text))
        })
        .map(|each| (each.block, each.text.clone()))
        .collect();
    if texts.is_empty() {
        return Ok(translated);
    }
    let mut patches: HashMap<LayerId, Value> = placement::place(project, page, &texts, target)?
        .into_iter()
        .collect();
    for each in &mut translated {
        each.placed = patches.remove(&each.block);
    }
    Ok(translated)
}

/// The ops writing each block's translation, as it's placed, into the project
/// as it is now.
fn written(
    before: &Project,
    project: &Project,
    translated: Vec<Translated>,
    config: &TranslatorConfig,
    sfx: SfxPolicy,
    conflicts: &mut std::collections::BTreeSet<LayerId>,
) -> (Vec<Op>, Vec<LayerId>) {
    let mut replacements = Vec::new();
    let target = &config.target;
    let mut ops = Vec::new();
    for each in translated {
        let block = each.block;
        let Some(found) = unchanged_block(before, project, block).filter(|b| replaceable(b, sfx))
        else {
            conflicts.insert(block);
            continue;
        };
        let Some(placed) = each.placed else {
            if unchanged(found, &each.text) {
                ops.push(Op::UpdateLayer {
                    layer: block.into(),
                    patch: json!({"translation": null, "cleanup": {"visible": false}}),
                });
            }
            continue;
        };
        replacements.push(block);
        ops.push(Op::SetText {
            layer: block.into(),
            text: each.text,
        });
        ops.push(Op::UpdateLayer {
            layer: block.into(),
            patch: placed,
        });
        ops.push(Op::UpdateLayer {
            layer: block.into(),
            patch: json!({"translation": {"language": target}, "cleanup": {"visible": true}}),
        });
        let parameters = json!({"sourceLanguage": found.source.language, "targetLanguage": target});
        ops.push(Op::SetAttribute {
            layer: block.into(),
            namespace: "c2pa".to_owned(),
            key: "translation".to_owned(),
            value: Some(action("c2pa.translated", &config.model, Some(parameters))),
        });
    }
    (ops, replacements)
}

/// Re-runs placement on every writable, visible translated block of `page` (or
/// only `blocks` when specified) using the current renderer config, without
/// modifying text content or calling any model.
pub fn relayout_page(
    project: &Project,
    page: PageId,
    blocks: Option<&[LayerId]>,
    default_target: &LanguageIdentifier,
) -> Result<Vec<Op>> {
    let config = koharu_config::get::<koharu_renderer::RendererConfig>().unwrap_or_default();
    relayout_page_with_config(project, page, blocks, default_target, &config)
}

fn relayout_page_with_config(
    project: &Project,
    page: PageId,
    blocks: Option<&[LayerId]>,
    default_target: &LanguageIdentifier,
    config: &koharu_renderer::RendererConfig,
) -> Result<Vec<Op>> {
    let selected = if let Some(blocks) = blocks {
        let mut set = std::collections::BTreeSet::new();
        for &id in blocks {
            if !matches!(project.layer(id)?.content, Content::Block(_)) {
                bail!("layer {id} isn't a block");
            }
            if project.parent(id)?.0.id != page {
                bail!("block {id} belongs to another page");
            }
            set.insert(id);
        }
        Some(set)
    } else {
        None
    };

    fn collect<'p>(
        project: &'p Project,
        layers: &'p [Layer],
        selected: Option<&std::collections::BTreeSet<LayerId>>,
        groups: &mut Vec<(LanguageIdentifier, Vec<(LayerId, String)>)>,
        default_target: &LanguageIdentifier,
    ) {
        for layer in layers
            .iter()
            .filter(|layer| layer.visible && f32::from(layer.opacity) > 0.0)
        {
            if let Content::Block(block) = &layer.content
                && selected.is_none_or(|ids| ids.contains(&layer.id))
                && layer.disposition().is_none()
                && project.locked_at(layer.id).is_none()
                && let Some(translation) = &block.translation
            {
                let text = translation.content.text();
                if !text.trim().is_empty() {
                    let language = if translation.language == LanguageIdentifier::UNKNOWN {
                        default_target.clone()
                    } else {
                        translation.language.clone()
                    };
                    if let Some((_, entries)) =
                        groups.iter_mut().find(|(lang, _)| *lang == language)
                    {
                        entries.push((layer.id, text));
                    } else {
                        groups.push((language, vec![(layer.id, text)]));
                    }
                }
            }
            collect(project, &layer.children, selected, groups, default_target);
        }
    }

    let mut groups = Vec::new();
    collect(
        project,
        &project.page(page)?.layers,
        selected.as_ref(),
        &mut groups,
        default_target,
    );
    let mut ops = Vec::new();
    for (target, texts) in groups {
        for (id, patch) in placement::place_with_config(project, page, &texts, &target, config)? {
            ops.push(Op::UpdateLayer {
                layer: id.into(),
                patch,
            });
        }
    }
    Ok(ops)
}

/// The target as it's named: Chinese by its script, which its region implies,
/// and another language without a region its language implies, as ja-JP is
/// Japanese.
fn named(target: &LanguageIdentifier) -> LanguageIdentifier {
    let mut target = target.clone();
    let expander = LocaleExpander::new_extended();
    if target.language == language!("zh") {
        expander.maximize(&mut target);
        target.region = None;
    } else {
        expander.minimize(&mut target);
    }
    target
}

/// The target as PLaMo 3 Translate's chat template reads `target_lang`: the
/// language and the script it's [`named`] by, in lower case, such as `zh-hans`.
fn target_lang(target: &LanguageIdentifier) -> String {
    let mut target = named(target);
    target.region = None;
    target.to_string().to_ascii_lowercase()
}

/// The target's plain English name from CLDR, such as Simplified Chinese, as
/// it's [`named`]. A language CLDR doesn't name fails, rather than going in as
/// its tag.
fn name(target: &LanguageIdentifier) -> Result<String> {
    let target = named(target);
    let english = DisplayNamesPreferences::from(&langid!("en"));
    let options = DisplayNamesOptions::default();
    let languages = LanguageDisplayNames::try_new(english, options)
        .context("couldn't load CLDR's language names")?;
    ensure!(
        languages.of(target.language).is_some(),
        "CLDR has no English name for {target}"
    );
    let locales = LocaleDisplayNamesFormatter::try_new(english, options)
        .context("couldn't load CLDR's locale names")?;
    Ok(locales.of(&Locale::from(target)).into_owned())
}

#[cfg(test)]
mod tests {
    use indoc::indoc;
    use koharu_scene::{Edit, Session};

    use super::*;

    #[test]
    fn a_balloon_locked_while_translating_leaves_the_others_their_translation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())?;
        let block = |x: f64| {
            json!({"kind": "block", "source": {
                "content": "猫", "language": "ja",
                "frame": {"box": {"bounds": {"x": x, "y": 20.0, "width": 40.0, "height": 120.0}}},
            }})
        };
        session.apply(Edit {
            label: "test".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "id": "$balloon", "page": "$p", "index": 0,
                    "layer": {"kind": "balloon", "outline": "M0 0 L200 0 L200 160 L0 160 Z"}},
                {"op": "add_layer", "page": "$p", "parent": "$balloon", "index": 0,
                    "layer": block(20.0)},
                {"op": "add_layer", "page": "$p", "index": 1, "layer": block(220.0)},
                // The lock comes on after the translator read the page.
                {"op": "update_layer", "layer": "$balloon", "patch": {"locked": true}},
            ]))?,
        })?;
        let project = session.project();
        let page = project.pages().next().context("a page")?.id;
        let translated = project
            .blocks(page)?
            .into_iter()
            .map(|(block, _)| Translated {
                block,
                text: "Cat".to_owned(),
                placed: Some(json!({})),
            })
            .collect();
        let (ops, replacements) = written(
            &project,
            &project,
            translated,
            &TranslatorConfig::default(),
            SfxPolicy::Translate,
            &mut Default::default(),
        );
        assert_eq!(replacements, [project.page(page)?.layers[1].id]);
        session.apply(Edit {
            label: "translate".to_owned(),
            ops,
        })?;
        let translations: Vec<Option<String>> = session
            .project()
            .blocks(page)?
            .into_iter()
            .map(|(_, block)| block.translation.as_ref().map(|text| text.content.text()))
            .collect();
        assert_eq!(translations, [None, Some("Cat".to_owned())]);
        Ok(())
    }

    #[test]
    fn only_committed_replacements_are_cleaned_after_manual_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("edits.khr"), koharu_scene::Meta::default())?;
        let mut seed = vec![json!({
            "op": "add_page", "id": "$p", "index": 0, "size": {"width": 800, "height": 400}
        })];
        for i in 0..8 {
            let frame = json!({"box": {"bounds": {
                "x": i * 90, "y": 20, "width": 60, "height": 80
            }}});
            seed.push(json!({
                "op": "add_layer", "page": "$p", "index": i,
                "layer": {
                    "kind": "block", "role": if i == 5 { "sfx" } else { "text" },
                    "source": {"content": "猫", "language": "ja", "frame": frame},
                    "translation": {"content": "Old", "language": "en", "frame": frame}
                }
            }));
        }
        session.apply(Edit {
            label: "seed".to_owned(),
            ops: serde_json::from_value(Value::Array(seed))?,
        })?;
        let before = session.project();
        let page = before.pages().next().context("page")?;
        let ids: Vec<_> = page.layers.iter().map(|layer| layer.id).collect();
        let translated = ids
            .iter()
            .enumerate()
            .map(|(i, &block)| Translated {
                block,
                // Both a stale echo and a valid echo must stay out of cleanup.
                text: if i == 1 || i == 6 { "猫" } else { "Cat" }.to_owned(),
                placed: (i != 1 && i != 6).then(|| json!({})),
            })
            .collect();
        session.apply(Edit {
            label: "manual edits".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "update_layer", "layer": ids[0], "patch": {"source": {"content": "犬"}}},
                {"op": "set_text", "layer": ids[1], "text": "Mine"},
                {"op": "update_layer", "layer": ids[2], "patch": {
                    "translation": {"frame": {"box": {"bounds": {"x": 210, "y": 30, "width": 45, "height": 90}}}}
                }},
                {"op": "update_layer", "layer": ids[3], "patch": {"cleanup": {"visible": false}}},
                {"op": "set_attribute", "layer": ids[4], "namespace": "koharu", "key": "disposition", "value": "review"}
            ]))?,
        })?;
        let edited = session.project();
        let mut conflicts = Default::default();
        let (ops, replacements) = written(
            &before,
            &edited,
            translated,
            &TranslatorConfig::default(),
            SfxPolicy::Annotate,
            &mut conflicts,
        );
        assert_eq!(conflicts, ids[..6].iter().copied().collect());
        assert_eq!(replacements, [ids[7]]);
        session.apply(Edit {
            label: "translate".to_owned(),
            ops,
        })?;
        let after = session.project();
        for &id in &ids[..6] {
            assert_eq!(after.layer(id)?, edited.layer(id)?);
        }
        let Content::Block(echo) = &after.layer(ids[6])?.content else {
            bail!("missing echo");
        };
        assert!(echo.translation.is_none() && !echo.cleanup.visible);
        Ok(())
    }

    #[test]
    fn a_language_cldr_doesnt_name_fails() {
        let language = LanguageIdentifier::try_from_str("xx").expect("a tag");
        assert!(name(&language).is_err());
    }

    #[test]
    fn instructions_follow_the_whole_template() {
        let template = system(&TranslatorConfig::default()).expect("English names it");
        let config = TranslatorConfig {
            instructions: indoc! {"

                シャーレはSchaleと訳す。

                敬称は残す。

            "}
            .to_owned(),
            ..Default::default()
        };
        assert_eq!(
            system(&config).expect("English names it"),
            formatdoc! {"
                {template}

                シャーレはSchaleと訳す。

                敬称は残す。",
                template = template,
            }
        );
    }

    #[test]
    fn relayout_page_updates_only_writable_visible_translated_blocks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("test.khr"), koharu_scene::Meta::default())?;
        let block = |text: &str, x: f64, visible: bool, locked: bool, translated: bool| {
            let mut value = json!({
                "kind": "block",
                "visible": visible,
                "locked": locked,
                "source": {
                    "content": "猫",
                    "language": "ja",
                    "frame": {"box": {"bounds": {"x": x, "y": 20.0, "width": 60.0, "height": 80.0}}},
                },
            });
            if translated {
                value["translation"] = json!({
                    "content": text,
                    "language": "en",
                    "frame": {"box": {"bounds": {"x": x, "y": 20.0, "width": 60.0, "height": 80.0}}},
                });
            }
            value
        };
        session.apply(Edit {
            label: "test".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "id": "$ok", "page": "$p", "index": 0, "layer": block("Cat", 20.0, true, false, true)},
                {"op": "add_layer", "id": "$locked", "page": "$p", "index": 1, "layer": block("Dog", 100.0, true, true, true)},
                {"op": "add_layer", "id": "$hidden", "page": "$p", "index": 2, "layer": block("Fox", 180.0, false, false, true)},
                {"op": "add_layer", "id": "$empty", "page": "$p", "index": 3, "layer": block("   ", 260.0, true, false, true)},
                {"op": "set_attribute", "layer": "$ok", "namespace": "koharu", "key": "disposition", "value": "preserve"},
                {"op": "add_layer", "id": "$none", "page": "$p", "index": 4, "layer": block("", 320.0, true, false, false)},
                {"op": "add_layer", "id": "$writable", "page": "$p", "index": 5, "layer": block("Bee", 320.0, true, false, true)},
            ]))?,
        })?;
        let project = session.project();
        let page = project.pages().next().context("a page")?.id;
        let ops = relayout_page_with_config(
            &project,
            page,
            None,
            &langid!("en"),
            &koharu_renderer::RendererConfig::default(),
        )?;
        assert_eq!(ops.len(), 1);
        let Op::UpdateLayer { layer, patch } = &ops[0] else {
            anyhow::bail!("expected UpdateLayer");
        };
        assert_eq!(*layer, project.page(page)?.layers[5].id.into());
        assert!(patch.pointer("/translation/content").is_none());
        Ok(())
    }

    #[test]
    fn relayout_page_can_target_selected_blocks_without_touching_others() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("target.khr"), koharu_scene::Meta::default())?;
        let block = |text: &str, x: f64| {
            json!({
                "kind": "block",
                "source": {
                    "content": "猫",
                    "language": "ja",
                    "frame": {"box": {"bounds": {"x": x, "y": 20.0, "width": 60.0, "height": 80.0}}},
                },
                "translation": {
                    "content": text,
                    "language": "en",
                    "frame": {"box": {"bounds": {"x": x, "y": 20.0, "width": 60.0, "height": 80.0}}},
                },
            })
        };
        session.apply(Edit {
            label: "seed".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p1", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_page", "id": "$p2", "index": 1, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "page": "$p1", "index": 0, "layer": block("Cat", 20.0)},
                {"op": "add_layer", "page": "$p1", "index": 1, "layer": block("Dog", 120.0)},
                {"op": "add_layer", "page": "$p1", "index": 2, "layer": {"kind": "group"}},
                {"op": "add_layer", "page": "$p2", "index": 0, "layer": block("Fox", 20.0)},
            ]))?,
        })?;
        let project = session.project();
        let mut pages = project.pages();
        let p1 = pages.next().context("p1")?;
        let p2 = pages.next().context("p2")?;
        let (block_a, group, other_page_block) =
            (p1.layers[0].id, p1.layers[2].id, p2.layers[0].id);

        let ops = relayout_page_with_config(
            &project,
            p1.id,
            Some(&[block_a, block_a]),
            &langid!("en"),
            &koharu_renderer::RendererConfig::default(),
        )?;
        assert_eq!(ops.len(), 1);
        let Op::UpdateLayer { layer, .. } = &ops[0] else {
            anyhow::bail!("expected UpdateLayer");
        };
        assert_eq!(*layer, block_a.into());

        assert!(
            relayout_page_with_config(
                &project,
                p1.id,
                Some(&[group]),
                &langid!("en"),
                &koharu_renderer::RendererConfig::default(),
            )
            .is_err()
        );
        assert!(
            relayout_page_with_config(
                &project,
                p1.id,
                Some(&[other_page_block]),
                &langid!("en"),
                &koharu_renderer::RendererConfig::default(),
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn system_prompt_includes_profile_rules_and_glossary() -> Result<()> {
        let config = TranslatorConfig {
            target: langid!("zh-CN"),
            instructions: "Global rule.".to_owned(),
            ..Default::default()
        };
        let profile = ProjectTranslationProfile {
            style: TranslationStyle::LightNovel,
            honorifics: HonorificsPolicy::Keep,
            sfx: SfxPolicy::Annotate,
            instructions: "Project rule.".to_owned(),
            punctuation: ChinesePunctuationConfig::default(),
            glossary: vec![GlossaryEntry {
                id: "g1".to_owned(),
                source: "シャーレ".to_owned(),
                target: "夏莱".to_owned(),
                language: None,
                category: GlossaryCategory::Organization,
                note: String::new(),
                aliases: Vec::new(),
            }],
        };
        let prompt = system_with_profile(&config, &profile, &["シャーレへ行く".to_owned()])?;
        assert!(prompt.contains("Global rule."));
        assert!(prompt.contains("Translation style: use expressive light-novel prose"));
        assert!(prompt.contains("Honorifics policy: keep Japanese honorifics"));
        assert!(prompt.contains("Project rule."));
        assert!(prompt.contains("シャーレ -> 夏莱 (organization)"));
        Ok(())
    }

    pub(super) fn test_member(session: Session, page_id: PageId) -> Member {
        Member {
            run: crate::RunId(1),
            job: petgraph::stable_graph::NodeIndex::new(0),
            page: page_id,
            index: 0,
            blocks: None,
            require_translation: false,
            baseline: None,
            writes: Default::default(),
            session: std::sync::Arc::new(parking_lot::Mutex::new(session)),
            cancel: tokio_util::sync::CancellationToken::new(),
            started: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    #[test]
    fn only_translate_policy_replaces_sfx() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session =
            Session::create(dir.path().join("sfx.khr"), koharu_scene::Meta::default())?;
        session.apply(Edit {
            label: "seed".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "page": "$p", "index": 0, "layer": {
                    "kind": "block", "role": "text",
                    "source": {"content": "こんにちは", "language": "ja", "frame": {"box": {"bounds": {"x": 10.0, "y": 10.0, "width": 80.0, "height": 40.0}}}}
                }},
                {"op": "add_layer", "page": "$p", "index": 1, "layer": {
                    "kind": "block", "attributes": {"koharu": {"disposition": "review"}},
                    "source": {"content": "待", "language": "ja", "frame": {"box": {"bounds": {"x": 10.0, "y": 140.0, "width": 80.0, "height": 40.0}}}}
                }},
                {"op": "add_layer", "page": "$p", "index": 2, "layer": {
                    "kind": "block", "role": "sfx",
                    "source": {"content": "ドカーン", "language": "ja", "frame": {"box": {"bounds": {"x": 10.0, "y": 80.0, "width": 80.0, "height": 40.0}}}}
                }}
            ]))?,
        })?;
        let page_id = session.project().pages().next().context("page")?.id;
        let member = test_member(session, page_id);
        for sfx in [SfxPolicy::KeepOriginal, SfxPolicy::Annotate] {
            let profile = ProjectTranslationProfile {
                sfx,
                ..Default::default()
            };
            let filtered =
                page(&member, false, &langid!("zh-CN"), &profile)?.context("page texts")?;
            assert_eq!(filtered.texts, vec!["こんにちは"]);
        }

        let translate_all = ProjectTranslationProfile::default();
        let all = page(&member, false, &langid!("zh-CN"), &translate_all)?.context("page texts")?;
        assert_eq!(all.texts, vec!["こんにちは", "ドカーン"]);
        Ok(())
    }
}
