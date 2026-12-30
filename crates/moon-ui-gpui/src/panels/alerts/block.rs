//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl AlertsPanel {
    /// The dock owns figure order and the visible set before the first layout preference.
    pub(crate) fn editor_dock_columns(
        info: Option<&PanelInfo>,
    ) -> moon_core::config::presets::sections::columns::TableColumns {
        let view = info.map(view_from_info).unwrap_or_default();
        moon_core::config::presets::sections::columns::TableColumns {
            visible: view
                .visible_columns()
                .iter()
                .map(|col| col.key().into())
                .collect(),
            order: info
                .map(column_order_from_info)
                .unwrap_or_default()
                .into_iter()
                .map(|key| key.to_string())
                .collect(),
        }
    }

    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        crate::persistence::table_persist::TableBinding::observe_visibility(
            &self.backend,
            cx,
            |p| (&p.block, &p.widths_id),
            |p, cx| p.apply_ctx_columns(cx),
        );
        self.block
            .observe_table(&self.backend, cx, |panel| &panel.block, Self::set_block);
    }

    /// Keep the machine's width and sort keys separate from portable display choices.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.block = crate::persistence::table_persist::TableBinding::new(block, backend.read(cx));
        let detached = self.widths_id.ends_with(":win");

        (self.widths_id, self.col_order_cache) = self.block.restore_table(
            &backend,
            &self.table_state,
            Some(&mut self.sel_cores),
            crate::persistence::table_persist::TableSource {
                base: "alerts-table",
                detached,
                keys: &AlCol::ALL.map(AlCol::key),
                dock_order: Some(&self.dock_order),
            },
            cx,
        );
        if !self.block.owns_display() {
            self.adopt_broadcast_core_filter(cx);
        }
        self.table_state.update(cx, |s, _| {
            s.column_widths = floored_widths(std::mem::take(&mut s.column_widths));
        });
        self.view.columns = self.dock_columns;
        self.apply_ctx_columns(cx);
        if self.block.entry(backend.read(cx)).is_some()
            && let Some(sort) =
                crate::persistence::table_persist::saved_sort(backend.read(cx), &self.widths_id)
            && let Some(column) = AlCol::from_key(&sort.column).filter(|column| column.sortable())
        {
            self.view.sort = column;
            self.view.sort_asc = sort.ascending;
        }
        self.reload(cx);
        self.sync_table_sort(cx);
        cx.notify();
    }
}
