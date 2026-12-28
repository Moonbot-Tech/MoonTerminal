//! Classify by field name, then consume the whole value even when it contains spaces or quotes.

use std::collections::HashMap;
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
    colon: bool,
    spaced_file: bool,
}

/// Classify the last dotted component, recognizing credential parts even within compound names.
pub(super) fn classify(name: &str) -> Option<Kind> {
    let name = name.rsplit('.').next()?;
    let mut parts = String::new();
    let mut lower = false;
    for c in name.chars() {
        if lower && c.is_uppercase() {
            parts.push('_');
        }
        parts.extend(c.to_lowercase());
        lower = c.is_lowercase();
    }
    if matches!(parts.as_str(), "market_name" | "coin_name") {
        return None;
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

/// A dotted colon heading can be a host in an error. Credential headers take priority.
fn headers<'a>(
    text: &'a str,
    hidden: &'a HashMap<usize, Kind>,
) -> impl Iterator<Item = Header> + 'a {
    static HEADER: LazyLock<Regex> =
        LazyLock::new(|| fixed(r#"(?:[\p{L}_][\p{L}\p{N}_.-]*|\x00)["']?[ \t]*[=:][ \t]*"#));
    HEADER.find_iter(text).filter_map(move |m| {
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
        let colon = m.as_str().trim_end().ends_with(':');
        let spaced = colon && !m.as_str().ends_with(':') && !quoted;
        let kind = if name.starts_with(MASK) {
            hidden.get(&m.start()).copied()
        } else if spaced && name.eq_ignore_ascii_case("srv") {
            None
        } else {
            classify(name)
        };
        if colon && !quoted && name.contains('.') && kind != Some(Kind::Key) {
            return None;
        }
        Some(Header {
            start: m.start() - usize::from(quoted),
            from: m.end(),
            kind,
            colon,
            spaced_file: spaced && matches!(name.to_lowercase().as_str(), "file" | "файл"),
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

/// Only a quote at a value boundary can protect a newline. Contractions are ordinary text.
fn credential_end(value: &str) -> usize {
    let mut depth = 0usize;
    let mut at = value.len() - value.trim_start().len();
    let mut boundary = true;
    while let Some(c) = value[at..].chars().next() {
        if let Some(len) = boundary.then(|| quoted_end(&value[at..])).flatten() {
            at += len;
            boundary = false;
            continue;
        }
        boundary = c.is_whitespace() || "([{,:=".contains(c);
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth = depth.saturating_sub(1),
            '\r' | '\n' if depth == 0 => break,
            _ => {}
        }
        at += c.len_utf8();
    }
    at
}

/// A credential consumes the rest of its line, even past apparent fields and labels.
pub(super) fn keys(record: &mut Record) {
    record.edit(|text, out| {
        for h in headers(text, &HashMap::new()) {
            if h.start < out.at || h.kind != Some(Kind::Key) {
                continue;
            }
            let to = h.from + credential_end(&text[h.from..]);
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

/// A numeric prefix in untrusted text is a name unless the field or a clause ends here.
fn uid_prefix(value: &str, own: bool) -> Option<&str> {
    let rest = value.trim_start_matches(|c: char| c.is_ascii_digit());
    let len = value.len() - rest.len();
    (len > 0
        && (rest.is_empty()
            || (own && diagnostic_tail(rest))
            || rest.starts_with([')', ']', '}', '"', '\'', '»'])
            || rest
                .strip_prefix([',', ';', ':', '!', '?', '.'])
                .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))))
    .then(|| &value[..len])
}

/// A spaced path heading can introduce an OS diagnostic instead of a file.
fn looks_like_path(value: &str) -> bool {
    value.contains(['/', '\\', MASK])
        || value.starts_with('<')
        || value.split_whitespace().any(|token| {
            token
                .trim_end_matches([',', ';', ':', ')'])
                .rsplit_once('.')
                .is_some_and(|(_, ext)| !ext.is_empty() && ext.chars().all(char::is_alphanumeric))
        })
}

/// A removed name can itself begin with a printed alias. Trust only a diagnostic continuation.
fn resolved_label(value: &str) -> bool {
    ["Ядро ", "Стратегия ", "стратегия "].iter().any(|prefix| {
        value.strip_prefix(prefix).is_some_and(|id| {
            let rest = id.strip_prefix('?').unwrap_or(id);
            uid_prefix(rest, true).is_some() || (rest != id && !rest.starts_with(word))
        })
    })
}

/// Recognize a diagnostic after a resolved number without trusting arbitrary name suffixes.
fn diagnostic_tail(tail: &str) -> bool {
    tail.starts_with(char::is_whitespace)
        && tail.split_whitespace().next().is_some_and(|s| {
            super::vocabulary::diagnostic_word(&s.trim_end_matches(':').to_lowercase())
        })
}

/// Stop the sentinel lookup at the first delimiter, even in a long chain of empty fields.
fn complete_identity(tail: &str) -> bool {
    tail.starts_with(LABEL)
        || resolved_label(tail)
        || tail.strip_prefix(MASK).is_some_and(diagnostic_tail)
        || tail
            .split_once(|c: char| !c.is_ascii_alphabetic() && c != '?')
            .is_some_and(|(first, _)| {
                matches!(
                    first.to_ascii_lowercase().as_str(),
                    "none" | "false" | "true" | "?"
                ) && diagnostic_tail(&tail[first.len()..])
            })
}

/// A replacement already includes the comma or closing quote that ended the original field.
fn masked(value: &str) -> bool {
    matches!(
        value,
        "<ключ>" | "<имя>" | "<адрес>" | "<путь>" | "<id>" | "<сумма>" | "<скрыто>"
    )
}

/// A colon in an unquoted name belongs to its value until an explicit separator intervenes.
fn continues_value(text: &str, from: usize, next: &Header) -> bool {
    let before = text[from..next.start].trim_end_matches([' ', '\t']);
    next.colon
        && !before.ends_with([',', ';', '"', '\'', '»'])
        && !masked(before)
        && !matches!(before, "группа" | "свой пресет" | "Ядро ?" | "стратегия ?")
}

impl Cleaner {
    /// Bound a private field before interpreting numeric ids, resolved slots or sentinels.
    pub(super) fn fields(&mut self, record: &mut Record, own: bool, hidden: &HashMap<usize, Kind>) {
        record.edit(|text, out| {
            let mut fields = headers(text, hidden).peekable();
            while let Some(h) = fields.next() {
                let Some(kind) = h.kind else { continue };
                if h.start < out.at || kind == Kind::Key {
                    continue;
                }
                let tail = &text[h.from..];
                let identity = matches!(kind, Kind::Core | Kind::Strategy);
                if (identity || matches!(kind, Kind::Group | Kind::Preset))
                    && complete_identity(tail)
                {
                    continue;
                }
                let after = h.from + quoted_end(tail).unwrap_or_default();
                let mut scanned = after;
                while let Some(next) = fields.peek() {
                    if next.start >= after {
                        if !continues_value(text, h.from, next)
                            || text[scanned..next.start].contains(['\r', '\n'])
                        {
                            break;
                        }
                        scanned = next.start;
                    }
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
                if identity {
                    if resolved_label(raw) {
                        continue;
                    }
                    if raw
                        .strip_prefix(MASK)
                        .is_some_and(|s| s.starts_with(char::is_whitespace))
                    {
                        // Keep the number even if the remaining words could be part of a name.
                        out.hide(h.from + MASK.len_utf8()..h.from + raw.len(), "");
                        continue;
                    }
                    if let Some(id) = uid_prefix(raw, own) {
                        let alias = if kind == Kind::Core {
                            self.core_number(id)
                        } else {
                            format!("стратегия {id}")
                        };
                        out.hide(h.from..h.from + id.len(), &alias);
                        continue;
                    }
                }
                let value = raw
                    .trim_end_matches(['}', ']', ',', ' ', '\t'])
                    .trim_matches(['"', '\'', '«', '»', ',', '.', ';', '!'])
                    .trim();
                if value.is_empty()
                    || (h.spaced_file && !looks_like_path(value))
                    || masked(value)
                    || (matches!(
                        kind,
                        Kind::Core | Kind::Strategy | Kind::Group | Kind::Preset
                    ) && matches!(
                        value.to_ascii_lowercase().as_str(),
                        "none" | "true" | "false" | "?"
                    ))
                {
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
                    Kind::Strategy => self.known.strategy(value),
                    Kind::Group => "группа".into(),
                    Kind::Preset if self.known.shipped.contains(&value.to_lowercase()) => {
                        value.into()
                    }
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
