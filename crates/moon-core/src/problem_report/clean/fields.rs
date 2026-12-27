//! Classify by field name, then consume the whole value even when it contains spaces or quotes.

use std::sync::LazyLock;

use regex::Regex;

use super::record::{LABEL, MASK, Record};
use super::vocabulary::{Kind, SUFFIXES, kind};
use super::{Cleaner, fixed, word};

/// A header of any class, including innocuous fields that terminate preceding values.
struct Header {
    start: usize,
    from: usize,
    kind: Option<Kind>,
}

/// Split snake, kebab and camel case. A credential component wins even inside a longer name.
pub(super) fn classify(name: &str) -> Option<Kind> {
    let mut parts = String::new();
    let mut lower = false;
    for c in name.chars() {
        if lower && c.is_uppercase() {
            parts.push('_');
        }
        parts.extend(c.to_lowercase());
        lower = c.is_lowercase();
    }
    let mut result = None;
    for part in parts.split(['-', '_']).filter(|p| !p.is_empty()) {
        let class = kind(part);
        if class == Some(Kind::Key) {
            return class;
        }
        if result.is_none() || !SUFFIXES.contains(&part) {
            result = class;
        }
    }
    result
}

/// Avoid clocks, drive letters, URLs and module paths. Include a JSON key's closing quote.
fn headers(text: &str) -> impl Iterator<Item = Header> + '_ {
    static HEADER: LazyLock<Regex> =
        LazyLock::new(|| fixed(r#"[\p{L}_][\p{L}\p{N}_-]*["']?[ \t]*[=:][ \t]*"#));
    HEADER.find_iter(text).filter_map(|m| {
        let before = text[..m.start()].chars().next_back();
        if before.is_some_and(|c| word(c) || matches!(c, ':' | '.' | '/' | '\\'))
            || (m.as_str().ends_with(':') && text[m.end()..].starts_with([':', '/', '\\']))
        {
            return None;
        }
        let name = m
            .as_str()
            .trim_end_matches(['"', '\'', ' ', '\t', '=', ':']);
        let quoted = before.is_some_and(|c| matches!(c, '"' | '\''));
        Some(Header {
            start: m.start() - usize::from(quoted),
            from: m.end(),
            kind: classify(name),
        })
    })
}

/// Find the end of a leading quoted value, honoring escaped quotes and embedded line breaks.
fn quoted_end(value: &str) -> Option<usize> {
    let mut chars = value.char_indices();
    let close = match chars.next()?.1 {
        '"' => '"',
        '\'' => '\'',
        '«' => '»',
        _ => return None,
    };
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == close {
            return Some(i + c.len_utf8());
        }
    }
    Some(value.len())
}

/// A credential consumes the rest of the physical line, even past apparent fields and labels.
pub(super) fn keys(record: &mut Record) {
    record.edit(|text, out| {
        for h in headers(text) {
            if h.start < out.at || h.kind != Some(Kind::Key) {
                continue;
            }
            let value = &text[h.from..];
            let after = value.len() - value.trim_start().len();
            let end = h.from + after + quoted_end(&value[after..]).unwrap_or_default();
            let to = text[end..]
                .find(['\r', '\n'])
                .map_or(text.len(), |i| end + i);
            out.hide(h.from..to, "<ключ>");
        }
    });
}

/// Terminal punctuation is meaningful after a quantity, but commas are legal in private names.
fn terminal_end(value: &str) -> usize {
    for (i, c) in value.char_indices() {
        if c == LABEL
            || (matches!(c, ',' | ';' | '!' | '?' | ':' | '.')
                && value[i + 1..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace))
        {
            return i;
        }
    }
    value.len()
}

/// Only a standalone run of digits is a uid. A numeric prefix of a name is private.
fn uid_prefix(value: &str) -> Option<&str> {
    let rest = value.trim_start_matches(|c: char| c.is_ascii_digit());
    let len = value.len() - rest.len();
    (len > 0
        && (rest.is_empty() || rest.starts_with([' ', '\t', ',', ';', ':', '!', '?', '\r', '\n'])))
    .then(|| &value[..len])
}

impl Cleaner {
    /// Walk headers once, skipping field-like text inside a quoted value.
    pub(super) fn fields(&mut self, record: &mut Record, own: bool) {
        record.edit(|text, out| {
            let mut fields = headers(text).peekable();
            while let Some(h) = fields.next() {
                let Some(kind) = h.kind else { continue };
                if h.start < out.at || kind == Kind::Key {
                    continue;
                }
                let tail = &text[h.from..];
                if kind == Kind::Core {
                    if tail
                        .strip_prefix("Ядро ")
                        .and_then(|v| uid_prefix(v.trim_start_matches('?')))
                        .is_some()
                    {
                        continue;
                    }
                    if let Some(id) = uid_prefix(tail) {
                        out.hide(h.from..h.from + id.len(), &self.core_number(id));
                        continue;
                    }
                }
                let after = h.from + quoted_end(tail).unwrap_or_default();
                while fields.peek().is_some_and(|f| f.start < after) {
                    fields.next();
                }
                let limit = fields.peek().map_or(text.len(), |f| f.start);
                let rest = &text[after..limit];
                let line = rest.split(['\r', '\n']).next().unwrap_or_default();
                let end = if own && kind == Kind::Sum {
                    terminal_end(line)
                } else {
                    line.len()
                };
                let raw = text[h.from..after + end].trim_end();
                let value = raw
                    .trim_end_matches(['}', ']', ',', ' ', '\t'])
                    .trim_matches(['"', '\'', '«', '»', ',', '.', ';', '!'])
                    .trim();
                if value.is_empty() {
                    continue;
                }
                let alias = match kind {
                    Kind::Core | Kind::Strategy
                        if value.len() == 1 && value.starts_with([MASK, LABEL]) =>
                    {
                        if raw == value {
                            continue;
                        }
                        // Discard the quotes but keep the resolved identity.
                        let offset = raw.find(value).unwrap_or_default();
                        out.hide(h.from..h.from + offset, "");
                        out.hide(h.from + offset + value.len()..h.from + raw.len(), "");
                        continue;
                    }
                    Kind::Core => self.known.core(value),
                    Kind::Strategy
                        if value
                            .strip_prefix("Стратегия ")
                            .or_else(|| value.strip_prefix("стратегия "))
                            .is_some_and(|id| {
                                id == "?" || id.chars().all(|c| c.is_ascii_digit())
                            }) =>
                    {
                        continue;
                    }
                    Kind::Strategy => self.known.strategy(value),
                    Kind::Group => "группа".into(),
                    Kind::Preset if self.known.shipped.contains(value) => value.into(),
                    Kind::Preset => "свой пресет".into(),
                    Kind::Name => "<имя>".into(),
                    Kind::Address => "<адрес>".into(),
                    Kind::Path => "<путь>".into(),
                    Kind::Id => "<id>".into(),
                    Kind::Sum => "<сумма>".into(),
                    Kind::Key => continue,
                };
                out.hide(h.from..h.from + raw.len(), &alias);
            }
        });
    }
}
