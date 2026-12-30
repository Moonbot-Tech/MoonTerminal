//! Read private allocation and handover state without exposing it to production callers.

use super::{ChartHosts, ChartTabs, Stack};
use serde_json::{Value, json};

/// Include the identity of each stack, even when it is on its way to a different host.
fn stacks(entries: &[Stack]) -> Vec<Value> {
    entries
        .iter()
        .map(|(num, bucket, stack)| {
            json!([
                num,
                format!("{bucket:?}"),
                format!("{:?}", stack.entity_id())
            ])
        })
        .collect()
}

impl ChartHosts {
    /// Cover state a harmless-looking new chart could claim before its first draw.
    pub(crate) fn allocation_snapshot(&self) -> Value {
        let waiting = self
            .waiting
            .iter()
            .map(|transfer| {
                json!([
                    transfer.from,
                    transfer.main,
                    stacks(&transfer.add),
                    stacks(&transfer.custom),
                    stacks(&transfer.detached),
                    transfer.cursors
                ])
            })
            .collect::<Vec<_>>();
        let mut sets = self
            .sets
            .iter()
            .map(|(key, view)| format!("{key:?} {:?}", view.entity_id()))
            .collect::<Vec<_>>();
        sets.sort();
        json!([
            self.next_custom,
            self.cursors,
            self.multiple_visible,
            waiting,
            sets
        ])
    }
}

impl ChartTabs {
    /// Exercise the live allocator while a comparison is only reachable by Redo.
    pub(crate) fn allocate_live_number(&self, cx: &mut gpui::Context<Self>) -> Option<u32> {
        self.issue_custom(cx)
    }
}
