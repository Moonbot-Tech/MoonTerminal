//! Edit fields and the strategy kind in one full-list submission.

use moonproto::{StrategyKind, StrategySnapshot};

use crate::{
    fields::{fv_from_str, signaltype_to_kind_ordinal, storable_edits},
    placement::PlacementGuard,
    stamp::{EditTime, date_edit},
    wire::StrategyWire,
};

use super::{SyncOutcome, rebuild_sync};

/// Strategy IDs paired with their field changes.
pub type StrategyFieldEdits = [(u64, Vec<(String, String)>)];

/// One refusal encountered while preparing an individual strategy's edits.
#[derive(Debug)]
pub enum EditRefusal {
    Missing {
        id: u64,
    },
    AbsentFields {
        id: u64,
        names: Vec<String>,
    },
    InvalidValue {
        id: u64,
        name: String,
        value: String,
    },
}

/// Result of editing strategies, including partial field refusals.
#[derive(Debug)]
#[must_use]
pub struct EditOutcome {
    /// IDs whose changes the wire accepted.
    pub edited_ids: Vec<u64>,
    /// Field refusals in row and field order.
    pub refusals: Vec<EditRefusal>,
    /// The batch's queue result.
    pub sync: SyncOutcome,
}

/// Patch both fields and the kind, and return the IDs accepted by the wire.
pub fn edit_fields(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    at: &EditTime,
    edits: &StrategyFieldEdits,
    apply_to_orders: bool,
) -> EditOutcome {
    // Which strategies this command actually changed, filled inside the rebuild below.
    // Claiming an id as locally edited before knowing that would hand `strat_db` a
    // 30 s window in which a genuinely EXTERNAL change is stamped `origin = "local"`.
    let mut edited_ids: Vec<u64> = Vec::new();
    // `sync_local_strategies` SYNCHRONIZES THE ENTIRE local set (moonproto calls
    // replace_with_snapshots). Patch EVERY entry listed in `edits` in one pass and
    // issue one sync; separate commands for one core's strategies would overwrite
    // each other.
    let mut refusals = Vec::new();
    let sync = rebuild_sync(
        wire,
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        apply_to_orders,
        |full, schema| {
            let mut edited = 0usize;
            refusals.extend(
                edits
                    .iter()
                    .filter(|(id, _)| !full.iter().any(|row| row.strategy_id == *id))
                    .map(|(id, _)| EditRefusal::Missing { id: *id }),
            );
            for sc in full.iter_mut() {
                let Some((_, changes)) = edits.iter().find(|(id, _)| *id == sc.strategy_id) else {
                    continue;
                };
                let mut applied = 0usize;
                let before = sc.fields.clone();
                // Visibility follows the kind the strategy has once this edit lands.
                let kind = changes
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("SignalType"))
                    .and_then(|(_, sig)| signaltype_to_kind_ordinal(schema, sig))
                    .map_or(sc.kind(), StrategyKind::from_ordinal);
                let (storable, dropped) = storable_edits(schema, kind, changes);
                if !dropped.is_empty() {
                    refusals.push(EditRefusal::AbsentFields {
                        id: sc.strategy_id,
                        names: dropped.into_iter().map(str::to_owned).collect(),
                    });
                }
                for (name, val) in storable {
                    let existing = sc.fields.get(&name).cloned();
                    let stype = schema.and_then(|s| s.field(&name)).map(|f| f.type_id);
                    let Some(value) = fv_from_str(existing.as_ref(), stype, val) else {
                        // Leave the field at its current value. Inserting a fallback
                        // here would send a number the user never typed, and the core
                        // would answer with its own default for it.
                        refusals.push(EditRefusal::InvalidValue {
                            id: sc.strategy_id,
                            name,
                            value: val.to_owned(),
                        });
                        continue;
                    };
                    sc.fields.insert(name.as_str(), value);
                    applied += 1;
                }
                // Every field was rejected: this strategy is untouched, so it must not
                // claim a new `last_date` and must not make the batch look changed.
                if applied == 0 {
                    continue;
                }
                edited_ids.push(sc.strategy_id);
                // Changing SignalType changes the strategy kind. The snapshot stores the
                // kind in a separate `pub(crate)` byte rather than a field, so rebuild it
                // with the new `kind`; otherwise the tree's kind badge stays stale.
                if let Some((_, sig)) = changes
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("SignalType"))
                {
                    if let Some(ord) = signaltype_to_kind_ordinal(schema, sig) {
                        if ord != sc.kind().ordinal() {
                            *sc = StrategySnapshot::new(
                                sc.strategy_id,
                                sc.strategy_ver,
                                sc.last_date,
                                sc.checked,
                                StrategyKind::from_ordinal(ord),
                                sc.path.clone(),
                                sc.fields.clone(),
                            );
                        }
                    }
                }
                // Deliberately not bumping `strategy_ver`: moonproto's `same_revision`
                // compares `last_date` AND `strategy_ver`. We send back the last
                // core-confirmed `strategy_ver` untouched, so if the core preserves it
                // the echo matches and the edit resolves to `Confirmed`. Bumping it
                // locally would be strictly worse — if the core does not preserve it,
                // the echo matches neither `same_revision` nor
                // `revision_strictly_dominates`, the edit resolves to nothing, and every
                // successful edit would sit `Pending` until it reported `TimedOut` at
                // 45 s. The Delphi rollback guard is `>=` on both fields, so bumping
                // `last_date` alone already wins it.
                sc.last_date = at.ms.max(sc.last_date + 1);
                date_edit(schema, &before, sc, &at.minute);
                edited += 1;
            }
            edited
        },
    );
    if !sync.queued() {
        edited_ids.clear();
    }
    EditOutcome {
        edited_ids,
        refusals,
        sync,
    }
}

#[cfg(test)]
mod tests;
