//! Create and restore snapshots with the destination core's format and placement.

use std::collections::HashSet;

use moonproto::{FieldValue, StrategyFields, StrategyKind, StrategySchema, StrategySnapshot};

use crate::{
    fields::{OmittedField, fields_from_text},
    names::{STRATEGY_NAME_FIELD, unique_name},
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
    /// The build had no changes to send.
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
    let mut assigned = Vec::with_capacity(specs.len());
    let mut refusals = Vec::new();
    let mut had_view = false;
    let sync = rebuild_sync(
        wire,
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            had_view = true;
            for inserted in insert_specs(full, schema, server_id, now, specs) {
                assigned.push(inserted.id);
                if !inserted.fields.is_empty() {
                    refusals.push(inserted);
                }
            }
            specs.len()
        },
    );
    let items = (0..specs.len())
        .map(|index| match assigned.get(index).copied() {
            Some(id) if sync.queued() => CreateItem::Queued(id),
            Some(id) => CreateItem::Rejected(id),
            None if had_view => CreateItem::NothingToSend,
            None => CreateItem::StateUnavailable,
        })
        .collect();
    CreateOutcome {
        sync,
        items,
        refusals,
    }
}

/// Insert the planned rows and return their IDs and omitted fields in request order.
pub(crate) fn insert_specs(
    full: &mut Vec<StrategySnapshot>,
    schema: Option<&StrategySchema>,
    server_id: u64,
    now: u64,
    specs: &[NewStrategySpec],
) -> Vec<CreateRefusal> {
    let mut inserted = Vec::with_capacity(specs.len());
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
    let mut taken = taken_names(full);
    for (offset, (spec, at)) in specs.iter().zip(positions).enumerate() {
        let id = next_id + offset as u64;
        let (mut fields, omitted) = fields_from_text(
            schema,
            StrategyKind::from_ordinal(spec.kind_ordinal),
            &spec.fields,
        );
        reserve_name(&mut fields, &mut taken);
        inserted.push(CreateRefusal {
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

/// Collect actual strategy names from the effective rows, including queued creations.
fn taken_names(rows: &[StrategySnapshot]) -> HashSet<String> {
    rows.iter()
        .filter_map(|row| row.strategy_name().map(str::to_owned))
        .collect()
}

/// Keep the desired name when free and use the paste naming rule for any collision.
fn reserve_name(fields: &mut StrategyFields, taken: &mut HashSet<String>) {
    if let Some(desired) = fields.get_string(STRATEGY_NAME_FIELD) {
        let name = unique_name(taken, desired);
        if name != desired {
            fields.insert(STRATEGY_NAME_FIELD, FieldValue::String(name.clone()));
        }
        taken.insert(name);
    }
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
            let (mut f, omitted) =
                fields_from_text(schema, StrategyKind::from_ordinal(kind_ordinal), fields);
            reserve_name(&mut f, &mut taken_names(full));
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
