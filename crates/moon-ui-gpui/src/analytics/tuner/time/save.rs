//! The "By time" axis' write actions: Save and Make-a-copy over the schedule fields.
//! Both feed the SHARED confirmation dialog (`open_change_dialog` / `open_copy_with`);
//! only the change-set assembly — which fields, from `TimeTunerState` — is the axis' own.

use gpui::{Context, Window};

use super::super::super::AnalyticsView;
use super::super::shared::SaveDialog;

impl AnalyticsView {
    /// Share the live schedule, ignore flags and wake warnings between Save and Copy.
    fn time_dialog(&mut self, copy: bool, cx: &Context<Self>) -> Option<SaveDialog> {
        let targets = self.selected_targets();
        let bulk = targets.len() > 1;
        let source = self.live_fields(cx)?;
        let card = moon_core::db::tuner::StratFilters::from_live(source);
        self.time_tuner
            .apply_current_read(Some(Self::live_schedule(source)), false);
        let mut changes = if bulk {
            self.time_tuner.changes_forced()
        } else {
            self.time_tuner.changes()
        };
        if copy {
            changes.push(self.analyzer_comment(&card.comment));
        } else if changes.is_empty() {
            return None;
        }
        let warns = super::super::filter::wake::warnings(&card, &changes, bulk);
        Some(SaveDialog {
            targets,
            changes,
            warns,
            ..Default::default()
        })
    }

    pub(in crate::analytics::tuner) fn time_open_save_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.axis_write_ready(super::super::shared::TunerKind::Time, cx) {
            return;
        }
        if let Some(dlg) = self.time_dialog(false, cx) {
            self.open_change_dialog(dlg, cx);
        }
    }

    pub(in crate::analytics::tuner) fn time_open_copy_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.axis_write_ready(super::super::shared::TunerKind::Time, cx) {
            return;
        }
        if let Some(dlg) = self.time_dialog(true, cx) {
            self.open_copy_with(dlg, window, cx);
        }
    }
}

impl super::state::TimeTunerState {
    /// An empty grid row leaves that target's old window in force if the checks are enabled.
    pub(in crate::analytics::tuner) fn retained_windows(
        &self,
        source: moon_core::feed::StrategySource<'_>,
        changes: &[(String, String)],
    ) -> Vec<String> {
        for gate in ["IgnoreTime", "IgnoreFilters"] {
            let value = changes
                .iter()
                .find(|(name, _)| name == gate)
                .map(|(_, value)| value.as_str())
                .or_else(|| source.text(gate));
            if value.and_then(moon_core::feed::strategy_deps::as_bool) == Some(true) {
                return Vec::new();
            }
        }
        ["WorkingWeekTime", "WorkingTime"]
            .into_iter()
            .enumerate()
            .filter(|(i, _)| self.field_value(0, *i).is_empty())
            .filter_map(|(_, key)| {
                let value = source.text(key)?.trim();
                (!value.is_empty()).then(|| format!("{key}={value}"))
            })
            .collect()
    }
}
