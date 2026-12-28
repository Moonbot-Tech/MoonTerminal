//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl AssetsView {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        crate::persistence::table_persist::TableBinding::observe_visibility(
            &self.backend,
            cx,
            |p| (&p.block, &p.widths_id),
            Self::follow_columns,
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
                base: "assets-table",
                detached,
                keys: &AssetCol::ALL.map(AssetCol::key),
                dock_order: None,
            },
            cx,
        );
        if !self.block.owns_display() {
            self.adopt_broadcast_core_filter(cx);
        }

        self.roster_widths_id = self.block.table_id("assets-roster", detached);
        let roster =
            crate::persistence::table_persist::saved(backend.read(cx), &self.roster_widths_id);
        self.roster_widths
            .update(cx, |s, _| s.column_widths = roster);
        self.hidden_cols.clear();
        self.apply_ctx_columns(cx);
        self.apply_ctx_sort(cx);
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}
