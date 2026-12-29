//! Restore the table when a preset replaces this instance's settings.

use super::*;

impl CoinsPanel {
    /// Retained dock views also need to follow edits applied after the dock was built.
    pub(super) fn observe_block(&self, cx: &mut Context<Self>) {
        table_persist::TableBinding::observe_visibility(
            &self.backend,
            cx,
            |p| (&p.block, &p.table_id),
            |p, cx| {
                let had_member_rows = facts::needs_member_rows(&p.visible);
                p.visible =
                    facts::visible_columns(p.block.visible(p.backend.read(cx), &p.table_id));
                p.reconcile_columns(had_member_rows, false, cx);
            },
        );
        self.block
            .observe_table(&self.backend, cx, |panel| &panel.block, Self::set_block);
    }

    /// Keep the machine's width and sort keys separate from portable display choices.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.block = crate::persistence::table_persist::TableBinding::new(block, backend.read(cx));
        let detached = self.table_id.ends_with(":win");
        let keys: Vec<_> = facts::columns().map(|c| c.0).collect();
        (self.table_id, self.col_order_cache) = self.block.restore_table(
            &backend,
            &self.table_state,
            None,
            crate::persistence::table_persist::TableSource {
                base: TABLE_ID,
                detached,
                keys: &keys,
                dock_order: None,
            },
            cx,
        );
        let b = backend.read(cx);
        self.visible = facts::visible_columns(self.block.visible(b, &self.table_id));
        self.sort = Sort::restore(table_persist::saved_sort(b, &self.table_id), &self.visible);
        self.table_state
            .update(cx, |s, _| s.set_sort(self.sort.key, !self.sort.desc));

        self.bump_revision(cx);
        cx.notify();
    }
}
