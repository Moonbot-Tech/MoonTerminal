//! A group's button and the chart accent share one published target. Trading keys stay local.

use gpui::{AnyWindowHandle, App, Context, EntityId, WindowId};

use super::{ActiveChart, ActiveChartChanged};
use crate::{Backend, shell::editor::gate};

/// Keep the native handle with the pane. A detached stack can have the same name as its lender.
#[derive(Clone, Copy)]
pub(crate) struct ButtonChart<'a> {
    pub window: AnyWindowHandle,
    pub chart: &'a ActiveChart,
}

impl ButtonChart<'_> {
    /// At dispatch also verify the live tab and viewport, which can precede their publication.
    pub(crate) fn live(&self, b: &Backend, group: &str, cx: &App) -> bool {
        let id = self.window.window_id();
        let visible = if let Some(detached) = b.preset_windows.charts.get(&id) {
            detached
                .panel
                .upgrade()
                .map(|stack| stack.read(cx).visible_panes(cx))
        } else {
            b.preset_charts
                .get(group)
                .and_then(|hosts| hosts.named(&self.chart.host))
                .filter(|host| host.read(cx).window_handle == self.window)
                .map(|host| host.read(cx).visible_panes(cx))
        };
        visible.is_some_and(|panes| panes.iter().any(|pane| pane.same(self.chart)))
    }
}

/// A covered or vacated local choice cannot silently move to another tab in that window.
#[derive(Default)]
struct Choice<'a> {
    target: Option<ButtonChart<'a>>,
    multiple: bool,
}

impl Choice<'_> {
    /// Keep a lone legacy strip free of the editor accent, even when it tiles several coins.
    fn accent(&self, b: &Backend, group: &str) -> Option<(AnyWindowHandle, EntityId)> {
        let target = self.target?;
        let id = target.window.window_id();
        let hosts = b.preset_charts.get(group)?;
        (self.multiple
            && (hosts.live().nth(1).is_some()
                || b.single_strip_in(group, Some(id)).is_some()
                || b.detached_chart_windows.iter().any(|(g, _)| g == group)))
        .then_some((target.window, target.chart.pane.entity_id()))
    }
}

impl Backend {
    /// Resolve only from snapshots. This runs inside both chart and button renders.
    fn chart_choice(&self, group: &str) -> Choice<'_> {
        let Some(hosts) = self.preset_charts.get(group) else {
            return Choice::default();
        };
        let main = self.group_window_id(group);
        // A covered strip still owns a rest. Only removing or parking the strip
        // (or losing its native window) releases that choice to an older window.
        let docked = hosts.live().filter_map(|(name, state)| {
            let window = state.window?;
            let id = window.window_id();
            let registered = Some(id) == main
                || self
                    .preset_windows
                    .live
                    .get(&id)
                    .is_some_and(|host| host.binding.group == group);
            let panes = if state.visible {
                state.panes.as_slice()
            } else {
                &[]
            };
            registered.then_some((window, name, panes))
        });
        let detached = self
            .detached_chart_windows
            .iter()
            .filter_map(|(g, handle)| {
                if g != group {
                    return None;
                }
                let stack = self.preset_windows.charts.get(&handle.window_id())?;
                Some((
                    (*handle).into(),
                    stack.address.host.as_str(),
                    stack.panes.as_slice(),
                ))
            });

        let mut choice = Choice::default();
        let mut first = None;
        let mut newest = None;
        for (window, name, panes) in docked.chain(detached) {
            if gate::is_edited(self, window) {
                continue;
            }
            if let Some(chart) = panes.first() {
                choice.multiple |= first.is_some() || panes.len() > 1;
                first.get_or_insert(ButtonChart { window, chart });
            }
            let id = window.window_id();
            let rest = if Some(id) == main {
                hosts.rested.as_ref()
            } else {
                hosts.secondary_rests.get(&id)
            };
            let Some(rest) = rest.filter(|r| r.host == name) else {
                continue;
            };
            let rank = hosts.rest_order.iter().position(|w| *w == id);
            if newest.is_none_or(|(best, _, _, _)| rank > best) {
                newest = Some((rank, window, rest, panes));
            }
        }
        // Resolve the pane only after choosing its strip. A coin or tab change must
        // leave the button disabled, even with a valid older rest on another screen.
        if let Some((_, window, rest, panes)) = newest {
            choice.target = panes
                .iter()
                .find(|pane| rest.same(pane) && pane.pane.upgrade().is_some())
                .map(|chart| ButtonChart { window, chart });
        } else if !choice.multiple && hosts.rested.is_none() && hosts.secondary_rests.is_empty() {
            choice.target = first.filter(|p| p.chart.pane.upgrade().is_some());
        }
        choice
    }

    /// The button may live in any panel, window or overflow menu of this group.
    pub(crate) fn button_chart(&self, group: &str) -> Option<ButtonChart<'_>> {
        self.chart_choice(group).target
    }

    /// The old and new native surfaces can differ. Invalidate those two, never all chart data.
    pub(crate) fn refresh_chart_mark(&mut self, group: &str, cx: &mut Context<Self>) {
        let choice = self.chart_choice(group);
        // A strip can publish its first snapshot before its window is registered. On
        // the next change repaint even a sole remaining rest to clear any stale line.
        let multiple = choice.multiple;
        let mark = choice
            .target
            .map(|target| (target.window, target.chart.pane.entity_id()));
        let Some(hosts) = self.preset_charts.get_mut(group) else {
            return;
        };
        cx.emit(ActiveChartChanged(group.to_owned()));
        let mark = mark.filter(|(w, _)| hosts.rest_in(Some(w.window_id())).is_some());
        let prior = std::mem::replace(&mut hosts.last_mark, mark);
        let was_multiple = std::mem::replace(&mut hosts.multiple_visible, multiple);
        if prior == mark && was_multiple == multiple {
            return;
        }
        let old = prior.map(|(w, _)| w);
        let next = mark.map(|(w, _)| w);
        for window in old.into_iter().chain(next.filter(|w| Some(*w) != old)) {
            cx.defer(move |app| {
                let _ = window.update(app, |_, w, _| w.refresh());
            });
        }
    }

    /// Editing and retirement can revoke a window without changing its strip's contents.
    pub(crate) fn refresh_window_mark(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let group = self
            .preset_charts
            .iter()
            .find_map(|(group, hosts)| {
                (hosts
                    .by_name
                    .values()
                    .any(|s| s.window.is_some_and(|w| w.window_id() == id))
                    || hosts.secondary_rests.contains_key(&id)
                    || hosts.last_mark.is_some_and(|(w, _)| w.window_id() == id))
                .then(|| group.clone())
            })
            .or_else(|| {
                self.detached_chart_windows
                    .iter()
                    .find_map(|(group, w)| (w.window_id() == id).then(|| group.clone()))
            });
        if let Some(group) = group {
            self.refresh_chart_mark(&group, cx);
        }
    }
}

/// Read the same choice as the face, including a detached chart without a terminal dock.
pub(crate) fn marked(b: &Backend, window: WindowId, id: EntityId) -> bool {
    let group = b.terminal_group(window).or_else(|| {
        b.detached_chart_windows
            .iter()
            .find_map(|(group, w)| (w.window_id() == window).then_some(group.as_str()))
    });
    group
        .filter(|group| {
            b.preset_charts
                .get(*group)
                .and_then(|hosts| hosts.rest_in(Some(window)))
                .is_some_and(|p| p.pane.entity_id() == id)
        })
        .and_then(|group| b.chart_choice(group).accent(b, group))
        .is_some_and(|(w, pane)| w.window_id() == window && pane == id)
}
