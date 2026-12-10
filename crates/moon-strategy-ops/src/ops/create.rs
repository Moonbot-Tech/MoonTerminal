//! Create and restore snapshots with the destination core's format and placement.

use moonproto::{StrategyKind, StrategySchema, StrategySnapshot};

use crate::{
    fields::{OmittedField, fields_from_text},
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
    /// The wire refused the submission with this tentative ID.
    Rejected(u64),
    /// The destination strategy view was unavailable.
    StateUnavailable,
    /// The folder path exceeds the wire's one-byte length.
    FolderPathTooLong,
    /// Copy planning placeholder before a submission outcome is available.
    NothingToSend,
}

/// Queue result and one outcome per specification in request order.
#[derive(Debug)]
#[must_use]
pub struct CreateOutcome {
    pub sync: SyncOutcome,
    pub items: Vec<CreateItem>,
    pub refusals: Vec<CreateRefusal>,
}

/// Omitted fields associated with their tentative or historical strategy ID.
#[derive(Debug)]
pub struct CreateRefusal {
    pub id: u64,
    pub fields: Vec<OmittedField>,
}

/// The restore submission and any omitted fields.
#[derive(Debug)]
#[must_use]
pub struct RestoreOutcome {
    pub sync: SyncOutcome,
    pub refusals: Vec<OmittedField>,
}

/// Place new snapshots using the same destination guard as copy and restore.
pub fn create_batch(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    specs: &[NewStrategySpec],
) -> CreateOutcome {
    // Add new snapshots to the complete set. The id is max + 1 for the TARGET core,
    // which is safe for cross-core paste. Parse fields from strings according to the
    // schema type, as `fv_from_str` does for edits, with `existing=None`.
    let mut inserted = None;
    let sync = rebuild_sync(
        wire,
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            let rows = insert_specs(full, schema, server_id, now, specs);
            let changed = rows.iter().flatten().count();
            inserted = Some(rows);
            changed
        },
    );
    let mut refusals = Vec::new();
    let items = match inserted {
        Some(rows) => rows
            .into_iter()
            .map(|row| match row {
                Some(row) => {
                    let id = row.id;
                    if !row.fields.is_empty() {
                        refusals.push(row);
                    }
                    if sync.queued() {
                        CreateItem::Queued(id)
                    } else {
                        CreateItem::Rejected(id)
                    }
                }
                None => CreateItem::FolderPathTooLong,
            })
            .collect(),
        None => specs.iter().map(|_| CreateItem::StateUnavailable).collect(),
    };
    CreateOutcome {
        sync,
        items,
        refusals,
    }
}

/// Insert sendable rows, returning their IDs and omissions or `None` for an overlong path.
pub(crate) fn insert_specs(
    full: &mut Vec<StrategySnapshot>,
    schema: Option<&StrategySchema>,
    server_id: u64,
    now: u64,
    specs: &[NewStrategySpec],
) -> Vec<Option<CreateRefusal>> {
    let mut inserted: Vec<Option<CreateRefusal>> = specs.iter().map(|_| None).collect();
    let sendable: Vec<_> = specs
        .iter()
        .enumerate()
        .filter(|(_, spec)| spec.folder_path.len() <= usize::from(u8::MAX))
        .collect();
    if sendable.is_empty() {
        return inserted;
    }
    let next_id = full.iter().map(|s| s.strategy_id).max().unwrap_or(0) + 1;
    let ver = revision_stamp(full);
    // Plan the whole batch before insertion because each insertion shifts every
    // later position; id assignment still scans the complete vector.
    let ids: Vec<u64> = full.iter().map(|s| s.strategy_id).collect();
    // The drain knows the destination core authoritatively, so it is the safe
    // boundary for rejecting a foreign placement anchor.
    let anchors: Vec<Option<u64>> = sendable
        .iter()
        .map(|(_, spec)| anchor_on_core(spec.insert_after, server_id))
        .collect();
    let positions = plan_insert_positions(&ids, &anchors);
    for (offset, ((index, spec), at)) in sendable.into_iter().zip(positions).enumerate() {
        let id = next_id + offset as u64;
        let (fields, omitted) = fields_from_text(
            schema,
            StrategyKind::from_ordinal(spec.kind_ordinal),
            &spec.fields,
        );
        inserted[index] = Some(CreateRefusal {
            id,
            fields: omitted,
        });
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
    inserted
}

/// Restore a missing snapshot under its historical ID and keep it unchecked.
pub fn restore(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    restore: RestoreStrategy<'_>,
) -> RestoreOutcome {
    let RestoreStrategy {
        id,
        kind_ordinal,
        folder_path,
        fields,
    } = restore;
    let mut refusals = Vec::new();
    let sync = rebuild_sync(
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
            let (f, omitted) =
                fields_from_text(schema, StrategyKind::from_ordinal(kind_ordinal), fields);
            refusals = omitted;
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
    );
    RestoreOutcome { sync, refusals }
}

#[cfg(test)]
mod tests;
