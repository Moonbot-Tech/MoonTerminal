//! Credentials have priority over every other interpretation of a span.

use std::collections::HashSet;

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

/// The flattened view removes both a writer's wraps and the passphrase's own spaces.
pub(super) struct Patterns {
    original: Option<Regex>,
    compact: Option<Regex>,
    /// Removing a passphrase's own spaces can make it look like a single word.
    joined_phrases: HashSet<String>,
}

/// Short credentials require whole tokens so a one-letter login cannot censor prose.
pub(super) fn compile(mut values: Vec<String>) -> Result<Patterns, &'static str> {
    values.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    let mut joined_phrases = HashSet::new();
    let compact = if values
        .iter()
        .any(|v| v.contains(char::is_whitespace) || v.chars().count() < 4)
    {
        let mut joined: Vec<_> = values
            .iter()
            .map(|v| {
                let mut value = v.clone();
                value.retain(|c| !c.is_whitespace());
                if value.len() != v.len() && value.chars().all(char::is_alphabetic) {
                    joined_phrases.insert(value.clone());
                }
                value
            })
            .collect();
        joined.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
        known::compile(
            joined
                .iter()
                .map(|s| spelling(s))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("|"),
        )?
    } else {
        None
    };
    let patterns: Vec<_> = values
        .into_iter()
        .filter_map(|v| {
            let pattern = spelling(&v);
            if pattern.is_empty() {
                None
            } else if v.chars().count() < 4 {
                Some(format!(r"\b{{start-half}}{pattern}\b{{end-half}}"))
            } else {
                Some(pattern)
            }
        })
        .collect();
    Ok(Patterns {
        original: known::compile(patterns.join("|"))?,
        compact,
        joined_phrases,
    })
}

/// Search the original as well as a view joined across line wraps and intervening labels.
pub(super) fn hide(record: &mut Record, patterns: &Patterns) {
    let pattern = patterns.original.as_ref();
    // A field mask would otherwise destroy the first half of a wrapped literal.
    if let Some(pattern) = pattern {
        wrapped(record, pattern, None);
        // The disk, ring and panic writers replace every line break with a space.
        wrapped(
            record,
            patterns.compact.as_ref().unwrap_or(pattern),
            Some(&patterns.joined_phrases),
        );
        // A field pass can split a configured secret at a wrap or an apparent assignment.
        record.edit(|text, out| {
            if text.contains(['\r', '\n', '=']) {
                for m in pattern.find_iter(text) {
                    if m.as_str().contains(['\r', '\n', '=']) {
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

/// Only single words need boundaries when joining flattened continuations.
fn wrapped(record: &mut Record, pattern: &Regex, phrases: Option<&HashSet<String>>) {
    let flattened = phrases.is_some();
    record.edit(|text, out| {
        let labels = text.contains('«') && LABELS.is_match(text);
        let reflowed = if flattened {
            text.contains([' ', '\t'])
        } else {
            text.contains(['\r', '\n']) || labels
        };
        if !reflowed {
            return;
        }
        let mut compact = String::with_capacity(text.len());
        let mut positions = Vec::with_capacity(text.len());
        let mut at = 0;
        let mut indent = false;
        let mut append = |start: usize, part: &str| {
            for (i, c) in part.char_indices() {
                if matches!(c, '\r' | '\n') {
                    indent = true;
                    continue;
                }
                if (indent || flattened) && matches!(c, ' ' | '\t') {
                    continue;
                }
                indent = false;
                compact.push(c);
                positions.extend(start + i..start + i + c.len_utf8());
            }
        };
        for label in labels.then(|| LABELS.find_iter(text)).into_iter().flatten() {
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
            if last + 1 - start > m.as_str().len()
                && (phrases.is_none_or(|set| {
                    !m.as_str().chars().all(char::is_alphabetic) || set.contains(m.as_str())
                }) || (!text[..start].ends_with(super::word)
                    && !text[last + 1..].starts_with(super::word)))
            {
                out.hide(start..last + 1, "<ключ>");
            }
        }
    });
}
