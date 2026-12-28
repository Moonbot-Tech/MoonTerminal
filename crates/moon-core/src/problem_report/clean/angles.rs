//! Angle-bracket strategy names survive in core files long after the strategy is deleted.

use std::sync::LazyLock;

use regex::Regex;

use super::{Known, Source, fixed, record::Record, vocabulary::PLACEHOLDER, word};

/// A terminal record can also contain unrelated Rust types and comparison operators.
fn strategy_prefix(prefix: &str) -> bool {
    let head = prefix.trim_end_matches([' ', '\t']);
    if head.len() == prefix.len() {
        return false;
    }
    if let Some(kind) = head.strip_suffix(':') {
        return kind.ends_with(word);
    }
    head.rsplit(|c| !word(c))
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("strategy"))
}

/// Standalone numeric values and known market spellings are public outside strategy slots.
fn public(name: &str, known: &Known) -> bool {
    if name.parse::<f64>().is_ok_and(f64::is_finite) {
        return true;
    }
    let symbol = name.to_ascii_uppercase();
    let pair = crate::symbol::parse::split_market(&symbol, crate::symbol::Exchange::Unknown);
    known.coins.contains(&symbol)
        || (pair.dex.is_none()
            && pair.contract.is_none()
            && known.coins.contains(pair.base)
            && (super::shapes::currency(pair.quote) || known.coins.contains(pair.quote)))
        || symbol.split_once(['-', '_']).is_some_and(|(quote, coin)| {
            (super::shapes::currency(quote) || known.coins.contains(quote))
                && known.coins.contains(coin)
        })
}

/// Hide through the line ending if the core stopped writing before the closing bracket.
pub(super) fn hide(record: &mut Record, source: Source, known: &Known) {
    static MARKER: LazyLock<Regex> = LazyLock::new(|| fixed(&format!("^{PLACEHOLDER}")));
    record.edit(|text, out| {
        for (start, _) in text.match_indices('<') {
            let tail = &text[start..];
            if start < out.at || tail.starts_with("< ") {
                continue;
            }
            if tail.starts_with("<Short>") && text[..start].ends_with(word) {
                out.hide(start..start + "<Short>".len(), "<Short>");
                continue;
            }
            let explicit = strategy_prefix(&text[..start]);
            if (!explicit && source == Source::Own) || MARKER.is_match(tail) {
                continue;
            }
            let from = start + 1;
            let segment = text[from..]
                .split(['<', '\r', '\n'])
                .next()
                .unwrap_or_default();
            let end = known.strategy_end(segment).or_else(|| segment.rfind('>'));
            let name = &segment[..end.unwrap_or(segment.len())];
            if end.is_some() && !explicit && public(name, known) {
                continue;
            }
            out.hide(from..from + name.len(), &known.strategy(name));
        }
    });
}
