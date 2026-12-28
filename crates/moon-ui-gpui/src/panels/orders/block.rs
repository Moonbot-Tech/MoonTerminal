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
        let b = backend.read(cx);
        self.block = block;
        self.block_owned = self.block.entry(b).is_some();
        if self.block_owned {
            self.block.restore_selection(b, &mut self.sel_cores);
        } else {
            self.sel_cores.clear();
            self.adopt_broadcast_core_filter(cx);
        }
        let b = backend.read(cx);
        let detached = self.widths_id.ends_with(":win");
        self.widths_id = self.block.table_id("orders-table", detached);
        let keys = OrdCol::ALL.map(OrdCol::key);
        let order = self.block.order(b, &keys).unwrap_or_else(|| {
            if !detached {
                return self.dock_order.clone();
            }
            crate::persistence::table_persist::restored_order(b, &self.widths_id, &keys)
        });
        self.col_order_cache = order.clone();
        let widths = crate::persistence::table_persist::saved(b, &self.widths_id);
        self.table_state.update(cx, |s, _| {
            s.column_widths = widths;
            s.column_order = order;
        });
        self.view.columns = self.dock_columns;
        self.view.kind = match self.block.table(backend.read(cx)).and_then(|t| t.real) {
            Some(true) => OrderKind::Real,
            Some(false) => OrderKind::Emu,
            None => self.dock_kind,
        };
        self.apply_ctx_columns(cx);
        self.apply_ctx_sort(cx);
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}
