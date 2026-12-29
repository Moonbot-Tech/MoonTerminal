//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl CoreStatusView {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        // Flat reads its hidden columns at render time and needs only the repaint.
        crate::persistence::table_persist::TableBinding::observe_visibility(
            &self.backend,
            cx,
            |p| (&p.block, &p.widths_id),
            |_, _| {},
        );
        self.block
            .observe_table(&self.backend, cx, |panel| &panel.block, Self::set_block);
    }

    /// Keep the machine's width and sort keys separate from portable display choices.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.block = crate::persistence::table_persist::TableBinding::new(block, backend.read(cx));
        let detached = self.detached;

        let (id, order) = self.block.restore_table(
            &backend,
            &self.table_state,
            Some(&mut self.sel_cores),
            crate::persistence::table_persist::TableSource {
                base: "core-status-table",
                detached,
                keys: table::order_keys(),
                dock_order: None,
            },
            cx,
        );
        if !self.block.owns_display() {
            self.adopt_broadcast_core_filter(cx);
        }
        self.widths_id = id;
        self.order_seen.insert(self.widths_id.clone(), order);
        self.rebuild_cache(cx);
        cx.notify();
    }
}
