//! Compose outgoing rows with unresolved local changes.

use std::collections::{HashMap, HashSet};

use moonproto::StrategySnapshot;

use crate::{order::resequence, view::StrategyView};

/// Start the outgoing full-list sync from CONFIRMED state with every still-open edit's
/// DESIRED snapshot laid back over it, and every still-open create/restore appended.
///
/// Since MoonProto 9c7b3d73 `stage_local_strategies_owned` no longer overwrites local state,
/// `strats.snapshots()` is strictly core-confirmed. This guards against TWO distinct failure
/// modes, and a reader who has only seen the first must not "simplify" the second step away:
///
/// - **Reverted field.** Rebuilding from confirmed state alone would re-send the PRE-EDIT value
///   for every strategy whose previous edit has not yet been echoed, silently reverting the
///   user's change on the wire.
/// - **Vanished create/restore.** A still-open create or restore has, by construction, no
///   confirmed counterpart yet — it exists only as an entry in `strategy_edits()` — so it is
///   absent from `strats.snapshots()` entirely. Omitting step 2 below would drop it from the
///   NEXT unrelated outgoing sync altogether, since `stage_local_snapshot_batch` rebuilds its
///   whole `strategy_edits` map from whatever list this sends: a strategy missing from that list
///   is not merely reverted, it stops existing.
///
/// Applies to a `Pending` edit and a `TimedOut` one alike, in both steps: a timeout is
/// explicitly not a rejection in the upstream contract (a late core echo still confirms), so
/// dropping a timed-out desired value here would convert a lost echo into a real revert or a
/// real disappearance.
///
/// Returns the list, and whether the queued order it was given has been satisfied and can be
/// retired.
///
/// Appended entries are sorted by `(submitted_at, strategy_id)` because `strategy_edits()` is a
/// `HashMap` iterator with no stable order — an unsorted append would make the outgoing list
/// order vary between runs.
///
/// One accepted side effect: re-staging resets `submitted_at` and `deadline` for every still-
/// open edit, so an unrelated edit EXTENDS another's 45 s confirmation window. It can only ever
/// extend, never cause a false `TimedOut`. It is not fixed here — the fix belongs upstream.
pub fn overlay_pending_edits(
    strats: StrategyView<'_>,
    order: Option<&[u64]>,
) -> (Vec<StrategySnapshot>, bool) {
    let open_edits: HashMap<_, _> = strats
        .open_edits()
        .map(|(id, submitted_at, desired)| (id, (submitted_at, desired)))
        .collect();
    let mut full: Vec<StrategySnapshot> = strats
        .confirmed()
        .map(|confirmed| {
            open_edits
                .get(&confirmed.strategy_id)
                .map_or(confirmed, |(_, desired)| *desired)
                .clone()
        })
        .collect();

    let confirmed_ids: HashSet<_> = strats.confirmed().map(|row| row.strategy_id).collect();
    let mut unconfirmed: Vec<_> = open_edits
        .into_iter()
        .filter_map(|(id, edit)| (!confirmed_ids.contains(&id)).then_some(edit))
        .collect();
    unconfirmed.sort_by_key(|(submitted_at, snapshot)| (*submitted_at, snapshot.strategy_id));
    full.extend(
        unconfirmed
            .into_iter()
            .map(|(_, snapshot)| snapshot.clone()),
    );

    // The order this terminal last sent and the core has not answered yet. Without it every command
    // here would rebuild the list in the CONFIRMED order and quietly undo a reorder still in
    // flight — see [`crate::placement::PlacementGuard`].
    if let Some(order) = order {
        let ranks: HashMap<u64, usize> = order
            .iter()
            .enumerate()
            .map(|(rank, id)| (*id, rank))
            .collect();
        if resequence(&mut full, |sc| ranks.get(&sc.strategy_id).copied()) == 0 {
            // The confirmed list already holds this sequence, so there is nothing left to owe. The
            // second retirement rule, and the one that covers a core whose Full carries no order
            // version at all: `last_modified` then never moves, and the version test alone would
            // keep re-asserting a sequence the core had already applied.
            return (full, true);
        }
    }

    (full, false)
}

#[cfg(test)]
mod tests;
