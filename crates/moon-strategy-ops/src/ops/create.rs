//! Create and restore snapshots with the destination core's format and placement.

use std::fmt::Display;

use moonproto::{StrategyKind, StrategySnapshot};

use crate::{
    fields::fields_from_text,
    placement::{PlacementGuard, anchor_on_core, plan_insert_positions},
    plan::NewStrategySpec,
    stamp::revision_stamp,
    wire::StrategyWire,
};

use super::{SyncOutcome, rebuild_sync};

/// The historical identity and fields supplied by the restore command.
pub struct RestoreStrategy<'a> {
    pub id: u64,
    pub kind_ordinal: u8,
    pub folder_path: &'a str,
    pub fields: &'a [(String, String)],
}

/// Outcome for one request in the create batch.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateItem {
    /// The wire accepted the new row with this ID.
    Queued(u64),
    /// The batch could not be queued, with the tentative ID when one was assigned.
    Refused(Option<u64>),
}

/// Queue result and one outcome per specification in request order.
#[derive(Debug)]
#[must_use]
pub struct CreateOutcome {
    pub sync: SyncOutcome,
    pub items: Vec<CreateItem>,
}

/// Place the new snapshots relative to anchors on the destination core.
pub fn create_batch(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    specs: &[NewStrategySpec],
    label: impl Display,
) -> CreateOutcome {
    // Add new snapshots to the complete set. The id is max + 1 for the TARGET core,
    // which is safe for cross-core paste. Parse fields from strings according to the
    // schema type, as `fv_from_str` does for edits, with `existing=None`.
    let mut assigned = Vec::with_capacity(specs.len());
    let sync = rebuild_sync(
        wire,
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            let next_id = full.iter().map(|s| s.strategy_id).max().unwrap_or(0) + 1;
            let ver = revision_stamp(full);
            // Plan the whole batch before insertion because each insertion shifts every
            // later position; id assignment still scans the complete vector.
            let ids: Vec<u64> = full.iter().map(|s| s.strategy_id).collect();
            // The drain knows the destination core authoritatively, so it is the safe
            // boundary for rejecting a foreign placement anchor.
            let anchors: Vec<Option<u64>> = specs
                .iter()
                .map(|spec| anchor_on_core(spec.insert_after, server_id))
                .collect();
            let positions = plan_insert_positions(&ids, &anchors);
            for (offset, (spec, at)) in specs.iter().zip(positions).enumerate() {
                let id = next_id + offset as u64;
                assigned.push(id);
                let fields = fields_from_text(
                    schema,
                    StrategyKind::from_ordinal(spec.kind_ordinal),
                    &spec.fields,
                    &label,
                    &format!("create strategy {id}"),
                );
                full.insert(
                    at,
                    StrategySnapshot::new(
                        id,
                        ver,
                        now,
                        false,
                        StrategyKind::from_ordinal(spec.kind_ordinal),
                        spec.folder_path.clone(),
                        fields,
                    ),
                );
            }
            specs.len()
        },
    );
    let items = (0..specs.len())
        .map(|index| match assigned.get(index).copied() {
            Some(id) if sync.queued() => CreateItem::Queued(id),
            tentative => CreateItem::Refused(tentative),
        })
        .collect();
    CreateOutcome { sync, items }
}

/// Restore a missing snapshot under its historical ID and keep it unchecked.
pub fn restore(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    restore: RestoreStrategy<'_>,
    label: impl Display,
) -> SyncOutcome {
    let RestoreStrategy {
        id,
        kind_ordinal,
        folder_path,
        fields,
    } = restore;
    rebuild_sync(
        wire,
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            // It is already live (double-click in the menu or an echo), so do not duplicate it.
            if full.iter().any(|s| s.strategy_id == id) {
                return 0;
            }
            let f = fields_from_text(
                schema,
                StrategyKind::from_ordinal(kind_ordinal),
                fields,
                label,
                &format!("restore strategy {id}"),
            );
            full.push(StrategySnapshot::new(
                id,
                revision_stamp(full),
                now,
                false, // A restored strategy is always UNCHECKED and must be enabled deliberately.
                StrategyKind::from_ordinal(kind_ordinal),
                folder_path,
                f,
            ));
            1
        },
    )
}

#[cfg(test)]
mod tests;
