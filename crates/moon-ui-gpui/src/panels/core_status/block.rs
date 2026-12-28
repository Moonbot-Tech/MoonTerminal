//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl CoreStatusView {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        self.block
            .observe_table(&self.backend, cx, |panel| &panel.block, Self::set_block);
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
        let b = backend.read(cx);
        self.widths_id = self.block.table_id("core-status-table", self.detached);
        let order = self.block.order(b, table::order_keys()).unwrap_or_else(|| {
            crate::persistence::table_persist::restored_order(
                b,
                &self.widths_id,
                table::order_keys(),
            )
        });
        self.order_seen
            .insert(self.widths_id.clone(), order.clone());
        self.table_state.update(cx, |s, _| s.column_order = order);
        self.rebuild_cache(cx);
        cx.notify();
    }
}
