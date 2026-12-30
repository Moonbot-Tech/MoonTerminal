//! Group-window dock mechanics: detach a panel into its own window; repin it by preferring
//! remembered split placement, then remembered tab placement, with canonical home-strip fallback;
//! open and remove on-demand panels, re-home ordinary panels, rebuild the Classic centre and persist
//! OS-window geometry. Factored out of `shell.rs`; methods called from sibling shell modules are
//! exposed as `pub(super)`.

use std::rc::Rc;

use gpui::*;

use moon_ui::{
    DockArea, DockAreaState, DockItem, DockPlacement, DockSplitPlacement, PanelInfo, PanelState,
    PanelView,
};

use moon_core::config::layout::DockSplitSlot;
use moon_core::config::{GroupLayout, WorkspaceMode};

use crate::Backend;
use crate::panels::registry::{self, home_ordered_names};
use crate::persistence::panel_meta::base;
use crate::window::detached;

use super::Shell;

pub(super) mod tabs;

/// Default width of Detects and height of the home tab strip, also used during migration.
pub(super) const CLASSIC_PANEL_EXTENT: f32 = 220.0;

/// Stable dock name of the chart host that stays visible beside an on-demand panel.
pub(crate) const CHART_SIBLING: &str = "ChartTabs";

/// One registry lookup governs opening beside charts and permanent removal on close.
pub(super) fn on_demand_panel(name: &str) -> Option<&'static registry::DockPanelKind> {
    registry::find(base(name)).filter(|kind| kind.home_order.is_none())
}

/// One-shot request to put a panel into a MANUAL group's dock.
pub(crate) struct DockOpenRequest {
    pub(crate) group: String,
    /// Stable registry name.
    pub(crate) name: &'static str,
    /// Tabs of the strip whose "+" asked. `None` opens an on-demand panel beside the charts.
    pub(crate) strip: Option<Vec<SharedString>>,
}

/// How a group should handle a request without duplicating an existing instance.
#[derive(Debug, PartialEq, Eq)]
enum OpenAction {
    Drop,
    Activate,
    Leave,
    Insert,
}

/// Check the applied mode again because the group can enter Auto before the drain.
fn open_action(mode: WorkspaceMode, docked: bool, detached: bool) -> OpenAction {
    match (mode, docked, detached) {
        (WorkspaceMode::AutoTrading, _, _) => OpenAction::Drop,
        (_, true, _) => OpenAction::Activate,
        (_, _, true) => OpenAction::Leave,
        (_, _, _) => OpenAction::Insert,
    }
}

/// Wrap just the chart leaf or its tab group, preserving the surrounding splits. Without a
/// remembered width the panel gets the one the ready presets give it.
/// Empty split anchors force MoonUI to wrap the slot even inside a horizontal row.
fn insert_beside_charts(
    dock: &Entity<DockArea>,
    split: Option<&DockSplitSlot>,
    panel: Rc<dyn PanelView>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = panel.panel_name(cx);
    dock.update(cx, |area, cx| {
        let names = area.topology_by_name(cx).panel_names();
        let chart = names
            .iter()
            .find(|n| base(n) == CHART_SIBLING)
            .map_or(CHART_SIBLING, String::as_str);
        if area.insert_panel_beside_sibling(
            panel.clone(),
            &[],
            &[chart],
            1,
            DockSplitPlacement::Right,
            split
                .filter(|s| s.placement <= 1 && s.size > 0.)
                .map(|s| s.size)
                .or_else(|| crate::presets::builtin::column_width(base(&name))),
            split
                .filter(|s| {
                    s.placement <= 1
                        && s.sibling_size > 0.
                        && s.slot_panels.iter().any(|name| name == chart)
                })
                .map(|s| s.sibling_size),
            window,
            cx,
        ) {
            area.activate_panel_by_name(chart, window, cx);
        } else {
            insert_at_home(area, panel, window, cx);
        }
        area.activate_panel_by_name(&name, window, cx);
    });
}

/// End the home strip with `panel`, or open a bottom dock when no home strip is left.
fn insert_at_home(
    area: &mut DockArea,
    panel: Rc<dyn PanelView>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let names = area.topology_by_name(cx).panel_names();
    let home = home_anchors(&names);
    if !area.insert_panel_into_home_tabs(panel.clone(), home.len(), &home, window, cx) {
        area.add_panel(panel, DockPlacement::Bottom, None, window, cx);
    }
}

/// Return the final fallback home index for a bottom-row panel.
///
/// The home-strip order is [`home_ordered_names`], derived from `panels::registry`. Remembered
/// split placement and persisted left-neighbor/tab-index placement take priority; if those cannot
/// place the panel, this index is clamped to the current tab count so a partially detached set
/// still preserves the
/// `Orders < Assets < Report < Alerts < News < CoreStatus < Log` relative order.
///
/// The order mirrors [`Shell::default_classic_center`] because both derive from the registry. A
/// saved layout whose `DOCK_VERSION` still matches is restored verbatim. After a version reset the
/// default strip uses this canonical order, while an intentionally remembered detached-panel
/// placement still takes priority when that panel is repinned.
fn dock_home_priority(name: &str) -> usize {
    let order = home_ordered_names();
    order
        .iter()
        .position(|n| *n == base(name))
        .unwrap_or(order.len())
}

/// MoonUI identifies a home strip by exact names, so include copies among its anchors.
fn home_anchors(names: &[String]) -> Vec<&str> {
    let home = home_ordered_names();
    home.iter()
        .copied()
        .chain(
            names
                .iter()
                .map(String::as_str)
                .filter(|n| base(n) != *n && home.contains(&base(n))),
        )
        .collect()
}

/// Return whether a `{group}:{panel}` placement key belongs to `group` exactly.
///
/// Group names are free text and may themselves contain `:`, so a prefix test would treat
/// `g:sub:Report` as belonging to `g`. Split at the final separator and compare the group half.
fn dock_placement_key_belongs_to(key: &str, group: &str) -> bool {
    key.rsplit_once(':').is_some_and(|(g, _)| g == group)
}

/// Look up the live panel in an existing dock dump, before removing any panels.
fn dumped_panel<'a>(state: &'a DockAreaState, name: &str) -> Option<&'a serde_json::Value> {
    fn walk<'a>(node: &'a PanelState, name: &str) -> Option<&'a serde_json::Value> {
        if node.panel_name == name
            && let PanelInfo::Panel(info) = &node.info
        {
            return Some(info);
        }
        node.children.iter().find_map(|child| walk(child, name))
    }
    walk(&state.center, name).or_else(|| {
        [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
            .find_map(|dock| walk(&dock.panel, name))
    })
}

/// Rebuild a docked-only Classic panel through the same registry factory `DockArea::load` uses.
fn rebuild_classic_named_panel(
    name: &str,
    group: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<Rc<dyn PanelView>> {
    log::warn!("classic dock reset: {name} missing from dock, rebuilding");
    match crate::persistence::dock_persist::panel_state_with_group(name, group).to_item(window, cx)
    {
        DockItem::Panel(panel) => Some(panel),
        _ => None,
    }
}

/// A Classic preset parks omitted views outside the dock. Reuse the exact instance on
/// explicit reopen so it keeps its selection and does not duplicate its subscriptions.
pub(super) fn take_parked_panel(
    parked: &mut Vec<Rc<dyn PanelView>>,
    name: &str,
    cx: &App,
) -> Option<Rc<dyn PanelView>> {
    let index = parked
        .iter()
        .position(|panel| panel.panel_name(cx).as_ref() == name)?;
    Some(parked.swap_remove(index))
}

/// Park a view outside the dock. Only the newest view of a panel is kept: a layout reset or a repin
/// builds a new one while an older one is still parked.
pub(super) fn park_panel(parked: &mut Vec<Rc<dyn PanelView>>, panel: Rc<dyn PanelView>, cx: &App) {
    let name = panel.panel_name(cx);
    parked.retain(|older| older.panel_name(cx) != name);
    parked.push(panel);
}

/// Reveal a docked or detached panel before considering building a new instance.
/// `detached` is given only while the panel lives in its own window.
pub(super) fn open_dock_panel(
    dock: &Entity<DockArea>,
    request: &DockOpenRequest,
    mode: WorkspaceMode,
    detached: Option<&Entity<Backend>>,
    build: impl FnOnce(&mut Window, &mut App) -> Rc<dyn PanelView>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = request.name;
    let names = dock.read(cx).topology_by_name(cx).panel_names();
    let docked = names.iter().any(|panel| panel == name);
    match open_action(mode, docked, detached.is_some()) {
        OpenAction::Drop => {}
        OpenAction::Leave => {
            if let Some(backend) = detached {
                detached::raise_existing(backend, &request.group, name, cx);
            }
        }
        OpenAction::Activate => dock.update(cx, |area, cx| {
            area.activate_panel_by_name(name, window, cx);
        }),
        OpenAction::Insert => {
            let panel = build(window, cx);
            match &request.strip {
                Some(strip) => tabs::append_to_strip(dock, strip, panel, window, cx),
                None => insert_beside_charts(dock, None, panel, window, cx),
            }
        }
    }
}

impl Shell {
    /// Build the first-run Classic centre: Charts left, Detects ~220px right, utility tabs ~220px below.
    ///
    /// `Shell::new` and Classic layout reset share this function so they cannot diverge.
    ///
    /// Args:
    ///     charts: Live or freshly built ChartTabs instance.
    ///     detects: Live or freshly built Detects instance.
    ///     bottom_tabs: Home-strip panels in [`home_ordered_names`] order, omitting detached ones.
    ///     weak: Owning DockArea, used to attach panels.
    ///     window: Group window required by MoonUI dock construction.
    ///     cx: App context used to attach panels.
    ///
    /// Returns:
    ///     The default Classic centre tree.
    pub(super) fn default_classic_center(
        charts: impl Into<Option<Rc<dyn PanelView>>>,
        detects: impl Into<Option<Rc<dyn PanelView>>>,
        bottom_tabs: Vec<Rc<dyn PanelView>>,
        weak: &WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> DockItem {
        let mut attached = |panel: Rc<dyn PanelView>| {
            panel.on_added_to(weak.clone(), window, cx);
            DockItem::panel(panel)
        };
        let top = match (charts.into(), detects.into()) {
            (Some(chart), Some(feed)) => DockItem::split_with_sizes(
                Axis::Horizontal,
                vec![attached(chart), attached(feed)],
                vec![None, Some(px(CLASSIC_PANEL_EXTENT))],
                weak,
                window,
                cx,
            ),
            (Some(panel), None) | (None, Some(panel)) => attached(panel),
            (None, None) => return DockItem::tabs(bottom_tabs, weak, window, cx),
        };
        if bottom_tabs.is_empty() {
            return top;
        }
        let bottom = DockItem::tabs(bottom_tabs, weak, window, cx);
        DockItem::split_with_sizes(
            Axis::Vertical,
            vec![top, bottom],
            vec![None, Some(px(CLASSIC_PANEL_EXTENT))],
            weak,
            window,
            cx,
        )
    }

    /// Detach the panels queued on `Backend`, through the same path the tab's double-click uses.
    ///
    /// Exists so something holding only a `Backend` can drive a detach — the UI event is otherwise
    /// the only way in. Drained beside the repins, on the same backend observation.
    pub(super) fn drain_panel_detach_requests(&mut self, cx: &mut Context<Self>) {
        let group = self.group.clone();
        let panels: Vec<String> = self.backend.update(cx, |b, _| {
            let mut mine = Vec::new();
            b.panel_detach_request.retain(|(g, p)| {
                if *g == group {
                    mine.push(p.clone());
                    false
                } else {
                    true
                }
            });
            mine
        });
        for panel in panels {
            // No gesture is behind a drained request, so nothing here may take the foreground.
            self.defer_detach_panel(panel, false, cx);
        }
    }

    /// Restore every detached panel that queued a repin for this Classic group window.
    ///
    /// Auto suspends ordinary detached windows without consuming their specs, so a request already
    /// queued at the mode boundary waits until Classic owns the dock again.
    pub(super) fn drain_repin_requests(&mut self, cx: &mut Context<Self>) {
        // Never repin while the application is quitting. A detached window dying with the process
        // is not the user returning its panel to the dock, but a repin reads exactly like one: it
        // docks the panel and CONSUMES its `DetachedSpec`, so the final save would persist the
        // panel docked and the next launch would lose the detachment. Detached charts guard the
        // same edge in `chart_tabs::windows::drain_chart_repin`.
        if self.backend.read(cx).quitting {
            return;
        }
        if self.applied_workspace_mode == moon_core::config::WorkspaceMode::AutoTrading {
            return;
        }
        let repins: Vec<String> = self.backend.update(cx, |b, _| {
            b.repin_request
                .extract_if(.., |(g, _)| *g == self.group)
                .map(|(_, panel)| panel)
                .collect()
        });
        if repins.is_empty() {
            return;
        }
        let shell = cx.entity().downgrade();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                for panel_name in repins {
                    let _ = shell.update(app, |this, cx| {
                        // Re-read the exit flag HERE too. Draining and restoring are separated by a
                        // deferred turn, and the quit can land inside it — the drain-time check
                        // alone would let a repin erase the `DetachedSpec` after the exit began.
                        if this.backend.read(cx).quitting {
                            return;
                        }
                        this.repin_panel(&panel_name, window, cx);
                    });
                }
            });
        });
    }

    /// Defer detaching one named panel while Classic owns the dock.
    ///
    /// Auto mode rejects the request before and after deferral so a queued action cannot create a
    /// window or mutate Classic detached persistence after a mode transition.
    ///
    /// Args:
    ///     panel_name: Dock panel to move into its own window.
    ///     activate: Whether a gesture asked for this. The tab double-click raises the new window;
    ///         the `Backend` drain does not, because no user is waiting to look at it.
    ///     cx: Shell context used to defer the detach into the owner window's update.
    pub(super) fn defer_detach_panel(
        &mut self,
        panel_name: String,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        if super::presets::windows::managed(self.backend.read(cx), &self.group) {
            self.detach_in_preset(panel_name, activate, cx);
            return;
        }
        if !crate::workspace::should_persist_normal_dock(
            self.backend.read(cx).workspace_mode(&self.group),
        ) {
            return;
        }
        let backend = self.backend.clone();
        let dock = self.dock.clone();
        let group = self.group.clone();
        let handle = self.window_handle;
        let shell = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                if !crate::workspace::should_persist_normal_dock(
                    backend.read(app).workspace_mode(&group),
                ) || super::presets::windows::managed(backend.read(app), &group)
                    || backend.read(app).preset_guards.blocked(&group) || app.has_active_drag() {
                    return;
                }
                // A detach deferred across the final save would create — and raise — a native window
                // during teardown, and its spec would never be written. Same gate the repin drain
                // and the detached respawn already carry.
                if backend.read(app).quitting {
                    return;
                }
                // Assets detaches like any other panel: open a per-group window, remove its tab,
                // and repin it when that window closes. Its separate all-cores window opens from
                // the panel toolbar button rather than a double-click.
                if !detached::supports_panel(&panel_name) {
                    return;
                }
                if backend.read(app).is_detached(&group, &panel_name) {
                    // The panel already has a window, and the user just asked for it again — which
                    // is what a person does when they cannot see it.
                    if activate {
                        detached::raise_existing(&backend, &group, &panel_name, app);
                    }
                    return;
                }
                let mut spec = detached::DetachedSpec::with_saved_geom(
                    &backend,
                    app,
                    group.clone(),
                    panel_name.clone(),
                );
                // The preset keeps the panel's slot while its window is open.
                let _ = shell.update(app, |this, cx| this.remember_before_detach(window, cx));
                // Capture placement before removal so restoration can return to the same location.
                // A split leaf records a split slot; a tab records its index. These stores are
                // mutually exclusive, so recording one clears the other; `None` changes neither.
                let key = format!("{group}:{panel_name}");
                let log_group = moon_core::feed::group_label(&group);
                if crate::diag::is_enabled() {
                    let outline = dock.update(app, |area, cx| tree_outline(&area.dump(cx).center));
                    dock_log(&format!("[dock] detach {log_group} panel={panel_name}: tree={outline}"));
                }
                let state = dock.read(app).dump(app);
                // The new window uses its own order. Keep only the dock's order for repinning.
                let dock_order = match base(&panel_name) {
                    "Orders" | "Alerts" => dumped_panel(&state, &panel_name)
                        .and_then(|info| info.get("column_order"))
                        .cloned(),
                    _ => None,
                };
                match captured_slot(
                    state,
                    &panel_name,
                    backend.read(app).manual_fits.get(&group),
                ) {
                    Some(DockSlot::Split(slot)) => {
                        dock_log(&format!(
                            "[dock] detach {log_group} panel={panel_name}: split index={} placement={} siblings={:?} slot_panels={:?}",
                            slot.index, slot.placement, slot.siblings, slot.slot_panels
                        ));
                        backend.update(app, |b, _| {
                            b.layout.dock_split_slot.insert(key.clone(), slot);
                            b.layout.dock_tab_index.remove(&key);
                            b.layout_dirty = true;
                        });
                    }
                    Some(DockSlot::Tab { ix, left }) => {
                        dock_log(&format!(
                            "[dock] detach {log_group} panel={panel_name}: tab ix={ix} left={:?}",
                            left.as_deref().unwrap_or("<leftmost>")
                        ));
                        backend.update(app, |b, _| {
                            b.layout.dock_tab_index.insert(key.clone(), ix);
                            // An empty string means leftmost; otherwise store the left neighbor name.
                            b.layout
                                .dock_tab_left
                                .insert(key.clone(), left.unwrap_or_default());
                            b.layout.dock_split_slot.remove(&key);
                            b.layout_dirty = true;
                        });
                    }
                    None => {
                        dock_log(&format!(
                            "[dock] detach {log_group} panel={panel_name}: no slot captured (panel not found in dock)"
                        ));
                    }
                }
                let owner = window.window_handle();
                // Captured here because this runs inside the owner window's update: its slot in
                // `cx.windows` is taken, so `spawn`'s `owner.update()` fallback resolves nothing and
                // macOS would place the panel on the primary display instead of this group's.
                let owner_display = crate::window::windowing::window_display_id(window, app);
                // `spawn` records the window handle on `Backend` itself, so every detach route
                // gets it and none has to remember.
                let detached_window =
                    match detached::spawn(app, &backend, &mut spec, Some(owner), owner_display) {
                        Ok(detached_window) => detached_window,
                        Err(err) => {
                            log::warn!(
                                "detach panel failed {} panel={}: {err:#}",
                                moon_core::feed::group_label(&group),
                                panel_name
                            );
                            return;
                        }
                    };
                dock.update(app, |area, cx| {
                    area.remove_panel_by_name(&panel_name, window, cx);
                });
                backend.update(app, |b, _| {
                    b.detached.push(spec);
                    b.detached_dirty = true;
                    if let Some(order) = dock_order {
                        let mut panel = crate::persistence::dock_persist::panel_state_with_group(
                            &panel_name,
                            &group,
                        );
                        if let PanelInfo::Panel(info) = &mut panel.info {
                            info["column_order"] = order;
                        }
                        b.dock_states
                            .entry(group.clone())
                            .or_default()
                            .hidden
                            .insert(panel_name.clone(), panel);
                        b.dock_dirty = true;
                    }
                    if let Some(fit) = b.manual_fits.get_mut(&group) {
                        fit.tab_removed(&panel_name);
                    }
                });
                // Remaining bases still describe the full row. Project the smaller membership
                // before its layout event can mistake the old pixels for a divider edit.
                if super::presets::bridge::marked(
                    &backend.read(app).presets,
                    &group,
                    moon_core::config::presets::PresetMode::Manual,
                ) {
                    let _ = shell.update(app, |this, cx| {
                        this.refit_dock(window, cx);
                        let state = this.dock.read(cx).dump(cx);
                        this.backend.update(cx, |b, _| b.store_manual_edit(group.clone(), state));
                    });
                }
                // Raised only after the move is complete, so the window the user is about to look at
                // is already backed by a recorded spec and an emptied dock slot. On macOS a window
                // created on another display otherwise stays hidden until the next app activation.
                if activate {
                    crate::window::windowing::activate_new_window(detached_window.into(), app);
                }
            });
        });
    }

    /// Remove on-demand panels and restore ordinary Classic panels to their home strip.
    pub(super) fn defer_restore_closed_panel(
        &mut self,
        panel_name: String,
        cx: &mut Context<Self>,
    ) {
        if !detached::supports_panel(&panel_name) {
            return;
        }
        let shell = cx.entity().downgrade();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                let _ = shell.update(app, |this, cx| {
                    if on_demand_panel(&panel_name).is_some() {
                        this.dock.update(cx, |dock, cx| {
                            dock.remove_panel_by_name(&panel_name, window, cx);
                        });
                        return;
                    }
                    // Closing a docked Classic panel resets its placement to the normal home strip.
                    let key = format!("{}:{panel_name}", this.group);
                    this.backend.update(cx, |backend, _| {
                        if backend.layout.dock_split_slot.remove(&key).is_some() {
                            backend.layout_dirty = true;
                        }
                    });
                    // The living view moves, with its filters, columns and sorting.
                    let panel = this.dock.update(cx, |dock, cx| {
                        dock.take_panel_by_name(&panel_name, window, cx)
                    });
                    if let Some(panel) = panel {
                        restore_panel_to_home_tabs(
                            &this.dock,
                            &this.backend,
                            &this.group,
                            panel,
                            false,
                            window,
                            cx,
                        );
                    }
                });
            });
        });
    }

    /// Return a panel whose window was closed to the currently visible Classic topology and drop
    /// its detached-window spec. The active preset knows the slot; the placement remembered at the
    /// detach serves a panel the preset does not have.
    ///
    /// Args:
    ///     panel_name: Stable dock persistence name to rebuild and insert.
    ///     window: Owning group window required by DockArea mutation APIs.
    ///     cx: Shell context used to update dock and persistence state.
    ///
    /// Returns:
    ///     Nothing; a missing panel factory leaves state unchanged.
    fn repin_panel(&mut self, panel_name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.redock_in_preset(panel_name, window, cx) {
            let Some(panel) =
                detached::build_panel(panel_name, &self.group, &self.backend, window, cx)
            else {
                return;
            };
            restore_panel_to_home_tabs(
                &self.dock,
                &self.backend,
                &self.group,
                panel,
                true,
                window,
                cx,
            );
        }
        let group = self.group.clone();
        self.backend.update(cx, |backend, _| {
            backend
                .detached
                .retain(|spec| !(spec.group == group && spec.panel == panel_name));
            backend.detached_dirty = true;
            if matches!(base(panel_name), "Orders" | "Alerts")
                && let Some(dock) = backend.dock_states.get_mut(&group)
            {
                backend.dock_dirty |= dock.hidden.remove(panel_name).is_some();
            }
        });
    }

    /// Rebuild this group's Classic dock as a first-run centre, reusing live panel instances.
    ///
    /// Saved `docks.json` state is discarded the same way a `DOCK_VERSION` mismatch is. ChartTabs
    /// is taken rather than rebuilt so open chart tabs survive. Detached panels stay detached.
    ///
    /// Args:
    ///     window: Owning group window required by DockArea mutation APIs.
    ///     cx: Shell context used to update dock and persistence state.
    ///
    /// Returns:
    ///     Nothing; a missing ChartTabs or Detects factory is confirmed BEFORE any panel leaves
    ///     the live dock and before the persisted layout is touched, so the reset simply does not
    ///     happen and both are left exactly as they were.
    pub(super) fn reset_classic_dock_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let group = self.group.clone();

        // Confirm ChartTabs and Detects resolve — live in the dock, or via the registry factory —
        // before taking anything. `dump` is a read, so a resolution failure here leaves the live
        // dock and `Backend`'s persisted layout untouched.
        let state = self.dock.update(cx, |dock, dock_cx| dock.dump(dock_cx));
        let charts_rebuilt = if dumped_panel(&state, "ChartTabs").is_some()
            || self.backend.read(cx).is_detached(&group, "ChartTabs")
        {
            None
        } else {
            let Some(panel) = rebuild_classic_named_panel("ChartTabs", &group, window, cx) else {
                return;
            };
            Some(panel)
        };
        let detects_rebuilt = if dumped_panel(&state, "Detects").is_some()
            || self.backend.read(cx).is_detached(&group, "Detects")
        {
            None
        } else {
            let Some(panel) = rebuild_classic_named_panel("Detects", &group, window, cx) else {
                return;
            };
            Some(panel)
        };

        // Both resolved: the destructive part can begin.
        self.backend.update(cx, |backend, _| {
            backend.dock_states.remove(&group);
            backend.dock_dirty = true;
            let before = backend.layout.dock_split_slot.len();
            backend
                .layout
                .dock_split_slot
                .retain(|key, _| !dock_placement_key_belongs_to(key, &group));
            if backend.layout.dock_split_slot.len() != before {
                backend.layout_dirty = true;
            }
        });

        let mut home = Vec::new();
        let (charts, detects) = self.dock.update(cx, |dock, dock_cx| {
            dock.clear_zoom(window, dock_cx);
            let charts =
                charts_rebuilt.or_else(|| dock.take_panel_by_name("ChartTabs", window, dock_cx));
            let detects =
                detects_rebuilt.or_else(|| dock.take_panel_by_name("Detects", window, dock_cx));
            for name in home_ordered_names() {
                home.push((*name, dock.take_panel_by_name(name, window, dock_cx)));
            }
            (charts, detects)
        });
        // A missing chart or feed can be owned by a different native window.

        let backend = self.backend.clone();
        let mut bottom_tabs = Vec::new();
        for (name, taken) in home {
            if let Some(panel) = taken {
                bottom_tabs.push(panel);
                continue;
            }
            if backend.read(cx).is_detached(&group, name) {
                continue;
            }
            if let Some(kind) = crate::panels::registry::find(name) {
                bottom_tabs.push(kind.build_docked(&backend, &group, None, window, cx));
            }
        }

        let weak = self.dock.downgrade();
        let center = Self::default_classic_center(charts, detects, bottom_tabs, &weak, window, cx);
        self.dock
            .update(cx, |area, cx| area.set_center(center, window, cx));
    }

    /// Remember where this group was left so it can reopen with the same geometry and state.
    pub(super) fn persist_group_geometry(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (bounds, maximized, fullscreen) =
            crate::window::windowing::window_persisted_bounds(window);
        // Identify the window's display by stable UUID. On macOS, x/y are relative to each screen
        // and cannot identify the display during restoration; see `GroupLayout::display_uuid`.
        // An unknown display means "unknown", not "moved to nowhere": macOS reports none for a
        // window whose screen is gone or mid-move, and persisting that erases the monitor memory
        // this very field exists to keep. Same rule the other window classes carry as
        // `GeomRect::keeping_display_of`.
        let display_uuid = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string())
            .or_else(|| {
                self.backend
                    .read(cx)
                    .layout
                    .groups
                    .get(&self.group)
                    .and_then(|previous| previous.display_uuid.clone())
            });
        let layout = GroupLayout {
            x: f32::from(bounds.origin.x) as i32,
            y: f32::from(bounds.origin.y) as i32,
            w: f32::from(bounds.size.width) as u32,
            h: f32::from(bounds.size.height) as u32,
            maximized,
            fullscreen,
            collapsed: false,
            tab: 0,
            dock_h: 220.0,
            orders_primary: 0,
            orders_newest_first: true,
            orders_only_current: false,
            orders_kind: 0,
            display_uuid,
        };
        let group = self.group.clone();
        self.backend.update(cx, |backend, _| {
            let changed = backend
                .layout
                .groups
                .get(&group)
                .map(|old| {
                    old.x != layout.x
                        || old.y != layout.y
                        || old.w != layout.w
                        || old.h != layout.h
                        || old.maximized != layout.maximized
                        || old.fullscreen != layout.fullscreen
                        || old.display_uuid != layout.display_uuid
                })
                .unwrap_or(true);
            if changed {
                backend.layout.groups.insert(group, layout);
                backend.layout_dirty = true;
            }
        });
    }
}

/// Return left-to-right names from the first tab strip containing any [`home_ordered_names`] panel.
///
/// This identifies the home strip for stable restoration relative to the remembered left neighbor.
fn strip_names(node: &PanelState) -> Option<Vec<String>> {
    if let PanelInfo::Tabs { .. } = &node.info {
        let names: Vec<String> = node.children.iter().map(|c| c.panel_name.clone()).collect();
        if names
            .iter()
            .any(|n| home_ordered_names().contains(&base(n)))
        {
            return Some(names);
        }
    }
    node.children.iter().find_map(strip_names)
}

/// Append one dock-diagnostic line to `logs/dock_diag.log` and the app log, but only when render
/// diagnostics are enabled (`channels.render`, same gate as `diag.rs`).
///
/// Gated because the debug binary is built for the `windows` subsystem (no console; `[profile.dev]`
/// disables debug assertions, so `not(debug_assertions)` holds even in debug): `[dock]` events reach
/// neither a redirected stderr nor a terminal — only the in-memory Log tab, which cannot be read
/// while a detached Log window is what is being reproduced. A per-line-flushed file is the only
/// channel that also survives a subsequent hang: the last line written localizes the freeze. Off by
/// default so ordinary detach/restore neither grows a file in the process CWD nor spams the Log tab.
fn dock_log(msg: &str) {
    if !crate::diag::is_enabled() {
        return;
    }
    log::info!("{msg}");
    moon_core::diagnostics::channel_line("dock_diag.log", msg);
}

/// Render a compact one-line outline of a dock subtree for diagnostics, e.g.
/// `Split(H)[Tabs[Orders,Log,Alerts], Panel(Report), Panel(Assets)]`.
///
/// Restoration bugs are position defects in a tree the static logs do not show, so a single
/// reproduction with the whole tree printed pins the exact node shape (a lone tab strip vs a
/// bare split leaf) that decides which restore path runs.
fn tree_outline(node: &PanelState) -> String {
    match &node.info {
        PanelInfo::Tabs { active_index } => {
            let kids: Vec<&str> = node
                .children
                .iter()
                .map(|c| c.panel_name.as_str())
                .collect();
            format!("Tabs@{active_index}[{}]", kids.join(","))
        }
        PanelInfo::Stack { axis, .. } => {
            let dir = if *axis == 0 { "H" } else { "V" };
            let kids: Vec<String> = node.children.iter().map(tree_outline).collect();
            format!("Split({dir})[{}]", kids.join(", "))
        }
        PanelInfo::Panel(_) if node.panel_name.is_empty() => "Panel(<empty>)".to_string(),
        PanelInfo::Panel(_) => format!("Panel({})", node.panel_name),
        PanelInfo::Tiles { .. } => {
            let kids: Vec<&str> = node
                .children
                .iter()
                .map(|c| c.panel_name.as_str())
                .collect();
            format!("Tiles[{}]", kids.join(","))
        }
    }
}

/// Insert `panel` at the split slot remembered when it was detached.
///
/// Returns:
///     `false`, leaving the dock alone, when nothing the panel stood beside is left.
fn insert_in_slot(
    area: &mut DockArea,
    slot: &DockSplitSlot,
    panel: Rc<dyn PanelView>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) -> bool {
    let placement = match slot.placement {
        1 => DockSplitPlacement::Right,
        2 => DockSplitPlacement::Top,
        3 => DockSplitPlacement::Bottom,
        _ => DockSplitPlacement::Left,
    };
    // A zero size means flex layout, represented by no fixed slot size.
    let panel_size = (slot.size > 0.0).then_some(slot.size);
    let sibling_size = (slot.sibling_size > 0.0).then_some(slot.sibling_size);
    // Fork work-around for `insert_panel_beside_sibling` Case 1: one sibling slot holding one
    // panel means the panel shared a TWO-slot split with a lone neighbor, which COLLAPSES on
    // detach — the neighbor is absorbed into a same-orientation parent split. Case 1 then
    // re-inserts by the STALE `index` (the panel's position in the vanished inner split),
    // landing it at the wrong end of the parent row (e.g. Report ahead of the Orders strip
    // instead of beside Assets). Passing NO anchors makes the fork skip Case 1 and take Case 2,
    // which wraps the neighbor and places the panel on `placement` — rebuilding the pair in
    // place. See docs-internal/FORK_BUGS.md.
    //
    // Scope is deliberately `slot_panels.len() == 1`, not merely `siblings.len() == 1`: a lone
    // neighbor PANEL makes Case 2's `smallest_subtree_with_all` resolve to exactly that leaf, so
    // the wrap is precise. A multi-panel neighbor slot could have been dragged apart while this
    // panel was detached, and forcing Case 2 there would wrap their smallest common ancestor (up
    // to the whole row) — a wider blast radius than the Case-1 mis-index. Those keep the old
    // path. `siblings.len() == 1` counts NAMED neighbor slots and assumes real panels are named
    // (an unnamed split leaf could undercount), which holds for every panel this app docks.
    let slot_panels: Vec<&str> = slot.slot_panels.iter().map(|s| s.as_str()).collect();
    let two_slot_single_neighbor = slot.siblings.len() == 1 && slot_panels.len() == 1;
    let anchors: Vec<&str> = if two_slot_single_neighbor {
        Vec::new()
    } else {
        slot.siblings.iter().map(|s| s.as_str()).collect()
    };
    // Call with anchors (normal Case-1-first path) or when deliberately forcing the wrap for a
    // single-neighbor collapse. A malformed persisted entry (`siblings` empty via serde default)
    // is refused, and the caller falls back to its own default place.
    (!anchors.is_empty() || two_slot_single_neighbor)
        && area.insert_panel_beside_sibling(
            panel,
            &anchors,
            &slot_panels,
            slot.index,
            placement,
            panel_size,
            sibling_size,
            window,
            cx,
        )
}

/// Return an on-demand panel to its remembered slot, else beside the charts, or an ordinary panel
/// to its saved slot, else to the home strip.
///
/// Args:
///     dock: Live group DockArea currently showing the normal topology.
///     backend: Shared panel factories and placement persistence.
///     group: Owning group name.
///     panel: The view to insert, not docked any more.
///     prefer_split: Whether a remembered split slot takes priority over home tabs.
///     window: Owning group window required by DockArea mutation APIs.
///     app: Application context used to insert the panel.
fn restore_panel_to_home_tabs(
    dock: &Entity<DockArea>,
    backend: &Entity<Backend>,
    group: &str,
    panel: Rc<dyn PanelView>,
    prefer_split: bool,
    window: &mut Window,
    app: &mut App,
) {
    let name = panel.panel_name(app);
    let panel_name = name.as_ref();
    let key = format!("{group}:{panel_name}");
    let log_group = moon_core::feed::group_label(group);
    dock_log(&format!(
        "[dock] restore {log_group} panel={panel_name}: begin (prefer_split={prefer_split})"
    ));
    let split = prefer_split
        .then(|| backend.read(app).layout.dock_split_slot.get(&key).cloned())
        .flatten();
    if on_demand_panel(panel_name).is_some() {
        let placed = dock.update(app, |area, cx| {
            area.remove_panel_by_name(panel_name, window, cx);
            split
                .as_ref()
                .is_some_and(|slot| insert_in_slot(area, slot, panel.clone(), window, cx))
        });
        if !placed {
            insert_beside_charts(dock, split.as_ref(), panel, window, app);
        }
        return;
    }
    // Restoration priority:
    //   1) for `prefer_split`, restore the split slot beside a surviving sibling;
    //   2) restore into the home tab strip relative to the remembered left neighbor, falling back
    //      to the saved tab index;
    //   3) use canonical home priority.
    // Closing a docked panel passes `prefer_split = false` and therefore resets it to the tab strip.
    // Insert helpers clamp indices or locate siblings. A failed split insertion falls through with
    // the same panel; cloned handles go into attempts while the original remains for fallback.
    let tab_ix = backend.read(app).layout.dock_tab_index.get(&key).copied();
    // Left neighbor at detach time: empty means leftmost, while `None` means it was not recorded.
    let tab_left = backend.read(app).layout.dock_tab_left.get(&key).cloned();
    // Dump the live home-strip order in a separate dock update, as `captured_slot` does. `dump`
    // traverses and reads every dock panel; running it inside the insertion update that mutates the
    // tree risks reentrancy or deadlock.
    let strip: Vec<String> = dock.update(app, |area, cx| {
        let state = area.dump(cx);
        strip_names(&state.center)
            .or_else(|| {
                state
                    .bottom_dock
                    .as_ref()
                    .and_then(|d| strip_names(&d.panel))
            })
            .or_else(|| state.left_dock.as_ref().and_then(|d| strip_names(&d.panel)))
            .or_else(|| {
                state
                    .right_dock
                    .as_ref()
                    .and_then(|d| strip_names(&d.panel))
            })
            .unwrap_or_default()
    });
    if crate::diag::is_enabled() {
        let before = dock.update(app, |area, cx| tree_outline(&area.dump(cx).center));
        dock_log(&format!(
            "[dock] restore {log_group} panel={panel_name}: strip={strip:?} tab_ix={tab_ix:?} left={:?} tree={before}",
            tab_left.as_deref()
        ));
    }
    dock.update(app, |area, cx| {
        area.remove_panel_by_name(panel_name, window, cx);
        if let Some(slot) = &split
            && insert_in_slot(area, slot, panel.clone(), window, cx)
        {
            dock_log(&format!(
                "[dock] restore {log_group} panel={panel_name}: placed beside sibling (split)"
            ));
            return;
        }
        // Compute the insertion index from the live strip and remembered left neighbor so changes
        // to the strip do not shift the intended location. A missing neighbor falls back to the raw
        // `tab_ix`, then canonical priority; an empty neighbor means index 0.
        let ix = match tab_left.as_deref() {
            Some("") => 0,
            Some(name) => strip
                .iter()
                .position(|n| n == name)
                .map(|p| p + 1)
                .or(tab_ix)
                .unwrap_or_else(|| dock_home_priority(panel_name)),
            None => tab_ix.unwrap_or_else(|| dock_home_priority(panel_name)),
        };
        dock_log(&format!("[dock] restore {log_group} panel={panel_name}: -> ix={ix}, inserting"));
        if !area.insert_panel_into_home_tabs(panel.clone(), ix, &home_anchors(&strip), window, cx) {
            dock_log(&format!(
                "[dock] restore {log_group} panel={panel_name}: home-tab insert failed, add_panel(Bottom) fallback"
            ));
            area.add_panel(panel, DockPlacement::Bottom, None, window, cx);
        }
        dock_log(&format!("[dock] restore {log_group} panel={panel_name}: inserted"));
    });
    if crate::diag::is_enabled() {
        let after = dock.update(app, |area, cx| tree_outline(&area.dump(cx).center));
        dock_log(&format!(
            "[dock] restore {log_group} panel={panel_name}: done tree={after}"
        ));
    }
}

/// Remembered dock placement used when restoring a panel.
enum DockSlot {
    /// The panel was a tab at `ix`, to the right of `left`.
    ///
    /// Restoration prefers the neighbor so it remains stable when the strip shifts. `None` means
    /// there was no named left neighbor.
    Tab { ix: usize, left: Option<String> },
    /// The panel was a standalone leaf in a split.
    ///
    /// `siblings` are anchors for finding the split, `slot_panels` identifies the complete adjacent
    /// slot to wrap after collapse, `index` is the original split position, `placement` is its side,
    /// and `size`/`sibling_size` preserve pixel proportions; zero means flex sizing.
    Split(DockSplitSlot),
}

/// Find `panel_name` placement by traversing a dock dump.
///
/// A standalone leaf directly in a split becomes [`DockSlot::Split`]; a tab becomes
/// [`DockSlot::Tab`]. All dock zones are searched in order and the first match wins.
fn captured_slot(
    mut state: DockAreaState,
    panel_name: &str,
    fit: Option<&super::presets::DockFit>,
) -> Option<DockSlot> {
    /// Return the first leaf-panel name in a subtree for use as a sibling anchor.
    fn first_panel_name(node: &PanelState) -> Option<String> {
        if matches!(node.info, PanelInfo::Panel(_)) && !node.panel_name.is_empty() {
            return Some(node.panel_name.clone());
        }
        node.children.iter().find_map(first_panel_name)
    }
    /// Collect every leaf-panel name in a subtree to identify the complete neighboring slot.
    fn collect_panel_names(node: &PanelState, out: &mut Vec<String>) {
        if matches!(node.info, PanelInfo::Panel(_)) && !node.panel_name.is_empty() {
            out.push(node.panel_name.clone());
        }
        for c in &node.children {
            collect_panel_names(c, out);
        }
    }
    fn walk(node: &PanelState, target: &str) -> Option<DockSlot> {
        match &node.info {
            PanelInfo::Tabs { .. } => {
                if let Some(ix) = node.children.iter().position(|c| c.panel_name == target) {
                    // Remember the named tab at ix - 1 for stable restoration, skipping empty names.
                    let left = ix.checked_sub(1).and_then(|j| {
                        node.children
                            .get(j)
                            .map(|c| c.panel_name.clone())
                            .filter(|n| !n.is_empty())
                    });
                    return Some(DockSlot::Tab { ix, left });
                }
            }
            PanelInfo::Stack { axis, sizes } => {
                // A standalone leaf directly in the split, rather than inside Tabs, is a split slot.
                for (i, child) in node.children.iter().enumerate() {
                    let is_leaf_target =
                        child.panel_name == target && matches!(child.info, PanelInfo::Panel(_));
                    if is_leaf_target {
                        let horizontal = *axis == 0;
                        // Use the adjacent slot as sibling and record the panel's side relative to it.
                        let (sib_ix, target_after) =
                            if i > 0 { (i - 1, true) } else { (i + 1, false) };
                        let placement = match (horizontal, target_after) {
                            (true, true) => 1,   // Right of sibling.
                            (true, false) => 0,  // Left of sibling.
                            (false, true) => 3,  // Below sibling.
                            (false, false) => 2, // Above sibling.
                        };
                        // Every other split child contributes an anchor for finding it on restore.
                        let siblings: Vec<String> = node
                            .children
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| *j != i)
                            .filter_map(|(_, c)| first_panel_name(c))
                            .collect();
                        if siblings.is_empty() {
                            return None;
                        }
                        // Capture the complete adjacent slot, which may itself be a nested split.
                        let mut slot_panels = Vec::new();
                        if let Some(sib) = node.children.get(sib_ix) {
                            collect_panel_names(sib, &mut slot_panels);
                        }
                        // Preserve pixel slot sizes and use zero to represent flex sizing.
                        let size = sizes.get(i).copied().unwrap_or(0.0);
                        let sibling_size = sizes.get(sib_ix).copied().unwrap_or(0.0);
                        return Some(DockSlot::Split(DockSplitSlot {
                            siblings,
                            slot_panels,
                            index: i,
                            placement,
                            size,
                            sibling_size,
                        }));
                    }
                }
            }
            _ => {}
        }
        node.children.iter().find_map(|c| walk(c, target))
    }
    if let Some(fit) = fit {
        fit.restore(&mut state);
    }
    walk(&state.center, panel_name)
        .or_else(|| {
            state
                .bottom_dock
                .as_ref()
                .and_then(|d| walk(&d.panel, panel_name))
        })
        .or_else(|| {
            state
                .left_dock
                .as_ref()
                .and_then(|d| walk(&d.panel, panel_name))
        })
        .or_else(|| {
            state
                .right_dock
                .as_ref()
                .and_then(|d| walk(&d.panel, panel_name))
        })
}

#[cfg(test)]
mod tests;
