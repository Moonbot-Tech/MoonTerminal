//! Which visible chart the pointer last chose, independent of trading-key routing.

use gpui::{App, Context, EntityId, WeakEntity, WindowId};
use moon_core::session::CoreId;

use super::ChartTabs;
use crate::Backend;
use crate::panels::ChartPanel;

/// A retained or detached button needs the new target even when no chart follows the mark.
pub(crate) struct ActiveChartChanged(pub(crate) WindowId);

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
}

impl ChartTabs {
    /// Only the open strip tab contributes, including every shown pane of a tiled Main.
    pub(super) fn visible_panes(&self, cx: &App) -> Vec<ActiveChart> {
        if !self.host_visible || !self.includes_tab(&self.active) {
            return Vec::new();
        }
        let chart = |panel: &gpui::Entity<ChartPanel>| {
            if !panel.read(cx).accepts_pointer_rest() {
                return None;
            }
            Some(ActiveChart {
                host: self.host.clone(),
                pane: panel.downgrade(),
                market: panel.read(cx).active_target()?,
            })
        };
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
        let Some(pane) = self
            .visible_panes(cx)
            .into_iter()
            .find(|p| p.pane.entity_id() == id)
        else {
            return;
        };
        let changed = self.backend.update(cx, |b, bcx| {
            let Some(hosts) = b.preset_charts.get_mut(&self.group) else {
                return false;
            };
            if hosts.rested.as_ref().is_some_and(|last| last.same(&pane)) {
                return false;
            }
            hosts.rested = Some(pane);
            // Only a symbolic follower has chart data to update. A Backend notification
            // would also wake every pane's axis and orders observers on a mere rest.
            if hosts.live().any(|(_, state)| state.shared) {
                bcx.notify();
            } else {
                bcx.emit(ActiveChartChanged(self.window_handle.window_id()));
            }
            true
        });
        if changed {
            let handle = self.window_handle;
            let backend = self.backend.clone();
            cx.defer(move |app| {
                let b = backend.read(app);
                let window = handle.window_id();
                if marked(b, window, id)
                    && active_chart(b, window, app).is_some_and(|p| p.pane.entity_id() == id)
                {
                    let _ = handle.update(app, |_, window, _| window.refresh());
                }
            });
        }
    }
}

/// Call deferred or from a Backend observer only. Reading the host, stack or pane from its own
/// update or render would re-enter a GPUI entity lease.
pub(crate) fn active_chart(b: &Backend, window: WindowId, cx: &App) -> Option<ActiveChart> {
    let (group, _) = b
        .group_windows
        .iter()
        .find(|(_, h)| h.window_id() == window)?;
    let hosts = b.preset_charts.get(group)?;
    let mut visible = hosts
        .live()
        .filter_map(|(_, s)| s.view.as_ref()?.upgrade())
        .flat_map(|host| host.read(cx).visible_panes(cx));
    let active = if let Some(last) = &hosts.rested {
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

/// Only editor or multi-strip windows use the accent. Paint from the published snapshot.
pub(crate) fn marked(b: &Backend, window: WindowId, id: EntityId) -> bool {
    b.group_windows
        .iter()
        .find(|(_, h)| h.window_id() == window)
        .and_then(|(group, _)| Some((group, b.preset_charts.get(group)?)))
        .is_some_and(|(group, hosts)| {
            (hosts.live().nth(1).is_some() || b.single_editor_strip(group).is_some())
                && hosts.visible_panes().nth(1).is_some()
                && hosts.active().is_some_and(|p| p.pane.entity_id() == id)
        })
}
