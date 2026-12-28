//! Which order books the active chart tab draws, published for the Exchange books panel.

use gpui::{App, Context};
use moon_core::session::CoreId;

use super::ChartTabs;

impl ChartTabs {
    /// Collect the drawn books of the active tab. Main also stands in for a missing stack, as it
    /// does on screen, and a Charts dock behind another tab shows nothing.
    fn drawn_books(&self, cx: &App) -> Vec<(CoreId, String)> {
        if !self.host_visible {
            return Vec::new();
        }
        match self.active_stack() {
            Some(stack) => stack
                .read(cx)
                .chart_panels()
                .filter_map(|panel| panel.read(cx).drawn_book())
                .collect(),
            None => self
                .main
                .read(cx)
                .shown_panels()
                .filter_map(|panel| panel.read(cx).drawn_book())
                .collect(),
        }
    }

    /// Publish the books after a chart, a tab or a book setting may have changed.
    pub(super) fn sync_chart_books(&self, cx: &mut Context<Self>) {
        let books = self.drawn_books(cx);
        self.backend.update(cx, |b, _| {
            b.publish_host_books(&self.group, &self.host, books)
        });
    }
}
