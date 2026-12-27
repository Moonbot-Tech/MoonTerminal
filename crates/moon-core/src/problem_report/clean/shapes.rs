//! Recognizable private values outside named fields.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::record::Record;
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
        fixed(r"(?i)<home>|<data>|[a-z][a-z0-9+.-]*://|[a-z]:[\\/]|\\\\|~/|/[\p{L}\p{N}_.-]+/")
    });
    static END: LazyLock<Regex> =
        LazyLock::new(|| fixed(r#"\.[a-zA-Z0-9]{1,5}(?:["'»\s,;)]|$)|[\r\n]"#));
    record.edit(|text, out| {
        for m in START.find_iter(text) {
            if m.start() < out.at {
                continue;
            }
            let prefix = m.as_str();
            let before = text[..m.start()].chars().next_back();
            if prefix.starts_with('/') && before.is_some_and(|c| word(c) || "/.<>%".contains(c)) {
                continue;
            }
            if prefix.ends_with("://") && !prefix.eq_ignore_ascii_case("file://") {
                let tail = &text[m.end()..];
                let end = tail
                    .find(|c: char| c.is_whitespace() || "\"'»<>".contains(c))
                    .unwrap_or(tail.len());
                out.hide(m.start()..m.end() + end, "<адрес>");
                continue;
            }
            let tail = &text[m.end()..];
            let end = if prefix.starts_with('<') && !tail.starts_with(['/', '\\']) {
                0
            } else if let Some(ext) = END.find(tail) {
                ext.start()
                    + ext
                        .as_str()
                        .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                        .len()
            } else {
                tail.len()
            };
            out.hide(m.start()..m.end() + end, "<путь>");
        }
    });
}

/// Keep file names, Rust module paths, version strings and clocks out of the host grammar.
fn hosts(record: &mut Record) {
    static HOST: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"(?i-u)<addr>|(?:[a-z0-9-]+\.)+[a-z]{2,}(?::[0-9]+)?|[a-z][a-z0-9_-]*:[0-9]{2,5}")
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
                if let Some((_, ext)) = host.rsplit_once('.') {
                    if matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "txt" | "log" | "dll" | "exe" | "toml" | "png" | "dmp" | "rs" | "sqlite"
                    ) {
                        continue;
                    }
                } else if text[m.end()..].starts_with([':', '.']) {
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

/// A hexadecimal build revision or instruction address is useful diagnostic context.
pub(super) fn diagnostic(token: &str) -> bool {
    let value = token.rsplit('=').next().unwrap_or(token);
    let hex = value.strip_prefix("0x").unwrap_or(value);
    (value.starts_with("0x") || matches!(value.len(), 40 | 64))
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A long mixed token can be followed by more space-separated Base64 blocks.
fn keys(record: &mut Record) {
    static KEY: LazyLock<Regex> = LazyLock::new(|| fixed(r"[A-Za-z0-9+/=_-]{24,}"));
    record.edit(|text, out| {
        for m in KEY.find_iter(text) {
            let token = m.as_str();
            if m.start() < out.at
                || diagnostic(token)
                || !token.bytes().any(|b| b.is_ascii_digit())
                || !token.bytes().any(|b| b.is_ascii_alphabetic())
            {
                continue;
            }
            let mut end = m.end();
            loop {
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
            out.hide(m.start()..end, "<ключ>");
        }
    });
}

/// Hide numeric quantities on either side of a currency, without shortening market pairs.
fn sums(record: &mut Record, coins: &HashSet<String>) {
    // Consume a clock as a whole so its seconds cannot absorb an adjacent amount.
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?|[+−-]?[0-9](?:[0-9 .,\x{a0}]*[0-9])?")
    });
    static UNIT: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(?:[$€₽]|[A-Z]+)"));
    record.edit(|text, out| {
        for m in AMOUNT.find_iter(text) {
            if m.as_str().contains(':') {
                continue;
            }
            let before = &text[..m.start()];
            let after = &text[m.end()..];
            let left = before.trim_end_matches([' ', '\u{a0}', '\t']);
            let start = left
                .trim_end_matches(|c: char| c.is_ascii_uppercase() || "$€₽".contains(c))
                .len();
            let prefix = &left[start..];
            if currency(prefix, coins)
                && !left[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || "/-".contains(c))
                && !after.starts_with(|c| word(c) || c == ':')
            {
                out.hide(start..m.end(), "<сумма>");
                continue;
            }
            if before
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
                .any(|p| before.ends_with(p))
            {
                continue;
            }
            let suffix = after.trim_start_matches([' ', '\u{a0}', '\t']);
            let scaled = suffix
                .strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М'])
                .map(|s| s.trim_start_matches([' ', '\u{a0}', '\t']));
            for candidate in std::iter::once(suffix).chain(scaled) {
                let Some(unit) = UNIT.find(candidate) else {
                    continue;
                };
                if currency(unit.as_str(), coins) && !candidate[unit.end()..].starts_with(word) {
                    out.hide(
                        m.start()..text.len() - candidate.len() + unit.end(),
                        "<сумма>",
                    );
                    break;
                }
            }
        }
    });
}

/// Include the caller's traded coins in addition to the report's fixed currencies.
fn currency(unit: &str, coins: &HashSet<String>) -> bool {
    matches!(unit, "$" | "€" | "₽" | "USD" | "USDT" | "USDC" | "EUR") || coins.contains(unit)
}
