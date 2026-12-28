//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl OrdersPanel {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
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
                base: "orders-table",
                detached,
                keys: &OrdCol::ALL.map(OrdCol::key),
                dock_order: Some(&self.dock_order),
            },
            cx,
        );
        if !self.block.owns_display() {
            self.adopt_broadcast_core_filter(cx);
        }

        self.view.columns = self.dock_columns;
        use moon_core::config::presets::sections::blocks::TableKind;
        self.view.kind = match self.block.table(backend.read(cx)).and_then(|t| t.real) {
            Some(TableKind::Real) => OrderKind::Real,
            Some(TableKind::Emu) => OrderKind::Emu,
            Some(TableKind::All) => OrderKind::All,
            None => self.dock_kind,
        };
        self.apply_ctx_columns(cx);
        self.apply_ctx_sort(cx);
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}
