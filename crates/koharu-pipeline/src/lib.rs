//! Koharu's models run over a project's pages: every stage on every page in
//! one click, or one stage by hand on a page, a block, or a painted area. The
//! README is the design.

mod config;
mod error;
mod event;
mod gpu;
mod pipeline;
mod request;
mod scheduler;
mod stages;

pub use config::PipelineConfig;
pub use error::{Error, Result};
pub use event::{Event, Outcome, RunId};
pub use pipeline::Pipeline;
pub use request::{Area, Onto, Request, Stage, Target};
pub use stages::{
    detect::{Detector, DetectorConfig, Thresholds},
    inpaint::{Inpainter, InpainterConfig},
    recognize::{Recognizer, RecognizerConfig},
    translate::{
        ChinesePunctuationConfig, GlossaryCandidate, GlossaryCategory, GlossaryEntry,
        GlossaryEvidence, GlossaryReplacement, HonorificsPolicy, ProjectTranslationProfile,
        SfxPolicy, TranslationStyle, TranslatorConfig, build_glossary_apply_ops,
        discover_glossary_candidates, load_project_profile, normalize_chinese_text,
        normalize_punctuation_ops, preview_glossary_apply, relayout_page, save_project_profile,
        sidecar_path,
    },
};
