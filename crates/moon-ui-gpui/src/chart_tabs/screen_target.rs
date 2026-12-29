//! The market the tab on screen lends to the trading keys and to the panels that follow the chart.

use gpui::{App, Context, WindowId};
use moon_core::session::CoreId;

use super::{AddChartStack, ChartTabs};
use crate::hotkeys::WindowTarget;
use crate::panels::ChartRested;

impl super::hosts::ChartHosts {
    /// Resolve an order-line press by pane identity even when two strips show the same coin.
    pub(crate) fn report_copy(&self, pane: gpui::EntityId) -> Option<usize> {
        let host = &self
            .visible_panes()
            .find(|p| p.pane.entity_id() == pane)?
            .host;
        self.ordinal(host)
    }

    /// The dock publishes chart names in traversal order, excluding parked strips.
    fn ordinal(&self, host: &str) -> Option<usize> {
        if self.order.len() < 2 {
            return None;
        }
        self.order
            .iter()
            .position(|name| name == host)
            .map(|i| i + 1)
    }

    /// A menu identifies its own strip. Otherwise use the visible pointer selection,
    /// retaining the existing Main/comparison rule for a single strip.
    pub(crate) fn report_target(
        &self,
        backend: &crate::Backend,
        window: WindowId,
        pressed: Option<usize>,
        cx: &App,
    ) -> Option<((CoreId, String), Option<usize>)> {
        if let Some(n) = pressed {
            let name = self.order.get(n.checked_sub(1)?)?;
            let market = self.named(name)?.read(cx).report_market(cx)?;
            return Some((market, Some(n)));
        }
        if self.live().nth(1).is_some() {
            let active = super::active::active_chart(backend, window, cx)?;
            return Some((active.market, self.ordinal(&active.host)));
        }
        let (name, _) = self.live().next()?;
        Some((
            self.named(name)?.read(cx).report_market(cx)?,
            self.ordinal(name),
        ))
    }
}

/// The one chart a stack's trading keys may address with the pointer on no chart: the locked
/// comparison anchor, or the only market. One rule for a tab of the strip and a detached window.
pub(super) fn stack_target(stack: &AddChartStack, cx: &App) -> WindowTarget {
    if let Some(anchor) = stack.compare_anchor() {
        return WindowTarget::Market(anchor);
    }
    let mut coins = stack.coins(cx);
    match coins.len() {
        0 => WindowTarget::NoChart,
        1 => coins.pop().into(),
        _ => WindowTarget::SeveralCharts,
    }
}

impl ChartTabs {
    /// Only consult the active stack while the dock actually shows the chart host.
    fn report_market(&self, cx: &App) -> Option<(CoreId, String)> {
        self.host_visible
            .then(|| self.screen_target(cx).market())
            .flatten()
    }

    /// Resolve the target of the tab on screen. Main covered by another tab never supplies one.
    ///
    /// Args:
    ///     cx: Application context used to read child stack state.
    ///
    /// Returns:
    ///     Main's active chart while Main is on screen, else [`stack_target`] of the active tab.
    pub(super) fn screen_target(&self, cx: &App) -> WindowTarget {
        if !self.includes_tab(&self.active) {
            return WindowTarget::NoChart;
        }
        match self.active_stack() {
            Some(stack) => stack_target(stack.read(cx), cx),
            None => self.main.read(cx).active_target(cx).into(),
        }
    }

    /// Whether the header's core follows the tab on screen, as it does Main's active chart and a
    /// comparison anchor. An ordinary tab, which detects fill on their own, leaves it alone.
    pub(super) fn leads_header(&self, cx: &App) -> bool {
        self.active_stack()
            .is_none_or(|stack| stack.read(cx).compare_anchor().is_some())
    }

    /// The coin an ordinary tab shows in the Exchange books panel.
    pub(super) fn books_coin(&self, cx: &mut Context<Self>) -> Option<(CoreId, String)> {
        let stack = self.active_stack()?;
        stack.update(cx, |stack, cx| stack.books_coin(cx))
    }

    /// The pointer came to rest on a chart. Only a chart of the tab on screen moves the books.
    pub(super) fn on_chart_rested(&mut self, rested: &ChartRested, cx: &mut Context<Self>) {
        self.remember_rest(rested.0, cx);
        let Some(stack) = self.active_stack() else {
            return;
        };
        if stack.update(cx, |stack, _| stack.rest_on(rested.0)) {
            self.sync_main_chart_target(cx);
        }
    }
}
