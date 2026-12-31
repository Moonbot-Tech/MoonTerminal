//! Group window actions and the Detects configurator retain their owner across rows.

use gpui::{App, Entity, IntoElement as _};
use moon_core::config::presets::sections::bars::{BarId, controls};
use moon_ui::{MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette, MoonSize};
use rust_i18n::t;

use super::{ControlHost, Drawn, PopupAnchor};
use crate::{Backend, chart_tabs::GATHER_FACE, design, shell::Shell};

/// The gather icon is static whenever available. A gear carries a specific feed's callbacks.
#[derive(PartialEq)]
pub(crate) enum Facts {
    Gather,
    Detects(Option<gpui::EntityId>),
}

/// The shared availability gate has already checked for a detached chart in this group.
pub(super) fn facts(
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Facts> {
    match control {
        controls::GATHER => Some(Facts::Gather),
        controls::DETECTS_GEAR => {
            if *host.row == BarId::Detects {
                return None;
            }
            let owner = crate::panels::DetectsPanel::gear_owner(host, backend, cx);
            if owner
                .as_ref()
                .is_some_and(|feed| feed.read(cx).gear_open(cx))
            {
                return None;
            }
            Some(Facts::Detects(owner.map(|feed| feed.entity_id())))
        }
        _ => None,
    }
}

/// A detached window is itself a possible caller, so leave the current update before raising it.
fn gather(backend: Entity<Backend>, group: String, cx: &mut App) {
    cx.defer(move |cx| {
        let windows: Vec<_> = backend
            .read(cx)
            .detached_chart_windows
            .iter()
            .filter(|(owner, _)| *owner == group)
            .map(|(_, handle)| *handle)
            .collect();
        for (index, handle) in windows.into_iter().enumerate() {
            let _ = handle.update(cx, |_, window, _| {
                crate::window::windowing::reset_window_onscreen(window, index);
                window.activate_window();
            });
        }
    });
}

/// Address the installed feed or the whole group independently of the selected chart.
pub(super) fn draw(
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    _shell: Option<&Entity<Shell>>,
    _palette: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    if control == controls::DETECTS_GEAR {
        return Some(crate::panels::DetectsPanel::placed_gear(host, backend, cx));
    }
    if control != controls::GATHER {
        return None;
    }
    let group = host.group.to_owned();
    // A row can drop a measured candidate without ever mounting it.
    let backend = backend.downgrade();
    let button = MoonButton::new("chart-gather-windows")
        .leading_icon(MoonButtonIconSlot::new(GATHER_FACE.0))
        .tooltip(t!(GATHER_FACE.1).to_string())
        .size(MoonSize::Xs)
        .variant(MoonButtonVariant::Ghost)
        .on_click(move |_, _, app| {
            if let Some(owner) = backend.upgrade() {
                gather(owner, group.clone(), app);
            }
        })
        .render();
    Some(Drawn {
        narrow_menu: None,
        width: design::micro_control_h_value(cx),
        body: button.into_any_element(),
        folded: Vec::new(),
        anchor: PopupAnchor::new(host.key()),
    })
}
