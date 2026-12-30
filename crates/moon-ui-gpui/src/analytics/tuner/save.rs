//! Preview live strategy settings and dispatch the confirmed edits in one batch per core.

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
use super::shared::{SaveDialog, SaveTarget};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::tuner::ticks::params::{
    FormulaIdentity, fold_formula_edits, formula_identity, formula_slot,
};

#[cfg(test)]
mod tests;

/// Keep a large bulk failure short enough for the dismiss button to remain reachable.
fn target_preview(targets: &[String]) -> String {
    if targets.len() > 3 {
        format!("{} +{}", targets[..3].join(", "), targets.len() - 3)
    } else {
        targets.join(", ")
    }
}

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

/// Ceiling on how long a bulk-write watch waits for core evidence past `submitted`,
/// well past the upstream confirmation window (45s) so a late-but-real echo still has time to
/// land before this fires. Past it, any pair still unresolved -- no note and no core-reported
/// `TimedOut` phase either -- is folded into the existing "not confirmed" wording and dropped,
/// so [`AnalyticsView::drain_strategy_edit_watch`] can never leave a watch pending forever.
const STRATEGY_EDIT_WATCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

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

/// Addressed data borrowed only until this synchronous preview or dispatch finishes.
pub(super) struct CheckedTarget<'a> {
    core: u64,
    data: &'a moon_core::session::store::CoreData,
    source: moon_core::feed::StrategySource<'a>,
    label: String,
    changes: Vec<(String, String)>,
}

pub(super) fn write_source<'a>(
    data: Option<&'a moon_core::session::store::CoreData>,
    target: &SaveTarget,
    allowed: Option<&[u64]>,
) -> Result<
    (
        &'a moon_core::session::store::CoreData,
        moon_core::feed::StrategySource<'a>,
    ),
    &'static str,
> {
    if allowed.is_some_and(|cores| !cores.contains(&target.core)) {
        return Err("analytics.purge.gate_out_of_workspace");
    }
    let data = data
        .filter(|data| data.status == moon_core::feed::ConnStatus::Ready)
        .ok_or("analytics.purge.gate_offline")?;
    if !data.strategy_rows_current {
        return Err("strat.tree_empty_loading");
    }
    if !data.strategy_schema_current {
        return Err("strat.no_schema");
    }
    let row = data
        .strategies
        .iter()
        .find(|row| row.id == target.sid as u64)
        .ok_or("analytics.write_missing")?;
    // The outgoing sync overlays every open edit, even after its echo timed out.
    Ok((
        data,
        data.strategy_fields(row, data.strategy_edit(row.id))
            .ok_or("strat.no_schema")?,
    ))
}

/// Capture virtual thresholds from this strategy's own expression, including its defaults.
fn formula_source(
    source: moon_core::feed::StrategySource<'_>,
    edits: &[(String, String)],
) -> HashMap<String, String> {
    if edits.iter().any(|(key, _)| formula_slot(key).is_some()) {
        return HashMap::from([(
            "SellByCustomEMA".into(),
            source
                .text("SellByCustomEMA")
                .unwrap_or_default()
                .to_string(),
        )]);
    }
    HashMap::new()
}

fn copy_target_fields(
    source: moon_core::feed::StrategySource<'_>,
    changes: &[(String, String)],
    menu_list: Option<&str>,
) -> Vec<(String, String)> {
    use moon_strategy_ops::names::set_field;
    let mut fields = source.row.fields.clone();
    for (key, value) in source.edit.into_iter().flat_map(|edit| &edit.fields) {
        set_field(&mut fields, key, value);
    }
    if let Some(list) = menu_list {
        set_field(&mut fields, moon_core::feed::FIELD_COINS_BLACK_LIST, list);
    }
    for (key, value) in changes {
        set_field(&mut fields, key, value);
    }
    fields
}

fn inline_current(
    write: &SaveDialog,
    targets: &[SaveTarget],
    changes: &[(String, String)],
) -> bool {
    write.changes == changes
        && write
            .targets
            .iter()
            .map(|t| (t.sid, t.core))
            .eq(targets.iter().map(|t| (t.sid, t.core)))
}

impl AnalyticsView {
    /// Capture the searched selection once, before a later selection becomes the destination.
    pub(super) fn pick_source_label(&self) -> String {
        let targets = self.selected_targets();
        if targets.is_empty() {
            return self.scope_label();
        }
        self.preview_targets(&targets)
    }

    pub(super) fn preview_targets(&self, targets: &[SaveTarget]) -> String {
        target_preview(
            &targets
                .iter()
                .map(|target| self.target_label(target))
                .collect::<Vec<_>>(),
        )
    }

    pub(super) fn target_label(&self, target: &SaveTarget) -> String {
        let uid = target.core;
        format!(
            "{} / {}",
            self.core_names.resolve(uid, &uid.to_string()),
            super::super::summary::strat_display(&target.name)
        )
    }

    /// Validate every selected address before the first command. No background read or
    /// later callback can cancel consent or retarget the edits.
    pub(super) fn checked_targets<'a>(
        &self,
        dlg: &SaveDialog,
        cx: &'a App,
    ) -> Result<Vec<CheckedTarget<'a>>, String> {
        if dlg.targets.is_empty()
            || (dlg.copy && dlg.targets.len() != 1)
            || dlg
                .per_target
                .as_ref()
                .is_some_and(|edits| edits.len() != dlg.targets.len() || dlg.copy)
        {
            return Err(t!("analytics.ticks.sum.confirm_stale").to_string());
        }
        let session = &self.backend.read(cx).session;
        let store = session.store();
        let mut menu_lists = HashMap::new();
        let mut checked = Vec::with_capacity(dlg.targets.len());
        for (i, target) in dlg.targets.iter().enumerate() {
            let core = target.core;
            let label = self.target_label(target);
            let (data, source) = write_source(store.core(core), target, self.action_core_ids())
                .map_err(|key| format!("{label}: {}", t!(key)))?;
            let edits = dlg.per_target.as_ref().map_or(&dlg.changes, |all| &all[i]);
            let mut changes = if let Some(delta) = &dlg.coins {
                let menu_list = menu_lists
                    .entry(core)
                    .or_insert_with(|| session.pending_blacklists(core))
                    .get(&Some(source.row.id))
                    .map(|(_, list)| list.as_str());
                delta
                    .apply_to(
                        source,
                        menu_list,
                        dlg.cleared_lists.get(i).map(Vec::as_slice),
                    )
                    .ok_or_else(|| format!("{label}: {}", t!("analytics.coins.save_moved")))?
            } else {
                target_changes(&formula_source(source, edits), edits, dlg.formula.as_ref())
                    .ok_or_else(|| {
                        format!("{label}: {}", t!("analytics.write_failed_formula_stale"))
                    })?
            };
            for (index, (key, value)) in changes.iter_mut().enumerate() {
                let field = source.field(key).ok_or_else(|| {
                    format!("{label}: {key} — {}", t!("analytics.write_field_missing"))
                })?;
                if !moon_core::feed::field_text_is_valid(&field.type_name, value) {
                    return Err(format!(
                        "{label}: {key} = {value} — {}",
                        t!("analytics.write_invalid")
                    ));
                }
                // Preserve the previewed stamp unless the user's comment changed during consent.
                if key == "Comment"
                    && let Some(Some(old)) = dlg.olds.get(index)
                    && old != source.field_text(field).0
                {
                    *value = self.analyzer_comment(source.field_text(field).0).1;
                }
            }
            checked.push(CheckedTarget {
                core,
                data,
                source,
                label,
                changes,
            });
        }
        Ok(checked)
    }

    /// Build the confirmation directly from the current selection and the displayed edit.
    pub(super) fn open_change_dialog(&mut self, mut dlg: SaveDialog, cx: &mut Context<Self>) {
        let checked = match self.checked_targets(&dlg, cx) {
            Ok(checked) => checked,
            Err(error) => return self.set_write_error(error, cx),
        };
        if !dlg.copy && checked.iter().all(|row| row.changes.is_empty()) {
            return self.set_write_error(t!("analytics.save_not_storable").to_string(), cx);
        }
        for (i, item) in checked.iter().enumerate() {
            if self.strat_mode == super::StratMode::Time {
                let kept = self.time_tuner.retained_windows(item.source, &item.changes);
                if !kept.is_empty() {
                    dlg.warns.push(format!(
                        "{}: {}",
                        item.label,
                        t!("analytics.time.kept", list = kept.join(", "))
                    ));
                }
            }
            if dlg.coins.is_some() {
                let mut cleared = Vec::new();
                for (key, value) in &item.changes {
                    if value.trim().is_empty() {
                        cleared.push(key.clone());
                        let warning = if key == "CoinsWhiteList" {
                            t!("analytics.coins.clear_white")
                        } else {
                            t!("analytics.tuner.save_clears")
                        };
                        dlg.warns.push(format!("{}: {key} — {warning}", item.label));
                    }
                }
                dlg.cleared_lists.push(cleared);
                continue;
            }
            if item.changes.is_empty() && !dlg.copy {
                dlg.warns.push(format!(
                    "{}: {}",
                    item.label,
                    t!("analytics.save_not_storable")
                ));
            }
            if dlg.per_target.is_none() && i != 0 {
                continue;
            }
            let edits = dlg.per_target.as_ref().map_or(&dlg.changes, |all| &all[i]);
            let slots = moon_core::db::tuner::ticks::params::formula_slot_values(&formula_source(
                item.source,
                edits,
            ));
            let old = edits
                .iter()
                .map(|(key, _)| {
                    slots
                        .get(key)
                        .map(ToString::to_string)
                        .or_else(|| item.source.text(key).map(str::to_owned))
                })
                .collect();
            if dlg.per_target.is_some() {
                dlg.per_target_olds.push(old);
            } else {
                dlg.olds = old;
            }
        }
        dlg.warns.extend(self.last_v1_pick());
        self.tuner.save_dialog = Some(Arc::new(dlg));
        cx.notify();
    }

    /// Inline consent leaves the variant controls editable.
    pub(super) fn commit_inline_write(
        &mut self,
        axis: super::TicksAxis,
        write: SaveDialog,
        cx: &mut Context<Self>,
    ) {
        if !inline_current(
            &write,
            &self.selected_targets(),
            &self.ticks[axis].variant_changes(),
        ) {
            return self.set_write_error(t!("analytics.ticks.sum.confirm_stale").to_string(), cx);
        }
        self.send_bulk_changes(&write, cx);
    }

    pub(super) fn confirm_save_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.tuner.save_dialog.take() else {
            return;
        };
        if dlg.copy {
            self.create_strategy_copy(&dlg, cx);
        } else {
            self.send_bulk_changes(&dlg, cx);
        }
        cx.notify();
    }

    /// Queue a disabled copy beside the selected row in this core's root.
    fn create_strategy_copy(&mut self, dlg: &SaveDialog, cx: &mut Context<Self>) {
        use moon_core::util::display_time::edit_date_now;
        use moon_strategy_ops::names::{STRATEGY_NAME_FIELD, set_field, unique_name};
        use moon_strategy_ops::stamp::LAST_EDIT_DATE_FIELD;
        let item = match self.checked_targets(dlg, cx) {
            Ok(mut checked) => checked.pop().expect("one copy target"),
            Err(error) => return self.set_write_error(error, cx),
        };
        let source = item.source;
        let desired = self.tuner.copy_name.trim();
        let taken = item
            .data
            .strategies
            .iter()
            .map(|row| row.name.clone())
            .chain(self.backend.read(cx).pending_strategy_names(item.core))
            .collect();
        let name = unique_name(
            &taken,
            if desired.is_empty() {
                &source.row.name
            } else {
                desired
            },
        );
        let menu_lists = self.backend.read(cx).session.pending_blacklists(item.core);
        let menu_list = menu_lists
            .get(&Some(source.row.id))
            .map(|(_, list)| list.as_str());
        let mut fields = copy_target_fields(source, &item.changes, menu_list);
        set_field(&mut fields, STRATEGY_NAME_FIELD, &name);
        set_field(
            &mut fields,
            LAST_EDIT_DATE_FIELD,
            &edit_date_now(
                moon_core::util::now_unix_ms_i64(),
                item.data.time_offset.offset_secs,
            ),
        );
        let core = item.core;
        let spec = moon_strategy_ops::plan::NewStrategySpec {
            kind_ordinal: source.row.kind_ordinal,
            folder_path: String::new(),
            fields,
            insert_after: Some((core, source.row.id)),
        };
        if let Err(error) = self.backend.read(cx).submit_creations(
            cx.entity_id(),
            core,
            vec![spec],
            true,
            None,
            Vec::new(),
        ) {
            let err = format!("{}: {error:#}", item.label);
            self.set_write_error(t!("analytics.copy_failed", err = err).to_string(), cx);
        }
    }

    /// A same-name strategy or a queued command is no proof that a copy was saved.
    pub(in crate::analytics) fn drain_strategy_copies(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut notes = Vec::new();
        let copies = self
            .backend
            .read(cx)
            .take_creations(cx.entity_id(), &mut notes);
        for note in notes {
            window.push_notification(note.notification(), cx);
        }
        for (copy, echoes) in copies {
            let [moon_core::feed::CreatedStrategy::Confirmed(id)] = echoes.as_slice() else {
                continue;
            };
            let core = copy.dst;
            let core_name = self.core_names.resolve(core, &core.to_string()).to_string();
            let note = t!(
                "analytics.copy_created_root",
                name = copy.names[0].as_str(),
                core = core_name
            )
            .to_string();
            if copy.select {
                crate::strategies::reveal_created(&self.backend, core, *id, copy.group, cx);
            }
            window.push_notification(MoonNotification::success(note), cx);
        }
    }

    /// The feed syncs a complete set, so edits for the same core travel together.
    fn send_bulk_changes(&mut self, dlg: &SaveDialog, cx: &mut Context<Self>) {
        self.drain_strategy_edit_watch(None, cx);
        let checked = match self.checked_targets(dlg, cx) {
            Ok(checked) => checked,
            Err(error) => return self.set_write_error(error, cx),
        };
        let mut by_core = HashMap::new();
        for item in checked {
            if item.changes.is_empty() {
                continue;
            }
            let sid = item.source.row.id;
            let watch = StrategyEditWatch {
                cursor: item.data.strategy_edit_cursor(sid),
                target: item.label,
                submitted: std::time::Instant::now(),
            };
            let (edits, watches) = by_core
                .entry(item.core)
                .or_insert_with(|| (Vec::new(), Vec::new()));
            edits.push((sid, item.changes));
            watches.push(((item.core, sid), watch));
        }
        let mut sent = false;
        let mut failed = Vec::new();
        let b = self.backend.read(cx);
        for (core, (edits, watches)) in by_core {
            match b.session.edit_strategies(core, edits) {
                Ok(()) => {
                    sent = true;
                    self.strategy_edit_watch.extend(watches);
                }
                Err(error) => {
                    let labels: Vec<_> =
                        watches.into_iter().map(|(_, watch)| watch.target).collect();
                    failed.push(format!("{}: {error:#}", target_preview(&labels)));
                }
            }
        }
        if !sent {
            return self.set_write_error(
                t!("analytics.write_failed", err = failed.join("; ")).to_string(),
                cx,
            );
        }
        if !failed.is_empty() {
            self.set_write_error(
                t!("analytics.write_partial", err = failed.join("; ")).to_string(),
                cx,
            );
        }
        self.tuner.staged_ignore.clear();
        self.reload_active_tuner(cx);
        cx.notify();
    }
    /// Also drain before reusing a target, in case the observer has yet to run.
    pub(in crate::analytics) fn drain_strategy_edit_watch(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.strategy_edit_watch.is_empty() {
            return;
        }
        let store = self.backend.read(cx).session.store();
        let mut confirmed = 0usize;
        let mut adjusted = Vec::new();
        let mut superseded = Vec::new();
        let mut timed_out = Vec::new();
        let mut interrupted = Vec::new();
        self.strategy_edit_watch.retain(|&(core, _), watch| {
            let issue = match store
                .core(core)
                .map(|data| data.resolve_strategy_edit(watch.cursor))
            {
                Some(StrategyEditOutcome::Resolved(note)) => match note.result {
                    StrategyEditResult::Confirmed => {
                        confirmed += 1;
                        return false;
                    }
                    StrategyEditResult::Adjusted => &mut adjusted,
                    StrategyEditResult::Superseded => &mut superseded,
                },
                Some(StrategyEditOutcome::Pending)
                    if watch.submitted.elapsed() < STRATEGY_EDIT_WATCH_TIMEOUT =>
                {
                    return true;
                }
                Some(StrategyEditOutcome::Pending | StrategyEditOutcome::TimedOut) => {
                    &mut timed_out
                }
                Some(StrategyEditOutcome::Interrupted) | None => &mut interrupted,
            };
            issue.push(std::mem::take(&mut watch.target));
            false
        });
        let mut issues = Vec::new();
        for (targets, key) in [
            (adjusted, "analytics.edit_adjusted"),
            (superseded, "analytics.edit_superseded"),
            (timed_out, "analytics.edit_timeout"),
            (interrupted, "strat.edit_timeout"),
        ] {
            if !targets.is_empty() {
                issues.push(format!(
                    "{}: {}",
                    target_preview(&targets),
                    t!(key, n = targets.len())
                ));
            }
        }
        let clean = issues.is_empty();
        if !clean {
            self.set_write_error(issues.join(" · "), cx);
        } else if confirmed == 0 {
            return;
        }
        if let Some(window) = window {
            if clean {
                let msg = t!("analytics.edit_confirmed", n = confirmed).to_string();
                window.push_notification(MoonNotification::success(msg), cx);
            }
            self.reload_active_tuner(cx);
            cx.notify();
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
        let anchor_name = self.target_label(dlg.targets.first()?);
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
            let names: Vec<String> = dlg.targets.iter().map(|t| self.target_label(t)).collect();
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
        for (index, group) in groups.into_iter().enumerate() {
            if group.name.is_some() {
                list = list.child(
                    div()
                        .w_full()
                        .px(design::ui_px(cx, 10.0))
                        .py(design::ui_px(cx, 5.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.target_label(&dlg.targets[index])),
                );
            }
            for (i, (k, v)) in group.changes.iter().enumerate() {
                // Single: "now → next" (current muted, new amber). Bulk: the "now" differs per
                // target, so show only the value written to all of them (no misleading anchor "now").
                // An EMPTY value is a real edit — "erase this field" — and it used to render as a
                // blank cell, which reads as "nothing happens here". A coin list wiped by an
                // accidental untick-all went out looking like a no-op.
                let blank = |s: &str| s.trim().is_empty();
                let note = dlg.coins.is_some().then(|| v.clone());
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
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_save_dialog(cx);
                                        }))
                                        .render(),
                                ),
                        ),
                ),
        )
    }
}
