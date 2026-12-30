//! Which visible chart the pointer last chose, independent of trading-key routing.

use gpui::{AnyWindowHandle, App, Context, Entity, EntityId, WeakEntity, WindowId};
use moon_core::session::CoreId;

use super::{AddChartStack, ChartTabs};
use crate::{Backend, panels::ChartPanel, shell::editor::gate};

mod button;
pub(crate) use button::marked;

/// Address the group even after the originating window has been unregistered.
pub(crate) struct ActiveChartChanged(pub(crate) String);

impl gpui::EventEmitter<ActiveChartChanged> for Backend {}

/// The pane and the market seen at the same instant.
#[derive(Clone)]
pub(crate) struct ActiveChart {
    pub host: String,
    pub pane: WeakEntity<ChartPanel>,
    pub market: (CoreId, String),
}

impl ActiveChart {
    /// A recycled pane or another tab displaying the same coin must not match.
    pub(super) fn same(&self, other: &Self) -> bool {
        self.host == other.host
            && self.pane.entity_id() == other.pane.entity_id()
            && self.market == other.market
    }

    /// One visibility rule for strips and independent stacks, including virtualized rows.
    fn read(host: &str, panel: &Entity<ChartPanel>, cx: &App) -> Option<Self> {
        let chart = panel.read(cx);
        if !chart.accepts_pointer_rest() {
            return None;
        }
        Some(Self {
            host: host.to_owned(),
            pane: panel.downgrade(),
            market: chart.active_target()?,
        })
    }
}

impl AddChartStack {
    /// An independent stack keeps its originating host but owns its native coordinate space.
    pub(super) fn visible_panes(&self, cx: &App) -> Vec<ActiveChart> {
        self.chart_panels()
            .filter_map(|panel| ActiveChart::read(&self.origin_host, panel, cx))
            .collect()
    }
}

impl ChartTabs {
    /// Only the open strip tab contributes, including every shown pane of a tiled Main.
    pub(super) fn visible_panes(&self, cx: &App) -> Vec<ActiveChart> {
        if !self.host_visible || !self.includes_tab(&self.active) {
            return Vec::new();
        }
        let chart = |panel: &Entity<ChartPanel>| ActiveChart::read(&self.host, panel, cx);
        if let Some(stack) = self.active_stack() {
            stack.read(cx).chart_panels().filter_map(chart).collect()
        } else {
            self.main
                .read(cx)
                .shown_panels()
                .filter_map(chart)
                .collect()
        }
    }

    /// The backend event is broadcast, but only the owner of the actual pane records it.
    pub(super) fn remember_rest(&self, id: EntityId, cx: &mut Context<Self>) {
        if !self.host_visible || !self.docked(cx) {
            return;
        }
        if let Some(pane) = self
            .visible_panes(cx)
            .into_iter()
            .find(|p| p.pane.entity_id() == id)
        {
            self.backend.update(cx, |b, c| {
                b.note_chart_rest(&self.group, self.window_handle, pane, c);
            });
        }
    }
}

impl Backend {
    /// Returning to a different window can change the button even if its local rest stayed put.
    pub(super) fn note_chart_rest(
        &mut self,
        group: &str,
        window: AnyWindowHandle,
        pane: ActiveChart,
        cx: &mut Context<Self>,
    ) {
        let id = window.window_id();
        if gate::is_edited(self, window) {
            return;
        }
        let secondary = self.preset_windows.live.contains_key(&id)
            || self.preset_windows.charts.contains_key(&id);
        let Some(hosts) = self.preset_charts.get_mut(group) else {
            return;
        };
        let local_change = !hosts.rest_in(Some(id)).is_some_and(|last| last.same(&pane));
        if !local_change && hosts.rest_order.last() == Some(&id) {
            return;
        }
        hosts.rest_order.retain(|other| *other != id);
        hosts.rest_order.push(id);
        if secondary {
            hosts.secondary_rests.insert(id, pane);
        } else {
            hosts.rested = Some(pane);
        }
        // Only a symbolic follower has chart data to update. Other panes should sleep.
        if local_change && hosts.live_in(Some(id)).any(|(_, state)| state.shared) {
            cx.notify();
        }
        self.refresh_chart_mark(group, cx);
    }
}

/// Call deferred or from a Backend observer only. Reading the host, stack or pane from its own
/// update or render would re-enter a GPUI entity lease.
pub(crate) fn active_chart(b: &Backend, window: WindowId, cx: &App) -> Option<ActiveChart> {
    let group = b.terminal_group(window)?;
    let hosts = b.preset_charts.get(group)?;
    let mut visible = hosts
        .live_in(Some(window))
        .filter_map(|(_, s)| s.view.as_ref()?.upgrade())
        .flat_map(|host| host.read(cx).visible_panes(cx));
    let active = if let Some(last) = hosts.rest_in(Some(window)) {
        visible.find(|pane| pane.same(last))?
    } else {
        let single = visible.next()?;
        if visible.next().is_some() {
            return None;
        }
        single
    };
    b.core_belongs_to_group(group, active.market.0)
        .then_some(active)
}
