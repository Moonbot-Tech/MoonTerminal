//! Restore the table when a preset replaces this instance's settings.

use super::*;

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
        let b = backend.read(cx);
        self.block = block;
        if self.block.entry(b).is_some() {
            self.block.restore_selection(b, &mut self.sel_cores);
        } else {
            self.sel_cores.clear();
            self.adopt_broadcast_core_filter(cx);
        }
        self.widths_id = self.block.table_id("report-table-v2", self.detached);
        self.autopilot = false;
        // An omitted field inherits the host, never the previously displayed preset.
        self.visible.clone_from(&self.legacy_visible);
        self.side = SideFilter::All;
        self.kind = ReportKind::Real;
        self.deleted_only = false;
        self.show_open = true;
        self.period_basis = db::PeriodBasis::CloseDate;
        self.period = Period::Today;
        self.enabled_strategies_only = false;
        self.overview_cores.clear();
        self.strategy_name_mask.clear();
        self.strategy_name_mask_input
            .update(cx, |input, cx| input.sync_value(String::new(), cx));
        self.apply_ctx_columns(cx);
        self.load_block_order(cx);
        self.restore_persisted_filters(cx);
        self.sync_open_positions(cx);
        self.request_requery(cx);
        cx.notify();
    }
}

impl ReportPanel {
    /// Apply partial entry filters over the legacy context, preserving unmentioned fields.
    pub(super) fn block_filters(
        &self,
        b: &Backend,
        id: &str,
    ) -> Option<moon_core::config::ReportFilterPrefs> {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        let fallback = crate::persistence::table_persist::report_filters(b, id);
        let Some(BlockSettings::Report(report)) =
            self.block.entry(b).and_then(|e| e.settings.as_ref())
        else {
            return fallback.cloned();
        };
        let mut prefs = report.filters.clone().unwrap_or_default();
        if let Some(real) = report.table.real {
            prefs.kind = Some(if real { "real" } else { "emu" }.into());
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
        use moon_core::config::presets::sections::blocks::{
            BlockSettings, CoreRef, ReportBlock, TableBlock,
        };
        self.backend.update(cx, |b, cx| {
            b.edit_block(
                &self.group,
                &self.block.name,
                |entry| {
                    let settings = entry.settings.get_or_insert_with(|| {
                        BlockSettings::Report(ReportBlock {
                            table: TableBlock {
                                cores: CoreRef::All,
                                columns: None,
                                filter_row: None,
                                real: None,
                            },
                            filters: None,
                        })
                    });
                    if let BlockSettings::Report(report) = settings {
                        report.table.real = self.kind.to_filter().map(|emu| !emu);
                        report.filters = Some(prefs);
                    }
                },
                cx,
            );
        });
    }

    /// Restore the complete column catalogue until the database supplies this host's schema.
    pub(super) fn load_block_order(&mut self, cx: &mut Context<Self>) {
        use crate::persistence::table_persist as tables;
        let b = self.backend.read(cx);
        let order = self.block.order(b, db::DISPLAY_COLUMNS).unwrap_or_else(|| {
            if self.detached {
                tables::restored_order(b, &self.widths_id, db::DISPLAY_COLUMNS)
            } else {
                tables::report_order(&b.layout, &self.group)
                    .into_iter()
                    .map(Into::into)
                    .collect()
            }
        });
        let mut widths = tables::saved(b, &self.widths_id);
        widths::complete_widths(&mut widths, &self.cols);
        let sort = tables::saved_sort(b, &self.widths_id)
            .filter(|s| db::DISPLAY_COLUMNS.contains(&s.column.as_str()));
        self.col_order_cache = order.clone();
        if let Some(sort) = sort {
            self.sort_key = sort.column;
            self.sort_desc = !sort.ascending;
            self.preference_revisions.sort = self.preference_revisions.sort.wrapping_add(1);
        }
        self.table_state.update(cx, |state, _| {
            state.column_order = order;
            state.column_widths = widths;
            state.set_sort(self.sort_key.clone(), !self.sort_desc);
        });
        self.reconcile_column_order(cx);
    }
}
