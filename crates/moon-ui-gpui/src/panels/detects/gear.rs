//! Route a placed configurator to an installed card feed, even behind another dock tab.

use gpui::*;
use moon_core::config::presets::{
    ids::{BlockKind, kind_of},
    sections::bars::BarId,
};
use moon_ui::MoonPalette;

use super::{DetectsPanel, popup};
use crate::{
    Backend,
    chrome::controls::{ControlHost, Drawn, PopupAnchor},
    design,
    panels::instance::PanelSubscription as _,
    shell::editor::gate,
};

/// Only live card feeds can lend their controller. Hidden tabs retain theirs, previews never register.
#[derive(Default)]
struct Feeds(Vec<WeakEntity<DetectsPanel>>);
impl Global for Feeds {}

/// Store no names here. The factory can assign a copy's name after construction.
pub(super) fn register(cx: &mut Context<DetectsPanel>) {
    let owner = cx.weak_entity();
    let id = cx.entity_id();
    cx.on_release(move |_, cx| {
        cx.default_global::<Feeds>()
            .0
            .retain(|p| p.entity_id() != id);
    })
    .detach();
    let app: &mut App = cx;
    app.default_global::<Feeds>().0.push(owner);
}

/// The shared gear has no per-copy binding once moved. Only the canonical or sole feed is unambiguous.
fn destination<'a>(b: &'a Backend, group: &str) -> Option<&'a str> {
    let names = &b.preset_charts.get(group)?.detects;
    let canonical = BlockKind::Detects.panel_name();
    if names.iter().any(|name| name == canonical) {
        return Some(canonical);
    }
    let mut feeds = names
        .iter()
        .filter(|name| kind_of(name) == Some(BlockKind::Detects));
    let only = feeds.next()?;
    feeds.next().is_none().then_some(only)
}

/// Only a native trigger can be in a feed render. Resolve that instance by id without
/// reading its state. A visiting row may also reach a feed behind another tab.
fn find_feed(
    backend: &Entity<Backend>,
    group: &str,
    name: &str,
    local: Option<EntityId>,
    cx: &App,
) -> Option<Entity<DetectsPanel>> {
    cx.try_global::<Feeds>()?
        .0
        .iter()
        .rev()
        .filter_map(WeakEntity::upgrade)
        .find(|panel| {
            if let Some(id) = local {
                return panel.entity_id() == id;
            }
            let feed = panel.read(cx);
            &feed.backend == backend
                && feed.group == group
                && feed.block.name == name
                && !feed.block.is_preview()
        })
}

impl DetectsPanel {
    /// Visiting rows can cache the actual owner or its absence. A native row may already
    /// be rendering the feed and never needs to look it up here.
    pub(crate) fn gear_owner(
        host: &ControlHost<'_>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> Option<Entity<Self>> {
        let name = destination(backend.read(cx), host.group)?;
        find_feed(backend, host.group, name, None, cx)
    }

    /// The interactive editor needs fresh sliders and menus until the placement closes.
    pub(crate) fn gear_open(&self, cx: &App) -> bool {
        self.open_gear
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_some_and(|state| *state.read(cx))
    }

    /// Resolve the native entity during layout, after the feed's own render lease has ended.
    pub(crate) fn placed_gear(
        host: &ControlHost<'_>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> Drawn {
        let local = *host.row == BarId::Detects;
        let name = if local {
            Some(host.host)
        } else {
            destination(backend.read(cx), host.group)
        };
        let trigger = Trigger {
            backend: backend.downgrade(),
            group: host.group.to_owned(),
            name: name.map(str::to_owned),
            local,
        };
        Drawn {
            narrow_menu: None,
            width: design::action_control_h_value(cx),
            body: trigger.into_any_element(),
            folded: Vec::new(),
            anchor: PopupAnchor::new(host.key()),
        }
    }
}

/// Only the mounted placement owns a popover. Removing it also drops its open state.
#[derive(IntoElement)]
struct Trigger {
    backend: WeakEntity<Backend>,
    group: String,
    name: Option<String>,
    local: bool,
}

impl RenderOnce for Trigger {
    /// A remote placement borrows the same sliders, saved override and write path as the native one.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (Some(backend), Some(name)) = (self.backend.upgrade(), self.name) else {
            return popup::disabled_gear();
        };
        let local = self.local.then(|| window.current_view());
        let Some(panel) = find_feed(&backend, &self.group, &name, local, cx)
            .filter(|_| !gate::is_edited(backend.read(cx), window.window_handle()))
        else {
            return popup::disabled_gear();
        };
        let open = window.use_keyed_state(("detects-gear", panel.entity_id()), cx, |window, cx| {
            gate::on_window_begin(&backend, window.window_handle(), cx, |open, _| {
                *open = false
            });
            if !self.local {
                cx.observe(&panel, |open, _, cx| {
                    if *open {
                        cx.notify();
                    }
                })
                .until_release(cx);
            }
            false
        });
        panel.update(cx, |feed, cx| {
            if *open.read(cx) {
                feed.seed_sliders(&feed.view_cfg(cx), window, cx);
            }
            popup::placed(feed, open, MoonPalette::active(cx), cx).into_any_element()
        })
    }
}
