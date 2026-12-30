//! Which order books the active chart tab draws, published for the Exchange books panel.

use gpui::{App, Context};
use moon_core::session::CoreId;

use super::ChartTabs;

impl ChartTabs {
    /// Only an awake chart contributes depth. The scene also excludes strips covered in its
    /// own layout before asking an unchanged dock strip for its drawn books.
    pub(crate) fn drawn_books(&self, cx: &App) -> Vec<(CoreId, String)> {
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

    /// Publish the books of a visible live tab. A covered tab contributes an empty list.
    pub(super) fn sync_chart_books(&self, cx: &mut Context<Self>) {
        if self.preview {
            return;
        }
        let books = self.drawn_books(cx);
        self.backend.update(cx, |b, _| {
            b.publish_host_books(&self.group, &self.host, books)
        });
    }
}
