//! What a Filters-axis save may write onto one target, given the strategy schema of the core
//! that holds it.
//!
//! A spot core's schema has no leverage or mark-price bounds (`MinLeverage`, `MaxLeverage`,
//! `MarkPriceMin`, `MarkPriceMax`), and a TopMarket strategy no mark-price bounds on any core. A
//! fit fills `Lev` / `dMark` like every other row, and before this filter the save sent them
//! anyway: the core could not store them, the whole strategy came back `Adjusted` (#1160), and
//! writing them had already cleared `IgnoreBase` — a real change on a strategy that has nothing
//! for it to switch on. The feed drops such a name too (`moon_strategy_ops::fields::storable_edits`); this
//! side also takes back the ignore flags the dropped bounds alone had cleared, which the feed
//! cannot tell from a flag the user asked for.

use std::collections::HashMap;

use moon_core::db::tuner::{FIELDS, FieldClass};

/// The class of the threshold a parameter writes, `None` for anything else (a flag, a comment).
fn class_of(key: &str) -> Option<FieldClass> {
    if let Some(spec) = FIELDS
        .iter()
        .find(|spec| spec.p_min == Some(key) || spec.p_max == Some(key))
    {
        return Some(spec.class);
    }
    let slot = key
        .strip_prefix("Delta")
        .and_then(|rest| rest.split_once('_'))
        .is_some_and(|(n, part)| n.parse::<u8>().is_ok() && matches!(part, "Type" | "Min" | "Max"));
    slot.then_some(FieldClass::DeltaSlot)
}

/// Whether an ignore flag's enabling value still has a threshold behind it.
///
/// Mirrors what `wake::flag_changes` clears for the thresholds a save writes.
fn flag_needed(flag: &str, written: &[FieldClass]) -> Option<bool> {
    let any = |classes: &[FieldClass]| written.iter().any(|c| classes.contains(c));
    Some(match flag {
        "IgnoreFilters" => written.iter().any(|c| *c != FieldClass::Detect),
        "IgnoreDelta" => any(&[FieldClass::Delta, FieldClass::DeltaSlot]),
        "IgnoreVolume" => any(&[FieldClass::Volume, FieldClass::BvSv]),
        "UseBV_SV_Filter" => any(&[FieldClass::BvSv]),
        "IgnorePing" => any(&[FieldClass::Ping]),
        "IgnoreBase" => any(&[FieldClass::Base]),
        _ => return None,
    })
}

/// The value of an ignore flag that switches its group ON — what the save writes for the
/// thresholds it sets. `UseBV_SV_Filter` is an enabler, the others are ignores.
fn enabling(flag: &str) -> &'static str {
    if flag == "UseBV_SV_Filter" {
        "YES"
    } else {
        "NO"
    }
}

/// Drop unsupported thresholds and the switches enabled only for them. A flag the user
/// staged on a subheader stays.
pub(super) fn fit_to_schema(
    mut changes: Vec<(String, String)>,
    shown: impl Fn(&str) -> bool,
    staged: &HashMap<&'static str, bool>,
) -> Vec<(String, String)> {
    let count = changes.len();
    changes.retain(|(key, _)| class_of(key).is_none() || shown(key));
    if changes.len() != count {
        let written: Vec<_> = changes
            .iter()
            .filter_map(|(key, _)| class_of(key))
            .collect();
        changes.retain(|(key, value)| {
            staged.contains_key(key.as_str())
                || value != enabling(key)
                || flag_needed(key, &written).unwrap_or(true)
        });
    }
    changes
}

#[cfg(test)]
mod tests;
