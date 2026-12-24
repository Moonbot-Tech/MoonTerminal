//! The chart of a stack the pointer last rested on, which the Exchange books panel shows.

use gpui::{App, EntityId};
use moon_core::session::CoreId;

use super::AddChartStack;

impl AddChartStack {
    /// Remember a rest on one of this stack's charts.
    ///
    /// Returns:
    ///     Whether the remembered chart changed. A chart of another stack changes nothing.
    pub(in crate::chart_tabs) fn rest_on(&mut self, chart: EntityId) -> bool {
        let Some(entry) = self
            .charts
            .iter()
            .find(|entry| !entry.vacated && entry.panel.entity_id() == chart)
        else {
            return false;
        };
        let rested = Some((entry.core, entry.market.clone()));
        let changed = self.rested != rested;
        self.rested = rested;
        changed
    }

    /// The coin for the Exchange books panel: the rested chart while it is open, else the first
    /// one. A closed chart is forgotten, so opening it again does not take the panel back.
    pub(in crate::chart_tabs) fn books_coin(&mut self, cx: &App) -> Option<(CoreId, String)> {
        let coins = self.coins(cx);
        self.rested.take_if(|rested| !coins.contains(rested));
        self.rested.clone().or_else(|| coins.into_iter().next())
    }
}
