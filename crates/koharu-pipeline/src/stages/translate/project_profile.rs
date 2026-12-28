//! Per-project translation profile stored beside the `.khr` file as
//! `<project>.khr.translation.json`, keeping `.khr` 1.4.0 files untouched.

use std::{
    ffi::OsString,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use atomicwrites::{AtomicFile, OverwriteBehavior};
use icu_locale_core::LanguageIdentifier;
use parking_lot::Mutex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TranslationStyle {
    #[default]
    Default,
    Natural,
    Faithful,
    LightNovel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HonorificsPolicy {
    #[default]
    Auto,
    Keep,
    Localize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SfxPolicy {
    #[default]
    Translate,
    KeepOriginal,
    Annotate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GlossaryCategory {
    Character,
    Organization,
    Place,
    ItemSkill,
    Term,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ChinesePunctuationConfig {
    pub enabled: bool,
    pub strip_trailing_period: bool,
    pub normalize_ellipsis: bool,
    pub corner_quotes: bool,
    pub fullwidth_punctuation: bool,
}

impl Default for ChinesePunctuationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            strip_trailing_period: true,
            normalize_ellipsis: true,
            corner_quotes: false,
            fullwidth_punctuation: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct GlossaryEntry {
    pub id: String,
    pub source: String,
    pub target: String,
    /// Automatic translations belong to one target. An unscoped project rule applies to all.
    #[specta(type = Option<String>)]
    #[schemars(with = "Option<String>")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<LanguageIdentifier>,
    pub category: GlossaryCategory,
    pub note: String,
    pub aliases: Vec<String>,
}

impl GlossaryEntry {
    pub fn applies_to(&self, target: &LanguageIdentifier) -> bool {
        self.language
            .as_ref()
            .is_none_or(|language| language == target)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectTranslationProfile {
    pub style: TranslationStyle,
    pub honorifics: HonorificsPolicy,
    pub sfx: SfxPolicy,
    pub instructions: String,
    pub punctuation: ChinesePunctuationConfig,
    pub glossary: Vec<GlossaryEntry>,
}

/// Sidecar path next to the project file (`foo.khr` -> `foo.khr.translation.json`).
pub fn sidecar_path(project_path: &Path) -> PathBuf {
    let mut name = OsString::from(project_path.as_os_str());
    name.push(".translation.json");
    PathBuf::from(name)
}

/// Serializes profile reads and writes within one Koharu process. Atomic
/// replacement protects readers from partial files, while this lock keeps a
/// concurrent Agent call from reading an older profile during a write.
static PROFILE_IO: Mutex<()> = Mutex::new(());

/// Loads the sidecar translation profile, returning [`Default::default`] when
/// no sidecar file exists yet.
pub fn load_project_profile(project_path: &Path) -> Result<ProjectTranslationProfile> {
    let _io = PROFILE_IO.lock();
    let path = sidecar_path(project_path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ProjectTranslationProfile::default());
        }
        Err(error) => {
            return Err(error).context("failed to read project translation profile");
        }
    };
    serde_json::from_str(&text).context("failed to parse project translation profile")
}

/// Saves the sidecar translation profile atomically via temp file + rename.
pub fn save_project_profile(
    project_path: &Path,
    profile: &ProjectTranslationProfile,
) -> Result<()> {
    let _io = PROFILE_IO.lock();
    let path = sidecar_path(project_path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .context("failed to create directory for project translation profile")?;
    }
    let bytes = serde_json::to_vec_pretty(profile)
        .context("failed to serialize project translation profile")?;
    AtomicFile::new(&path, OverwriteBehavior::AllowOverwrite)
        .write(|file| file.write_all(&bytes))
        .context("failed to write project translation profile")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_path_appends_to_full_filename() {
        assert_eq!(
            sidecar_path(Path::new("books/chapter1.khr")),
            PathBuf::from("books/chapter1.khr.translation.json")
        );
        assert_eq!(
            sidecar_path(Path::new("plain")),
            PathBuf::from("plain.translation.json")
        );
    }

    #[test]
    fn missing_profile_returns_default() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = load_project_profile(&dir.path().join("missing.khr"))?;
        assert_eq!(profile, ProjectTranslationProfile::default());
        assert!(profile.punctuation.enabled);
        assert!(profile.punctuation.strip_trailing_period);
        assert!(profile.punctuation.normalize_ellipsis);
        assert!(!profile.punctuation.corner_quotes);
        assert!(profile.punctuation.fullwidth_punctuation);
        Ok(())
    }

    #[test]
    fn save_and_load_round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project_path = dir.path().join("nested").join("vol1.khr");
        let profile = ProjectTranslationProfile {
            style: TranslationStyle::LightNovel,
            honorifics: HonorificsPolicy::Keep,
            sfx: SfxPolicy::KeepOriginal,
            instructions: "Keep banter brisk.".to_owned(),
            punctuation: ChinesePunctuationConfig {
                enabled: true,
                strip_trailing_period: false,
                normalize_ellipsis: true,
                corner_quotes: true,
                fullwidth_punctuation: true,
            },
            glossary: vec![GlossaryEntry {
                id: "entry-1".to_owned(),
                source: "シャーレ".to_owned(),
                target: "夏莱".to_owned(),
                language: Some(icu_locale_core::langid!("zh-Hans")),
                category: GlossaryCategory::Organization,
                note: "Federal Investigation Club".to_owned(),
                aliases: vec!["沙勒".to_owned(), "夏雷".to_owned()],
            }],
        };

        save_project_profile(&project_path, &profile)?;
        assert!(sidecar_path(&project_path).exists());
        assert_eq!(load_project_profile(&project_path)?, profile);
        Ok(())
    }

    #[test]
    fn malformed_profile_fails_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project_path = dir.path().join("chapter.khr");
        std::fs::write(sidecar_path(&project_path), b"{ malformed")?;
        assert!(load_project_profile(&project_path).is_err());
        Ok(())
    }

    #[test]
    fn unknown_profile_fields_fail_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project_path = dir.path().join("chapter.khr");
        std::fs::write(sidecar_path(&project_path), br#"{"future": true}"#)?;
        assert!(load_project_profile(&project_path).is_err());
        Ok(())
    }
}
