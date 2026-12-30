//! Restore the table when a preset replaces this instance's settings.

use super::*;

crate::panels::common::table_scope::table_kind_conversions!(ReportKind);

impl ReportPanel {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        self.block.observe_table(
            &self.backend,
            cx,
            |panel| &panel.block,
            |panel, block, cx| {
                if !panel.standalone && !panel.scoped {
                    panel.set_block(block, cx);
                }
            },
        );
    }

    /// Keep the machine's width and sort keys separate from portable display choices.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        // Leaving an owned display can also change the scope before the picker is restored.
        let was_owned = self.block.owns_display();
        self.block = crate::persistence::table_persist::TableBinding::new(block, backend.read(cx));
        if was_owned && !self.block.owns_display() {
            self.data = LoadState::default();
            self.selection.clear();
            self.last_strategy_scope = None;
        }
        self.load_block_order(cx);
        if !self.block.owns_display() {
            self.adopt_broadcast_core_filter(cx);
        }
        self.autopilot = false;
        self.show_comment = self
            .block_comment(backend.read(cx))
            .unwrap_or(self.legacy_comment);
        // An omitted field inherits the host, never the previously displayed preset.
        self.visible.clone_from(&self.legacy_visible);
        self.side = SideFilter::All;
        self.kind = ReportKind::Real;
        self.deleted_only = false;
        self.show_open = true;
        self.period_basis = db::PeriodBasis::CloseDate;
        self.period = if self.uses_typed_period() {
            Period::All
        } else {
            Period::Today
        };
        self.enabled_strategies_only = false;
        self.overview_cores.clear();
        self.strategy_name_mask.clear();
        self.strategy_name_mask_input
            .update(cx, |input, cx| input.sync_value(String::new(), cx));
        self.apply_ctx_columns(cx);
        self.restore_persisted_filters(cx);
        self.sync_open_positions(cx);
        self.request_requery(cx);
        cx.notify();
    }
}

impl ReportPanel {
    /// A local comment choice outranks late metadata from the shared preference store.
    pub(super) fn block_comment(&self, b: &Backend) -> Option<bool> {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        match self.block.entry(b)?.settings.as_ref()? {
            BlockSettings::Report(report) => report.show_comment,
            _ => None,
        }
    }

    /// Apply partial entry filters over the legacy context, preserving unmentioned fields.
    pub(super) fn block_filters(
        &self,
        b: &Backend,
        id: &str,
    ) -> Option<moon_core::config::ReportFilterPrefs> {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        let report = match self.block.entry(b).and_then(|e| e.settings.as_ref()) {
            Some(BlockSettings::Report(report)) => Some(report),
            _ => None,
        };
        Self::effective_filters(b, id, report)
    }

    /// A draft has its own entry but inherits the same dock toolbar as a live Report.
    pub(crate) fn editor_preferences(
        b: &Backend,
        report: Option<&moon_core::config::presets::sections::blocks::ReportBlock>,
    ) -> Option<moon_core::config::ReportFilterPrefs> {
        Self::effective_filters(b, &filters_ctx_id(false), report)
    }

    /// Merge a local override field by field, including the inactive period bucket.
    fn effective_filters(
        b: &Backend,
        id: &str,
        report: Option<&moon_core::config::presets::sections::blocks::ReportBlock>,
    ) -> Option<moon_core::config::ReportFilterPrefs> {
        let fallback = crate::persistence::table_persist::report_filters(b, id);
        let Some(report) = report else {
            return fallback.cloned();
        };
        let mut prefs = report.filters.clone().unwrap_or_default();
        if let Some(real) = report.table.real {
            prefs.kind = Some(ReportKind::from(real).id().into());
        }
        if let Some(old) = fallback {
            prefs.kind = prefs.kind.or_else(|| old.kind.clone());
            prefs.side = prefs.side.or_else(|| old.side.clone());
            prefs.show_open = prefs.show_open.or(old.show_open);
            prefs.deleted_only = prefs.deleted_only.or(old.deleted_only);
            prefs.period_basis = prefs.period_basis.or_else(|| old.period_basis.clone());
            prefs.period = prefs.period.or_else(|| old.period.clone());
            prefs.period_overview = prefs
                .period_overview
                .or_else(|| old.period_overview.clone());
            prefs.enabled_strategies_only = prefs
                .enabled_strategies_only
                .or(old.enabled_strategies_only);
            prefs.strategy_name_mask = prefs
                .strategy_name_mask
                .or_else(|| old.strategy_name_mask.clone());
            prefs.overview_cores = prefs.overview_cores.or_else(|| old.overview_cores.clone());
        }
        Some(prefs)
    }

    /// Keep a Report's toolbar out of both the shared layout and the AUTO lifecycle switch.
    pub(super) fn save_block_filters(
        &self,
        prefs: moon_core::config::ReportFilterPrefs,
        cx: &mut App,
    ) {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        self.block
            .edit_settings(&self.backend, Some(&self.sel_cores), cx, |settings| {
                if let BlockSettings::Report(report) = settings {
                    report.table.real = Some(self.kind.into());
                    report.filters = Some(prefs);
                }
            });
    }

    /// Restore the complete column catalogue until the database supplies this host's schema.
    pub(super) fn load_block_order(&mut self, cx: &mut Context<Self>) {
        use crate::persistence::table_persist as tables;
        let dock: Vec<SharedString> =
            tables::report_order(&self.backend.read(cx).layout, &self.group)
                .into_iter()
                .map(Into::into)
                .collect();
        (self.widths_id, _) = self.block.restore_table(
            &self.backend,
            &self.table_state,
            Some(&mut self.sel_cores),
            tables::TableSource {
                base: "report-table-v2",
                detached: self.detached,
                keys: db::DISPLAY_COLUMNS,
                dock_order: Some(&dock),
            },
            cx,
        );
        let sort = tables::saved_sort(self.backend.read(cx), &self.widths_id)
            .filter(|s| db::DISPLAY_COLUMNS.contains(&s.column.as_str()));
        if let Some(sort) = sort {
            self.sort_key = sort.column;
            self.sort_desc = !sort.ascending;
            self.preference_revisions.sort = self.preference_revisions.sort.wrapping_add(1);
        }
        self.table_state.update(cx, |state, _| {
            widths::complete_widths(&mut state.column_widths, &self.cols);
            state.set_sort(self.sort_key.clone(), !self.sort_desc);
        });
        self.reconcile_column_order(cx);
        self.col_order_cache
            .clone_from(&self.table_state.read(cx).column_order);
    }
}
