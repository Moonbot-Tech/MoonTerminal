//! Credentials have priority over every other interpretation of a span.

use regex::Regex;

use super::{fields, known::literals, labels::LABELS, record::Record};

/// Short credentials are still hidden in named fields, but cannot censor ordinary prose.
pub(super) fn compile(values: Vec<String>) -> Result<Option<Regex>, &'static str> {
    let values: Vec<_> = values
        .into_iter()
        .filter(|v| v.chars().count() >= 4)
        .map(|v| v.replace(['\r', '\n'], ""))
        .collect();
    literals(values.iter().map(String::as_str))
}

/// Search the original as well as a view joined across line wraps and intervening labels.
pub(super) fn hide(record: &mut Record, pattern: Option<&Regex>) {
    // A field mask would otherwise destroy the first half of a wrapped literal.
    if let Some(pattern) = pattern {
        wrapped(record, pattern);
    }
    fields::keys(record);
    let Some(pattern) = pattern else { return };
    record.edit(|text, out| {
        for m in pattern.find_iter(text) {
            out.hide(m.range(), "<ключ>");
        }
    });
}

/// Join continuations and preserve a byte map to the original, including indentation.
fn wrapped(record: &mut Record, pattern: &Regex) {
    record.edit(|text, out| {
        if !text.contains(['\r', '\n', '«']) {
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
