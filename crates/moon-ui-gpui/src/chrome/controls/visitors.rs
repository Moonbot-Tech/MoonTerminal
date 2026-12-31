//! A chart strip can replay unchanged chart data while one of its non-chart controls changes.

use super::{
    ControlHost, RowControls,
    refresh::{Inputs, Refresh},
};
use crate::{
    Backend,
    chrome::lite::{LiteControl, LiteView},
    panels::instance::PanelSubscription as _,
    shell::Shell,
};
use gpui::{AnyWindowHandle, App, Context, Entity, SharedString, Window};
use moon_core::config::presets::sections::bars::{BarId, Item, controls};

/// Keep only placements that the native chart revision does not already cover.
struct Visitors {
    window: AnyWindowHandle,
    group: String,
    host: String,
    backend: gpui::WeakEntity<Backend>,
    visitors: Vec<Item>,
    refresh: Refresh,
}

impl Visitors {
    /// Use the same host key for the painted state and every subsequent comparison.
    fn address<'a>(&'a self, item: &'a Item) -> ControlHost<'a> {
        ControlHost {
            window: self.window,
            group: &self.group,
            row: &BarId::Chart,
            host: &self.host,
            place: item.place().as_str(),
            count: item.count(),
            tab: None,
        }
    }

    /// A secondary window can be drawn from inside its group's window update. GPUI
    /// restores the owner to its registry only when that update returns.
    fn follow_clock(
        backend: &Entity<Backend>,
        group: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shell) = window
            .root::<moon_ui::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<Shell>().ok())
        {
            if shell.entity_id() != window.current_view() {
                cx.observe(&shell, |this, _, cx| this.tick(cx))
                    .until_release(cx);
            }
            return;
        }
        let watch = cx.weak_entity();
        let group = group.to_owned();
        let backend = backend.downgrade();
        cx.defer(move |app| {
            let Some(backend) = backend.upgrade() else {
                return;
            };
            let Some(shell) = backend
                .read(app)
                .group_windows
                .get(&group)
                .and_then(|owner| {
                    owner
                        .read(app)
                        .ok()?
                        .view()
                        .clone()
                        .downcast::<Shell>()
                        .ok()
                })
            else {
                return;
            };
            let _ = watch.update(app, |_, cx| {
                cx.observe(&shell, |this, _, cx| this.tick(cx))
                    .until_release(cx);
            });
        });
    }

    /// Only a selection revision bypasses the normal clock for non-chart controls.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        if !self
            .refresh
            .ready(backend.read(cx).order_size_rev, Self::tick, cx)
        {
            return;
        }
        let Some(last) = &self.refresh.painted else {
            return;
        };
        let unchanged = last.unchanged(
            false,
            self.visitors.iter().map(|item| (item, self.address(item))),
            &backend,
            cx,
        );
        if !unchanged {
            cx.notify();
        }
    }
}

impl RowControls {
    /// Bind the comparison and its selection revision to the visible chart visitors.
    pub(crate) fn watch_chart(
        &self,
        group: &str,
        host: &str,
        backend: &Entity<Backend>,
        lite: &LiteView,
        window: &mut Window,
        cx: &mut App,
    ) {
        let items = lite
            .row(&BarId::Chart)
            .iter()
            .filter(|item| item.shown() && controls::home(item.key()) != Some(BarId::Chart));
        if items.clone().next().is_none() {
            return;
        }
        let clock = items
            .clone()
            .any(|item| item.key() == LiteControl::Clock.key());
        let key = SharedString::from(format!("chart-visitors:{host}:{clock}"));
        let watch = window.use_keyed_state(key, cx, |window, cx| {
            Refresh::observe(
                backend,
                cx,
                |this: &Visitors| (&this.group, &this.refresh),
                Visitors::tick,
            );
            if clock {
                Visitors::follow_clock(backend, group, window, cx);
            }
            Visitors {
                window: window.window_handle(),
                group: group.to_owned(),
                host: host.to_owned(),
                backend: backend.downgrade(),
                visitors: Vec::new(),
                refresh: Refresh::default(),
            }
        });
        watch.update(cx, |this, cx| {
            this.visitors.clear();
            let mut painted = Inputs::for_chart(lite);
            for item in items {
                let facts = self.facts(item.key(), &this.address(item), backend, cx);
                painted.record(item, facts, true);
                this.visitors.push(item.clone());
            }
            this.refresh
                .record_paint(Some(painted), backend.read(cx).order_size_rev);
        });
    }
}
