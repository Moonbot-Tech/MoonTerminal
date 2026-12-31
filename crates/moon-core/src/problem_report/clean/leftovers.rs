//! Suspicious fragments that could not be classified safely by earlier rules.

use std::sync::LazyLock;

use regex::Regex;

use super::{fixed, record::Record, shapes::diagnostic, word};

/// Only numbered, successful order subscriptions have this exact diagnostic spelling.
pub(super) fn subscription(value: &str, tail: &str) -> bool {
    value.strip_prefix("SubscribeOrders_").is_some_and(|id| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && tail
                .strip_prefix(": OK")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    })
}

/// Omit a log record if any part of an equals-separated run still resembles a secret.
pub(super) fn hide(record: &mut Record) -> bool {
    static HINT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r"(?i)\b{start-half}(?:(?:password|passwd|пароль|secret|секрет|seed|token|токен|key|ключ)\s+)+(?:(?:is|это|[-—])\s+)?[^\s<\x00-\x02]+",
        )
    });
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| fixed(r"[A-Za-z0-9+/=_-]{16,}"));
    let mut suspect = false;
    record.edit(|text, out| {
        for m in HINT.find_iter(text) {
            if text[..m.start()]
                .chars()
                .next_back()
                .is_some_and(|c| word(c) || c == '<')
            {
                continue;
            }
            if m.as_str()
                .chars()
                .any(|c| c.is_ascii_digit() || "!@#$%^&*+/=".contains(c))
            {
                out.hide(m.range(), "<скрыто>");
                suspect = true;
            }
        }
    });
    record.edit(|text, out| {
        for m in TOKEN.find_iter(text) {
            if let Some((start, _)) = super::shapes::token_parts(m).find(|&(start, value)| {
                value.len() >= 16
                    && !diagnostic(value, &text[..start])
                    && !subscription(value, &text[start + value.len()..])
                    && value.bytes().any(|b| b.is_ascii_lowercase())
                    && value.bytes().any(|b| b.is_ascii_uppercase())
                    && value.bytes().any(|b| b.is_ascii_digit())
            }) {
                out.hide(start..m.end(), "<скрыто>");
                suspect = true;
            }
        }
    });
    suspect
}
