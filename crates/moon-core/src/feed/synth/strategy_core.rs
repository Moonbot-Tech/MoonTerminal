//! A synthetic core's own strategy list: what it reports, and how it answers a field edit.
//!
//! A bench that shows the Strategies window needs more than a recorded list (`recorded`): an edit
//! sent from the window has to come back the way a live core answers it, or every Apply sits
//! Pending until its 45 s window runs out. So this holds the strategies the way a core does —
//! typed `StrategySnapshot`s against a typed schema — and reports them through the live feed's own
//! formatting (`fmt_field`), so a row reads exactly like one decoded from a live core.
//!
//! What a core does with a field value, and so what this does with every value it stores, from
//! the bench's own data and from an edit alike:
//! - a value equal to the field's schema default is not stored and not sent: absence IS the
//!   default, which is why a real strategy carries only the fields somebody changed;
//! - a name the strategy's kind does not show, or text that is not a value of the field's type, is
//!   left alone — the live sender refuses both before anything leaves (`moon_strategy_ops::ops::edit`).
//!
//! An edit is answered whenever the live sender would have sent it: at least one value the kind
//! shows and the type accepts, even one equal to what is stored (`ops::edit` counts it applied and
//! stamps a new edit time all the same). The strategy keeps its version, as the sender sends it
//! back untouched; its edit time moves past the old one; a `SignalType` naming another kind moves
//! the strategy to that kind, as the sender rebuilds it. The new list goes out and the edit
//! resolves `Confirmed` — the verdict a live core's echo produces when it stored what was sent.
//! A request for the whole list is answered with it, and nothing else is executed: checkbox
//! changes, creates, deletes and moves stay unanswered, as on every other synthetic core.

use std::sync::Arc;

use moon_strategy_ops::fields::{fv_from_str, strat_display_name, strat_kind_name, zero_for_type};
use moonproto::{FieldValue, StrategyFieldType, StrategyFields, StrategyKind, StrategySnapshot};

use super::super::strategies::schema_kind_name;
use super::super::{
    CoreCmd, EngineActionKind, EngineActionResult, FeedMsg, FeedTx, SchemaField, SchemaFieldUi,
    SchemaKind, SchemaSection, StrategyEditResolution, StrategyEditResult, StrategyEditSnapshot,
    StrategyRow, StrategySchemaModel, fmt_field,
};

/// One field of a synthetic core's schema, typed as the core holds it.
pub(crate) struct CoreField {
    pub(crate) name: &'static str,
    pub(crate) ty: StrategyFieldType,
    pub(crate) ui: SchemaFieldUi,
    pub(crate) picklist: &'static [&'static str],
    /// The default the schema sends; `None` where a core sends none, and absence then means the
    /// type's zero.
    pub(crate) default: Option<FieldValue>,
}

impl CoreField {
    /// The value a strategy holds when it carries no value for this field.
    fn absent_value(&self) -> Option<FieldValue> {
        self.default.clone().or_else(|| zero_for_type(self.ty))
    }
}

/// One editor section of a strategy kind.
pub(crate) struct CoreSection {
    pub(crate) title: &'static str,
    pub(crate) fields: Vec<CoreField>,
}

/// One strategy kind: its ordinal, the core's name for it, and its editor.
pub(crate) struct CoreKind {
    pub(crate) ordinal: u8,
    pub(crate) name: &'static str,
    pub(crate) sections: Vec<CoreSection>,
}

impl CoreKind {
    /// The field `name` as this kind's editor shows it, if it shows it at all.
    fn field(&self, name: &str) -> Option<&CoreField> {
        self.sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.name == name)
    }
}

/// A synthetic core's schema and strategies.
pub(crate) struct StrategyCore {
    kinds: Vec<CoreKind>,
    strategies: Vec<StrategySnapshot>,
}

impl StrategyCore {
    /// An empty core with the given schema.
    pub(crate) fn new(kinds: Vec<CoreKind>) -> Self {
        Self {
            kinds,
            strategies: Vec::new(),
        }
    }

    /// Store one strategy, its values given as text, through the same rule an edit takes.
    ///
    /// Args:
    ///     id: Strategy id, local to this core.
    ///     kind: Kind ordinal; must be one the schema describes.
    ///     folder: Folder path, `/`-separated as a core sends it.
    ///     checked: Whether its checkbox is set.
    ///     values: Field values as text; one the kind does not show, or that does not parse, is
    ///         dropped exactly as an edit would drop it.
    pub(crate) fn add(
        &mut self,
        id: u64,
        kind: u8,
        folder: &str,
        checked: bool,
        values: &[(&str, &str)],
    ) {
        let mut fields = StrategyFields::new();
        if let Some(schema) = self.kind(kind) {
            for (name, text) in values {
                store(schema, &mut fields, name, text);
            }
        }
        self.strategies.push(StrategySnapshot::new(
            id,
            1,
            0,
            checked,
            StrategyKind::from_ordinal(kind),
            folder,
            fields,
        ));
    }

    /// The schema for `ordinal`.
    fn kind(&self, ordinal: u8) -> Option<&CoreKind> {
        self.kinds.iter().find(|kind| kind.ordinal == ordinal)
    }

    /// The schema as the live feed hands it to the terminal (`build_schema_model`'s shape).
    pub(crate) fn schema(&self) -> StrategySchemaModel {
        let kinds = self
            .kinds
            .iter()
            .map(|kind| SchemaKind {
                ordinal: kind.ordinal,
                name: schema_kind_name(kind.ordinal, kind.name),
                sections: kind
                    .sections
                    .iter()
                    .map(|section| SchemaSection {
                        title: section.title.to_string(),
                        fields: section
                            .fields
                            .iter()
                            .map(|field| SchemaField {
                                name: field.name.to_string(),
                                type_name: field.ty.name().to_string(),
                                ui: field.ui,
                                picklist: field.picklist.iter().map(|s| s.to_string()).collect(),
                                default: field.default.as_ref().map(fmt_field),
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        StrategySchemaModel { kinds }
    }

    /// The strategies as the live feed turns a core's snapshots into rows.
    pub(crate) fn rows(&self) -> Vec<StrategyRow> {
        self.strategies
            .iter()
            .map(|snapshot| StrategyRow {
                id: snapshot.strategy_id,
                name: strat_display_name(snapshot),
                kind: strat_kind_name(snapshot.kind().ordinal()).to_string(),
                kind_ordinal: snapshot.kind().ordinal(),
                folder_path: snapshot.path.to_string(),
                last_edit_ms: snapshot.last_edit_time().unix_millis(),
                active: None,
                checked: snapshot.checked,
                is_short: snapshot.is_short(),
                fields: snapshot
                    .fields
                    .iter()
                    .map(|(name, value)| (name.to_string(), fmt_field(value)))
                    .collect(),
            })
            .collect()
    }

    /// Send the schema, the strategies and the run state, once, as a live core does on connect.
    ///
    /// Args:
    ///     running: Whether the core's strategy engine runs; a running core confirms every
    ///         checked strategy as executing.
    ///     tx: The feed's channel to the terminal.
    ///
    /// Returns:
    ///     The id and name of the first strategy, for whatever else the core reports to name.
    pub(crate) fn send(&self, running: bool, tx: &FeedTx) -> (u64, String) {
        let rows = self.rows();
        let first = rows
            .first()
            .map(|row| (row.id, row.name.clone()))
            .unwrap_or_default();
        let active = running.then(|| super::recorded::confirmed_running_ids(&rows));
        let _ = tx.send(FeedMsg::StrategySchema(self.schema()));
        let _ = tx.send(FeedMsg::Strategies(rows));
        let _ = tx.send(FeedMsg::StrategiesRunning(running, active));
        first
    }

    /// Answer one terminal command, if it is a field edit or a request for the whole list.
    ///
    /// The new list goes out before the verdict, so the confirmed value is already in the rows
    /// when the pending marker clears; the live feed forces the same order for the same reason.
    ///
    /// Args:
    ///     cmd: The command.
    ///     now_ms: The edit time to stamp, in Unix milliseconds.
    ///     tx: The feed's channel to the terminal.
    pub(crate) fn answer(&mut self, cmd: &CoreCmd, now_ms: u64, tx: &FeedTx) {
        let edits = match cmd {
            CoreCmd::EditStrategyFields { edits, .. } => edits,
            CoreCmd::RefreshStrategies => {
                let _ = tx.send(FeedMsg::EngineActions(vec![EngineActionResult {
                    kind: EngineActionKind::RequestStrategiesSnapshot,
                    success: true,
                    error_code: 0,
                    error_msg: String::new(),
                }]));
                let _ = tx.send(FeedMsg::Strategies(self.rows()));
                return;
            }
            _ => return,
        };
        let resolved = self.apply(edits, now_ms);
        if resolved.is_empty() {
            return;
        }
        let _ = tx.send(FeedMsg::Strategies(self.rows()));
        let _ = tx.send(FeedMsg::StrategyEdits(StrategyEditSnapshot {
            open: Vec::new(),
            resolved,
        }));
    }

    /// Apply field edits and say which strategies they changed.
    ///
    /// Args:
    ///     edits: `(strategy id, [(field, text)])`, as `CoreCmd::EditStrategyFields` carries them.
    ///     now_ms: The edit time to stamp, in Unix milliseconds.
    ///
    /// Returns:
    ///     One `Confirmed` resolution per strategy that took at least one value. A strategy this
    ///     core lacks, or an edit with no value the kind shows and the type accepts, gets none:
    ///     the live sender sends no edit for either, so there is no pending one to resolve.
    pub(crate) fn apply(
        &mut self,
        edits: &[(u64, Vec<(String, String)>)],
        now_ms: u64,
    ) -> Vec<StrategyEditResolution> {
        let mut resolved = Vec::new();
        for (id, changes) in edits {
            let Some(at) = self.strategies.iter().position(|s| s.strategy_id == *id) else {
                log::warn!("synthetic core: edit for strategy {id}, which it does not have");
                continue;
            };
            let current = self.strategies[at].kind().ordinal();
            // Which fields exist follows the kind the strategy has once the edit lands, as the
            // live sender reads it: a `SignalType` in the core's spelling of another kind.
            let target = changes
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("SignalType"))
                .and_then(|(_, signal)| {
                    self.kinds
                        .iter()
                        .find(|kind| kind.name.eq_ignore_ascii_case(signal.trim()))
                })
                .map_or(current, |kind| kind.ordinal);
            let Some(kind) = self.kinds.iter().find(|kind| kind.ordinal == target) else {
                continue;
            };
            let snapshot = &mut self.strategies[at];
            let mut accepted = 0usize;
            for (name, text) in changes {
                if store(kind, &mut snapshot.fields, name, text) {
                    accepted += 1;
                }
            }
            if accepted == 0 {
                continue;
            }
            if target != current {
                *snapshot = StrategySnapshot::new(
                    snapshot.strategy_id,
                    snapshot.strategy_ver,
                    snapshot.last_date,
                    snapshot.checked,
                    StrategyKind::from_ordinal(target),
                    snapshot.path.clone(),
                    snapshot.fields.clone(),
                );
            }
            snapshot.last_date = now_ms.max(snapshot.last_date + 1);
            log::info!(
                "synthetic core: strategy {id} edited, {accepted} of {} value(s) taken",
                changes.len()
            );
            resolved.push(StrategyEditResolution {
                id: *id,
                result: StrategyEditResult::Confirmed,
                sent_revision: (snapshot.strategy_ver, snapshot.last_date),
                actual: Arc::new(snapshot.clone()),
                changes: Vec::new(),
            });
        }
        resolved
    }
}

/// Store one value as a core does: parsed by the field's type, absent when it equals the default.
///
/// Args:
///     kind: The strategy's kind.
///     fields: The strategy's stored values.
///     name: Field name.
///     text: The value as the terminal sends it.
///
/// Returns:
///     Whether the value was taken, changed or not. A field the kind does not show, or text that
///     is not a value of its type, is not.
fn store(kind: &CoreKind, fields: &mut StrategyFields, name: &str, text: &str) -> bool {
    let Some(field) = kind.field(name) else {
        log::warn!(
            "synthetic core: {} does not show {name}, value kept out",
            kind.name
        );
        return false;
    };
    let Some(value) = fv_from_str(None, Some(field.ty), text) else {
        log::warn!(
            "synthetic core: {name} = {text:?} is not a {}",
            field.ty.name()
        );
        return false;
    };
    if field.absent_value().as_ref() != Some(&value) {
        fields.insert(name, value);
    } else if fields.contains_key(name) {
        *fields = fields
            .iter()
            .filter(|(stored, _)| stored.as_ref() != name)
            .map(|(stored, value)| (stored.clone(), value.clone()))
            .collect();
    }
    true
}

#[cfg(test)]
mod tests;
