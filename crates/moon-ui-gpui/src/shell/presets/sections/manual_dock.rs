//! Install an exact set of named panels while preserving their local identities.

use std::rc::Rc;

use gpui::{Context, Window};
use moon_core::config::presets::{PresetMode, PresetNode, PresetTopology};
use moon_ui::{DockArea, DockItem, PanelState, PanelView};

use super::*;
use crate::persistence::dock_persist;
use crate::shell::presets::{DockFit, bridge, topology};
use crate::window::detached;
use moon_core::config::presets::ids::{BlockKind, is_copy, kind_of};

/// Manual workspaces own their dock and selection per group.
pub(crate) struct ManualDock;

/// Project only panels the registry can construct and keep detached panels in their own windows.
/// A strip saved without its fixed height, or stretched to the divider floor, gets it back.
pub(crate) fn available(tree: &mut PresetTopology, detached: &[String], auto: bool) -> ApplyReport {
    let mut report = ApplyReport::default();
    for name in tree.panel_names() {
        let known = if tree.engine.is_some() {
            kind_of(&name).is_some()
        } else if auto {
            crate::shell::workspace::topology::AUTO_PANEL_ORDER.contains(&name.as_str())
        } else {
            matches!(name.as_str(), "Detects" | "DetectsStrip" | "ChartTabs")
                || (!is_copy(&name)
                    && kind_of(&name) != Some(BlockKind::Buttons)
                    && !kind_of(&name).is_some_and(|kind| kind.is_own())
                    && detached::supports_panel(&name))
        };
        if !known {
            report.skipped.push(name);
        }
    }
    tree.retain_panels(|name| !detached.iter().chain(&report.skipped).any(|s| s == name));
    if tree.engine.is_none() {
        topology::settle_strips(tree, false);
    }
    report
}

/// Select the requested tab in every strip even when its topology stayed unchanged.
/// A strip without a request keeps the tab it shows.
fn activate(
    node: &PresetNode,
    dock: &mut DockArea,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    match node {
        PresetNode::Tabs { active, .. } => {
            if let Some(name) = active {
                dock.activate_panel_by_name(name, window, cx);
            }
        }
        PresetNode::Split { children, .. } => {
            for (child, _) in children {
                activate(child, dock, window, cx);
            }
        }
        // Standalone panels own their header policy. Split sizes were resolved by topology::pixels.
        PresetNode::Panel { .. } | PresetNode::Empty => {}
    }
}

/// Return the temporary fit of the installed dock, keeping omitted identities out of MoonUI.
pub(in crate::shell) fn install(
    dock: &mut DockArea,
    cx: &mut Context<DockArea>,
    window: &mut Window,
    tree: &PresetTopology,
    extent: topology::Extent,
    hidden: &mut Vec<Rc<dyn PanelView>>,
    restore: impl Fn(&str) -> PanelState,
) -> Option<DockFit> {
    let mut requested = tree.panel_names();
    let mut seen = std::collections::HashSet::new();
    requested.retain(|name| seen.insert(name.clone()));
    if requested.is_empty() && tree.engine.is_none() {
        return None;
    }
    let live = dock.topology_by_name(cx).panel_names();
    for name in &live {
        if !requested.contains(name)
            && let Some(panel) = dock.take_panel_by_name(name, window, cx)
        {
            crate::shell::docks::park_panel(hidden, panel, cx);
        }
    }
    let mut extra = Vec::new();
    for name in requested {
        let retained = hidden
            .iter()
            .position(|p| p.panel_name(cx).as_ref() == name)
            .map(|index| hidden.swap_remove(index));
        if live.contains(&name) {
            continue;
        }
        if let Some(panel) = retained {
            extra.push(panel);
        } else if let DockItem::Panel(panel) = restore(&name).to_item(window, cx) {
            extra.push(panel);
        }
    }
    let mut fit = DockFit::default();
    let layout = if tree.engine.is_some() {
        bridge::project(tree, extent)
    } else {
        let mut layout = topology::pixels(tree.clone(), extent);
        fit.fit(&mut layout, extent);
        fit.remember_preset(tree);
        layout
    };
    dock.apply_topology_by_name(&layout, extra, window, cx);
    activate_layout(tree, dock, window, cx);
    Some(fit)
}

/// Bring `panel` back from its own window to its slot in `tree`, the capture that kept it. The
/// other `detached` panels stay in their windows. Returns `None`, leaving the dock alone, when the
/// layout has no such slot.
pub(in crate::shell) fn redock(
    dock: &mut DockArea,
    cx: &mut Context<DockArea>,
    window: &mut Window,
    mut tree: PresetTopology,
    panel: Rc<dyn PanelView>,
    detached: &[String],
    extent: topology::Extent,
    hidden: &mut Vec<Rc<dyn PanelView>>,
    before: &DockFit,
    restore: impl Fn(&str) -> PanelState,
) -> Option<DockFit> {
    let name = panel.panel_name(cx);
    if !tree.panel_names().iter().any(|own| *own == name.as_ref()) {
        return None;
    }
    let mut others = detached.to_vec();
    others.retain(|other| *other != name.as_ref());
    available(&mut tree, &others, false);
    crate::shell::docks::park_panel(hidden, panel, cx);
    let mut fit = install(dock, cx, window, &tree, extent, hidden, restore)?;
    if tree.engine.is_none() {
        fit.panel_returned(before, &name);
    }
    Some(fit)
}

/// Rebudget only split bases. MoonUI retains the current panel instances, tabs and zoom.
pub(in crate::shell) fn refit(
    fit: &mut DockFit,
    dock: &mut DockArea,
    extent: topology::Extent,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let mut layout = dock.topology_by_name(cx);
    fit.fit(&mut layout, extent);
    if layout != dock.topology_by_name(cx) {
        dock.apply_topology_by_name(&layout, Vec::new(), window, cx);
    }
}

/// Activate each requested strip without reopening a deliberately collapsed side.
pub(in crate::shell) fn activate_layout(
    tree: &PresetTopology,
    dock: &mut DockArea,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    dock.clear_zoom(window, cx);
    activate(&tree.center, dock, window, cx);
    for (side, closed) in [
        (&tree.left, tree.left_closed),
        (&tree.right, tree.right_closed),
        (&tree.bottom, tree.bottom_closed),
    ] {
        if !closed && let Some((node, _)) = side {
            activate(node, dock, window, cx);
        }
    }
}

/// Update the existing panel even when the preset keeps the exact same topology.
pub(crate) fn apply_book(
    tree: &PresetTopology,
    style: &gpui::Entity<Option<moon_core::config::BookKind>>,
    app: &mut gpui::App,
) {
    if tree
        .panel_names()
        .iter()
        .any(|name| name == "ExchangeBooks")
    {
        crate::panels::ExchangeBooksPanel::select_kind(style, tree.exchange_books, app);
    }
}

impl SectionGlue for ManualDock {
    /// Match the Classic layout codec.
    fn key(&self) -> &'static str {
        "manual_dock"
    }

    /// The structural dump adds active tabs to the otherwise name-only topology.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        cx.capture_live_dock(PresetMode::Manual)
    }

    /// Hidden panels remain owned by this Shell until the user returns.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value.clone()) else {
            return ApplyReport::default();
        };
        let report = available(&mut tree, &cx.detached(), false);
        if tree.engine.is_some() {
            bridge::register(&cx.shell.backend, &tree, cx.app);
        }
        let extent = cx.extent();
        let saved = cx
            .shell
            .backend
            .read(cx.app)
            .dock_states
            .get(&cx.group)
            .map(|stored| stored.hidden.clone())
            .unwrap_or_default();
        let generation = cx.shell.begin_auto_topology_application();
        let fit = cx.shell.dock.update(cx.app, |dock, app| {
            install(
                dock,
                app,
                cx.window,
                &tree,
                extent,
                &mut cx.shell.preset_hidden,
                |name| {
                    saved
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| dock_persist::panel_state_with_group(name, &cx.group))
                },
            )
        });
        cx.manual_applied = fit.is_some();
        if let Some(fit) = fit {
            super::blocks::set_engine(cx, PresetMode::Manual, tree.engine);
            cx.shell.backend.update(cx.app, |b, _| {
                if tree.engine.is_some() {
                    b.manual_fits.remove(&cx.group);
                } else {
                    b.manual_fits.insert(cx.group.clone(), fit);
                }
            });
        }
        // Handover distinguishes a legacy hidden strip from an intentionally empty editor dock.
        cx.shell
            .finish_auto_topology_application(generation, cx.app);
        if cx.manual_applied
            && let Some(style) = cx
                .shell
                .backend
                .read(cx.app)
                .preset_books
                .get(&cx.group)
                .and_then(|p| p.upgrade())
        {
            apply_book(&tree, &style, cx.app);
        }
        report
    }
}
