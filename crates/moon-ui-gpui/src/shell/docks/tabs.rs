//! Tabs the user adds with "+" and removes from the tab menu while MANUAL owns the dock.
//!
//! Both work on ordinary panels only, the ones with a place in the default bottom strip. A removed
//! panel is parked beside the panels a preset hides, so adding it back resumes the same view.

use std::rc::Rc;

use gpui::*;

use moon_core::config::WorkspaceMode;
use moon_ui::{
    DockAddTabPredicate, DockArea, DockTopologyByName, DockTopologyNode, PanelState, PanelView,
};

use super::{home_ordered_names, insert_at_home, take_parked_panel};
use crate::Backend;
use crate::panels::tab_menu;
use crate::shell::Shell;

/// Ordinary panels that are neither docked nor in their own window, in registry order.
pub(super) fn missing_tabs(
    mode: WorkspaceMode,
    docked: &[String],
    detached: impl Fn(&str) -> bool,
) -> Vec<&'static str> {
    if mode != WorkspaceMode::Classic {
        return Vec::new();
    }
    home_ordered_names()
        .iter()
        .copied()
        .filter(|name| !docked.iter().any(|panel| panel == name) && !detached(name))
        .collect()
}

/// Whether the strip holding `strip` offers "+". `missing` runs only for a strip that qualifies,
/// because the dock asks on every frame.
pub(super) fn offers_add(
    strip: &[SharedString],
    missing: impl FnOnce() -> Vec<&'static str>,
) -> bool {
    strip
        .iter()
        .any(|name| home_ordered_names().contains(&name.as_ref()))
        && !missing().is_empty()
}

/// Whether the tab menu may remove `name`: an ordinary MANUAL panel that leaves a tab behind.
pub(super) fn removable(mode: WorkspaceMode, name: &str, dock: &DockTopologyByName) -> bool {
    /// Whether `name` shares its strip with another tab.
    fn shares_strip(node: &DockTopologyNode, name: &str) -> bool {
        match node {
            DockTopologyNode::Tabs { names } => names.len() > 1 && names.iter().any(|n| n == name),
            DockTopologyNode::Split { items, .. } => items.iter().any(|n| shares_strip(n, name)),
            _ => false,
        }
    }
    mode == WorkspaceMode::Classic
        && home_ordered_names().contains(&name)
        && std::iter::once(&dock.center)
            .chain(
                [&dock.left, &dock.right, &dock.bottom]
                    .into_iter()
                    .flatten()
                    .map(|side| &side.item),
            )
            .any(|node| shares_strip(node, name))
}

/// Put `panel` after the last tab of the clicked strip and select it. A strip that closed since
/// the click sends the panel to the home strip.
pub(super) fn append_to_strip(
    dock: &Entity<DockArea>,
    strip: &[SharedString],
    panel: Rc<dyn PanelView>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = panel.panel_name(cx);
    dock.update(cx, |area, cx| {
        if !area.append_panel_to_strip(panel.clone(), strip, window, cx) {
            insert_at_home(area, panel, window, cx);
        }
        area.activate_panel_by_name(&name, window, cx);
    });
}

/// Take `name` out of the dock and keep the live view in `parked`.
///
/// Returns:
///     The panel's saved state, which brings it back after a restart, or `None` when the dock does
///     not hold it.
pub(super) fn park_tab(
    dock: &Entity<DockArea>,
    parked: &mut Vec<Rc<dyn PanelView>>,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<PanelState> {
    let panel = dock.update(cx, |area, cx| area.take_panel_by_name(name, window, cx))?;
    // A layout reset or a repin builds a new view and leaves the older one parked.
    while take_parked_panel(parked, name, cx).is_some() {}
    let state = panel.dump(cx);
    parked.push(panel);
    Some(state)
}

/// Ordinary panels missing from this group's live dock.
fn missing_from(
    backend: &Entity<Backend>,
    group: &str,
    dock: &Entity<DockArea>,
    cx: &App,
) -> Vec<&'static str> {
    let docked = dock.read(cx).topology_by_name(cx).panel_names();
    let backend = backend.read(cx);
    missing_tabs(backend.workspace_mode(group), &docked, |name| {
        backend.is_detached(group, name)
    })
}

/// Decide for one group's dock which strips draw "+".
pub(in crate::shell) fn add_tab_predicate(
    backend: Entity<Backend>,
    group: String,
    dock: WeakEntity<DockArea>,
) -> DockAddTabPredicate {
    Rc::new(move |strip, cx| {
        dock.upgrade()
            .is_some_and(|dock| offers_add(strip, || missing_from(&backend, &group, &dock, cx)))
    })
}

impl Shell {
    /// Offer the missing panels under the "+" of the strip holding `strip`.
    pub(in crate::shell) fn open_add_tab_menu(
        &self,
        strip: &[SharedString],
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let names = missing_from(&self.backend, &self.group, &self.dock, cx);
        let (backend, group, strip) = (self.backend.clone(), self.group.clone(), strip.to_vec());
        let pick = move |name, _: &mut Window, app: &mut App| {
            backend.update(app, |backend, cx| {
                backend.request_add_dock_tab(&group, name, strip.clone(), cx);
            });
        };
        tab_menu::open_missing(&names, position, Rc::new(pick), window, cx);
    }

    /// The removal the tab menu offers for `name`, or `None` when this tab has to stay.
    pub(in crate::shell) fn tab_removal(
        &self,
        name: &str,
        cx: &Context<Self>,
    ) -> Option<tab_menu::RemoveTab> {
        if !self.may_remove_tab(name, cx) {
            return None;
        }
        let shell = cx.entity().downgrade();
        let name = name.to_owned();
        Some(Rc::new(move |window, app| {
            let _ = shell.update(app, |this, cx| this.remove_tab(&name, window, cx));
        }))
    }

    /// Both the requested and the applied mode must be MANUAL: between them the dock is changing.
    fn may_remove_tab(&self, name: &str, cx: &App) -> bool {
        self.applied_workspace_mode == WorkspaceMode::Classic
            && removable(
                self.backend.read(cx).workspace_mode(&self.group),
                name,
                &self.dock.read(cx).topology_by_name(cx),
            )
    }

    /// Park the tab with its state. The layout can change while the menu is open, so ask again.
    fn remove_tab(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_remove_tab(name, cx) {
            return;
        }
        let Some(state) = park_tab(&self.dock, &mut self.preset_hidden, name, window, cx) else {
            return;
        };
        self.backend.update(cx, |backend, _| {
            let stored = backend.dock_states.entry(self.group.clone()).or_default();
            stored.hidden.insert(name.to_owned(), state);
            backend.dock_dirty = true;
        });
    }
}

#[cfg(test)]
mod tests;
