//! Recognizable private values outside named fields.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::record::Record;
use super::vocabulary::{COUNTERS, EXTENSIONS};
use super::{fixed, word};

/// Cover URL and path tails before looking for domains, tokens or monetary values inside them.
pub(super) fn hide(record: &mut Record, coins: &HashSet<String>) {
    paths(record);
    record.addresses();
    people(record);
    hosts(record);
    keys(record);
    sums(record, coins);
}

/// Paths may contain spaces. Keep diagnostics after a clearly terminated file name.
fn paths(record: &mut Record) {
    static START: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r"(?i)<home>|<data>|[a-z][a-z0-9+.-]*://|[a-z]:[\\/]|\\\\|~/|\.\.[\\/]|//[^\s/]|/[\p{L}\p{N}_.-]+/",
        )
    });
    static END: LazyLock<Regex> = LazyLock::new(|| fixed(r#"\.[a-zA-Z0-9]{1,5}(?:["'»\s,;)]|$)"#));
    record.edit(|text, out| {
        let mut starts = START
            .find_iter(text)
            .filter(|m| {
                let before = text[..m.start()].chars().next_back();
                !m.as_str().starts_with(['/', '.'])
                    || !before.is_some_and(|c| word(c) || ":/.<>%".contains(c))
            })
            .peekable();
        while let Some(m) = starts.next() {
            if m.start() < out.at {
                continue;
            }
            let prefix = m.as_str();
            if prefix.ends_with("://") && !prefix.eq_ignore_ascii_case("file://") {
                let tail = &text[m.end()..];
                let end = tail
                    .find(|c: char| c.is_whitespace() || "\"'»<>".contains(c))
                    .unwrap_or(tail.len());
                out.hide(m.start()..m.end() + end, "<адрес>");
                continue;
            }
            let limit = starts.peek().map_or(text.len(), |next| next.start());
            let tail = text[m.end()..limit]
                .split(['\r', '\n'])
                .next()
                .unwrap_or_default();
            let file = tail.rfind(['/', '\\']).map_or(0, |i| i + 1);
            let end = if prefix.starts_with('<') && !tail.starts_with(['/', '\\']) {
                0
            } else if let Some(ext) = END.find(&tail[file..]) {
                file + ext.start()
                    + ext
                        .as_str()
                        .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                        .len()
            } else {
                tail.trim_end().len()
            };
            out.hide(m.start()..m.end() + end, "<путь>");
        }
    });
}

/// Keep file names, Rust module paths, version strings and clocks out of the host grammar.
fn hosts(record: &mut Record) {
    static HOST: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"(?i-u)<addr>|(?:[a-z0-9-]+\.)+[a-z]{2,}(?::[0-9]+)?|[a-z][a-z0-9_-]*:[0-9]{1,5}")
    });
    record.edit(|text, out| {
        for m in HOST.find_iter(text) {
            let host = m.as_str();
            if host != "<addr>" {
                if text[..m.start()]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || ".:-".contains(c))
                    || text[m.end()..].starts_with(word)
                {
                    continue;
                }
                let name = host.split(':').next().unwrap_or(host);
                if let Some((_, ext)) = name.rsplit_once('.') {
                    if EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
                        || (super::fields::classify(name).is_some()
                            && text[m.end()..]
                                .trim_start_matches(['"', '\'', ' ', '\t'])
                                .starts_with([':', '=']))
                    {
                        continue;
                    }
                } else if text[m.end()..].starts_with([':', '.'])
                    || COUNTERS.contains(&name.to_ascii_lowercase().as_str())
                {
                    continue;
                }
            }
            out.hide(m.range(), "<адрес>");
        }
    });
}

/// Handle chat numbers without a field separator, handles and email addresses.
fn people(record: &mut Record) {
    static USER: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"(?i)[\w.+-]+@[\w.-]+|@\w{4,}|(?:chat|user|чат)(?:[ _-]?id)?[ \t]+-?[0-9]{5,}")
    });
    record.edit(|text, out| {
        for m in USER.find_iter(text) {
            if let Some((local, domain)) = m.as_str().split_once('@') {
                if !local.is_empty()
                    && (!domain.contains('.') || !domain.chars().any(char::is_alphabetic))
                {
                    continue;
                }
            }
            if text[..m.start()].chars().next_back().is_some_and(word) {
                continue;
            }
            let start = m
                .as_str()
                .rfind([' ', '\t'])
                .map_or(m.start(), |i| m.start() + i + 1);
            out.hide(start..m.end(), "<id>");
        }
    });
}

/// Ignore field names when testing token contents, keeping Base64 padding out of the split.
pub(super) fn token_value(token: regex::Match<'_>) -> (usize, &str) {
    let raw = token.as_str().trim_end_matches('=');
    let value = raw.split_once('=').map_or(raw, |(_, value)| value);
    (token.start() + raw.len() - value.len(), value)
}

/// Only a named build field can vouch for a 64-digit revision.
pub(super) fn diagnostic(value: &str, before: &str) -> bool {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return hex.len() <= 16 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        let Some(field) = before
            .trim_end_matches([' ', '\t', '"', '\''])
            .strip_suffix(['=', ':'])
        else {
            return false;
        };
        let name = field
            .trim_end_matches([' ', '\t', '"', '\''])
            .rsplit(|c| !word(c))
            .next()
            .unwrap_or_default();
        return matches!(
            name.to_ascii_lowercase().as_str(),
            "commit" | "build" | "rev" | "sha" | "sha256" | "hash"
        );
    }
    value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        || (value.len() == 36 && uuid::Uuid::parse_str(value).is_ok())
}

/// A long mixed token can be followed by more space-separated Base64 blocks.
fn keys(record: &mut Record) {
    static KEY: LazyLock<Regex> = LazyLock::new(|| fixed(r"[A-Za-z0-9+/=_-]{19,}"));
    record.edit(|text, out| {
        for m in KEY.find_iter(text) {
            let (start, token) = token_value(m);
            let hex = (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
                || ((token.starts_with("0x") || token.starts_with("0X")) && token.len() > 18);
            if m.start() < out.at
                || diagnostic(token, &text[..start])
                || (!hex
                    && (token.len() < 24
                        || !token.bytes().any(|b| b.is_ascii_digit())
                        || !token.bytes().any(|b| b.is_ascii_alphabetic())))
            {
                continue;
            }
            let mut end = m.end();
            loop {
                if hex {
                    break;
                }
                let tail = &text[end..];
                let part = tail.trim_start_matches([' ', '\t']);
                if part.len() == tail.len() {
                    break;
                }
                let block = part
                    .split(|c: char| !c.is_ascii_alphanumeric() && !"+/=".contains(c))
                    .next()
                    .unwrap_or_default();
                if block.len() < 4 || !block.bytes().any(|b| !b.is_ascii_lowercase()) {
                    break;
                }
                end += tail.len() - part.len() + block.len();
            }
            out.hide(start..end, "<ключ>");
        }
    });
}

/// Hide numeric quantities on either side of a currency, without shortening market pairs.
fn sums(record: &mut Record, coins: &HashSet<String>) {
    // Consume a clock as a whole so its seconds cannot absorb an adjacent amount.
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?|[+−-]?[0-9](?:[0-9 .,\x{a0}]*[0-9])?")
    });
    static UNIT: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(?:[$€₽£¥]|\p{L}+)"));
    record.edit(|text, out| {
        for m in AMOUNT.find_iter(text) {
            if m.as_str().contains(':') {
                continue;
            }
            let before = &text[..m.start()];
            let after = &text[m.end()..];
            let left = before.trim_end_matches([' ', '\u{a0}', '\t']);
            let start = left
                .trim_end_matches(|c: char| c.is_alphabetic() || "$€₽£¥".contains(c))
                .len();
            let prefix = &left[start..];
            let scaled_end = after
                .strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М'])
                .unwrap_or(after);
            if currency(prefix)
                && !left[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || "/-".contains(c))
                && !scaled_end.starts_with(|c| word(c) || c == ':')
            {
                out.hide(start..text.len() - scaled_end.len(), "<сумма>");
                continue;
            }
            let rejected = before
                .chars()
                .next_back()
                .is_some_and(|c| word(c) || ".,:".contains(c))
                || [
                    "Ядро ",
                    "Ядро ?",
                    "ядро ",
                    "Стратегия ",
                    "стратегия ",
                    "core ",
                ]
                .iter()
                .any(|p| before.ends_with(p));
            // A clock, version or id may have absorbed the next number as a thousands group.
            let mut amount = m.start();
            if rejected {
                let Some(space) = m.as_str().find([' ', '\u{a0}']) else {
                    continue;
                };
                let remaining = m.as_str()[space..].trim_start();
                if !remaining.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                amount = m.end() - remaining.len();
            }
            let suffix = after.trim_start_matches([' ', '\u{a0}', '\t']);
            let scaled = suffix
                .strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М'])
                .map(|s| s.trim_start_matches([' ', '\u{a0}', '\t']));
            for candidate in std::iter::once(suffix).chain(scaled) {
                let Some(unit) = UNIT.find(candidate) else {
                    continue;
                };
                if (currency(unit.as_str()) || coins.contains(unit.as_str()))
                    && !candidate[unit.end()..].starts_with(word)
                {
                    out.hide(amount..text.len() - candidate.len() + unit.end(), "<сумма>");
                    break;
                }
            }
        }
    });
}

/// Only fiat and stable currencies can precede an amount without looking like a market price.
fn currency(unit: &str) -> bool {
    matches!(
        unit.to_uppercase().as_str(),
        "$" | "€"
            | "₽"
            | "£"
            | "¥"
            | "USD"
            | "USDT"
            | "USDC"
            | "EUR"
            | "RUB"
            | "РУБ"
            | "GBP"
            | "JPY"
            | "CNY"
    )
}
