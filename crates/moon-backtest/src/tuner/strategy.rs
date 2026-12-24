//! Strategies with a variant laid over them, as the text the library reads.

use std::collections::HashMap;

use moon_strategy_ops::text::push_strategy;
use moon_tape_model::ticks::params::fold_formula_edits;

use super::Missing;
use crate::request::Variant;

/// One strategy, alone and switched on: [`together`] of one.
pub(super) fn variant(
    own: &HashMap<String, String>,
    changes: &[(String, String)],
) -> Result<Variant, Missing> {
    together([(own, changes)])
}

/// Strategies that share one account and one set of trigger keys, all switched on. The library
/// numbers them by their place, from one ([`crate::reply::RunDeal::strategy_id`]).
///
/// The form is text and not MoonProto's snapshot: the values of the day are kept as text, no core
/// has to be connected for a schema, and the two forms trade alike. A field the library does not
/// know it names in its notes and passes over; a value it cannot read it refuses in words.
///
/// Args:
///     strategies: Of each, every field it holds, in strategy spelling, and the variant's fields. A
///         threshold of a custom EMA formula (`SellByCustomEMA#1`) is folded into the strategy's own
///         formula.
///
/// Returns:
///     [`Missing::Settings`] for a strategy nothing is known of: it would run at the library's
///     defaults, which nobody traded.
pub fn together<'a>(
    strategies: impl IntoIterator<Item = (&'a HashMap<String, String>, &'a [(String, String)])>,
) -> Result<Variant, Missing> {
    let mut text = String::new();
    for (own, changes) in strategies {
        push(&mut text, own, changes)?;
    }
    Ok(Variant::text(text, Vec::new()))
}

/// Append one strategy's block.
fn push(
    text: &mut String,
    own: &HashMap<String, String>,
    changes: &[(String, String)],
) -> Result<(), Missing> {
    if own.is_empty() {
        return Err(Missing::Settings);
    }
    let changes = fold_formula_edits(own, changes);
    let kept = own.iter().filter(|(key, _)| {
        !changes
            .iter()
            .any(|(changed, _)| changed.eq_ignore_ascii_case(key))
    });
    let mut fields: Vec<(&str, &str)> = kept
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .chain(changes.iter().map(|(key, value)| (&**key, &**value)))
        .map(|(key, value)| (key, as_whole(value)))
        // An empty number is refused, and an empty text is what a missing one is.
        .filter(|(_, value)| !value.trim().is_empty())
        .collect();
    // The map's order changes from run to run; the same variant must be the same text.
    fields.sort_unstable();
    push_strategy(text, true, fields);
    Ok(())
}

/// A whole number without its empty fraction: the library refuses `2.0` for a whole field, and a
/// grid spells it so.
fn as_whole(value: &str) -> &str {
    match value.split_once('.') {
        Some((whole, zeros))
            if !zeros.is_empty()
                && zeros.bytes().all(|digit| digit == b'0')
                && whole.parse::<i64>().is_ok() =>
        {
            whole
        }
        _ => value,
    }
}

#[cfg(test)]
mod tests;
