//! Copy confirmed rows between cores using the same paste and placement rules as the UI.

use moonproto::{FieldValue, StrategySnapshot};

use crate::{
    fields::{OmittedField, strat_display_name, strat_kind_name},
    ops::{
        SyncOutcome,
        create::{CreateItem, draw_strategy_id, insert_specs},
        rebuild_sync,
    },
    placement::PlacementGuard,
    plan::{CopyItem, copy_item_is_hidden, paste_plan},
    wire::StrategyWire,
};

/// Result for one requested source row.
#[derive(Debug, PartialEq, Eq)]
pub enum CopyResult {
    SourceUnavailable,
    Missing,
    HiddenKind,
    SiblingHidden,
    FolderPathTooLong,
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
/// The wire tuples carry the caller's core identities. Share the destination's
/// placement guard with every copy, create, and restore on that connection.
pub fn copy_between(
    source: (u64, &impl StrategyWire),
    destination: (u64, &impl StrategyWire),
    ids: &[u64],
    target_folder: &[String],
    now: u64,
    placements: &mut PlacementGuard,
) -> CopyOutcome {
    let (src_core, src) = source;
    let (dst_core, dst) = destination;
    let clip = src.with_view(|view| {
        ids.iter()
            .map(|&id| view.snapshot(id).map(|row| copy_item(src_core, row)))
            .collect::<Vec<_>>()
    });
    let hidden = clip.iter().flatten().flatten().any(copy_item_is_hidden);
    let mut items: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, &source_id)| CopyRowOutcome {
            source_id,
            result: match clip.as_ref().and_then(|clip| clip[index].as_ref()) {
                None if clip.is_none() => CopyResult::SourceUnavailable,
                None => CopyResult::Missing,
                Some(item) if copy_item_is_hidden(item) => CopyResult::HiddenKind,
                Some(_) if hidden => CopyResult::SiblingHidden,
                Some(_) => CopyResult::Create(CreateItem::NothingToSend),
            },
            refusals: Vec::new(),
        })
        .collect();
    let clip: Vec<_> = clip.into_iter().flatten().flatten().collect();
    if clip.is_empty() || hidden {
        return CopyOutcome {
            sync: SyncOutcome::default(),
            items,
        };
    }

    let mut reserved_ids = placements.reserved_strategy_ids().clone();
    let mut had_view = false;
    let mut creates = Vec::new();
    let sync = rebuild_sync(dst, placements, None, false, |full, schema| {
        had_view = true;
        let taken = full.iter().map(strat_display_name).collect();
        let specs = paste_plan(&clip, target_folder, &taken);
        creates = insert_specs(
            full,
            schema,
            dst_core,
            now,
            &specs,
            &mut reserved_ids,
            draw_strategy_id,
        );
        creates.iter().flatten().count()
    });
    let queued = sync.queued();
    let mut created = creates.into_iter();
    for item in &mut items {
        let CopyResult::Create(result) = &mut item.result else {
            continue;
        };
        match created.next() {
            Some(Some(created)) => {
                item.refusals = created.fields;
                *result = if queued {
                    CreateItem::Queued(created.id)
                } else {
                    CreateItem::Rejected(created.id)
                };
            }
            Some(None) => item.result = CopyResult::FolderPathTooLong,
            None if !had_view => *result = CreateItem::StateUnavailable,
            None => {}
        }
    }
    CopyOutcome { sync, items }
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
        checked: false,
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
