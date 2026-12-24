//! The tuner's write-confirmation dialog: assembling it (the parameters' current values are
//! pulled in the background), rendering the "now → next" overlay, and executing it on confirm.
//! Edits go out grouped BY CORE — several strategies on one core must travel in a single
//! command — and "Make a copy" creates a NEW strategy instead of editing the source.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::{StrategyEditOutcome, StrategyEditResult};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInput, MoonNotification, MoonPalette, MoonWindowExt as _,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::super::{AnalyticsView, StrategyEditWatch, Tab};
use super::shared::{InlineWrite, SaveAuthority, SaveDialog, SaveTarget};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::tuner::ticks::params::{
    FormulaIdentity, fold_formula_edits, formula_identity, formula_slot,
};

#[cfg(test)]
mod tests;

/// The dimmed area behind the write dialog. It occludes, so the click that closes the dialog does
/// not also press the control under it.
fn save_backdrop(p: MoonPalette) -> Stateful<Div> {
    div()
        .id("an-save-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(moon_alpha(p.shell, 0.6))
}

/// Whether a key press dismisses the write dialog: a plain Escape.
fn dismisses(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "escape" && !event.keystroke.modifiers.modified()
}

/// Take the write dialog off for an Escape. The dialog is drawn on the Strategies tab alone, so on
/// another tab the key is not its own.
///
/// Returns:
///     Whether the key closed a dialog.
fn take_on_escape<T>(tab: Tab, event: &KeyDownEvent, dialog: &mut Option<T>) -> bool {
    tab == Tab::Strategies && dismisses(event) && dialog.take().is_some()
}

/// Fold a captured target's virtual edits against its own source, leaving the held draft intact.
fn target_changes(
    own: &HashMap<String, String>,
    edits: &[(String, String)],
    expected: Option<&FormulaIdentity>,
) -> Option<Vec<(String, String)>> {
    if !edits.iter().any(|(key, _)| formula_slot(key).is_some()) {
        return Some(edits.to_vec());
    }
    if !target_slots_valid(own, edits, expected) {
        return None;
    }
    Some(fold_formula_edits(own, edits))
}

/// Validate virtual edits without replacing them with one core's rewritten formula.
fn target_slots_valid(
    own: &HashMap<String, String>,
    edits: &[(String, String)],
    expected: Option<&FormulaIdentity>,
) -> bool {
    if !edits.iter().any(|(key, _)| formula_slot(key).is_some()) {
        return true;
    }
    if expected.is_none() || formula_identity(own).as_ref() != expected {
        return false;
    }
    let slots = moon_core::db::tuner::ticks::params::formula_slot_values(own);
    edits
        .iter()
        .all(|(key, _)| formula_slot(key).is_none() || slots.contains_key(key))
}

/// Apply edits to one core's copy source, refusing stale slots before any copy is queued.
fn copy_target_fields(
    fields: &[(String, String)],
    edits: &[(String, String)],
    expected: Option<&FormulaIdentity>,
) -> Option<Vec<(String, String)>> {
    let own = fields.iter().cloned().collect();
    let changes = target_changes(&own, edits, expected)?;
    let mut fields = fields.to_vec();
    for (key, value) in changes {
        moon_strategy_ops::names::set_field(&mut fields, &key, &value);
    }
    Some(fields)
}

/// Read virtual thresholds from the stored formula so slot rows retain their current values.
fn current_preview_values(sid: i64, core: Option<u64>, keys: &[String]) -> HashMap<String, String> {
    let mut read_keys = keys.to_vec();
    if keys.iter().any(|key| formula_slot(key).is_some()) {
        read_keys.push("SellByCustomEMA".into());
    }
    let mut values = moon_core::db::tuner::strategy_current_values(sid, core, &read_keys);
    let slots = moon_core::db::tuner::ticks::params::formula_slot_values(&values);
    values.extend(
        slots
            .into_iter()
            .map(|(key, value)| (key, value.to_string())),
    );
    values
}

/// The source whose exact ordered targets authorize a pending confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum SaveProducer {
    /// The strategies the user selected in the list.
    Selection,
    /// Selection carrying the structure from which the editable slots were projected.
    FormulaSelection(Option<FormulaIdentity>),
}

impl SaveProducer {
    /// Expected comparison structure, frozen before preview or live target reads.
    fn formula_identity(&self) -> Option<&FormulaIdentity> {
        match self {
            Self::Selection => None,
            Self::FormulaSelection(identity) => identity.as_ref(),
        }
    }
}

/// Resolve the live targets a confirmation producer is allowed to write.
///
/// Args:
///     producer: The captured confirmation source. Selection is the only producer.
///     selection: Current table selection, in write order.
///
/// Returns:
///     The targets that producer may dispatch.
fn producer_targets(producer: &SaveProducer, selection: Vec<SaveTarget>) -> Vec<SaveTarget> {
    match producer {
        SaveProducer::Selection | SaveProducer::FormulaSelection(_) => selection,
    }
}

/// Ceiling on how long a bulk-write watch waits for core evidence past `submitted`,
/// well past the upstream confirmation window (45s) so a late-but-real echo still has time to
/// land before this fires. Past it, any pair still unresolved -- no note and no core-reported
/// `TimedOut` phase either -- is folded into the existing "not confirmed" wording and dropped,
/// so [`AnalyticsView::drain_strategy_edit_watch`] can never leave a watch pending forever.
const STRATEGY_EDIT_WATCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether an inline confirmation may dispatch its captured payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum InlineWriteDecision {
    Send,
    Drop,
}

/// Refuse stale authority or a changed variant without consuming the user's draft.
pub(in crate::analytics::tuner) fn inline_write_decision(
    confirm_changes: &[(String, String)],
    current_changes: &[(String, String)],
    authority_current: bool,
) -> InlineWriteDecision {
    if authority_current && confirm_changes == current_changes {
        InlineWriteDecision::Send
    } else {
        InlineWriteDecision::Drop
    }
}

/// Normalize an unordered concrete core set for stable authority comparison.
fn normalized_cores(cores: impl IntoIterator<Item = u64>) -> Vec<u64> {
    let mut cores: Vec<u64> = cores.into_iter().collect();
    cores.sort_unstable();
    cores.dedup();
    cores
}

/// Return the ordered strategy identities whose per-target payload positions must stay aligned.
fn save_target_identities(targets: &[SaveTarget]) -> Vec<(i64, Option<u64>)> {
    targets
        .iter()
        .map(|target| (target.sid, target.core))
        .collect()
}

/// Verify a Save authority without admitting a surviving subset of its original targets.
///
/// Args:
///     authority: Producer token carried by the confirmation.
///     dialog_seq: Current draft/selection sequence.
///     workspace_generation: Current Auto generation, or `None` in Classic.
///     workspace_cores: Current concrete Auto scope, or `None` in Classic.
///     targets: Current complete effective target list.
///
/// Returns:
///     `true` only when generation, scope, and ordered target identity all still match.
fn save_authority_matches(
    authority: &SaveAuthority,
    dialog_seq: u64,
    workspace_generation: Option<u64>,
    workspace_cores: Option<&[u64]>,
    targets: &[SaveTarget],
) -> bool {
    let current_cores = workspace_cores.map(|cores| normalized_cores(cores.iter().copied()));
    authority.dialog_seq == dialog_seq
        && authority.workspace_generation == workspace_generation
        && authority.workspace_cores == current_cores
        && authority.targets == save_target_identities(targets)
}

/// Resolve every target's live core set atomically before grouping commands.
///
/// A concrete target missing from its live strategy set rejects the complete operation. Legacy
/// `None` targets retain Classic's intentional fan-out over their current live cores.
fn resolve_complete_target_cores(
    targets: &[SaveTarget],
    live: &HashMap<i64, Vec<u64>>,
) -> Option<Vec<Vec<u64>>> {
    targets
        .iter()
        .map(|target| {
            let live_cores = live.get(&target.sid).map(Vec::as_slice).unwrap_or(&[]);
            match target.core {
                Some(core) if live_cores.contains(&core) => Some(vec![core]),
                Some(_) => None,
                None => (!live_cores.is_empty()).then(|| live_cores.to_vec()),
            }
        })
        .collect()
}

/// One visible group of the exact payload that confirmation will dispatch.
struct SavePreviewGroup<'a> {
    /// Target label for individual payloads; shared edits use the dialog's target header.
    name: Option<&'a str>,
    /// Edits in dispatch order, including explicit empty values.
    changes: &'a [(String, String)],
    /// Known current values aligned with the edits.
    olds: &'a [Option<String>],
}

/// Project the dispatch payload into visible groups, refusing misaligned target lists.
fn save_preview_groups(dlg: &SaveDialog) -> Option<Vec<SavePreviewGroup<'_>>> {
    match &dlg.per_target {
        Some(all) if all.len() == dlg.targets.len() && !dlg.copy => Some(
            dlg.targets
                .iter()
                .zip(all)
                .enumerate()
                .map(|(i, (target, changes))| SavePreviewGroup {
                    name: Some(&target.name),
                    changes,
                    olds: dlg.per_target_olds.get(i).map(Vec::as_slice).unwrap_or(&[]),
                })
                .collect(),
        ),
        Some(_) => None,
        None => Some(vec![SavePreviewGroup {
            name: None,
            changes: &dlg.changes,
            olds: &dlg.olds,
        }]),
    }
}

impl AnalyticsView {
    /// Capture authority when the user opens the inline confirmation, before final consent.
    pub(in crate::analytics::tuner) fn begin_inline_write(
        &self,
        targets: Vec<SaveTarget>,
        changes: Vec<(String, String)>,
        cx: &App,
    ) -> InlineWrite {
        InlineWrite {
            authority: self.capture_save_authority(&targets, SaveProducer::Selection, cx),
            targets,
            changes,
        }
    }

    /// Revalidate the captured authority and variant, then use the existing bulk save path.
    pub(in crate::analytics::tuner) fn commit_inline_write(
        &mut self,
        axis: super::TicksAxis,
        write: InlineWrite,
        cx: &mut Context<Self>,
    ) {
        self.write_error = None;
        let authority_current =
            self.save_authority_is_current(&write.authority, &write.targets, cx);
        if inline_write_decision(
            &write.changes,
            &self.ticks[axis].variant_changes(),
            authority_current,
        ) == InlineWriteDecision::Drop
        {
            log::info!("analytics: stale inline confirmation refused before dispatch");
            self.write_error = Some(t!("analytics.ticks.sum.confirm_stale").to_string());
            cx.notify();
            return;
        }
        self.send_bulk_changes(write.targets, write.changes, None, write.authority, cx);
        cx.notify();
    }

    /// Capture the complete workspace and ordered target identity for a Save or Copy producer.
    ///
    /// Args:
    ///     targets: Ordered effective strategy targets represented by the producer.
    ///     producer: Selection authority for the ordered targets.
    ///     cx: Application context used to read the shared workspace generation.
    ///
    /// Returns:
    ///     Immutable authority token; Classic deliberately carries no workspace generation/scope.
    fn capture_save_authority(
        &self,
        targets: &[SaveTarget],
        producer: SaveProducer,
        cx: &App,
    ) -> SaveAuthority {
        let workspace_cores = self
            .workspace_scope
            .as_ref()
            .map(|scope| normalized_cores(scope.core_ids.iter().copied()));
        let workspace_generation = workspace_cores.as_ref().map(|_| {
            let revision = self.backend.read(cx).workspace_revision();
            revision.read(cx).generation()
        });
        SaveAuthority {
            producer: match producer {
                SaveProducer::Selection => {
                    // The formula the draft on screen was typed against; only a tape-replay axis
                    // edits one.
                    let axis = self.strat_mode.ticks_axis().unwrap_or_default();
                    SaveProducer::FormulaSelection(self.ticks[axis].formula_identity.clone())
                }
                producer => producer,
            },
            dialog_seq: self.tuner.dialog_seq,
            workspace_generation,
            workspace_cores,
            targets: save_target_identities(targets),
        }
    }

    /// Return whether a carried Save authority still equals the live workspace and its producer.
    ///
    /// Args:
    ///     authority: Producer authority carried through preview and confirmation.
    ///     targets: Exact dialog targets whose payload would be dispatched.
    ///     cx: Application context used to read current revision and effective producer targets.
    ///
    /// Returns:
    ///     `true` only when no scope, producer, target-set or draft transition occurred.
    pub(in crate::analytics::tuner) fn save_authority_is_current(
        &self,
        authority: &SaveAuthority,
        targets: &[SaveTarget],
        cx: &App,
    ) -> bool {
        let current_targets = producer_targets(&authority.producer, self.selected_targets());
        let workspace_cores = self
            .workspace_scope
            .as_ref()
            .map(|scope| scope.core_ids.as_slice());
        let workspace_generation = workspace_cores.map(|_| {
            let revision = self.backend.read(cx).workspace_revision();
            revision.read(cx).generation()
        });
        save_authority_matches(
            authority,
            self.tuner.dialog_seq,
            workspace_generation,
            workspace_cores,
            &current_targets,
        ) && authority.targets == save_target_identities(targets)
    }

    /// Open the confirmation dialog (write/copy): the parameters' current values
    /// ("now → next") are pulled from strategies.sqlite in the background.
    /// `notes` is indexed like `changes` and may be shorter or empty — an axis whose fields
    /// read fine as "now → next" supplies nothing.
    ///
    /// Args:
    ///     targets: Ordered complete strategy identities and labels represented by the action.
    ///     changes: Shared serialized field edits.
    ///     per_target: Optional ordered field edits specific to each target.
    ///     notes: Optional human-readable descriptions aligned with `changes`.
    ///     warns: Confirmation warnings produced while preparing the edit.
    ///     copy: Whether confirmation creates a copy instead of editing targets.
    ///     cx: View context used to capture authority and prepare current values.
    ///
    /// Returns:
    ///     Nothing; empty or stale preparations do not publish a dialog.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_change_dialog(
        &mut self,
        targets: Vec<SaveTarget>,
        changes: Vec<(String, String)>,
        per_target: Option<Vec<Vec<(String, String)>>>,
        notes: Vec<Option<String>>,
        warns: Vec<String>,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        // Shared edits preview the anchor; individual payloads read each target's own values.
        let Some((sid, core)) = targets.first().map(|t| (t.sid, t.core)) else {
            return;
        };
        let authority = self.capture_save_authority(&targets, SaveProducer::Selection, cx);
        if per_target
            .as_ref()
            .is_some_and(|all| all.len() != targets.len())
        {
            self.set_write_error(
                t!("analytics.write_failed_stale", n = targets.len()).to_string(),
                cx,
            );
            return;
        }
        let needs_formula = changes
            .iter()
            .chain(per_target.iter().flatten().flatten())
            .any(|(key, _)| formula_slot(key).is_some());
        // A row that carries a NOTE never draws the "now" side, so reading it would be a
        // round trip whose result is discarded. The coins axis annotates every row.
        let needs_olds = needs_formula
            || per_target.is_some()
            || notes.len() < changes.len()
            || notes.iter().any(std::option::Option::is_none);
        if !needs_olds {
            let olds = vec![None; changes.len()];
            self.tuner.save_dialog = Some(Arc::new(SaveDialog {
                authority,
                targets,
                changes,
                per_target,
                per_target_olds: Vec::new(),
                olds,
                notes,
                warns,
                copy,
            }));
            cx.notify();
            return;
        }
        let keys: Vec<String> = changes.iter().map(|(k, _)| k.clone()).collect();
        // The user scope and draft this dialog belongs to. Report generations retire only
        // analytical results, while scope changes and draft edits advance `dialog_seq`. Without
        // this separate guard, a live report refresh dropped valid Save clicks; using no guard
        // instead resurrected dialogs for selections the panel had already discarded.
        let req = authority.clone();
        let individual = per_target.as_ref().map(|all| {
            targets
                .iter()
                .zip(all)
                .map(|(target, edits)| {
                    (
                        target.sid,
                        target.core,
                        edits.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        });
        let formula_targets = needs_formula.then(|| {
            targets
                .iter()
                .enumerate()
                .map(|(i, target)| {
                    (
                        target.clone(),
                        per_target.as_ref().map_or(&changes, |all| &all[i]).clone(),
                    )
                })
                .collect::<Vec<_>>()
        });
        let expected_formula = authority.producer.formula_identity().cloned();
        self.spawn_db(
            true,
            cx,
            move || {
                if let Some(targets) = formula_targets {
                    for (target, edits) in targets {
                        let cores = moon_core::db::tuner::strategy_cores(target.sid);
                        let cores = match target.core {
                            Some(core) if cores.contains(&core) => vec![core],
                            Some(_) => return None,
                            None => cores,
                        };
                        if cores.is_empty()
                            || cores.into_iter().any(|core| {
                                let own = moon_core::db::tuner::strategy_current_values(
                                    target.sid,
                                    Some(core),
                                    &["SellByCustomEMA".into()],
                                );
                                !target_slots_valid(&own, &edits, expected_formula.as_ref())
                            })
                        {
                            return None;
                        }
                    }
                }
                let olds = current_preview_values(sid, core, &keys);
                let individual_olds = individual
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(sid, core, keys)| {
                        let values = current_preview_values(sid, core, &keys);
                        keys.iter().map(|key| values.get(key).cloned()).collect()
                    })
                    .collect();
                Some((olds, individual_olds))
            },
            move |this, prepared, cx| {
                if !this.save_authority_is_current(&req, &targets, cx) {
                    log::info!("analytics: the confirmation's scope changed, dialog dropped");
                    return;
                }
                let Some((olds_map, per_target_olds)) = prepared else {
                    this.set_write_error(
                        t!("analytics.write_failed_formula_stale").to_string(),
                        cx,
                    );
                    return;
                };
                let olds = changes
                    .iter()
                    .map(|(k, _)| olds_map.get(k).cloned())
                    .collect();
                this.tuner.save_dialog = Some(Arc::new(SaveDialog {
                    authority: req,
                    targets,
                    changes,
                    per_target,
                    per_target_olds,
                    olds,
                    notes,
                    warns,
                    copy,
                }));
                cx.notify();
            },
        );
    }

    /// "Yes" in the confirmation dialog: write into the strategy or create a copy.
    ///
    /// `window` is threaded through for the copy path alone: a created strategy never appears in
    /// this list (it is grouped from TRADES, and a new one has none), so the only way to say
    /// where it went is a notification.
    ///
    /// Args:
    ///     window: Analytics window used by copy notifications.
    ///     cx: View context used to revalidate authority and dispatch the chosen operation.
    ///
    /// Returns:
    ///     Nothing; stale confirmation authority sends no commands.
    pub(super) fn confirm_save_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dlg) = self.tuner.save_dialog.take() else {
            return;
        };
        // A new attempt supersedes the previous complaint — it is about to be answered by
        // this write's own outcome.
        self.write_error = None;
        if !self.save_authority_is_current(&dlg.authority, &dlg.targets, cx) {
            log::info!("analytics: stale Save/Copy confirmation refused before dispatch");
            return;
        }
        if save_preview_groups(&dlg)
            .is_none_or(|groups| !dlg.copy && groups.iter().all(|group| group.changes.is_empty()))
        {
            log::warn!("analytics: Save payload has no valid visible edit groups; nothing sent");
            return;
        }
        if dlg.copy {
            self.create_strategy_copy(&dlg, window, cx);
        } else {
            // Keep staged filter toggles until at least one write is dispatched so a total
            // delivery failure remains recoverable. `send_bulk_changes` clears them after send.
            self.send_bulk_changes(
                dlg.targets.clone(),
                dlg.changes.clone(),
                dlg.per_target.clone(),
                dlg.authority.clone(),
                cx,
            );
        }
        cx.notify();
    }

    /// Create a disabled copy with the requested changes on each target core.
    ///
    /// The dialog name is made unique per core; an empty name reuses the source name as its base.
    /// Each copy is sent to the core root because the receiver re-splits nonempty flat paths; see
    /// [`moon_core::feed::strategy_path::path_segments`] for the path ambiguity. That covers THIS
    /// COPY and no more: a create is applied by resending the core's whole strategy set
    /// (`rebuild_sync`), so every existing strategy's flat path travels along either way.
    ///
    /// The raw-list anchor places the copy after its source. Once a command is dispatched, the
    /// Strategies window is asked to reveal the echoed copy and a notification names its core.
    ///
    /// Names are not reserved between store snapshots, so concurrent requests can choose the same
    /// generated name before either copy is echoed.
    fn create_strategy_copy(
        &mut self,
        dlg: &super::shared::SaveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::strategies::tree::ops::{LAST_EDIT_DATE_FIELD, edit_date_now};
        use moon_strategy_ops::names::{STRATEGY_NAME_FIELD, set_field, unique_name};
        let Some(target) = dlg.targets.first() else {
            return;
        };
        if !self.save_target_in_workspace(target) {
            return;
        }
        let sid = target.sid as u64;
        let target_core = target.core;
        let desired = {
            let t = self.tuner.copy_name.trim();
            if t.is_empty() {
                target.name.clone()
            } else {
                t.to_string()
            }
        };
        let b = self.backend.read(cx);
        // One reading for the whole batch, so copies sent together carry one minute.
        let now_ms = moon_core::util::now_unix_ms_i64();
        let mut plans: Vec<(
            moon_core::session::CoreId,
            moon_strategy_ops::plan::NewStrategySpec,
            String,
        )> = Vec::new();
        let mut formula_stale = false;
        for (cid, cd) in b.session.store().cores() {
            if !self.workspace_core_visible(cid) {
                continue;
            }
            // In Classic, a missing target core applies the copy to every core containing the
            // strategy; Auto rejects that legacy aggregate target before reaching this loop.
            if let Some(tc) = target_core
                && cid != tc
            {
                continue;
            }
            let Some(row) = cd.strategies.iter().find(|r| r.id == sid) else {
                continue;
            };
            let taken: std::collections::HashSet<String> =
                cd.strategies.iter().map(|r| r.name.clone()).collect();
            let name = unique_name(&taken, &desired);
            // This core's own schema decides what the copy carries (#1160): a Classic target on
            // every core reaches spot and futures copies alike.
            let shown = super::filter::schema_fit::shown_fields([(cd.schema.as_ref(), Some(row))]);
            let edits = super::filter::schema_fit::fit_to_schema(
                &dlg.changes,
                shown.as_ref(),
                &self.tuner.staged_ignore,
            );
            let Some(mut fields) = copy_target_fields(
                &row.fields,
                &edits,
                dlg.authority.producer.formula_identity(),
            ) else {
                formula_stale = true;
                break;
            };
            set_field(&mut fields, STRATEGY_NAME_FIELD, &name);
            // A copy is a new strategy: it is dated now, not with the source's last edit (#1256).
            set_field(
                &mut fields,
                LAST_EDIT_DATE_FIELD,
                &edit_date_now(now_ms, cd.time_offset.offset_secs),
            );
            plans.push((
                cid,
                moon_strategy_ops::plan::NewStrategySpec {
                    kind_ordinal: row.kind_ordinal,
                    // An empty path sends the copy to the core root; see this function's docstring.
                    folder_path: String::new(),
                    fields,
                    // The core-qualified anchor places the copy beside its source.
                    insert_after: Some((cid, row.id)),
                },
                name,
            ));
        }
        if formula_stale {
            self.set_write_error(t!("analytics.write_failed_formula_stale").to_string(), cx);
            return;
        }
        if plans.is_empty() {
            let (sid, core) = (target.sid, target_core);
            // The closed dialog needs a visible failure when no live source can be copied.
            self.set_write_error(
                t!(
                    "analytics.copy_failed_missing",
                    sid = sid,
                    core = format!("{core:?}")
                )
                .to_string(),
                cx,
            );
            return;
        }
        let total = plans.len();
        let mut failed: Vec<String> = Vec::new();
        // Keep the first successful dispatch for the reveal request and notification.
        let mut landed: Option<(moon_core::session::CoreId, String)> = None;
        for (cid, spec, name) in plans {
            match b.session.create_strategies(cid, vec![spec]) {
                Ok(()) => {
                    log::info!("analytics: copy '{name}' created on core {cid}");
                    landed.get_or_insert((cid, name));
                }
                Err(e) => {
                    log::warn!("analytics: copy to core {cid} was not sent: {e:#}");
                    failed.push(format!("{cid}: {e:#}"));
                }
            }
        }
        log::info!(
            "analytics: 'Make a copy' — cores {}/{total}",
            total - failed.len()
        );
        if failed.is_empty() {
            self.write_error = None;
        } else {
            // Report partial delivery separately when at least one core accepted the command.
            let err = failed.join("; ");
            let msg = if landed.is_some() {
                t!("analytics.copy_partial", err = err.as_str())
            } else {
                t!("analytics.copy_failed", err = err.as_str())
            };
            self.set_write_error(msg.to_string(), cx);
        }
        if let Some((cid, name)) = landed {
            // Dispatch confirms only that the command was queued, so the notification says "sent."
            //
            // The reveal takes effect when the core echoes the strategy into an open Strategies
            // window; this trade-derived view cannot display a copy with no trades.
            let note = t!(
                "analytics.copy_created_root",
                name = name.as_str(),
                core = cid
            )
            .to_string();
            crate::strategies::reveal_name(&self.backend, cid, name, cx);
            window.push_notification(MoonNotification::success(note), cx);
        }
    }

    /// Write the same changes to one OR MANY targets, grouped BY core. `edit_strategies`
    /// applies a whole core's set in a single `sync_local_strategies`, so several strategies on
    /// the SAME core MUST go in one command (separate commands would clobber each other — see
    /// the `edit_strategies` doc). Each `(sid, core)` is validated against the strategy's live
    /// core set (strategies.sqlite) so a stale/foreign core writes nowhere. In Classic only, a
    /// `None`-core legacy target fans out to all of its live cores. One reload afterwards (not per
    /// target).
    ///
    /// Args:
    ///     targets: Complete ordered strategy identities captured by the confirmation.
    ///     changes: Shared serialized edits applied when no per-target value is supplied.
    ///     per_target: Optional ordered edits whose positions correspond to `targets`.
    ///     authority: Workspace generation, dialog sequence, and target identity producer token.
    ///     cx: View context used to run the live-core read and dispatch commands.
    ///
    /// Returns:
    ///     Nothing; authority or target drift rejects the whole plan before its first command.
    fn send_bulk_changes(
        &mut self,
        targets: Vec<SaveTarget>,
        changes: Vec<(String, String)>,
        per_target: Option<Vec<Vec<(String, String)>>>,
        authority: SaveAuthority,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            return;
        }
        let n_fields = per_target.as_ref().map_or(changes.len(), |all| {
            all.iter().map(Vec::len).max().unwrap_or(0)
        });
        let needs_formula = changes
            .iter()
            .chain(per_target.iter().flatten().flatten())
            .any(|(key, _)| formula_slot(key).is_some());
        let mut sids: Vec<i64> = targets.iter().map(|t| t.sid).collect();
        sids.sort_unstable();
        sids.dedup();
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            // Live core set per strategy (strategies.sqlite) — read off the UI thread.
            let live: HashMap<i64, Vec<u64>> = executor
                .spawn(async move {
                    sids.into_iter()
                        .map(|sid| (sid, moon_core::db::tuner::strategy_cores(sid)))
                        .collect()
                })
                .await;
            let formula_sources = executor.spawn({
                let targets = targets.clone();
                let live = live.clone();
                async move {
                    let mut sources = HashMap::new();
                    if !needs_formula {
                        return sources;
                    }
                    for target in targets {
                        for core in live.get(&target.sid).into_iter().flatten() {
                            if target.core.is_none_or(|selected| selected == *core) {
                                sources.insert((target.sid, *core), moon_core::db::tuner::strategy_current_values(target.sid, Some(*core), &["SellByCustomEMA".into()]));
                            }
                        }
                    }
                    sources
                }
            }).await;
            let _ = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    let changes = Arc::new(changes);
                    if !this.save_authority_is_current(&authority, &targets, cx) {
                        log::info!(
                            "analytics: Save authority changed during live-target read; nothing sent"
                        );
                        return false;
                    }
                    let Some(resolved_cores) = resolve_complete_target_cores(&targets, &live)
                    else {
                        log::warn!(
                            "analytics: at least one Save target left its captured core; nothing sent"
                        );
                        this.set_write_error(
                            t!("analytics.write_failed_stale", n = targets.len()).to_string(),
                            cx,
                        );
                        return false;
                    };
                    // Group validated targets by core: one edit command per core.
                    let mut by_core: HashMap<u64, Vec<(u64, Vec<(String, String)>)>> =
                        HashMap::new();
                    // A Classic aggregate target with no live copies retains the legacy skipped
                    // count; concrete stale targets already refused the whole operation above.
                    let skipped = resolved_cores.iter().filter(|cores| cores.is_empty()).count();
                    // What each core can store of each target (#1160). A target on every core of
                    // its strategy reaches spot and futures copies alike, and only here is the
                    // core of a payload known: a spot copy must not get the leverage and mark
                    // bounds, nor the ignore flags only they cleared.
                    let staged = this.tuner.staged_ignore.clone();
                    let shown: HashMap<(i64, u64), Option<std::collections::HashSet<String>>> = {
                        let store = this.backend.read(cx).session.store();
                        targets
                            .iter()
                            .zip(resolved_cores.iter())
                            .flat_map(|(t, cores)| cores.iter().map(move |c| (t.sid, *c)))
                            .map(|(sid, core)| {
                                let copy = store.core(core).map(|cd| {
                                    let row = cd.strategies.iter().find(|r| r.id == sid as u64);
                                    (cd.schema.as_ref(), row)
                                });
                                ((sid, core), super::filter::schema_fit::shown_fields(copy))
                            })
                            .collect()
                    };
                    for (i, (t, cores)) in targets.iter().zip(resolved_cores).enumerate() {
                        // Each target's OWN value when the axis supplied one — the coin
                        // lists differ per strategy, and one shared value would copy the
                        // first strategy's list onto all of them.
                        //
                        // A missing entry is an INVARIANT BREACH, not a default: falling back
                        // to the shared value would write the anchor's list onto this target,
                        // which is precisely the defect per-target values exist to prevent.
                        // Refuse the whole payload before any command and say so.
                        let mine = match per_target.as_ref() {
                            None => changes.as_ref().clone(),
                            Some(v) => match v.get(i) {
                                Some(m) => m.clone(),
                                None => {
                                    log::error!(
                                        "analytics: no value for target '{}' ({} of {}) — \
                                         whole write refused",
                                        t.name,
                                        i,
                                        v.len()
                                    );
                                    this.set_write_error(
                                        t!("analytics.write_failed_stale", n = targets.len())
                                            .to_string(),
                                        cx,
                                    );
                                    return false;
                                }
                            },
                        };
                        for c in cores {
                            let Some(payload) = target_changes(formula_sources.get(&(t.sid, c)).unwrap_or(&HashMap::new()), &mine, authority.producer.formula_identity()) else {
                                this.set_write_error(t!("analytics.write_failed_formula_stale").to_string(), cx);
                                return false;
                            };
                            let payload = super::filter::schema_fit::fit_to_schema(
                                &payload,
                                shown.get(&(t.sid, c)).and_then(Option::as_ref),
                                &staged,
                            );
                            // Nothing this copy can store: sent empty, the feed would change
                            // nothing and the watch would wait out its ceiling for a reply that
                            // never comes.
                            if payload.is_empty() {
                                continue;
                            }
                            by_core
                                .entry(c)
                                .or_default()
                                .push((t.sid as u64, payload));
                        }
                    }
                    // Per-core resolved-note cursor, captured BEFORE the first send: installed
                    // after dispatch, a fast resolution lands before the cursor exists and the
                    // outcome is missed entirely. Fixed for the watch's whole life — each drain
                    // rescans from it rather than advancing it, since the ring keeps every note
                    // until eviction.
                    let mut since: HashMap<u64, u64> = HashMap::new();
                    {
                        let store = this.backend.read(cx).session.store();
                        for core in by_core.keys() {
                            let cursor = store
                                .core(*core)
                                .and_then(|cd| {
                                    cd.strategy_edit_notes_since(0).last().map(|n| n.seq)
                                })
                                .unwrap_or(0);
                            since.insert(*core, cursor);
                        }
                    }
                    let mut sent_cores = 0usize;
                    let mut failed: Vec<String> = Vec::new();
                    // Only successful queues enter the watch — a pair whose send failed would
                    // hang there forever.
                    let mut pending: Vec<(u64, u64)> = Vec::new();
                    {
                        let b = this.backend.read(cx);
                        for (core, edits) in &by_core {
                            let n = edits.len();
                            match b.session.edit_strategies(*core, edits.clone()) {
                                Ok(()) => {
                                    sent_cores += 1;
                                    pending.extend(edits.iter().map(|(sid, _)| (*core, *sid)));
                                }
                                Err(e) => {
                                    log::warn!(
                                        "analytics: changes → core {core} ({n} strategies) \
                                         not sent: {e:#}"
                                    );
                                    failed.push(format!("{core}: {e:#}"));
                                }
                            }
                        }
                    }
                    log::info!(
                        "analytics: changes → {} targets ({n_fields} fields), cores {sent_cores}, \
                         skipped {skipped}",
                        targets.len()
                    );
                    // NOTHING left the terminal — every core refused, every target was filtered
                    // out as stale, or no core could store any of it. Reloading now would put the strategies' current
                    // values back over the pending edit, which is precisely what a SUCCESSFUL
                    // write looks like: the user would be shown a saved-looking panel with
                    // their change silently discarded. Keep the edit, say what happened.
                    if sent_cores == 0 {
                        // A third cause since #1160: every payload fitted to empty, because no
                        // core reached can store what the save wrote.
                        let detail = if !failed.is_empty() {
                            failed.join("; ")
                        } else if skipped > 0 {
                            t!("analytics.write_failed_stale", n = skipped).to_string()
                        } else {
                            t!("analytics.save_not_storable").to_string()
                        };
                        this.set_write_error(
                            t!("analytics.write_failed", err = detail).to_string(),
                            cx,
                        );
                        return false;
                    }
                    // Something went out, so the staged toggles it carried are spent.
                    this.tuner.staged_ignore.clear();
                    // Skipped targets and refusing cores are INDEPENDENT: reporting one as
                    // an alternative to the other hid the refusals behind a sentence claiming
                    // everything else went through. Both are said, or neither.
                    if skipped > 0 || !failed.is_empty() {
                        let mut parts = Vec::new();
                        if !failed.is_empty() {
                            parts.push(
                                t!("analytics.write_partial", err = failed.join("; ")).to_string(),
                            );
                        }
                        if skipped > 0 {
                            parts.push(t!("analytics.write_skipped", n = skipped).to_string());
                        }
                        this.set_write_error(parts.join(" · "), cx);
                    } else {
                        // WHAT "sent" ACTUALLY PROVES, so nobody reads more into it than it
                        // carries: `edit_strategies` returns as soon as the command is queued
                        // on the core's channel (`session::commands::send_core_cmd`). It
                        // catches a core that is gone from the session set and a closed
                        // channel — not a connected core that receives the command and never
                        // applies it. For that, the only real evidence is the edit-resolution
                        // watch installed below.
                        //
                        // A clean write clears the previous complaint; leaving it up would
                        // outlive the problem it describes.
                        this.write_error = None;
                    }
                    // `pending` is never empty here (`sent_cores > 0` guaranteed at least one
                    // entry). A bulk write is rare enough, and simple enough to reason about,
                    // that replacing any still-open watch from an earlier write outright — rather
                    // than merging — is the right trade here.
                    this.strategy_edit_watch = Some(StrategyEditWatch {
                        pending,
                        since,
                        submitted: std::time::Instant::now(),
                    });
                    // The snapshot echo will refresh strategies.sqlite — re-read the ACTIVE axis
                    // (filters, time, or the coin lists). Honest for a different reason than
                    // before: it re-reads whatever is already on disk, and the watch installed
                    // above is what drives the LATER re-read once core evidence arrives — the
                    // banner it raises covers the case where the core outcome disagrees with what
                    // was asked.
                    this.reload_active_tuner(cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false)
            });
        })
        .detach();
    }

    /// Drain core evidence for the active bulk-write watch, if any.
    ///
    /// Called from `AnalyticsView`'s general backend observer on every session update. A no-op
    /// when no watch is active, and cheap otherwise — bounded by the small watched-pair set and
    /// each core's capped resolved-note ring.
    ///
    /// Keys on BOTH `strategy_edit_rev` and `strategy_edit_note_rev`, by reading both the
    /// resolved-note ring (`strategy_edit_notes_since`) and each still-open row's own phase
    /// (`strategy_edit`): a `TimedOut` marks the edit IN PLACE and pushes no note, so it bumps
    /// only `strategy_edit_rev` — reading notes alone would make that outcome unreachable.
    ///
    /// Args:
    ///     window: Owning window, used only to push the clean-resolution success toast.
    ///     cx: View context used to read session state and raise the write-error banner.
    ///
    /// Returns:
    ///     Nothing; mutates `self.strategy_edit_watch`, `self.write_error`, and re-reads the
    ///     active tuner axis after a core outcome or the watch timeout.
    pub(in crate::analytics) fn drain_strategy_edit_watch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(watch) = self.strategy_edit_watch.as_ref() else {
            return;
        };
        let submitted = watch.submitted;
        if watch.pending.is_empty() {
            // Defensive only: a watch is always cleared the moment its last pair resolves.
            self.strategy_edit_watch = None;
            return;
        }
        let mut confirmed = 0u32;
        let mut adjusted = 0u32;
        let mut superseded = 0u32;
        let mut timed_out = 0u32;
        let mut still_open = Vec::with_capacity(watch.pending.len());
        {
            let store = self.backend.read(cx).session.store();
            for (core, sid) in &watch.pending {
                let Some(cd) = store.core(*core) else {
                    // Core vanished from the session entirely; nothing more will ever arrive for
                    // it, but there is no fresh resolution either — leave it open rather than
                    // guessing at an outcome.
                    still_open.push((*core, *sid));
                    continue;
                };
                let cursor = watch.since.get(core).copied().unwrap_or(0);
                match cd.resolve_strategy_edit(*sid, cursor) {
                    StrategyEditOutcome::Resolved(StrategyEditResult::Confirmed) => confirmed += 1,
                    StrategyEditOutcome::Resolved(StrategyEditResult::Adjusted) => adjusted += 1,
                    StrategyEditOutcome::Resolved(StrategyEditResult::Superseded) => {
                        superseded += 1
                    }
                    StrategyEditOutcome::TimedOut => timed_out += 1,
                    StrategyEditOutcome::Pending => still_open.push((*core, *sid)),
                }
            }
        }
        // A watch must not be able to hang forever: past the ceiling, any pair still
        // unresolved -- neither a note nor even a core-reported `TimedOut` phase -- is reported
        // as not confirmed using the same wording, and dropped, rather than left open with no
        // core evidence ever arriving.
        if submitted.elapsed() >= STRATEGY_EDIT_WATCH_TIMEOUT && !still_open.is_empty() {
            timed_out += still_open.len() as u32;
            still_open.clear();
        }
        if confirmed == 0 && adjusted == 0 && superseded == 0 && timed_out == 0 {
            // Nothing new resolved this tick — no state changed, so no repaint is owed beyond
            // whatever else this backend-dirty notify already triggers elsewhere in the view.
            return;
        }
        let bad = adjusted > 0 || superseded > 0 || timed_out > 0;
        if bad {
            let mut parts = Vec::new();
            if adjusted > 0 {
                parts.push(t!("analytics.edit_adjusted", n = adjusted).to_string());
            }
            if superseded > 0 {
                parts.push(t!("analytics.edit_superseded", n = superseded).to_string());
            }
            if timed_out > 0 {
                parts.push(t!("analytics.edit_timeout", n = timed_out).to_string());
            }
            let msg = parts.join(" · ");
            // Append rather than replace: an earlier drain of the SAME watch, or an unrelated
            // complaint already up, must not be silently overwritten by this one.
            let combined = match self.write_error.take() {
                Some(prev) => format!("{prev} · {msg}"),
                None => msg,
            };
            self.set_write_error(combined, cx);
        }
        let done = still_open.is_empty();
        if let Some(watch) = self.strategy_edit_watch.as_mut() {
            watch.pending = still_open;
        }
        if done && !bad {
            let msg = t!("analytics.edit_confirmed", n = confirmed).to_string();
            window.push_notification(MoonNotification::success(msg), cx);
        }
        if done {
            self.strategy_edit_watch = None;
            log::info!(
                "analytics: bulk-write watch settled after {:.1}s (confirmed {confirmed}, \
                 adjusted {adjusted}, superseded {superseded}, timed out {timed_out})",
                submitted.elapsed().as_secs_f32()
            );
        }
        self.reload_active_tuner(cx);
        if !bad {
            cx.notify();
        }
    }

    /// Return whether a concrete core remains inside the effective Analytics workspace.
    ///
    /// Args:
    ///     core: Core that a pending write would target.
    ///
    /// Returns:
    ///     `true` in Classic or while the core belongs to the current Auto scope.
    fn workspace_core_visible(&self, core: u64) -> bool {
        self.workspace_scope
            .as_ref()
            .is_none_or(|scope| scope.core_ids.contains(&core))
    }

    /// Validate one dialog target immediately before a Save or Copy dispatch.
    ///
    /// Args:
    ///     target: Retained dialog target awaiting dispatch.
    ///
    /// Returns:
    ///     `true` only for a concrete visible core, or a legacy aggregate target in Classic.
    fn save_target_in_workspace(&self, target: &SaveTarget) -> bool {
        match target.core {
            Some(core) => self.workspace_core_visible(core),
            None => self.workspace_scope.is_none(),
        }
    }

    /// Close the "Write to strategy" dialog without writing.
    fn close_save_dialog(&mut self, cx: &mut Context<Self>) {
        self.tuner.save_dialog = None;
        cx.notify();
    }

    /// Take the keyboard off the copy's name field once its dialog is no longer drawn. The field
    /// outlives the dialog, and a focused field that is not drawn swallows every key of the window.
    pub(in crate::analytics) fn release_undrawn_dialog_focus(&self, window: &mut Window, cx: &App) {
        if self.tab == Tab::Strategies && self.tuner.save_dialog.is_some() {
            return;
        }
        if let Some(field) = self.tuner.inputs.get("copy-name") {
            crate::hotkeys::release_field_focus(field, window, cx);
        }
    }

    /// Escape closes the write dialog wherever the focus is in the window.
    pub(in crate::analytics) fn save_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if take_on_escape(self.tab, event, &mut self.tuner.save_dialog) {
            cx.notify();
            cx.stop_propagation();
        }
    }

    /// The "Write to strategy" overlay: the list of edits + Yes/No.
    pub(super) fn save_dialog_overlay(
        &self,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dlg = self.tuner.save_dialog.clone()?;
        let groups = save_preview_groups(&dlg)?;
        // The header/preview use the anchor (first target); bulk shows a count instead of a
        // name and drops the "now" column — each target has its own current values.
        let bulk = dlg.targets.len() > 1;
        let anchor_name = dlg
            .targets
            .first()
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let title = if dlg.copy {
            t!("analytics.tuner.copy_title", name = anchor_name.as_str()).to_string()
        } else if bulk {
            t!("analytics.tuner.save_title_bulk", n = dlg.targets.len()).to_string()
        } else {
            t!("analytics.tuner.save_title", name = anchor_name.as_str()).to_string()
        };
        let mut list = v_flex().w_full().gap_0();
        // Copy dialog: the editable name of the new strategy as the first row.
        if dlg.copy
            && let Some(input) = self.tuner.inputs.get("copy-name")
        {
            list = list.child(
                h_flex()
                    .w_full()
                    .px(design::ui_px(cx, 10.0))
                    .py(design::ui_px(cx, 5.0))
                    .gap(design::ui_px(cx, 8.0))
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .font_family(design::ui_font())
                            .text_size(design::t_caption(cx))
                            .text_color(moon(p.text_muted))
                            .child(t!("analytics.tuner.copy_name_lbl").to_string()),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            MoonInput::new("tun-copy-name")
                                .state(input)
                                .size(design::INPUT_SIZE),
                        ),
                    ),
            );
        }
        // Bulk: name the strategies that will be written — some may be filtered out of the list,
        // and the count-only title would otherwise let a hidden target be written unseen.
        if bulk && !dlg.copy && dlg.per_target.is_none() {
            let names: Vec<String> = dlg
                .targets
                .iter()
                .map(|t| super::super::summary::strat_display(&t.name))
                .collect();
            list = list.child(
                div()
                    .w_full()
                    .px(design::ui_px(cx, 10.0))
                    .py(design::ui_px(cx, 5.0))
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(names.join(", ")),
            );
        }
        for group in groups {
            if let Some(name) = group.name {
                list = list.child(
                    div()
                        .w_full()
                        .px(design::ui_px(cx, 10.0))
                        .py(design::ui_px(cx, 5.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(super::super::summary::strat_display(name)),
                );
            }
            for (i, (k, v)) in group.changes.iter().enumerate() {
                // Single: "now → next" (current muted, new amber). Bulk: the "now" differs per
                // target, so show only the value written to all of them (no misleading anchor "now").
                // An EMPTY value is a real edit — "erase this field" — and it used to render as a
                // blank cell, which reads as "nothing happens here". A coin list wiped by an
                // accidental untick-all went out looking like a no-op.
                let blank = |s: &str| s.trim().is_empty();
                let note = if group.name.is_none() {
                    dlg.notes.get(i).cloned().flatten()
                } else {
                    None
                };
                let old = group
                    .olds
                    .get(i)
                    .cloned()
                    .flatten()
                    .filter(|s| !blank(s))
                    .unwrap_or_else(|| "—".to_string());
                let mut row = h_flex()
                    // MIN height, not fixed: a long value (a blacklist runs to hundreds of
                    // coins) wraps over several lines, and a fixed height would clip it.
                    .min_h(design::fit_h_px(cx, 22.0, 13.0, 4.5))
                    .w_full()
                    .px(design::ui_px(cx, 10.0))
                    .py(design::ui_px(cx, 3.0))
                    .gap(design::ui_px(cx, 6.0))
                    .items_start()
                    .border_t_1()
                    .border_color(moon_alpha(p.border, 0.5))
                    .child(
                        div()
                            .flex_none()
                            .max_w(design::font_w_px(cx, 110.0))
                            .truncate()
                            .child(k.clone()),
                    );
                if let Some(note) = note {
                    // A field the axis can describe in words: print WHAT changed and nothing
                    // else. For a SET this is the only readable form — two 376-entry lists that
                    // differ by one coin wrap differently on every line, so putting them side by
                    // side showed that something changed while hiding what.
                    row = row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(design::ui_font())
                            .text_color(moon(p.amber))
                            .child(note),
                    );
                } else {
                    if !bulk || group.name.is_some() {
                        row = row
                            .child(
                                // Wraps like the new value beside it. Truncating only one side
                                // let a long value be confirmed against a 90px stub of the one it
                                // replaces — the comparison the dialog exists to make.
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(moon(p.text_muted))
                                    .child(old),
                            )
                            .child(div().flex_none().text_color(moon(p.text_muted)).child("→"));
                    }
                    row = row.child(
                        // Wraps instead of truncating: this is the value about to be written, and
                        // a 120px prefix of it confirms nothing. The dialog scrolls.
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(blank(v), |el| el.text_color(moon(p.orange)))
                            .when(!blank(v), |el| el.text_color(moon(p.amber)))
                            .child(if blank(v) {
                                t!("analytics.tuner.save_clears").to_string()
                            } else {
                                v.clone()
                            }),
                    );
                }
                list = list.child(row);
            }
        }
        // Warnings (overwriting a foreign slot type and the like) — in orange,
        // with line wrapping (not truncated).
        for w in &dlg.warns {
            list = list.child(
                div()
                    .w_full()
                    .px(design::ui_px(cx, 10.0))
                    .py(design::ui_px(cx, 5.0))
                    .border_t_1()
                    .border_color(moon_alpha(p.border, 0.5))
                    .text_size(design::t_caption(cx))
                    .font_family(design::ui_font())
                    .text_color(moon(p.orange))
                    .child(w.clone()),
            );
        }
        Some(
            save_backdrop(p)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_save_dialog(cx);
                }))
                .child(
                    v_flex()
                        .id("an-save-dialog")
                        .w(design::font_w_px(cx, 360.0))
                        .max_h(design::ui_px(cx, 480.0))
                        .rounded(design::ui_px(cx, 8.0))
                        .bg(moon(p.panel_high))
                        .border_1()
                        .border_color(moon(p.border))
                        // Facet skin: the dialog floats above the window as a popup surface.
                        .when(design::is_facet(cx), |el| {
                            design::facet_surface(el, moon_ui::MoonFacetKind::Popup, cx)
                        })
                        .overflow_hidden()
                        .occlude()
                        .child(
                            h_flex()
                                .px(design::ui_px(cx, 12.0))
                                .py(design::ui_px(cx, 8.0))
                                .items_center()
                                .gap(design::ui_px(cx, 8.0))
                                .child(
                                    // NOT flipped to `ui_font()`: `title` always interpolates a
                                    // raw target name or a strategy count into the caption text
                                    // (`copy_title`/`save_title`/`save_title_bulk`), so this box
                                    // would sometimes render a VALUE. Left mono.
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(design::t_title(cx))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                // "now → next" caption only makes sense for a single target.
                                .children((!bulk).then(|| {
                                    div()
                                        .flex_none()
                                        .font_family(design::ui_font())
                                        .text_size(design::t_caption(cx))
                                        .text_color(moon(p.text_muted))
                                        .child(t!("analytics.tuner.save_now_next").to_string())
                                })),
                        )
                        .child(
                            div()
                                .id("an-save-list")
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(list),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .px(design::ui_px(cx, 12.0))
                                .py(design::ui_px(cx, 8.0))
                                .gap(design::ui_px(cx, 8.0))
                                .justify_end()
                                .border_t_1()
                                .border_color(moon_alpha(p.border, 0.6))
                                .font_family(design::ui_font())
                                .child(
                                    MoonButton::new("an-save-no")
                                        .variant(MoonButtonVariant::Ghost)
                                        .label(t!("analytics.tuner.save_no").to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_save_dialog(cx);
                                        }))
                                        .render(),
                                )
                                .child(
                                    MoonButton::new("an-save-yes")
                                        .variant(MoonButtonVariant::Blue)
                                        .label(t!("analytics.tuner.save_yes").to_string())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_save_dialog(window, cx);
                                        }))
                                        .render(),
                                ),
                        ),
                ),
        )
    }
}
