//! Project glossary discovery, prompt formatting, and single-pass batch apply.

mod prepare;

pub(crate) use prepare::discover;
pub(in crate::stages::translate) use prepare::prepare;

use std::collections::{HashMap, HashSet};

use icu_locale_core::LanguageIdentifier;
use koharu_scene::{Content, Layer, LayerId, Op, PageId, Project};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::project_profile::{GlossaryCategory, GlossaryEntry};

const MAX_CANDIDATES: usize = 24;
const MAX_EVIDENCE_PER_CANDIDATE: usize = 3;
const MAX_EVIDENCE_CHARS: usize = 180;
const MAX_PROMPT_ENTRIES: usize = 60;

const JP_SELF_INTRO_PRONOUNS: &[&str] = &[
    "わたし",
    "あたし",
    "ワタシ",
    "ぼく",
    "おれ",
    "私",
    "僕",
    "俺",
];
const JP_NAME_WORDS: &[&str] = &["名前", "なまえ"];
const JP_NAME_PARTICLES: &[char] = &['は', 'わ', 'が', ':', '：'];
const CN_SELF_INTRO_PREFIXES: &[&str] = &["我的名字是", "我叫"];
const JP_HONORIFICS: &[&str] = &[
    "ちゃん",
    "さん",
    "くん",
    "君",
    "さま",
    "様",
    "先生",
    "先輩",
    "後輩",
];
const TRAILING_INTRO_WORDS: &[&str] = &[
    "と申します",
    "といいます",
    "と言います",
    "です",
    "だ",
    "here",
];
const COMMON_NON_NAMES: &[&str] = &[
    "お兄",
    "お姉",
    "おじ",
    "おば",
    "お母",
    "お父",
    "あなた",
    "お前",
    "みな",
    "みんな",
    "おつかれ",
    "ごくろう",
    "ごちそう",
    "おかあ",
    "おとう",
    "おにい",
    "おねえ",
    "皆様",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlossaryEvidence {
    pub page: PageId,
    pub page_index: usize,
    pub layer: LayerId,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlossaryCandidate {
    pub source: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<GlossaryEntry>,
    pub evidence: Vec<GlossaryEvidence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlossaryReplacement {
    pub page: PageId,
    pub page_index: usize,
    pub layer: LayerId,
    pub source_text: String,
    pub before: String,
    pub after: String,
}

struct CandidateAccumulator {
    source: String,
    reason: String,
    evidence: Vec<GlossaryEvidence>,
    seen_layers: HashSet<LayerId>,
}

pub(super) fn sources(
    project: &Project,
    pages: Option<&[PageId]>,
    target: &LanguageIdentifier,
) -> Vec<GlossaryEvidence> {
    let selected = pages.map(|ids| ids.iter().copied().collect::<HashSet<_>>());
    let mut sources = Vec::new();
    for (page_index, page) in project.pages().enumerate() {
        if selected.as_ref().is_some_and(|ids| !ids.contains(&page.id)) {
            continue;
        }
        let Ok(blocks) = project.blocks(page.id) else {
            continue;
        };
        for (layer, block) in blocks {
            if block.role == koharu_scene::Role::Sfx
                || crate::stages::writable(project, layer).is_none()
            {
                continue;
            }
            let text = block.source.content.text();
            if text.chars().any(char::is_alphanumeric) {
                sources.push(GlossaryEvidence {
                    page: page.id,
                    page_index,
                    layer,
                    text,
                    translation: block
                        .translation
                        .as_ref()
                        .filter(|t| &t.language == target)
                        .map(|t| t.content.text())
                        .filter(|t| !t.trim().is_empty()),
                });
            }
        }
    }
    sources
}

fn candidates(sources: &[GlossaryEvidence], existing: &[GlossaryEntry]) -> Vec<GlossaryCandidate> {
    let mut candidates: HashMap<String, CandidateAccumulator> = HashMap::new();
    for source in sources {
        for raw_line in source.text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed == "..." {
                continue;
            }
            let text = strip_list_prefix(trimmed);
            let evidence = GlossaryEvidence {
                page: source.page,
                page_index: source.page_index,
                layer: source.layer,
                text: truncate_chars(trimmed, MAX_EVIDENCE_CHARS),
                translation: None,
            };

            for found in find_self_introductions(text) {
                let full_name = introduction_name(&found);
                add_candidate(&mut candidates, &full_name, "self_introduction", &evidence);
                for part in full_name.split_whitespace() {
                    if looks_like_name_part(part) {
                        add_candidate(&mut candidates, part, "self_introduction_part", &evidence);
                    }
                }
            }

            for prefix in find_honorifics(text) {
                let cleaned = clean_honorific_candidate(&prefix);
                add_candidate(&mut candidates, &cleaned, "honorific", &evidence);
            }
        }
    }

    // OCR often joins a preceding exclamation to a name. Only split on
    // a small tsu if another occurrence confirms the shorter reading.
    let joined: Vec<_> = candidates
        .iter()
        .filter_map(|(key, item)| {
            let (_, name) = key.rsplit_once('っ')?;
            (item.reason == "honorific" && candidates.contains_key(name))
                .then(|| (key.clone(), name.to_owned()))
        })
        .collect();
    for (key, name) in joined {
        if let Some(item) = candidates.remove(&key) {
            for evidence in item.evidence {
                add_candidate(&mut candidates, &name, "honorific", &evidence);
            }
        }
    }

    let covered: Vec<String> = existing
        .iter()
        .filter(|entry| !entry.target.trim().is_empty())
        .flat_map(|entry| std::iter::once(&entry.source).chain(&entry.aliases))
        .map(|value| candidate_key(value))
        .filter(|key| !key.is_empty())
        .collect();

    let mut ordered: Vec<(String, CandidateAccumulator)> = candidates
        .into_iter()
        .filter(|(key, _)| !is_covered(key, &covered))
        .collect();
    ordered.sort_by(|(_, a), (_, b)| {
        let a_rank = usize::from(a.reason != "self_introduction");
        let b_rank = usize::from(b.reason != "self_introduction");
        a_rank
            .cmp(&b_rank)
            .then_with(|| b.evidence.len().cmp(&a.evidence.len()))
            .then_with(|| b.source.chars().count().cmp(&a.source.chars().count()))
            .then_with(|| a.source.cmp(&b.source))
    });

    ordered
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|(_, item)| GlossaryCandidate {
            source: item.source,
            reason: item.reason,
            suggestion: None,
            evidence: item
                .evidence
                .into_iter()
                .take(MAX_EVIDENCE_PER_CANDIDATE)
                .collect(),
        })
        .collect()
}

/// Formats a concise glossary section for the translation system prompt,
/// prioritizing terms appearing on the current page and capping at 60 entries.
pub(super) fn format_glossary_prompt(
    entries: &[GlossaryEntry],
    page_texts: &[String],
    language: &LanguageIdentifier,
) -> Option<String> {
    let valid: Vec<&GlossaryEntry> = entries
        .iter()
        .filter(|entry| {
            entry.applies_to(language)
                && !entry.source.trim().is_empty()
                && !entry.target.trim().is_empty()
        })
        .collect();
    if valid.is_empty() {
        return None;
    }

    let joined_lower = page_texts.join("\n").to_lowercase();
    let mut matched = Vec::new();
    let mut rest = Vec::new();
    for entry in valid {
        let source = entry.source.trim();
        let present = if entry.language.is_some() {
            page_texts.iter().any(|text| mentions(text, source))
        } else {
            joined_lower.contains(&source.to_lowercase())
        };
        if present {
            matched.push(entry);
        } else if entry.language.is_none() {
            rest.push(entry);
        }
    }
    if matched.is_empty() && rest.is_empty() {
        return None;
    }

    let selected: Vec<&GlossaryEntry> = matched
        .into_iter()
        .chain(rest)
        .take(MAX_PROMPT_ENTRIES)
        .collect();

    let mut lines = Vec::with_capacity(selected.len() + 1);
    lines.push("Glossary (use these exact translations consistently):".to_owned());
    for entry in selected {
        let source = entry.source.trim();
        let target = entry.target.trim();
        let category = category_label(entry.category);
        let note = entry.note.trim();
        let meta = match (category, note.is_empty()) {
            (Some(cat), false) => format!(" ({cat}; {note})"),
            (Some(cat), true) => format!(" ({cat})"),
            (None, false) => format!(" ({note})"),
            (None, true) => String::new(),
        };
        lines.push(format!("- {source} -> {target}{meta}"));
    }
    Some(lines.join("\n"))
}

/// Previews all glossary alias and verbatim-source replacements across visible,
/// unlocked, translated block layers.
pub fn preview_glossary_apply(
    project: &Project,
    entries: &[GlossaryEntry],
) -> Vec<GlossaryReplacement> {
    let rules = build_rules(entries);
    if rules.is_empty() {
        return Vec::new();
    }
    let mut replacements = Vec::new();
    for (page_index, page) in project.pages().enumerate() {
        collect_replacements(
            project,
            page.id,
            page_index,
            &page.layers,
            &rules,
            &mut replacements,
        );
    }
    replacements
}

/// Builds `Op::SetText` operations for all previewed glossary replacements so
/// rich-text marks and styles stay intact.
pub fn build_glossary_apply_ops(project: &Project, entries: &[GlossaryEntry]) -> Vec<Op> {
    preview_glossary_apply(project, entries)
        .into_iter()
        .map(|replacement| Op::SetText {
            layer: replacement.layer.into(),
            text: replacement.after,
        })
        .collect()
}

fn collect_replacements(
    project: &Project,
    page: PageId,
    page_index: usize,
    layers: &[Layer],
    rules: &[(&str, &GlossaryEntry)],
    out: &mut Vec<GlossaryReplacement>,
) {
    for layer in layers
        .iter()
        .filter(|layer| layer.visible && f32::from(layer.opacity) > 0.0)
    {
        if let Content::Block(block) = &layer.content
            && layer.disposition().is_none()
            && project.locked_at(layer.id).is_none()
            && let Some(translation) = &block.translation
        {
            let before = translation.content.text();
            if !before.trim().is_empty() {
                let after = apply_rules_single_pass(&before, &translation.language, rules);
                if after != before {
                    out.push(GlossaryReplacement {
                        page,
                        page_index,
                        layer: layer.id,
                        source_text: block.source.content.text(),
                        before,
                        after,
                    });
                }
            }
        }
        collect_replacements(project, page, page_index, &layer.children, rules, out);
    }
}

fn build_rules(entries: &[GlossaryEntry]) -> Vec<(&str, &GlossaryEntry)> {
    let mut rules = Vec::new();

    for entry in entries {
        let source = entry.source.trim();
        let target = entry.target.trim();
        if source.is_empty() || target.is_empty() {
            continue;
        }
        for alias in &entry.aliases {
            let alias = alias.trim();
            if !alias.is_empty() && alias != target {
                rules.push((alias, entry));
            }
        }
        if source != target {
            rules.push((source, entry));
        }
    }

    rules.sort_by(|(a, _), (b, _)| {
        b.chars()
            .count()
            .cmp(&a.chars().count())
            .then_with(|| b.len().cmp(&a.len()))
    });
    rules
}

/// Applies longest-first literal replacements in one left-to-right pass so
/// newly inserted target text is never matched again by subsequent rules.
fn apply_rules_single_pass(
    text: &str,
    language: &LanguageIdentifier,
    rules: &[(&str, &GlossaryEntry)],
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        if let Some((pattern, entry)) = rules
            .iter()
            .find(|(pattern, entry)| entry.applies_to(language) && rest.starts_with(pattern))
        {
            out.push_str(entry.target.trim());
            pos += pattern.len();
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn category_label(category: GlossaryCategory) -> Option<&'static str> {
    match category {
        GlossaryCategory::Character => Some("character"),
        GlossaryCategory::Organization => Some("organization"),
        GlossaryCategory::Place => Some("place"),
        GlossaryCategory::ItemSkill => Some("item/skill"),
        GlossaryCategory::Term => Some("term"),
        GlossaryCategory::Other => None,
    }
}

fn add_candidate(
    candidates: &mut HashMap<String, CandidateAccumulator>,
    raw_source: &str,
    reason: &str,
    evidence: &GlossaryEvidence,
) {
    let source = raw_source.trim_matches(is_edge_punctuation).to_owned();
    let key = candidate_key(&source);
    if key.is_empty()
        || COMMON_NON_NAMES.contains(&source.as_str())
        || !looks_like_candidate(&source)
    {
        return;
    }
    let current = candidates
        .entry(key)
        .or_insert_with(|| CandidateAccumulator {
            source: source.clone(),
            reason: reason.to_owned(),
            evidence: Vec::new(),
            seen_layers: HashSet::new(),
        });
    if reason == "self_introduction" {
        current.reason = reason.to_owned();
        current.source = source;
    }
    if current.seen_layers.insert(evidence.layer) {
        current.evidence.push(evidence.clone());
    }
}

fn is_covered(candidate: &str, covered: &[String]) -> bool {
    let cand_len = candidate.chars().count();
    covered.iter().any(|existing| {
        if existing == candidate {
            return true;
        }
        cand_len >= 2
            && existing.chars().count() >= 2
            && (existing.contains(candidate) || candidate.contains(existing.as_str()))
    })
}

fn strip_list_prefix(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || bytes[i] != b'.' {
        return line;
    }
    let rest = line[i + 1..].trim_start();
    if let Some(after_open) = rest.strip_prefix('[')
        && let Some(close) = after_open.find(']')
    {
        return after_open[close + 1..].trim();
    }
    line
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

pub(super) fn mentions(text: &str, name: &str) -> bool {
    if name.chars().count() == 1 && name.chars().any(is_cjk) {
        return text.trim_matches(is_edge_punctuation) == name
            || text
                .match_indices(name)
                .any(|(start, _)| honorific_byte_len(&text[start + name.len()..]).is_some());
    }
    // Don't turn Ann in Annette or a short katakana prefix into another speaker.
    let continues = |a: char, b: char| {
        (a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric())
            || (is_katakana(a) && is_katakana(b))
    };
    text.match_indices(name).any(|(start, _)| {
        !text[..start]
            .chars()
            .next_back()
            .zip(name.chars().next())
            .is_some_and(|(a, b)| continues(a, b))
            && !text[start + name.len()..]
                .chars()
                .next()
                .zip(name.chars().next_back())
                .is_some_and(|(a, b)| continues(a, b))
    })
}

pub(super) fn is_edge_punctuation(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t'
            | '\r'
            | '\n'
            | ','
            | '，'
            | '、'
            | ':'
            | '：'
            | ';'
            | '；'
            | '。'
            | '.'
            | '!'
            | '！'
            | '?'
            | '？'
            | '…'
            | '〜'
            | '～'
            | '♡'
            | '♥'
            | '「'
            | '」'
            | '『'
            | '』'
            | '（'
            | '）'
            | '('
            | ')'
            | '['
            | ']'
            | '【'
            | '】'
    )
}

fn introduction_name(source: &str) -> String {
    let mut cleaned = source.trim_matches(is_edge_punctuation).to_owned();
    let lower = cleaned.to_lowercase();
    for suffix in TRAILING_INTRO_WORDS {
        if lower.ends_with(suffix) && cleaned.len() >= suffix.len() {
            let cut = cleaned.len() - suffix.len();
            if cleaned.is_char_boundary(cut) {
                cleaned.truncate(cut);
                break;
            }
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.trim_matches(is_edge_punctuation).to_owned()
}

fn candidate_key(source: &str) -> String {
    source
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '·' | '•' | '・' | '\'' | '’' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_cjk(ch: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&ch)
}

fn is_kanji(ch: char) -> bool {
    is_cjk(ch) || matches!(ch, '々' | '〆' | 'ヵ' | 'ヶ')
}

fn is_hiragana(ch: char) -> bool {
    ('\u{3041}'..='\u{3093}').contains(&ch)
}

fn is_katakana(ch: char) -> bool {
    ('\u{30a1}'..='\u{30f6}').contains(&ch) || ch == 'ー'
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || is_kanji(ch)
        || is_hiragana(ch)
        || is_katakana(ch)
        || matches!(ch, '·' | '•' | '\'' | '-')
}

fn is_honorific_prefix_char(ch: char) -> bool {
    ch.is_ascii_alphabetic() || is_kanji(ch) || is_hiragana(ch) || is_katakana(ch)
}

fn looks_like_candidate(source: &str) -> bool {
    let compact = candidate_key(source);
    let len = compact.chars().count();
    (2..=40).contains(&len) && compact.chars().any(char::is_alphabetic)
}

fn looks_like_name_part(source: &str) -> bool {
    let compact = candidate_key(source);
    let len = compact.chars().count();
    (2..=12).contains(&len) && compact.chars().all(is_name_char)
}

fn find_self_introductions(text: &str) -> Vec<String> {
    let mut results = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();

    for &(byte_idx, _) in &chars {
        let slice = &text[byte_idx..];

        // Japanese: (私|わたし|僕|ぼく|俺|おれ|あたし|ワタシ)(の)?(名前|なまえ)\s*(は|わ|が|:|：)\s*([^\n。！？!?]{2,24})
        for pronoun in JP_SELF_INTRO_PRONOUNS {
            let Some(mut rest) = slice.strip_prefix(pronoun) else {
                continue;
            };
            if let Some(after_no) = rest.strip_prefix('の') {
                rest = after_no;
            }
            for word in JP_NAME_WORDS {
                let Some(after_word) = rest.strip_prefix(word) else {
                    continue;
                };
                let after_ws = after_word.trim_start();
                let mut iter = after_ws.chars();
                let Some(particle) = iter.next() else {
                    continue;
                };
                if JP_NAME_PARTICLES.contains(&particle) {
                    let tail = iter.as_str().trim_start();
                    let captured: String = tail
                        .chars()
                        .take_while(|ch| !matches!(ch, '\n' | '。' | '！' | '？' | '!' | '?'))
                        .take(24)
                        .collect();
                    if captured.chars().count() >= 2 {
                        results.push(captured);
                    }
                }
            }
        }

        // Chinese: (我叫|我的名字是)\s*([\u3400-\u9fff·•]{2,12})
        for prefix in CN_SELF_INTRO_PREFIXES {
            if let Some(after_prefix) = slice.strip_prefix(prefix) {
                let tail = after_prefix.trim_start();
                let captured: String = tail
                    .chars()
                    .take_while(|ch| is_cjk(*ch) || matches!(ch, '·' | '•'))
                    .take(12)
                    .collect();
                if captured.chars().count() >= 2 {
                    results.push(captured);
                }
            }
        }

        // English: my name is ([A-Za-z][A-Za-z .'-]{1,40})
        if let Some(captured) = match_english_self_intro(slice) {
            results.push(captured);
        }
    }

    results
}

fn match_english_self_intro(slice: &str) -> Option<String> {
    let rest = strip_ascii_prefix_ci(slice, "my")?;
    let rest = strip_required_whitespace(rest)?;
    let rest = strip_ascii_prefix_ci(rest, "name")?;
    let rest = strip_required_whitespace(rest)?;
    let rest = strip_ascii_prefix_ci(rest, "is")?;
    let rest = strip_required_whitespace(rest)?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut captured = String::new();
    captured.push(first);
    for ch in chars.take(40) {
        if ch.is_ascii_alphabetic() || matches!(ch, ' ' | '.' | '\'' | '-') {
            captured.push(ch);
        } else {
            break;
        }
    }
    (captured.chars().count() >= 2).then_some(captured)
}

fn strip_ascii_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = text.as_bytes();
    let prefix_bytes = prefix.as_bytes();
    if bytes.len() < prefix_bytes.len() {
        return None;
    }
    if bytes[..prefix_bytes.len()].eq_ignore_ascii_case(prefix_bytes) {
        text.is_char_boundary(prefix_bytes.len())
            .then_some(&text[prefix_bytes.len()..])
    } else {
        None
    }
}

fn strip_required_whitespace(text: &str) -> Option<&str> {
    let trimmed = text.trim_start();
    (trimmed.len() < text.len()).then_some(trimmed)
}

pub(super) fn honorific_byte_len(slice: &str) -> Option<usize> {
    if let Some(rest) = slice.strip_prefix("ちゃ") {
        let mut pos = "ちゃ".len();
        let mut dashes = 0;
        for ch in rest.chars() {
            if ch == 'ー' {
                dashes += 1;
                pos += ch.len_utf8();
            } else if ch == 'ん' && dashes >= 1 {
                pos += ch.len_utf8();
                return Some(pos);
            } else {
                break;
            }
        }
    }
    JP_HONORIFICS
        .iter()
        .copied()
        .find(|honorific| slice.starts_with(honorific))
        .map(str::len)
}

fn find_honorifics(text: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let slice = &text[pos..];
        if let Some(matched) = honorific_byte_len(slice) {
            let prefix_chars: Vec<char> = text[..pos]
                .chars()
                .rev()
                .take_while(|ch| is_honorific_prefix_char(*ch))
                .take(16)
                .collect();
            if prefix_chars.len() >= 2 {
                let prefix: String = prefix_chars.into_iter().rev().collect();
                results.push(prefix);
            }
            pos += matched;
            continue;
        }
        if let Some(ch) = slice.chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    results
}

fn clean_honorific_candidate(source: &str) -> String {
    // The final だ in やまださん belongs to the name, unlike the copula
    // after a self-introduction.
    let chars: Vec<char> = source.chars().collect();

    if let Some(found) = trailing_run(&chars, is_kanji, 2, 8) {
        return found;
    }
    if let Some(found) = trailing_run(&chars, is_katakana, 2, 8) {
        return found;
    }
    if let Some(found) = trailing_latin(&chars) {
        return found;
    }
    trailing_run(&chars, |ch| is_hiragana(ch) || ch == 'ー', 2, 12)
        .filter(|name| name.chars().count() <= 5)
        .unwrap_or_default()
}

fn trailing_run(
    chars: &[char],
    pred: impl Fn(char) -> bool,
    min_len: usize,
    max_len: usize,
) -> Option<String> {
    let mut rev_len = 0;
    for &ch in chars.iter().rev() {
        if pred(ch) {
            rev_len += 1;
            if rev_len == max_len {
                break;
            }
        } else {
            break;
        }
    }
    (rev_len >= min_len).then(|| chars[chars.len() - rev_len..].iter().collect())
}

fn trailing_latin(chars: &[char]) -> Option<String> {
    let mut rev_len = 0;
    for &ch in chars.iter().rev() {
        if ch.is_ascii_alphabetic() || matches!(ch, '\'' | '-') {
            rev_len += 1;
            if rev_len == 40 {
                break;
            }
        } else {
            break;
        }
    }
    if rev_len < 2 {
        return None;
    }
    let slice = &chars[chars.len() - rev_len..];
    let first_alpha = slice.iter().position(char::is_ascii_alphabetic)?;
    let trimmed = &slice[first_alpha..];
    (trimmed.len() >= 2).then(|| trimmed.iter().collect())
}

#[cfg(test)]
mod tests {
    use icu_locale_core::langid;
    use koharu_scene::{Edit, Meta, Session};
    use rig_core::{
        catalog::ModelSpec,
        providers::registry::ProviderId,
        test_utils::{MockCompletionModel, MockTurn},
    };
    use serde_json::json;

    use super::super::{
        ProjectTranslationProfile, TranslatorConfig, load_profile, save_project_profile,
        tests::test_member,
    };
    use super::*;

    fn test_project(
        lines: &[(&str, Option<&str>, bool, bool)],
    ) -> anyhow::Result<(tempfile::TempDir, Session, PageId)> {
        let dir = tempfile::tempdir()?;
        let mut session = Session::create(dir.path().join("glossary.khr"), Meta::default())?;
        let mut ops = vec![json!({
            "op": "add_page",
            "id": "$p",
            "index": 0,
            "size": {"width": 600, "height": 800}
        })];
        for (idx, (src, tr, visible, locked)) in lines.iter().enumerate() {
            let mut layer = json!({
                "kind": "block",
                "visible": visible,
                "locked": locked,
                "source": {
                    "content": src,
                    "language": "ja",
                    "frame": {"box": {"bounds": {"x": 20.0, "y": (idx as f64) * 60.0 + 10.0, "width": 200.0, "height": 50.0}}}
                }
            });
            if let Some(tr) = tr {
                layer["translation"] = json!({
                    "content": tr,
                    "language": "zh-CN",
                    "frame": {"box": {"bounds": {"x": 20.0, "y": (idx as f64) * 60.0 + 10.0, "width": 200.0, "height": 50.0}}}
                });
            }
            ops.push(json!({
                "op": "add_layer",
                "page": "$p",
                "index": idx,
                "layer": layer
            }));
        }
        session.apply(Edit {
            label: "seed".to_owned(),
            ops: serde_json::from_value(serde_json::Value::Array(ops))?,
        })?;
        let page = session.project().pages().next().expect("page").id;
        Ok((dir, session, page))
    }

    #[test]
    fn discovers_self_intro_and_honorific_candidates_and_filters_existing() -> anyhow::Result<()> {
        let (_dir, session, _) = test_project(&[
            ("私の名前は星野アクアです！", None, true, false),
            ("お兄さん、みな様、あなた様", None, true, false),
            ("やまださん、こちらへ", None, true, false),
            ("黒川あかねちゃん、元気？", None, true, false),
            ("白銀御行先輩とシャーレさん", None, true, false),
            ("我叫林明！", None, true, false),
            ("My name is Alice Vance.", None, true, false),
            ("既に登録済みのアリスさん", None, true, false),
        ])?;
        let project = session.project();
        let existing = vec![GlossaryEntry {
            id: "1".to_owned(),
            source: "シャーレ".to_owned(),
            target: "夏莱".to_owned(),
            language: None,
            category: GlossaryCategory::Organization,
            note: String::new(),
            aliases: Vec::new(),
        }];

        let candidates = candidates(&sources(&project, None, &langid!("en")), &existing);
        let sources: Vec<&str> = candidates.iter().map(|c| c.source.as_str()).collect();

        assert!(sources.contains(&"星野アクア"));
        assert!(sources.contains(&"林明"));
        assert!(sources.contains(&"Alice Vance"));
        assert!(sources.contains(&"やまだ"));
        assert!(sources.contains(&"白銀御行"));
        assert!(!sources.contains(&"シャーレ"));
        assert!(!sources.contains(&"お兄"));
        assert!(!sources.contains(&"みな"));
        assert!(!sources.contains(&"あなた"));
        assert_eq!(candidates[0].reason, "self_introduction");
        Ok(())
    }

    #[tokio::test]
    async fn a_dedicated_translator_names_one_character_before_the_first_page() -> anyhow::Result<()>
    {
        let (_dir, session, page) = test_project(&[
            ("ちえりさんは負けられない！", None, true, false),
            ("帰るっちえりちゃん", None, true, false),
            ("ちえりちゃん！", None, true, false),
            ("みなさん", None, true, false),
        ])?;
        let sources = sources(&session.project(), Some(&[page]), &langid!("zh-Hant"));
        let names = candidates(&sources, &[]);
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].source, "ちえり");
        assert_eq!(names[0].evidence.len(), 3);
        let revision = session.revision();
        let member = test_member(session, page);
        let config = TranslatorConfig {
            target: langid!("zh-Hant"),
            ..Default::default()
        };
        let mut spec = ModelSpec::new(ProviderId::declare(koharu_llm::KOHARU)?, "mock");
        spec.details.kind = Some(koharu_llm::TRANSLATION.to_owned());
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(r#"{"terms":[]}"#),
            MockTurn::text(r#"{"01":"千繪里"}"#),
            MockTurn::text(r#"{"terms":[]}"#),
        ])
        .priced_as(spec);
        let model = mock.clone().erase();
        let profile = prepare(
            &member,
            revision.clone(),
            sources.clone(),
            &config,
            ProjectTranslationProfile::default(),
            &model,
        )
        .await?;
        assert_eq!(profile, load_profile(&member)?);
        let lines = ["ちえりさん".to_owned()];
        assert!(
            format_glossary_prompt(&profile.glossary, &lines, &config.target)
                .unwrap()
                .contains("ちえり -> 千繪里")
        );
        assert!(format_glossary_prompt(&profile.glossary, &lines, &langid!("en")).is_none());
        assert_eq!(
            profile,
            prepare(&member, revision, sources, &config, profile.clone(), &model).await?
        );
        assert_eq!(mock.request_count(), 3);
        Ok(())
    }

    #[tokio::test]
    async fn glossary_requires_evidence_and_keeps_concurrent_edits() -> anyhow::Result<()> {
        let (_dir, session, page) = test_project(&[
            ("霧島から北港に向かう", None, true, false),
            ("北港と灯台", None, true, false),
            ("霧島の秘密", None, false, false),
            ("灯台は閉鎖", None, true, true),
        ])?;
        let sources = sources(&session.project(), Some(&[page]), &langid!("zh-Hant"));
        assert_eq!(sources.len(), 2);
        let revision = session.revision();
        let member = test_member(session, page);
        let config = TranslatorConfig::default();
        let reply = r#"{"terms":[
            {"source":"北港","target":"Northport","category":"place"},
            {"source":"霧島","target":"Kirishima","category":"character"},
            {"source":"灯台","target":"Beacon","category":"place"},
            {"source":"水星","target":"Mercury","category":"place"}
        ]}"#;
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(reply),
            MockTurn::text(r#"{"terms":[]}"#),
            MockTurn::text(reply),
            MockTurn::text(r#"{"terms":[]}"#),
        ])
        .erase();
        let initial = ProjectTranslationProfile::default();
        let saved = prepare(
            &member,
            revision.clone(),
            sources.clone(),
            &config,
            initial.clone(),
            &mock,
        )
        .await?;
        assert_eq!(saved.glossary.len(), 1);
        assert_eq!(saved.glossary[0].target, "Northport");
        let mut edited = saved;
        edited.glossary[0].target = "North Harbour".to_owned();
        save_project_profile(member.session.lock().path(), &edited)?;
        let current = prepare(&member, revision, sources, &config, initial, &mock).await?;
        assert_eq!(current, edited);
        assert_eq!(load_profile(&member)?, edited);
        Ok(())
    }

    #[tokio::test]
    async fn chapter_scan_reviews_one_off_names_and_completes_empty_rules() -> anyhow::Result<()> {
        let (_dir, session, page) = test_project(&[
            ("明日、会える？", Some("明天见？"), true, false),
            ("ちあき〜", Some("千明～"), true, false),
            ("「夫」のユースケと", Some("和丈夫雄介"), true, false),
            ("ユースケの本", Some("雄介的书"), true, false),
            ("北港で待つ", None, true, false),
            ("南港で待つ", None, false, false),
            ("合流地点", None, true, true),
        ])?;
        let config = TranslatorConfig {
            target: langid!("zh-CN"),
            ..Default::default()
        };
        let lines = sources(&session.project(), Some(&[page]), &config.target);
        assert!(candidates(&lines, &[]).is_empty());
        assert!(
            sources(&session.project(), None, &langid!("en"))
                .iter()
                .all(|l| l.translation.is_none())
        );
        let revision = session.revision();
        let member = test_member(session, page);
        let initial = ProjectTranslationProfile {
            glossary: vec![
                GlossaryEntry {
                    id: "blank".into(),
                    source: "ちあき".into(),
                    note: "keep".into(),
                    ..Default::default()
                },
                GlossaryEntry {
                    id: "user".into(),
                    source: "北港".into(),
                    target: "北港码头".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        save_project_profile(member.session.lock().path(), &initial)?;
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(
                r#"{"terms":[
                {"source":"ちあき","target":"千明","category":"character"},
                {"source":"ユースケ","target":"雄介","category":"character"},
                {"source":"北港","target":"北港","category":"place"},
                {"source":"南港","target":"南港","category":"place"},
                {"source":"明日","target":"明日","category":"character"}
            ]}"#,
            ),
            MockTurn::text(
                r#"{"terms":[
                {"source":"ちあき","target":"千明","category":"character"},
                {"source":"合流地点","target":"会合点","category":"place"}
            ]}"#,
            ),
        ]);
        let saved = prepare(
            &member,
            revision,
            lines,
            &config,
            initial,
            &mock.clone().erase(),
        )
        .await?;
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let chapter = format!("{:?}", requests[0].chat_history);
        assert!(chapter.contains("千明") && chapter.contains("雄介") && chapter.contains("明天见"));
        assert!(!chapter.contains("南港") && !chapter.contains("合流地点"));
        let review = format!("{:?}", requests[1].chat_history);
        assert!(review.contains("review") && review.contains("明天见"));
        assert_eq!(saved.glossary.len(), 3);
        let blank = &saved.glossary[0];
        assert_eq!(
            (&*blank.id, &*blank.target, &*blank.note),
            ("blank", "千明", "keep")
        );
        assert_eq!(blank.category, GlossaryCategory::Character);
        assert_eq!(blank.language.as_ref(), Some(&config.target));
        assert_eq!(saved.glossary[1].target, "北港码头");
        assert_eq!(saved.glossary[2].target, "雄介");
        assert_eq!(load_profile(&member)?, saved);
        Ok(())
    }

    #[tokio::test]
    async fn glossary_review_keeps_one_spelling_and_rejects_an_unsupported_substring()
    -> anyhow::Result<()> {
        let (_dir, session, page) = test_project(&[
            ("春！", None, true, false),
            ("青春の物語", None, true, false),
            ("空港から出発する", None, true, false),
            ("カナと一緒に", None, true, false),
        ])?;
        let config = TranslatorConfig::default();
        let lines = sources(&session.project(), None, &config.target);
        let revision = session.revision();
        let member = test_member(session, page);
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(
                r#"{"terms":[
                {"source":"春","target":"Haru","category":"character"},
                {"source":"空","target":"Sora","category":"character"},
                {"source":"カナ","target":"Kana","category":"character"},
                {"source":"カナ","target":"Kanna","category":"character"}
            ]}"#,
            ),
            MockTurn::text(
                r#"{"terms":[
                {"source":"春","target":"Haru","category":"character"},
                {"source":"空","target":"Sora","category":"character"},
                {"source":"カナ","target":"Kana","category":"character"}
            ]}"#,
            ),
        ])
        .erase();
        let profile = prepare(
            &member,
            revision,
            lines,
            &config,
            ProjectTranslationProfile::default(),
            &mock,
        )
        .await?;
        assert_eq!(profile.glossary.len(), 2);
        assert!(profile.glossary.iter().any(|e| e.target == "Kana"));
        assert!(profile.glossary.iter().any(|e| e.target == "Haru"));
        assert!(
            format_glossary_prompt(&profile.glossary, &["青春の物語".into()], &config.target)
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn formats_glossary_prompt_prioritizing_current_page() {
        let mut entries = vec![
            GlossaryEntry {
                id: "1".to_owned(),
                source: "東京".to_owned(),
                target: "东京".to_owned(),
                language: None,
                category: GlossaryCategory::Place,
                note: String::new(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "2".to_owned(),
                source: "シャーレ".to_owned(),
                target: "夏莱".to_owned(),
                language: None,
                category: GlossaryCategory::Organization,
                note: "搜查社团".to_owned(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "3".to_owned(),
                source: "空".to_owned(),
                target: String::new(),
                language: None,
                category: GlossaryCategory::Other,
                note: String::new(),
                aliases: Vec::new(),
            },
        ];
        for i in 0..65 {
            entries.push(GlossaryEntry {
                id: format!("extra-{i}"),
                source: format!("用語{i}"),
                target: format!("术语{i}"),
                language: None,
                category: GlossaryCategory::Term,
                note: String::new(),
                aliases: Vec::new(),
            });
        }
        let prompt = format_glossary_prompt(
            &entries,
            &["ここはシャーレです".to_owned()],
            &icu_locale_core::langid!("zh-CN"),
        )
        .expect("glossary prompt");
        let lines: Vec<&str> = prompt.lines().collect();
        assert_eq!(lines.len(), 61);
        assert!(lines[1].contains("シャーレ -> 夏莱 (organization; 搜查社团)"));
        assert!(!prompt.contains("空 ->"));
    }

    #[test]
    fn preview_and_apply_skip_locked_and_hidden_and_avoid_double_replace() -> anyhow::Result<()> {
        let (_dir, mut session, page) = test_project(&[
            ("シャーレに行こう", Some("去沙勒和シャーレ吧"), true, false),
            ("名前", Some("甲"), true, false),
            ("ロック", Some("去沙勒"), true, true),
            ("非表示", Some("去沙勒"), false, false),
        ])?;
        let entries = vec![
            GlossaryEntry {
                id: "1".to_owned(),
                source: "シャーレ".to_owned(),
                target: "夏莱".to_owned(),
                language: None,
                category: GlossaryCategory::Organization,
                note: String::new(),
                aliases: vec!["沙勒".to_owned()],
            },
            GlossaryEntry {
                id: "2".to_owned(),
                source: "甲".to_owned(),
                target: "甲乙".to_owned(),
                language: None,
                category: GlossaryCategory::Term,
                note: String::new(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "3".to_owned(),
                source: "甲乙".to_owned(),
                target: "丙".to_owned(),
                language: None,
                category: GlossaryCategory::Term,
                note: String::new(),
                aliases: Vec::new(),
            },
        ];

        let preview = preview_glossary_apply(&session.project(), &entries);
        assert_eq!(preview.len(), 2);
        assert_eq!(preview[0].after, "去夏莱和夏莱吧");
        assert_eq!(preview[1].after, "甲乙");

        let ops = build_glossary_apply_ops(&session.project(), &entries);
        assert_eq!(ops.len(), 2);
        assert!(matches!(ops[0], Op::SetText { .. }));
        session.apply(Edit {
            label: "apply_glossary".to_owned(),
            ops,
        })?;

        let project = session.project();
        let blocks = project.blocks(page)?;
        let texts: Vec<Option<String>> = blocks
            .iter()
            .map(|(_, b)| b.translation.as_ref().map(|t| t.content.text()))
            .collect();
        assert_eq!(
            texts,
            vec![
                Some("去夏莱和夏莱吧".to_owned()),
                Some("甲乙".to_owned()),
                Some("去沙勒".to_owned()),
                Some("去沙勒".to_owned()),
            ]
        );
        Ok(())
    }
}
