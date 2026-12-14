//! Which strategies the "WL distribution" board covers: the selected folders and cores when the
//! tree holds a folder selection, otherwise the strategy selection.
//!
//! Kept apart from the board's rendering so the rule is testable on plain rows, without a session.

use std::collections::{HashMap, HashSet};

use moon_core::feed::{StrategyRow, strategy_path};
use moon_core::session::CoreId;

use crate::strategies::Key;
use crate::strategies::filter::PreparedFilter;
use moon_strategy_ops::path::starts_with;

/// Resolve the strategies the board covers, grouped by core.
///
/// A folder selection outranks the strategy selection, the same precedence a paste follows
/// (`resolve_paste_target`): a folder click leaves the strategy set in place, so reading that set
/// while folders are selected would put strategies on the board that the operator no longer looks
/// at — and a whitelist edit would land on them.
///
/// Args:
///     folders: Selected `(core, folder path)` nodes on visible cores; an empty path is the core
///         node itself.
///     fallback: The strategy selection, asked for only when `folders` is empty — and passed on
///         unchanged then, exactly as the tab read it before folders counted.
///     rows_of: A core's live strategy rows, or `None` when the store does not hold the core.
///     filter: The tree's prepared row filter.
///     core_shown: Whether the tree draws a core at all (the exchange filter).
///
/// Returns:
///     Strategy ids per core.
pub(super) fn board_scope<'a>(
    folders: &[(CoreId, String)],
    fallback: impl FnOnce() -> Vec<Key>,
    rows_of: impl Fn(CoreId) -> Option<&'a [StrategyRow]>,
    filter: &PreparedFilter,
    core_shown: impl Fn(CoreId) -> bool,
) -> HashMap<CoreId, HashSet<u64>> {
    let mut keys: HashMap<CoreId, HashSet<u64>> = HashMap::new();
    if folders.is_empty() {
        for (core, id) in fallback() {
            keys.entry(core).or_default().insert(id);
        }
        return keys;
    }
    // Split each selected key once, outside the row walk.
    let mut prefixes: HashMap<CoreId, Vec<Vec<String>>> = HashMap::new();
    for (core, path) in folders {
        prefixes
            .entry(*core)
            .or_default()
            .push(strategy_path::split_path(path));
    }
    for (core, prefixes) in prefixes {
        let Some(rows) = rows_of(core).filter(|_| core_shown(core)) else {
            continue;
        };
        // Testing "under ANY selected folder" per row is what dedupes a parent and its child
        // selected together: the row is visited once whichever of them holds it.
        //
        // This walk runs on every repaint of the tab. One folder's strategies sit together in the
        // core's list, so a row's folder is decoded only when it differs from the previous row's
        // and that one decode answers every selected folder: 5000 rows in 100 folders under three
        // selected folders cost 29 us per repaint in release, against 1.6 ms when each row was
        // decoded once per folder. Rows out of folder order stay correct; they only decode more
        // often. A selected core node covers every row, so it needs no decode at all.
        let whole_core = prefixes.iter().any(Vec::is_empty);
        let mut last: Option<(&str, bool)> = None;
        let ids: HashSet<u64> = rows
            .iter()
            .filter(|row| {
                if !filter.matches(row) {
                    return false;
                }
                if whole_core {
                    return true;
                }
                let path = row.folder_path.as_str();
                match last {
                    Some((seen, under)) if seen == path => under,
                    _ => {
                        let parts = strategy_path::split_path(path);
                        let under = prefixes.iter().any(|prefix| starts_with(&parts, prefix));
                        last = Some((path, under));
                        under
                    }
                }
            })
            .map(|row| row.id)
            .collect();
        if !ids.is_empty() {
            keys.insert(core, ids);
        }
    }
    keys
}

#[cfg(test)]
mod tests;
