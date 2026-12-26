//! Chinese manga punctuation normalization for translated bubbles.

use anyhow::Result;
use koharu_scene::{Content, Layer, Op, PageId, Project};

use super::project_profile::ChinesePunctuationConfig;

/// Normalizes Chinese manga punctuation in `text` according to `cfg`.
pub fn normalize_chinese_text(text: &str, cfg: &ChinesePunctuationConfig) -> String {
    if !cfg.enabled || text.trim().is_empty() {
        return text.to_owned();
    }

    let has_cjk = text.chars().any(is_cjk_or_fullwidth_punct);
    let segments = split_url_segments(text);
    let mut out = String::with_capacity(text.len());

    for (segment, is_url) in segments {
        if is_url {
            out.push_str(segment);
            continue;
        }
        let mut s = segment.to_owned();
        if cfg.normalize_ellipsis {
            s = normalize_ellipsis(&s);
        }
        if cfg.fullwidth_punctuation && has_cjk {
            s = convert_fullwidth_and_trim_spaces(&s);
        }
        if cfg.corner_quotes {
            s = convert_corner_quotes(&s);
        }
        out.push_str(&s);
    }

    if cfg.strip_trailing_period {
        out = strip_single_trailing_period(&out);
    }

    out
}

/// Emits `Op::SetText` for every writable, visible translated block (and text
/// layer) whose normalized text differs from its current text.
pub fn normalize_punctuation_ops(
    project: &Project,
    page: Option<PageId>,
    cfg: &ChinesePunctuationConfig,
) -> Result<Vec<Op>> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let pages = match page {
        Some(id) => vec![project.page(id)?],
        None => project.pages().collect(),
    };
    let mut ops = Vec::new();
    for page in pages {
        collect_normalize_ops(project, &page.layers, cfg, &mut ops);
    }
    Ok(ops)
}

fn collect_normalize_ops(
    project: &Project,
    layers: &[Layer],
    cfg: &ChinesePunctuationConfig,
    ops: &mut Vec<Op>,
) {
    for layer in layers
        .iter()
        .filter(|layer| layer.visible && f32::from(layer.opacity) > 0.0)
    {
        if layer.disposition().is_none() && project.locked_at(layer.id).is_none() {
            let current = match &layer.content {
                Content::Block(block) => block
                    .translation
                    .as_ref()
                    .map(|translation| translation.content.text()),
                Content::Text(text) => Some(text.content.text()),
                _ => None,
            };
            if let Some(before) = current
                && !before.trim().is_empty()
            {
                let after = normalize_chinese_text(&before, cfg);
                if after != before {
                    ops.push(Op::SetText {
                        layer: layer.id.into(),
                        text: after,
                    });
                }
            }
        }
        collect_normalize_ops(project, &layer.children, cfg, ops);
    }
}

fn is_cjk_or_fullwidth_punct(ch: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&ch)
        || ('\u{3040}'..='\u{30ff}').contains(&ch)
        || ('\u{f900}'..='\u{faff}').contains(&ch)
        || ('\u{3000}'..='\u{303f}').contains(&ch)
}

fn is_cjk_spacing_punct(ch: char) -> bool {
    matches!(ch, '，' | '。' | '！' | '？' | '；' | '：' | '、')
}

/// Splits text into `(slice, is_url)` segments for simple `http://` / `https://` URLs.
fn split_url_segments(text: &str) -> Vec<(&str, bool)> {
    let mut segments = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let rest = &text[cursor..];
        let next_http = rest.find("http://");
        let next_https = rest.find("https://");
        let next = match (next_http, next_https) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let Some(offset) = next else {
            segments.push((rest, false));
            break;
        };
        if offset > 0 {
            segments.push((&rest[..offset], false));
        }
        let url_start = cursor + offset;
        let url_rest = &text[url_start..];
        let mut url_len = url_rest
            .char_indices()
            .find(|&(_, ch)| {
                ch.is_whitespace()
                    || is_cjk_or_fullwidth_punct(ch)
                    || matches!(ch, '”' | '’' | '」' | '』' | '）' | '】')
            })
            .map_or(url_rest.len(), |(idx, _)| idx);
        while url_len > 0 {
            let trimmed = url_rest[..url_len].trim_end_matches([',', ';', ':', '!', '?', '.', ')']);
            if trimmed.len() == url_len {
                break;
            }
            url_len = trimmed.len();
        }
        segments.push((&text[url_start..url_start + url_len], true));
        cursor = url_start + url_len;
    }
    segments
}

fn normalize_ellipsis(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '.' {
            let mut end = i + 1;
            while end < chars.len() && chars[end] == '.' {
                end += 1;
            }
            if end - i >= 2 {
                out.push_str("……");
            } else {
                out.push('.');
            }
            i = end;
        } else if chars[i] == '。' {
            let mut end = i + 1;
            while end < chars.len() && chars[end] == '。' {
                end += 1;
            }
            if end - i >= 3 {
                out.push_str("……");
            } else {
                for _ in i..end {
                    out.push('。');
                }
            }
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn convert_fullwidth_and_trim_spaces(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut last_was_cjk_punct = false;

    for (i, &ch) in chars.iter().enumerate() {
        if last_was_cjk_punct && matches!(ch, ' ' | '\t' | '\u{3000}') {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|idx| chars.get(idx)).copied();
        let next = chars.get(i + 1).copied();
        let between_digits =
            prev.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit());

        let mapped = match ch {
            ',' if !between_digits => '，',
            ':' if !between_digits => '：',
            '?' => '？',
            '!' => '！',
            ';' => '；',
            '(' => '（',
            ')' => '）',
            other => other,
        };
        out.push(mapped);
        last_was_cjk_punct = is_cjk_spacing_punct(mapped);
    }
    out
}

fn convert_corner_quotes(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();

    // Matched straight double quotes "..." -> 「...」
    let mut open_straight: Option<usize> = None;
    for i in 0..chars.len() {
        if chars[i] == '"' {
            if let Some(open_idx) = open_straight.take() {
                chars[open_idx] = '「';
                chars[i] = '」';
            } else {
                open_straight = Some(i);
            }
        }
    }

    // Matched curly double quotes “...” -> 「...」
    let mut double_stack: Vec<usize> = Vec::new();
    for i in 0..chars.len() {
        match chars[i] {
            '“' => double_stack.push(i),
            '”' => {
                if let Some(open_idx) = double_stack.pop() {
                    chars[open_idx] = '「';
                    chars[i] = '」';
                }
            }
            _ => {}
        }
    }

    // Matched curly single quotes ‘...’ -> 『...』
    let mut single_stack: Vec<usize> = Vec::new();
    for i in 0..chars.len() {
        match chars[i] {
            '‘' => single_stack.push(i),
            '’' => {
                if let Some(open_idx) = single_stack.pop() {
                    chars[open_idx] = '『';
                    chars[i] = '』';
                }
            }
            _ => {}
        }
    }

    chars.into_iter().collect()
}

fn strip_single_trailing_period(text: &str) -> String {
    let trimmed = text.trim_end();
    let trailing = &text[trimmed.len()..];
    if let Some(without) = trimmed.strip_suffix('。')
        && !without.is_empty()
        && !without.contains('。')
    {
        return format!("{without}{trailing}");
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use koharu_scene::{Edit, Meta, Session};
    use serde_json::json;

    use super::*;

    #[test]
    fn disabled_config_is_a_noop() {
        let cfg = ChinesePunctuationConfig {
            enabled: false,
            ..Default::default()
        };
        assert_eq!(normalize_chinese_text("你好...", &cfg), "你好...");
    }

    #[test]
    fn normalizes_ellipsis_and_preserves_decimals_and_urls() {
        let cfg = ChinesePunctuationConfig::default();
        assert_eq!(normalize_chinese_text("等等...", &cfg), "等等……");
        assert_eq!(normalize_chinese_text("等等..", &cfg), "等等……");
        assert_eq!(normalize_chinese_text("等等......", &cfg), "等等……");
        assert_eq!(normalize_chinese_text("等等。。。", &cfg), "等等……");
        assert_eq!(normalize_chinese_text("得分是3.5分。", &cfg), "得分是3.5分");
        assert_eq!(
            normalize_chinese_text("详见https://example.com/a...b?x=1!", &cfg),
            "详见https://example.com/a...b?x=1！"
        );
    }

    #[test]
    fn converts_fullwidth_punctuation_and_strips_redundant_spaces() {
        let cfg = ChinesePunctuationConfig::default();
        assert_eq!(
            normalize_chinese_text("你好, 世界! 现在12:30, 售价1,000(元)? ", &cfg),
            "你好，世界！现在12:30，售价1,000（元）？"
        );
    }

    #[test]
    fn converts_matched_corner_quotes_and_leaves_unmatched_alone() {
        let cfg = ChinesePunctuationConfig {
            corner_quotes: true,
            ..Default::default()
        };
        assert_eq!(
            normalize_chinese_text("他说\"你好\"和“世界‘测试’”", &cfg),
            "他说「你好」和「世界『测试』」"
        );
        assert_eq!(
            normalize_chinese_text("未闭合的\"引号", &cfg),
            "未闭合的\"引号"
        );
        assert_eq!(
            normalize_chinese_text("未闭合的“引号", &cfg),
            "未闭合的“引号"
        );
        assert_eq!(
            normalize_chinese_text("未闭合的‘引号", &cfg),
            "未闭合的‘引号"
        );
    }

    #[test]
    fn strips_only_single_trailing_period() {
        let cfg = ChinesePunctuationConfig::default();
        assert_eq!(normalize_chinese_text("你好。", &cfg), "你好");
        assert_eq!(normalize_chinese_text("你好。\n", &cfg), "你好\n");
        assert_eq!(normalize_chinese_text("你好。再见。", &cfg), "你好。再见。");
        assert_eq!(normalize_chinese_text("等等。。", &cfg), "等等。。");
        assert_eq!(normalize_chinese_text("。", &cfg), "。");
    }

    #[test]
    fn normalize_ops_handles_blocks_and_text_layers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session = Session::create(dir.path().join("norm.khr"), Meta::default())?;
        session.apply(Edit {
            label: "seed".to_owned(),
            ops: serde_json::from_value(json!([
                {"op": "add_page", "id": "$p", "index": 0, "size": {"width": 400, "height": 400}},
                {"op": "add_layer", "page": "$p", "index": 0, "layer": {
                    "kind": "block",
                    "source": {"content": "猫", "language": "ja", "frame": {"box": {"bounds": {"x": 10.0, "y": 10.0, "width": 100.0, "height": 50.0}}}},
                    "translation": {"content": "你好, 世界...", "language": "zh-CN", "frame": {"box": {"bounds": {"x": 10.0, "y": 10.0, "width": 100.0, "height": 50.0}}}}
                }},
                {"op": "add_layer", "page": "$p", "index": 1, "layer": {
                    "kind": "text",
                    "content": "完了。",
                    "language": "zh-CN",
                    "frame": {"box": {"bounds": {"x": 10.0, "y": 80.0, "width": 100.0, "height": 50.0}}}
                }},
                {"op": "add_layer", "page": "$p", "index": 2, "layer": {
                    "kind": "block",
                    "locked": true,
                    "source": {"content": "犬", "language": "ja", "frame": {"box": {"bounds": {"x": 10.0, "y": 150.0, "width": 100.0, "height": 50.0}}}},
                    "translation": {"content": "别改。", "language": "zh-CN", "frame": {"box": {"bounds": {"x": 10.0, "y": 150.0, "width": 100.0, "height": 50.0}}}}
                }},
                {"op": "add_layer", "page": "$p", "index": 3, "layer": {
                    "kind": "text",
                    "visible": false,
                    "content": "隐藏。",
                    "language": "zh-CN",
                    "frame": {"box": {"bounds": {"x": 10.0, "y": 220.0, "width": 100.0, "height": 50.0}}}
                }}
            ]))?,
        })?;
        let page = session.project().pages().next().expect("page").id;
        let ops = normalize_punctuation_ops(
            &session.project(),
            Some(page),
            &ChinesePunctuationConfig::default(),
        )?;
        assert_eq!(ops.len(), 2);
        session.apply(Edit {
            label: "normalize_punctuation".to_owned(),
            ops,
        })?;
        let p = session.project();
        let layers = &p.page(page)?.layers;
        let Content::Block(b0) = &layers[0].content else {
            panic!("expected block");
        };
        assert_eq!(
            b0.translation.as_ref().expect("tr").content.text(),
            "你好，世界……"
        );
        let Content::Text(t1) = &layers[1].content else {
            panic!("expected text");
        };
        assert_eq!(t1.content.text(), "完了");
        Ok(())
    }
}
