//! Which visible chart the pointer last chose, independent of trading-key routing.

use gpui::{AnyWindowHandle, App, Context, Entity, EntityId, SharedString, WeakEntity, WindowId};
use moon_core::session::CoreId;

use super::{AddChartStack, ChartTabs};
use crate::chrome::controls::{ChartTarget, ControlHost};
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
    pub(crate) fn same(&self, other: &Self) -> bool {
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

#[cfg(test)]
thread_local! {
    /// Count full resolution passes separately from per-control facts and mounting.
    pub(super) static TARGET_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A detached Add can have exactly the same origin name as the docked Main.
/// Keep the concrete controller until the caller has built a weak trigger.
#[derive(Clone)]
pub(crate) enum Strip {
    Docked(Entity<ChartTabs>),
    Detached(Entity<super::DetachedChartHost>),
}

impl Strip {
    /// A recycled strip name or bucket cannot authorize a press on a different view.
    pub(crate) fn id(&self) -> EntityId {
        match self {
            Self::Docked(view) => view.entity_id(),
            Self::Detached(view) => view.entity_id(),
        }
    }

    /// The active tab and any held editor must come from the very same controller.
    fn address(&self, cx: &App) -> ((u32, moon_core::config::ChartBucket), Option<SharedString>) {
        /// Every controller uses its own stack identity, regardless of the strip that lent it.
        fn read(
            host: &impl super::common::LayoutPopupHost,
            cx: &App,
        ) -> ((u32, moon_core::config::ChartBucket), Option<SharedString>) {
            (
                host.spec_key(),
                host.placement().and_then(|p| p.held_key(host, cx)),
            )
        }
        match self {
            Self::Docked(view) => read(view.read(cx), cx),
            Self::Detached(view) => read(view.read(cx), cx),
        }
    }
}

/// Settings may resolve a live controller. Commands can run during that controller's
/// own render and must use its last published panes without leasing the view again.
enum RegisteredStrip<'a> {
    Docked(&'a super::hosts::HostState),
    Detached(
        gpui::WindowHandle<moon_ui::Root>,
        &'a super::desktop::Detached,
    ),
}

impl<'a> RegisteredStrip<'a> {
    /// A covered tab still owns its last rest but cannot lend a pane.
    fn panes(&self) -> &'a [ActiveChart] {
        match self {
            Self::Docked(host) if host.visible => &host.panes,
            Self::Docked(_) => &[],
            Self::Detached(_, stack) => &stack.panes,
        }
    }

    /// The detached root may itself be drawing, in which case it cannot lend its field.
    fn controller(self, cx: &App) -> Option<Strip> {
        match self {
            Self::Docked(host) => {
                let view = host.view.as_ref()?.upgrade()?;
                view.read(cx).host_visible.then_some(Strip::Docked(view))
            }
            Self::Detached(window, _) => {
                let view = window
                    .read(cx)
                    .ok()?
                    .view()
                    .clone()
                    .downcast::<super::DetachedChartHost>()
                    .ok()?;
                Some(Strip::Detached(view))
            }
        }
    }
}

/// A torn-off tab has its own field, stack and window even when a docked chart
/// has the same name. Both readers must exclude retired and edited owners.
fn registered_strips<'a>(
    b: &'a Backend,
    group: &str,
) -> impl Iterator<Item = (AnyWindowHandle, &'a str, RegisteredStrip<'a>)> {
    let docked = b
        .preset_charts
        .get(group)
        .into_iter()
        .flat_map(|hosts| hosts.live())
        .filter_map(move |(name, host)| {
            let window = host.window?;
            b.owns_chart_strip(group, window.window_id()).then_some((
                window,
                name,
                RegisteredStrip::Docked(host),
            ))
        });
    let detached = b
        .detached_chart_windows
        .iter()
        .filter_map(move |(g, window)| {
            if g != group {
                return None;
            }
            let stack = b.preset_windows.charts.get(&window.window_id())?;
            Some((
                (*window).into(),
                stack.address.host.as_str(),
                RegisteredStrip::Detached(*window, stack),
            ))
        });
    docked
        .chain(detached)
        .filter(move |(window, _, _)| !gate::is_edited(b, *window))
}

/// Only a visible, addressable strip can supply a moved control.
pub(super) fn strips<'a>(
    b: &'a Backend,
    group: &'a str,
    cx: &'a App,
) -> impl Iterator<Item = (AnyWindowHandle, &'a str, Strip)> + 'a {
    registered_strips(b, group)
        .filter_map(move |(window, name, strip)| Some((window, name, strip.controller(cx)?)))
}

/// One snapshot for a row. Editors retain their own strips while idle neighbours
/// and trading readouts remain free to follow the pointer.
pub(crate) struct ControlTargets {
    pub current: Option<ChartTarget>,
    held: Vec<(SharedString, ChartTarget)>,
}

impl ControlTargets {
    /// Avoid building placement strings in the common case of no open editors.
    pub(crate) fn for_place(&self, host: &ControlHost<'_>) -> Option<&ChartTarget> {
        if self.held.is_empty() {
            return self.current.as_ref();
        }
        let key = host.key();
        self.held
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, dest)| dest)
            .or(self.current.as_ref())
    }
}

/// Settings can still address an empty or tiled strip. Only the group's chart choice can
/// grant a pane, including the identity of a detached Add with a docked namesake.
pub(crate) fn control_targets(b: &Backend, group: &str, cx: &App) -> Option<ControlTargets> {
    #[cfg(test)]
    TARGET_SCANS.set(TARGET_SCANS.get() + 1);
    let hosts = b.preset_charts.get(group)?;
    let choice = b.button_chart(group);
    let available: Vec<_> = strips(b, group, cx).collect();
    let selected = if let Some(target) = choice {
        available
            .iter()
            .position(|(window, name, _)| *window == target.window && *name == target.chart.host)
    } else if hosts.rested.is_none() && hosts.secondary_rests.is_empty() {
        // Before any dwell, prefer Main for strip settings, even if it has no market.
        let main = b.main_host(group);
        available
            .iter()
            .position(|(_, name, _)| Some(*name) == main)
            .or(Some(0))
    } else if hosts.live().count()
        + b.detached_chart_windows
            .iter()
            .filter(|(g, _)| g == group)
            .count()
        == 1
    {
        // A sole remaining strip can change settings after a tab change. It cannot
        // supply a replacement pane until the pointer rests again.
        Some(0)
    } else {
        None
    };
    let mut current = None;
    let mut held = Vec::new();
    for (index, (_, name, strip)) in available.into_iter().enumerate() {
        let (tab, key) = strip.address(cx);
        if Some(index) == selected {
            let pane = choice
                .filter(|target| {
                    b.core_belongs_to_group(group, target.chart.market.0)
                        && target.live(b, group, cx)
                })
                .map(|target| target.chart.clone());
            current = Some(ChartTarget {
                host: name.to_owned(),
                tab,
                pane,
                strip,
            });
        } else if let Some(key) = key {
            held.push((
                key,
                ChartTarget {
                    host: name.to_owned(),
                    tab,
                    pane: None,
                    strip,
                },
            ));
        }
    }
    Some(ControlTargets { current, held })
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
