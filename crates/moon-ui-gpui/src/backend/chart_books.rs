//! Order books drawn by the charts on screen in each group window.

use std::collections::HashMap;

use moon_core::session::CoreId;

use crate::Backend;

/// Written only by the group's `ChartTabs`, which alone knows the active tab and its book
/// settings. Detached chart windows never write here.
#[derive(Default)]
pub(crate) struct ChartBooks(HashMap<String, Vec<(CoreId, String)>>);

impl ChartBooks {
    /// Replace the whole set of one group, so a closed chart or a left tab needs no removal.
    pub(crate) fn publish(&mut self, group: &str, books: Vec<(CoreId, String)>) {
        if self.of(group) != books {
            self.0.insert(group.to_owned(), books);
        }
    }

    /// The core and market of every chart whose book this group window shows now.
    pub(crate) fn of(&self, group: &str) -> &[(CoreId, String)] {
        self.0.get(group).map_or(&[], Vec::as_slice)
    }
}

impl Backend {
    /// Replace this host's contribution without overwriting its siblings.
    pub(crate) fn publish_host_books(
        &mut self,
        group: &str,
        host: &str,
        books: Vec<(CoreId, String)>,
    ) {
        let Some(hosts) = self.preset_charts.get_mut(group) else {
            return;
        };
        let Some(state) = hosts.by_name.get_mut(host) else {
            return;
        };
        if state.books != books {
            state.books = books;
            let merged = hosts.merged(true);
            self.set_chart_books(group, merged);
        }
    }

    /// Publish the books beside the visible charts of one group window.
    pub(crate) fn set_chart_books(&mut self, group: &str, books: Vec<(CoreId, String)>) {
        self.chart_books.publish(group, books);
    }

    /// Read the books beside the visible charts of one group window.
    pub(crate) fn chart_books(&self, group: &str) -> &[(CoreId, String)] {
        self.chart_books.of(group)
    }
}
