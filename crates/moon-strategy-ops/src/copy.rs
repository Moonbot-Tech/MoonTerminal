//! Copy confirmed rows between cores using the same paste and placement rules as the UI.

use std::collections::{HashMap, HashSet};

use moonproto::{FieldValue, StrategySnapshot};

use crate::{
    fields::{OmittedField, strat_display_name, strat_kind_name},
    names::STRATEGY_NAME_FIELD,
    ops::{
        SyncOutcome,
        create::{CreateItem, insert_specs},
        rebuild_sync,
    },
    placement::PlacementGuard,
    plan::{CopyItem, copy_item_is_hidden, paste_plan},
    wire::StrategyWire,
};

/// Reservations shared by all copies to a destination, including across source cores.
#[derive(Default)]
pub struct CopyReservations {
    destinations: HashMap<u64, Destination>,
}

/// Rows queued locally that the destination has yet to publish as confirmed or open edits.
#[derive(Default)]
struct Destination {
    placements: PlacementGuard,
    pending: Vec<(String, StrategySnapshot)>,
    sequence: Vec<u64>,
}

/// Result for one requested source row.
#[derive(Debug, PartialEq, Eq)]
pub enum CopyResult {
    SourceUnavailable,
    Missing,
    HiddenKind,
    Create(CreateItem),
}

/// A copy's source identity, submission result and field refusals.
#[derive(Debug)]
pub struct CopyRowOutcome {
    pub source_id: u64,
    pub result: CopyResult,
    pub refusals: Vec<OmittedField>,
}

/// Queue result and outcomes in the order of the requested IDs.
#[derive(Debug)]
#[must_use]
pub struct CopyOutcome {
    pub sync: SyncOutcome,
    pub items: Vec<CopyRowOutcome>,
}

/// Copy rows into a target folder, keeping each original core-qualified anchor.
///
/// The wire tuples carry the caller's core identities. Use the same reservations for
/// concurrent copies to one destination and a fresh instance when replacing the connection.
pub fn copy_between(
    source: (u64, &impl StrategyWire),
    destination: (u64, &impl StrategyWire),
    ids: &[u64],
    target_folder: &[String],
    now: u64,
    reservations: &mut CopyReservations,
) -> CopyOutcome {
    let (src_core, src) = source;
    let (dst_core, dst) = destination;
    let clip = src.with_view(|view| {
        ids.iter()
            .map(|&id| view.snapshot(id).map(|row| copy_item(src_core, row)))
            .collect::<Vec<_>>()
    });
    let mut items: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, &source_id)| CopyRowOutcome {
            source_id,
            result: match clip.as_ref().and_then(|clip| clip[index].as_ref()) {
                None if clip.is_none() => CopyResult::SourceUnavailable,
                None => CopyResult::Missing,
                Some(item) if copy_item_is_hidden(item) => CopyResult::HiddenKind,
                Some(_) => CopyResult::Create(CreateItem::NothingToSend),
            },
            refusals: Vec::new(),
        })
        .collect();
    let clip: Vec<_> = clip.into_iter().flatten().flatten().collect();
    if clip.is_empty() || clip.iter().any(copy_item_is_hidden) {
        return CopyOutcome {
            sync: SyncOutcome::default(),
            items,
        };
    }

    let Destination {
        placements,
        pending,
        sequence,
    } = reservations.destinations.entry(dst_core).or_default();
    let mut had_view = false;
    let mut creates = Vec::new();
    let mut reserved = Vec::new();
    let mut next_sequence = Vec::new();
    let sync = rebuild_sync(dst, placements, None, false, |full, schema| {
        had_view = true;
        // A newly queued copy may be missing even from open edits until the runtime consumes it.
        // Preserve its row in the next full list as well as reserving its name and ID.
        let visible_ids: HashSet<_> = full.iter().map(|row| row.strategy_id).collect();
        pending.retain(|(_, row)| !visible_ids.contains(&row.strategy_id));
        replay_pending_rows(full, pending, sequence);
        let taken = full
            .iter()
            .map(strat_display_name)
            .chain(pending.iter().map(|(name, _)| name.clone()))
            .collect();
        let specs = paste_plan(&clip, target_folder, &taken);
        creates = insert_specs(full, schema, dst_core, now, &specs);
        let names: HashMap<_, _> = creates
            .iter()
            .zip(&specs)
            .filter_map(|(created, spec)| {
                spec.fields
                    .iter()
                    .find(|(name, _)| name == STRATEGY_NAME_FIELD)
                    .map(|(_, name)| (created.id, name.clone()))
            })
            .collect();
        reserved = full
            .iter()
            .filter_map(|row| {
                names
                    .get(&row.strategy_id)
                    .map(|name| (name.clone(), row.clone()))
            })
            .collect();
        next_sequence = full.iter().map(|row| row.strategy_id).collect();
        creates.len()
    });
    let queued = sync.queued();
    if queued {
        pending.extend(reserved);
        *sequence = next_sequence;
    }
    let mut created = creates.into_iter();
    for item in &mut items {
        let CopyResult::Create(result) = &mut item.result else {
            continue;
        };
        *result = match created.next() {
            Some(created) => {
                item.refusals = created.fields;
                if queued {
                    CreateItem::Queued(created.id)
                } else {
                    CreateItem::Rejected(created.id)
                }
            }
            None if had_view => CreateItem::NothingToSend,
            None => CreateItem::StateUnavailable,
        };
    }
    CopyOutcome { sync, items }
}

/// Reinsert unpublished copies beside their previous neighbors without reordering visible rows.
fn replay_pending_rows(
    full: &mut Vec<StrategySnapshot>,
    pending: &[(String, StrategySnapshot)],
    sequence: &[u64],
) {
    if pending.is_empty() {
        return;
    }
    let rows: HashMap<_, _> = pending
        .iter()
        .map(|(_, row)| (row.strategy_id, row))
        .collect();
    let mut next = 0;
    for id in sequence {
        if let Some(position) = full.iter().position(|row| row.strategy_id == *id) {
            next = position + 1;
        } else if let Some(row) = rows.get(id) {
            full.insert(next, (*row).clone());
            next += 1;
        }
    }
}

/// Project a confirmed snapshot into the same flat clipboard format used by a row copy.
fn copy_item(core: u64, row: &StrategySnapshot) -> CopyItem {
    let kind_ordinal = row.kind().ordinal();
    CopyItem {
        kind_ordinal,
        kind: strat_kind_name(kind_ordinal).to_owned(),
        name: strat_display_name(row),
        rel_path: Vec::new(),
        fields: row
            .fields
            .iter()
            .map(|(name, value)| (name.to_string(), field_text(value)))
            .collect(),
        src: Some((core, row.strategy_id)),
    }
}

/// Convert wire scalars to paste text without rounding numeric values for display.
fn field_text(value: &FieldValue) -> String {
    match value {
        FieldValue::Bool(value) => value.to_string(),
        FieldValue::Int32(value) => value.to_string(),
        FieldValue::Int64(value) => value.to_string(),
        FieldValue::UInt32(value) => value.to_string(),
        FieldValue::UInt64(value) => value.to_string(),
        FieldValue::Byte(value) => value.to_string(),
        FieldValue::Word(value) => value.to_string(),
        FieldValue::Double(value) => value.to_string(),
        FieldValue::Single(value) => value.to_string(),
        FieldValue::String(value) => value.clone(),
    }
}

#[cfg(test)]
mod tests;
