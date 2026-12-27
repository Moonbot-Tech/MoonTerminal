//! What an AI client is shown of a strategy edit: names and the fields that differ.
//!
//! The Station keeps every listed strategy's whole before/after snapshot and compares them again
//! at apply time; the client never sends them back, so it has no use for them. A whole strategy is
//! about 9 KB, mostly coin lists, and the preview carried it twice: a client that re-reads its
//! conversation on every request paid for that hundreds of times over (#1458).

use std::collections::BTreeSet;

use moon_core::automation::Action;
use serde_json::{Map, Value, json};

/// A string value longer than this is a list for display: shown as its size and its difference,
/// not whole, unless the client asks for whole values.
pub(super) const LONG_VALUE: usize = 100;

/// Most items a list difference names on each side; the rest are in the counts.
const LIST_ITEMS: usize = 20;

/// The part of a preview the client reads; the retained preview stays whole.
///
/// Args:
///     action: The action previewed.
///     preview: The preview as retained for apply.
///     full_lists: Show long values whole.
///
/// Returns:
///     For a strategy edit, each changed strategy's id, name and differing fields, and the ids
///     left out because they already hold the values. Any other action's preview unchanged.
pub(super) fn client_view(action: &Action, preview: &Value, full_lists: bool) -> Value {
    if !matches!(action, Action::StrategyEdit { .. }) {
        let mut view = preview.clone();
        if let Some(membership) = view.get_mut("start_membership") {
            for key in [
                "checked_ids",
                "active_ids",
                "expected_enter_ids",
                "expected_leave_ids",
                "pending_edit_ids",
            ] {
                if let Some(ids) = membership[key].as_array_mut() {
                    let count = ids.len();
                    ids.truncate(200);
                    membership[format!("{key}_count")] = json!(count);
                }
            }
        }
        return view;
    }
    let mut changed = Vec::new();
    let mut unchanged = Vec::new();
    for strategy in preview["strategies"].as_array().into_iter().flatten() {
        let name = name_of(&strategy["after"]).or_else(|| name_of(&strategy["before"]));
        if strategy["unchanged"] == true {
            unchanged.push(json!({"id":strategy["id"],"name":name}));
            continue;
        }
        let before = &strategy["before"];
        let after = &strategy["after"];
        let mut changes = differences(before, after, full_lists);
        let mut omitted = Map::new();
        let absent: Vec<_> = changes
            .keys()
            .filter(|name| {
                before["fields"].get(*name).is_none() && after["fields"].get(*name).is_some()
            })
            .cloned()
            .collect();
        for name in absent {
            if let Some(pair) = changes.remove(&name) {
                omitted.insert(
                    name,
                    json!({"requested":pair["after"],
                    "saved":"omitted_unverified","saved_before":"absent","effective":null}),
                );
            }
        }
        let mut row = json!({"id":strategy["id"],"name":name,"changes":changes});
        if !omitted.is_empty() {
            row["requested_but_omitted"] = json!(omitted);
            row["observed_diff"] = json!(if changes.is_empty() {
                "none_observed_with_unverified_requests"
            } else {
                "present"
            });
        }
        if !strategy["kind_offer"].is_null() {
            row["kind_offer"] = strategy["kind_offer"].clone();
        }
        changed.push(row);
    }
    let mut view = json!({"strategies_changed":changed.len(),"strategies_to_submit":changed.len(),"strategies":changed,
        "apply_to_orders":preview["apply_to_orders"],"limits":preview["limits"],
        "snapshots":"Apply rechecks each whole saved snapshot. requested_but_omitted lists requested fields absent from the saved base. Read named fields with strategy_read to verify saved evidence before deciding on another edit."});
    if !unchanged.is_empty() {
        view["unchanged"] = json!(unchanged);
        view["unchanged_means"] =
            json!("already holds these values; left out of the submission, nothing is sent for it");
    }
    view
}

/// A strategy's name from its preview row.
fn name_of(row: &Value) -> Option<&str> {
    row["fields"]["StrategyName"].as_str()
}

/// Every attribute and field whose value differs between two rows of one strategy.
///
/// Revision stamps are left out: they move on every edit and say nothing about it. A field the
/// core did not send is `null`, as `strategy_read` reports it.
fn differences(before: &Value, after: &Value, full_lists: bool) -> Map<String, Value> {
    let mut out = Map::new();
    for key in ["kind", "checked", "path"] {
        if before[key] != after[key] {
            out.insert(key.into(), pair(key, &before[key], &after[key], full_lists));
        }
    }
    let names: BTreeSet<&String> = [&before["fields"], &after["fields"]]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(Map::keys)
        .collect();
    for name in names {
        let (was, is) = (&before["fields"][name], &after["fields"][name]);
        if was != is {
            out.insert(name.clone(), pair(name, was, is, full_lists));
        }
    }
    out
}

/// One field's before and after; a long list as its size and what entered and left it.
///
/// `field` names the attribute or strategy field, which decides how a long value splits into
/// items (see [`list_items`]).
fn pair(field: &str, was: &Value, is: &Value, full_lists: bool) -> Value {
    let long = |value: &Value| value.as_str().is_some_and(|text| text.len() > LONG_VALUE);
    if full_lists || !(long(was) || long(is)) {
        return json!({"before":was,"after":is});
    }
    let old = list_items(field, was.as_str().unwrap_or_default());
    let new = list_items(field, is.as_str().unwrap_or_default());
    let (added, added_count) = list_sample(new.difference(&old));
    let (removed, removed_count) = list_sample(old.difference(&new));
    json!({"before":{"items":old.len()},"after":{"items":new.len()},
        "added":added,"added_count":added_count,
        "removed":removed,"removed_count":removed_count,
        "whole_value":"pass full_lists=true to action_preview to see it"})
}

/// Keep just the displayed prefix while counting the entire difference.
pub(super) fn list_sample<T>(mut items: impl Iterator<Item = T>) -> (Vec<T>, usize) {
    let sample: Vec<_> = items.by_ref().take(LIST_ITEMS).collect();
    let count = sample.len() + items.count();
    (sample, count)
}

/// The items of one strategy field's long value, trimmed, upper-cased and unique — the way
/// `strategy_compare` counts it too, so both tools report one list the same way.
///
/// The split is `moon_core::automation::strategy_history::field_items`, shared with
/// `strategy_versions`: a coin list (CoinsBlackList, CoinsWhiteList) coin by coin with the
/// terminal's strategy separator set, so "ANC GALA" is two coins (#1448); any other field by
/// commas, as before, so a long comment stays its whole text. Only strategy fields and attributes
/// reach here; the core-wide blacklist is never diffed by these tools.
pub(super) fn list_items(field: &str, value: &str) -> BTreeSet<String> {
    moon_core::automation::strategy_history::field_items(field, value)
        .into_iter()
        .map(str::to_ascii_uppercase)
        .collect()
}

#[cfg(test)]
mod tests;
