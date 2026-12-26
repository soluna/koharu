//! Project glossary discovery, prompt formatting, and single-pass batch apply.

use std::collections::{HashMap, HashSet};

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
    "皆様",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlossaryEvidence {
    pub page: PageId,
    pub page_index: usize,
    pub layer: LayerId,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlossaryCandidate {
    pub source: String,
    pub reason: String,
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
    seen_texts: HashSet<String>,
}

/// Scans project source text for high-confidence proper-noun candidates using
/// self-introduction and Japanese honorific patterns.
pub fn discover_glossary_candidates(
    project: &Project,
    existing: &[GlossaryEntry],
) -> Vec<GlossaryCandidate> {
    let mut candidates: HashMap<String, CandidateAccumulator> = HashMap::new();

    for (page_index, page) in project.pages().enumerate() {
        let Ok(blocks) = project.blocks(page.id) else {
            continue;
        };
        for (layer, block) in blocks {
            let full_text = block.source.content.text();
            for raw_line in full_text.lines() {
                let trimmed = raw_line.trim();
                if trimmed.is_empty() || trimmed == "..." {
                    continue;
                }
                let text = strip_list_prefix(trimmed);
                let evidence = GlossaryEvidence {
                    page: page.id,
                    page_index,
                    layer,
                    text: truncate_chars(trimmed, MAX_EVIDENCE_CHARS),
                };

                for found in find_self_introductions(text) {
                    let full_name = clean_candidate(&found);
                    add_candidate(&mut candidates, &full_name, "self_introduction", &evidence);
                    for part in full_name.split_whitespace() {
                        if looks_like_name_part(part) {
                            add_candidate(
                                &mut candidates,
                                part,
                                "self_introduction_part",
                                &evidence,
                            );
                        }
                    }
                }

                for (prefix, honorific) in find_honorifics(text) {
                    let cleaned = clean_honorific_candidate(&prefix, &honorific);
                    add_candidate(&mut candidates, &cleaned, "honorific", &evidence);
                }
            }
        }
    }

    let covered: Vec<String> = existing
        .iter()
        .map(|entry| candidate_key(&entry.source))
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
pub fn format_glossary_prompt(entries: &[GlossaryEntry], page_texts: &[String]) -> Option<String> {
    let valid: Vec<&GlossaryEntry> = entries
        .iter()
        .filter(|entry| !entry.source.trim().is_empty() && !entry.target.trim().is_empty())
        .collect();
    if valid.is_empty() {
        return None;
    }

    let joined_lower = page_texts.join("\n").to_lowercase();
    let mut matched = Vec::new();
    let mut rest = Vec::new();
    for entry in valid {
        let needle = entry.source.trim().to_lowercase();
        if !needle.is_empty() && joined_lower.contains(&needle) {
            matched.push(entry);
        } else {
            rest.push(entry);
        }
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
    rules: &[(String, String)],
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
                let after = apply_rules_single_pass(&before, rules);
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

fn build_rules(entries: &[GlossaryEntry]) -> Vec<(String, String)> {
    let mut rules: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for entry in entries {
        let source = entry.source.trim();
        let target = entry.target.trim();
        if source.is_empty() || target.is_empty() {
            continue;
        }
        for alias in &entry.aliases {
            let alias = alias.trim();
            if !alias.is_empty() && alias != target && seen.insert(alias.to_owned()) {
                rules.push((alias.to_owned(), target.to_owned()));
            }
        }
        if source != target && seen.insert(source.to_owned()) {
            rules.push((source.to_owned(), target.to_owned()));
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
fn apply_rules_single_pass(text: &str, rules: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        if let Some((pattern, replacement)) =
            rules.iter().find(|(pattern, _)| rest.starts_with(pattern))
        {
            out.push_str(replacement);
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
    let source = clean_candidate(raw_source);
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
            seen_texts: HashSet::new(),
        });
    if reason == "self_introduction" {
        current.reason = reason.to_owned();
        current.source = source;
    }
    if current.seen_texts.insert(evidence.text.clone()) {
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

fn is_edge_punctuation(ch: char) -> bool {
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

fn clean_candidate(source: &str) -> String {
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
    (2..=40).contains(&len)
        && compact.chars().any(|ch| {
            ch.is_ascii_alphabetic()
                || is_cjk(ch)
                || ch == '々'
                || is_hiragana(ch)
                || is_katakana(ch)
        })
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

fn honorific_byte_len(slice: &str) -> Option<(&str, &'static str)> {
    if let Some(rest) = slice.strip_prefix("ちゃ") {
        let mut pos = "ちゃ".len();
        let mut dashes = 0;
        for ch in rest.chars() {
            if ch == 'ー' {
                dashes += 1;
                pos += ch.len_utf8();
            } else if ch == 'ん' && dashes >= 1 {
                pos += ch.len_utf8();
                return Some((&slice[..pos], "ちゃーん"));
            } else {
                break;
            }
        }
    }
    JP_HONORIFICS
        .iter()
        .copied()
        .find(|honorific| slice.starts_with(honorific))
        .map(|honorific| (&slice[..honorific.len()], honorific))
}

fn find_honorifics(text: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let slice = &text[pos..];
        if let Some((matched, canonical)) = honorific_byte_len(slice) {
            let prefix_chars: Vec<char> = text[..pos]
                .chars()
                .rev()
                .take_while(|ch| is_honorific_prefix_char(*ch))
                .take(16)
                .collect();
            if prefix_chars.len() >= 2 {
                let prefix: String = prefix_chars.into_iter().rev().collect();
                results.push((prefix, canonical.to_owned()));
            }
            pos += matched.len();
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

fn clean_honorific_candidate(source: &str, honorific: &str) -> String {
    let cleaned = clean_candidate(source);
    let chars: Vec<char> = cleaned.chars().collect();

    if let Some(found) = trailing_run(&chars, is_kanji, 2, 8) {
        return found;
    }
    if let Some(found) = trailing_run(&chars, is_katakana, 2, 8) {
        return found;
    }
    if let Some(found) = trailing_latin(&chars) {
        return found;
    }
    if matches!(honorific, "さん" | "さま") {
        return String::new();
    }
    if let Some(found) = trailing_run(&chars, |ch| is_hiragana(ch) || ch == 'ー', 2, 12) {
        let h_chars: Vec<char> = found.chars().collect();
        let start = h_chars.len().saturating_sub(5);
        return h_chars[start..].iter().collect();
    }
    String::new()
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
    use koharu_scene::{Edit, Meta, Session};
    use serde_json::json;

    use super::*;

    fn test_project(
        lines: &[(&str, Option<&str>, bool, bool)],
    ) -> anyhow::Result<(Session, PageId)> {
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
        Ok((session, page))
    }

    #[test]
    fn discovers_self_intro_and_honorific_candidates_and_filters_existing() -> anyhow::Result<()> {
        let (session, _) = test_project(&[
            ("私の名前は星野アクアです！", None, true, false),
            ("お兄さん、みな様、あなた様", None, true, false),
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
            category: GlossaryCategory::Organization,
            note: String::new(),
            aliases: Vec::new(),
        }];

        let candidates = discover_glossary_candidates(&project, &existing);
        let sources: Vec<&str> = candidates.iter().map(|c| c.source.as_str()).collect();

        assert!(sources.contains(&"星野アクア"));
        assert!(sources.contains(&"林明"));
        assert!(sources.contains(&"Alice Vance"));
        assert!(sources.contains(&"白銀御行"));
        assert!(!sources.contains(&"シャーレ"));
        assert!(!sources.contains(&"お兄"));
        assert!(!sources.contains(&"みな"));
        assert!(!sources.contains(&"あなた"));
        assert_eq!(candidates[0].reason, "self_introduction");
        Ok(())
    }

    #[test]
    fn formats_glossary_prompt_prioritizing_current_page() {
        let mut entries = vec![
            GlossaryEntry {
                id: "1".to_owned(),
                source: "東京".to_owned(),
                target: "东京".to_owned(),
                category: GlossaryCategory::Place,
                note: String::new(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "2".to_owned(),
                source: "シャーレ".to_owned(),
                target: "夏莱".to_owned(),
                category: GlossaryCategory::Organization,
                note: "搜查社团".to_owned(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "3".to_owned(),
                source: "空".to_owned(),
                target: String::new(),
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
                category: GlossaryCategory::Term,
                note: String::new(),
                aliases: Vec::new(),
            });
        }
        let prompt = format_glossary_prompt(&entries, &["ここはシャーレです".to_owned()])
            .expect("glossary prompt");
        let lines: Vec<&str> = prompt.lines().collect();
        assert_eq!(lines.len(), 61);
        assert!(lines[1].contains("シャーレ -> 夏莱 (organization; 搜查社团)"));
        assert!(!prompt.contains("空 ->"));
    }

    #[test]
    fn preview_and_apply_skip_locked_and_hidden_and_avoid_double_replace() -> anyhow::Result<()> {
        let (mut session, page) = test_project(&[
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
                category: GlossaryCategory::Organization,
                note: String::new(),
                aliases: vec!["沙勒".to_owned()],
            },
            GlossaryEntry {
                id: "2".to_owned(),
                source: "甲".to_owned(),
                target: "甲乙".to_owned(),
                category: GlossaryCategory::Term,
                note: String::new(),
                aliases: Vec::new(),
            },
            GlossaryEntry {
                id: "3".to_owned(),
                source: "甲乙".to_owned(),
                target: "丙".to_owned(),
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
