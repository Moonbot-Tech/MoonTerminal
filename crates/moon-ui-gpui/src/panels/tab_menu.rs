//! The dock tab's right-click menu: the display switches for a panel's unread counters and the
//! removal of the tab. The "+" after the last tab opens its list of missing panels here too, in
//! the same look.
//!
//! MoonUI's dock owns no menu of its own — a right-click on a tab emits `DockEvent::TabContextMenu`
//! and the host decides what it offers. Everything here is display policy over `TabBadgeSettings`,
//! so the menu is built from the panel NAME rather than from the panel entity: a tab can be
//! right-clicked while its panel is hidden, and the settings outlive both.
//!
//! Which panels have a menu, and what it contains, is read from [`registry`] — the repo's single
//! source of truth for per-panel facts. A tab with no counters that has to stay opens nothing at
//! all: an empty menu reads as a bug, and a switch for a counter that does not exist is a promise
//! the panel does not keep.

use std::rc::Rc;

use gpui::*;
use moon_ui::{MoonContextMenuWindowExt as _, MoonMenuItem, MoonWindowExt as _};
use rust_i18n::t;

use crate::Backend;
use crate::panels::registry;
use crate::persistence::panel_meta::{base, panel_title};
use moon_core::config::TabBadgeSettings;

/// Removes the right-clicked tab. The window's Shell owns the dock and decides when to offer it.
pub(crate) type RemoveTab = Rc<dyn Fn(&mut Window, &mut App)>;

/// Adds the picked panel, named by its stable registry name.
pub(crate) type PickTab = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// Open the right-click menu for `panel` at `position`, or do nothing when it has no menu.
pub(crate) fn open(
    panel: &str,
    position: Point<Pixels>,
    backend: &Entity<Backend>,
    remove: Option<RemoveTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let items = with_removal(items(panel, backend, cx), panel, remove);
    if items.is_empty() {
        return;
    }
    open_items(panel, position, items, window, cx);
}

/// Open the "+" menu at `position`: one row per panel of `names`, or nothing without any.
pub(crate) fn open_missing(
    names: &[&'static str],
    position: Point<Pixels>,
    pick: PickTab,
    window: &mut Window,
    cx: &mut App,
) {
    if names.is_empty() {
        return;
    }
    let rows = names.iter().map(|&name| {
        let pick = pick.clone();
        MoonMenuItem::with_key(format!("tab-menu-add-{name}"), panel_title(name)).on_click(
            move |_, window, app| {
                window.close_context_menu(app);
                pick(name, window, app);
            },
        )
    });
    open_items("add", position, rows.collect(), window, cx);
}

/// End a tab's menu with its removal, apart from the counter switches when there are any.
fn with_removal(
    mut items: Vec<MoonMenuItem>,
    panel: &str,
    remove: Option<RemoveTab>,
) -> Vec<MoonMenuItem> {
    let Some(remove) = remove else {
        return items;
    };
    if !items.is_empty() {
        items.push(MoonMenuItem::separator());
    }
    let label = t!("dock.tab_menu.remove").to_string();
    items.push(
        MoonMenuItem::with_key(format!("tab-menu-remove-{panel}"), label).on_click(
            move |_, window, app| {
                window.close_context_menu(app);
                remove(window, app);
            },
        ),
    );
    items
}

/// Fit the tab's localized switches while retaining the previous minimum width.
fn open_items(
    panel: &str,
    position: Point<Pixels>,
    items: Vec<MoonMenuItem>,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_fitted_moon_context_menu(
        cx,
        SharedString::from(format!("tab-menu-{panel}")),
        position,
        items,
        240.0,
        560.0,
    );
}

#[cfg(test)]
pub(crate) mod tests;

/// The switches `panel` offers, or nothing when its tab carries no counters.
fn items(panel: &str, backend: &Entity<Backend>, cx: &App) -> Vec<MoonMenuItem> {
    let Some(kind) = registry::find(base(panel)).filter(|kind| kind.tab_counters) else {
        return Vec::new();
    };
    let mut items = vec![switch_item(
        panel,
        backend,
        cx,
        "counters",
        t!("dock.tab_menu.counters").to_string(),
        TabBadgeSettings::counters_visible,
        TabBadgeSettings::set_counters_visible,
    )];
    // Offered only where the counter HAS colours. A panel with one number would otherwise be shown
    // a switch that names a choice it does not have.
    if kind.tab_colour_split {
        items.push(switch_item(
            panel,
            backend,
            cx,
            "merged",
            t!("dock.tab_menu.no_colour_split").to_string(),
            TabBadgeSettings::counters_merged,
            TabBadgeSettings::set_counters_merged,
        ));
    }
    items
}

/// One checkable switch over a `TabBadgeSettings` flag.
///
/// `get`/`set` are function pointers rather than a captured value because the menu overlay keeps
/// the items it was built with: the flag is read again at CLICK time, so a switch flipped
/// elsewhere (another window's tab menu) between opening and clicking cannot be written back.
fn switch_item(
    panel: &str,
    backend: &Entity<Backend>,
    cx: &App,
    key: &str,
    label: String,
    get: fn(&TabBadgeSettings, &str) -> bool,
    set: fn(&mut TabBadgeSettings, &str, bool) -> bool,
) -> MoonMenuItem {
    let checked = get(&backend.read(cx).tab_badges, base(panel));
    let backend = backend.clone();
    let panel = panel.to_string();
    MoonMenuItem::with_key(format!("tab-menu-{key}-{panel}"), label)
        .checked(checked)
        .on_click(move |_, window, app| {
            // Dismissed here: the overlay would otherwise stay open showing the old checkmark.
            window.close_context_menu(app);
            backend.update(app, |b, bcx| {
                let next = !get(&b.tab_badges, base(&panel));
                if set(&mut b.tab_badges, base(&panel), next) {
                    b.tab_badges_dirty = true;
                    bcx.notify();
                }
            });
        })
}
