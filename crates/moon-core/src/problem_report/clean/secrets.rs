//! Credentials have priority over every other interpretation of a span.

use regex::Regex;

use super::{fields, known, labels::LABELS, record::Record};

/// Match literal, Rust Debug and JSON spellings without decoding unrelated user input.
fn spelling(value: &str) -> String {
    let mut pattern = String::new();
    let mut space = false;
    for c in value
        .chars()
        .filter(|&c| !crate::venue::is_invisible_format(c))
    {
        if c.is_whitespace() {
            if !space {
                pattern.push_str(r"(?:\s|\\[nrtf]|\\u00(?i:09|0a|0b|0c|0d|20|85|a0))+");
            }
            space = true;
            continue;
        }
        space = false;
        let literal = c.to_string();
        let debug = c.escape_debug().to_string();
        let mut variants = vec![regex::escape(&literal)];
        if debug != literal {
            variants.push(regex::escape(&debug));
        }
        if c as u32 <= 255 {
            variants.push(format!(r"\\u00(?i:{:02x})", c as u32));
        }
        if c == '\x08' {
            variants.push(r"\\b".into());
        } else if c == '/' {
            variants.push(r"\\/".into());
        }
        pattern.push_str(&format!("(?:{})", variants.join("|")));
    }
    pattern
}

/// Short credentials are still hidden in named fields, but cannot censor ordinary prose.
pub(super) fn compile(mut values: Vec<String>) -> Result<Option<Regex>, &'static str> {
    values.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    let patterns: Vec<_> = values
        .into_iter()
        .filter(|v| v.chars().count() >= 4)
        .map(|v| spelling(&v))
        .filter(|pattern| !pattern.is_empty())
        .collect();
    known::compile(patterns.join("|"))
}

/// Search the original as well as a view joined across line wraps and intervening labels.
pub(super) fn hide(record: &mut Record, pattern: Option<&Regex>) {
    // A field mask would otherwise destroy the first half of a wrapped literal.
    if let Some(pattern) = pattern {
        wrapped(record, pattern);
        // A space in the original may itself have become the line wrap.
        record.edit(|text, out| {
            if text.contains(['\r', '\n']) {
                for m in pattern.find_iter(text) {
                    if m.as_str().contains(['\r', '\n']) {
                        out.hide(m.range(), "<ключ>");
                    }
                }
            }
        });
    }
    fields::keys(record);
    let Some(pattern) = pattern else { return };
    record.edit(|text, out| {
        for m in pattern.find_iter(text) {
            out.hide(m.range(), "<ключ>");
        }
    });
}

/// Join actual continuations or labels only, preserving byte positions through indentation.
fn wrapped(record: &mut Record, pattern: &Regex) {
    record.edit(|text, out| {
        if !(text.contains(['\r', '\n']) || text.contains('«') && LABELS.is_match(text)) {
            return;
        }
        let mut compact = String::new();
        let mut positions = Vec::new();
        let mut at = 0;
        let mut indent = false;
        let mut append = |start: usize, part: &str| {
            for (i, c) in part.char_indices() {
                if matches!(c, '\r' | '\n') {
                    indent = true;
                    continue;
                }
                if indent && matches!(c, ' ' | '\t') {
                    continue;
                }
                indent = false;
                compact.push(c);
                positions.extend(start + i..start + i + c.len_utf8());
            }
        };
        for label in LABELS.find_iter(text) {
            if label.start() < at || !label.as_str().ends_with('«') {
                continue;
            }
            let Some((name, _)) = text[label.end()..].split_once('»') else {
                break;
            };
            append(at, &text[at..label.start()]);
            at = label.end() + name.len() + '»'.len_utf8();
        }
        append(at, &text[at..]);
        if compact.len() == text.len() {
            return;
        }
        for m in pattern.find_iter(&compact) {
            let Some((&start, &last)) = positions.get(m.start()).zip(positions.get(m.end() - 1))
            else {
                continue;
            };
            if last + 1 - start > m.as_str().len() {
                out.hide(start..last + 1, "<ключ>");
            }
        }
    });
}
