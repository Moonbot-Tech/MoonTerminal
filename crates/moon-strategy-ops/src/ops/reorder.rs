//! Apply a new strategy sequence independently of the row revision dates.

use std::collections::HashMap;

use crate::{order::resequence, placement::PlacementGuard, wire::StrategyWire};

use super::{SyncOutcome, rebuild_sync};

/// Send the new sequence without advancing per-strategy edit dates.
pub fn reorder(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    order: &[u64],
) -> SyncOutcome {
    // The new SEQUENCE is the whole edit: no field is patched and no `last_date` moves,
    // because moonproto versions strategy order separately from per-strategy edit
    // dates and reads the order off the row sequence of the Full snapshot this sends.
    rebuild_sync(wire, strategy_placements, None, false, |full, _schema| {
        let ranks: HashMap<u64, usize> = order
            .iter()
            .enumerate()
            .map(|(rank, id)| (*id, rank))
            .collect();
        // Counted against the list as this terminal last left it — `full`
        // arrives already carrying any order still owed to the core — so pressing
        // Down and then Up inside one round trip is seen for what it is: a real
        // change back, rather than a no-op against a confirmed order the core is
        // no longer holding.
        resequence(full, |sc| ranks.get(&sc.strategy_id).copied())
    })
}
