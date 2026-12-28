//! Angle-bracket strategy names survive in core files long after the strategy is deleted.

use super::{Known, Source, record::Record, word};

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

/// Keep the report's own markers, numeric values and known market spellings.
fn public(name: &str, known: &Known) -> bool {
    if matches!(
        name,
        "ключ"
            | "имя"
            | "адрес"
            | "путь"
            | "id"
            | "сумма"
            | "скрыто"
            | "группа"
            | "свой пресет"
            | "addr"
            | "home"
            | "temp"
            | "data"
            | "стратегия ?"
    ) || name
        .strip_prefix("Стратегия ")
        .is_some_and(|id| id.parse::<u64>().is_ok())
        || name.parse::<f64>().is_ok_and(f64::is_finite)
    {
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
    record.edit(|text, out| {
        for (start, _) in text.match_indices('<') {
            if start < out.at || (source == Source::Own && !strategy_prefix(&text[..start])) {
                continue;
            }
            let from = start + 1;
            let name = text[from..]
                .split(['>', '\r', '\n'])
                .next()
                .unwrap_or_default();
            let end = from + name.len();
            if text[end..].starts_with('>') && public(name, known) {
                continue;
            }
            out.hide(from..end, &known.strategy(name));
        }
    });
}
