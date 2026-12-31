//! Independent Classic/shared-Auto dock layouts, all-core navigation rail, and chart reveal.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::{
    AUTO_WORKSPACE_RAIL_WIDTH_MAX, AUTO_WORKSPACE_RAIL_WIDTH_MIN, WorkspaceMode,
};
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;
use moon_ui::{
    DockTopologyByName, DockTopologyNode, MoonBackgroundPolicy, MoonBadge, MoonBadgeVariant,
    MoonDisclosure, MoonPalette, MoonScrollbarVisibility, MoonVirtualList, PanelView, h_flex,
    moon_h_resizable, moon_resizable_panel, v_flex,
};
use rust_i18n::t;

use super::Shell;
use super::presets::bridge;
use crate::controls::core_run::{RunKey, RunScope, RunSlots, run_cell, run_cell_with_status};
use crate::workspace::{
    RosterSectionHeading, RosterServer, WorkspaceCoreStatus, WorkspaceNavigationAction,
    WorkspaceRailDensity, WorkspaceRosterInput, WorkspaceRosterRow, WorkspaceRosterServer,
};
use crate::{Backend, design};
use moon_core::config::presets::{PresetMode, ids::kind_of};

/// MoonUI otherwise appends omitted live panels to the new layout. Park them so
/// returning to Classic or a larger Auto preset can reuse the exact same views.
pub(in crate::shell) fn park_omitted(
    dock: &mut moon_ui::DockArea,
    topology: &DockTopologyByName,
    retained: &mut Vec<Rc<dyn PanelView>>,
    window: &mut Window,
    cx: &mut Context<moon_ui::DockArea>,
) {
    park_for_layout(dock, topology, retained, false, window, cx);
}

/// An empty editor layout deliberately suspends every panel, including ordinary Auto tabs.
fn park_for_layout(
    dock: &mut moon_ui::DockArea,
    topology: &DockTopologyByName,
    retained: &mut Vec<Rc<dyn PanelView>>,
    marked: bool,
    window: &mut Window,
    cx: &mut Context<moon_ui::DockArea>,
) {
    let requested = topology.panel_names();
    if requested.is_empty() && !marked {
        return;
    }
    // An unmarked Auto layout never shows a Classic-only panel, so one that a stale
    // topology names stays parked.
    retained.retain(|p| {
        let panel_name = p.panel_name(cx);
        (!marked && auto_classic_only_panel_names().contains(&panel_name.as_ref()))
            || !requested.iter().any(|name| name == panel_name.as_ref())
    });
    for name in dock.topology_by_name(cx).panel_names() {
        if !requested.contains(&name)
            && let Some(panel) = dock.take_panel_by_name(&name, window, cx)
        {
            if marked {
                super::docks::park_panel(retained, panel, cx);
            } else {
                retained.push(panel);
            }
        }
    }
}

/// Rank both status lists only when at least one list can change order.
pub(super) fn sort_status_lists<A, B>(
    down: &mut [A],
    report_sync: &mut [B],
    key_a: impl Fn(&A) -> CoreId,
    key_b: impl Fn(&B) -> CoreId,
    make_order: impl FnOnce() -> moon_core::session::core_order::CoreOrder,
) {
    if down.len() > 1 || report_sync.len() > 1 {
        let order = make_order();
        order.sort_by(down, key_a);
        order.sort_by(report_sync, key_b);
    }
}

/// Build and filter canonically ordered rail facts from explicit snapshot accessors.
fn rail_inputs<'a, 'b>(
    fleet: &'a [moon_core::config::ServerConfig],
    order: &moon_core::session::core_order::CoreOrder,
    live: impl IntoIterator<Item = (CoreId, &'a str)>,
    get_core: impl Fn(CoreId) -> Option<&'b moon_core::session::store::CoreData>,
    get_venue: impl Fn(&moon_core::config::ServerConfig) -> Option<CoreVenue>,
    availability: impl Fn(
        &str,
        Option<&moon_core::config::ServerConfig>,
        bool,
    ) -> crate::workspace::WorkspaceCoreAvailability,
    machine: impl Fn(&moon_core::config::ServerConfig) -> Option<std::net::IpAddr>,
) -> Vec<WorkspaceRosterInput> {
    let mut servers: Vec<&moon_core::config::ServerConfig> = fleet.iter().collect();
    order.sort_by(&mut servers, |server| server.id);
    let live = crate::backend::WorkspaceLiveIndex::new(fleet, live);
    let is_ready = |id| get_core(id).is_some_and(|core| core.status == ConnStatus::Ready);
    // Fed the WHOLE fleet: hidden cores still contribute transport evidence.
    let modes = crate::conn_diag::FleetModeIndex::new(fleet, is_ready);
    servers.retain(|server| live.displayed(Some(WorkspaceMode::AutoTrading), server.id));
    servers
        .into_iter()
        .map(|server| {
            let core = get_core(server.id);
            let resolved = live.server(&server.group, server.id);
            WorkspaceRosterInput {
                core: server.id,
                name: server.name.clone(),
                group: server.group.clone(),
                venue: get_venue(server),
                availability: availability(
                    &server.group,
                    resolved,
                    live.live(&server.group, server.id),
                ),
                ready: is_ready(server.id),
                connection: core.map(|core| core.status.clone()),
                startup: core.map(|core| core.startup).unwrap_or_default(),
                fault: core.and_then(|core| core.fault.clone()),
                mode_suggestion: modes.suggestion(server.id),
                server: machine(server),
            }
        })
        .collect()
}

mod editor;
mod rail_item;
mod rail_model;
mod status;
pub(super) mod topology;
mod window_sync;
pub(super) use editor::EditorState;

use {rail_item::*, rail_model::*, status::*, topology::*};

pub(super) use rail_model::{RailMemo, width_beside_rail};

pub(super) use topology::{
    auto_workspace_tab_to_persist, auto_workspace_topology_is_persistable, rehome_auto_panel,
    resolved_auto_workspace_tab,
};

impl Shell {
    /// Transform the single live DockArea between independent Classic and shared Auto layouts.
    ///
    /// Args:
    ///     mode: Persisted desired workspace mode for this group.
    ///     window: Owning window required for panel activation synchronization.
    ///     cx: Shell context used for the dock update.
    ///
    /// Returns:
    ///     Nothing; local panel identities survive both name-based transformations.
    pub(super) fn apply_workspace_mode(
        &mut self,
        mode: WorkspaceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if mode == self.applied_workspace_mode {
            return;
        }
        // A retained dock can change the active rows without changing a single Lite field.
        // Detached headers observe this channel separately from the group's own shell.
        crate::chrome::lite::publish_change(cx);
        match mode {
            WorkspaceMode::AutoTrading => {
                self.start_exchange_logo_prewarm(cx);
                if let Some(tree) = self.auto_wish(cx) {
                    self.enter_editor_auto(tree, window, cx);
                    cx.notify();
                    return;
                }
                let classic = self.dock.read(cx).named_layout(cx);
                let classic_panel_names = classic.panel_names();
                let detached_names = auto_only_detached_panel_names(
                    &self.group,
                    &classic_panel_names,
                    &self.backend.read(cx).detached,
                );
                let mut auto_only_panels = detached_names
                    .iter()
                    .filter_map(|name| {
                        crate::window::detached::build_panel(
                            name,
                            &self.group,
                            &self.backend,
                            window,
                            cx,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut topology = self
                    .backend
                    .read(cx)
                    .auto_dock_topology()
                    .cloned()
                    .unwrap_or_else(default_auto_workspace_topology);
                self.push_missing_auto_topology_panels(
                    &topology,
                    &mut auto_only_panels,
                    window,
                    cx,
                );
                let active_panel = {
                    let backend = self.backend.read(cx);
                    resolved_auto_workspace_tab(backend.auto_workspace_tab(&self.group)).to_string()
                };
                // The Classic dock had no rail beside it, so its size is not this dock's.
                self.dock_extent.set(Size::default());
                // fit_shared discards local clamps but keeps the original fractions
                // of unchanged bases while this window was in Classic. The saved shares come
                // first: they restore a restart and any change another window made meanwhile.
                let shares = self.backend.read(cx).auto_dock_shares().to_vec();
                self.auto_fit.adopt(&shares);
                self.fit_auto_topology(&mut topology, window);
                let guard_generation = self.begin_auto_topology_application();
                let classic_only_panels = self.dock.update(cx, |dock, dock_cx| {
                    let mut classic_only_panels = auto_classic_only_panel_names()
                        .iter()
                        .filter_map(|panel_name| {
                            dock.take_panel_by_name(panel_name, window, dock_cx)
                        })
                        .collect::<Vec<_>>();
                    park_omitted(dock, &topology, &mut classic_only_panels, window, dock_cx);
                    dock.set_layout_editable(true, dock_cx);
                    dock.set_detach_allowed(false, dock_cx);
                    dock.set_close_allowed(true, dock_cx);
                    dock.apply_topology_by_name(
                        &topology,
                        auto_only_panels.clone(),
                        window,
                        dock_cx,
                    );
                    dock.set_pinned_leading_panels(vec!["ChartTabs".into()], dock_cx);
                    // Activating a tab also opens its side dock. Restore only visible roots.
                    let mut visible = topology.clone();
                    for side in [&mut visible.left, &mut visible.right, &mut visible.bottom] {
                        if side.as_ref().is_some_and(|s| !s.open) {
                            *side = None;
                        }
                    }
                    let names = visible.panel_names();
                    let activated = names.contains(&active_panel)
                        && dock.activate_panel_by_name(&active_panel, window, dock_cx);
                    if let Some(fallback) = auto_workspace_activation_fallback(activated)
                        && names.iter().any(|name| name == fallback)
                    {
                        dock.activate_panel_by_name(fallback, window, dock_cx);
                    }
                    classic_only_panels
                });
                let actual = self
                    .auto_fit
                    .preferred_topology(self.dock.read(cx).topology_by_name(cx));
                let changed = self.backend.update(cx, |backend, backend_cx| {
                    backend.reconcile_auto_dock_topology(actual, backend_cx)
                });
                if changed {
                    self.save_auto_shares(cx);
                }
                self.suspend_detached(cx);
                self.classic_dock_layout = Some(classic);
                self.classic_only_panels = classic_only_panels;
                self.auto_only_panels = auto_only_panels;
                self.header_core_selector_open = false;
                self.applied_workspace_mode = WorkspaceMode::AutoTrading;
                self.finish_auto_topology_application(guard_generation, cx);
            }
            WorkspaceMode::Classic => {
                let guard_generation = self.begin_auto_topology_application();
                let classic = self.classic_dock_layout.take();
                self.editor.parked_charts = self.chart_hosts.clone().unwrap_or_default();
                if let Some(layout) = &classic {
                    self.park_auto_copies(layout, window, cx);
                }
                self.dock.update(cx, |dock, dock_cx| {
                    dock.set_pinned_leading_panels(Vec::new(), dock_cx);
                    dock.set_detach_allowed(true, dock_cx);
                    dock.set_close_allowed(true, dock_cx);
                    dock.set_layout_editable(true, dock_cx);
                    if let Some(classic) = classic.as_ref() {
                        dock.apply_named_layout(
                            classic,
                            self.classic_only_panels.clone(),
                            window,
                            dock_cx,
                        );
                    }
                });
                self.finish_auto_topology_application(guard_generation, cx);
                self.classic_only_panels.clear();
                self.auto_only_panels.clear();
                // The rail's ⚙ popup lives only in Auto. Leaving with it open removes it with the
                // rail and reports no close, so the flag would survive and the popup would be
                // standing open on the next return — where the first ⚙ click shuts it instead.
                self.rail_settings_open = false;
                self.applied_workspace_mode = WorkspaceMode::Classic;
                // The rail may have changed size while the Classic layout was parked.
                self.dock_extent.set(Size::default());
                crate::window::detached::respawn_all(&self.backend, cx);
            }
        }
        cx.notify();
    }

    /// Re-home Auto panels through the topology setter. Classic-only panels have no Auto slot.
    ///
    /// `set_auto_dock_topology` unlocks an authority locked by an unreadable `auto_dock.json`
    /// as well as marking it dirty; a close click is a user edit, so it must not go through
    /// `reconcile_auto_dock_topology`.
    ///
    /// Args:
    ///     panel_name: Stable panel name carried by `DockEvent::PanelCloseRequested`.
    ///     cx: Shell context used to read and write the shared Auto topology authority.
    ///
    /// Returns:
    ///     Nothing; Classic mode, ineligible names, and an already-home panel are no-ops.
    pub(super) fn rehome_auto_panel_from_user(&mut self, panel_name: &str, cx: &mut Context<Self>) {
        if self.applied_workspace_mode != WorkspaceMode::AutoTrading {
            return;
        }
        if let Some(mut tree) = self.auto_wish(cx) {
            tree.retain_panels(|name| name != panel_name);
            self.publish_editor_auto(tree, cx);
            return;
        }
        let topology = self
            .backend
            .read(cx)
            .auto_dock_topology()
            .cloned()
            .unwrap_or_else(default_auto_workspace_topology);
        let next = rehome_auto_panel(topology.clone(), panel_name);
        if next != topology {
            self.backend.update(cx, |backend, backend_cx| {
                backend.set_auto_dock_topology(next, backend_cx);
            });
        }
    }

    /// Apply the latest shared Auto topology to this Shell's local panel instances.
    ///
    /// Args:
    ///     reveal: Unseen Auto surface to make present before the caller activates it.
    ///     window: Owning group window required by DockArea synchronization.
    ///     cx: Shell context used to read the authority and update the dock.
    ///
    /// Returns:
    ///     Nothing; Classic Shells ignore Auto-layout broadcasts. A reveal that names a panel
    ///     missing from the saved topology inserts that name once and builds a live instance when
    ///     the dock does not already own one, so activation is not a discarded no-op.
    pub(super) fn sync_auto_dock_topology(
        &mut self,
        reveal: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.applied_workspace_mode != WorkspaceMode::AutoTrading {
            return;
        }
        if bridge::marked(
            &self.backend.read(cx).presets,
            &self.group,
            PresetMode::Auto,
        ) {
            if let Some(tree) = self.auto_wish(cx) {
                self.sync_editor_auto(tree, reveal, false, window, cx);
            }
            return;
        }
        let Some(original) = self.backend.read(cx).auto_dock_topology().cloned() else {
            return;
        };
        let mut topology = original.clone();
        let mut extra = self.auto_only_panels.clone();
        if let Some(panel_name) = reveal {
            ensure_auto_topology_contains_panel(&mut topology, panel_name);
        }
        self.push_missing_auto_topology_panels(&topology, &mut extra, window, cx);
        self.fit_auto_topology(&mut topology, window);
        let guard_generation = self.begin_auto_topology_application();
        self.dock.update(cx, |dock, dock_cx| {
            dock.set_pinned_leading_panels(vec!["ChartTabs".into()], dock_cx);
            park_omitted(
                dock,
                &topology,
                &mut self.classic_only_panels,
                window,
                dock_cx,
            );
            dock.apply_topology_by_name(&topology, extra, window, dock_cx);
        });
        let repaired = self
            .auto_fit
            .preferred_topology(self.dock.read(cx).topology_by_name(cx));
        if repaired != original {
            self.backend.update(cx, |backend, backend_cx| {
                backend.reconcile_auto_dock_topology(repaired, backend_cx);
            });
            self.save_auto_shares(cx);
        }
        self.finish_auto_topology_application(guard_generation, cx);
    }

    /// Build Auto-eligible panels named by `topology` but missing from this dock.
    ///
    /// MoonUI discards unknown topology names, so a saved or just-injected Assets surface cannot
    /// activate until a live identity exists. Only the editor admits kinds beyond the legacy list.
    fn push_missing_auto_topology_panels(
        &self,
        topology: &DockTopologyByName,
        extra: &mut Vec<Rc<dyn PanelView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = self.dock.read(cx).topology_by_name(cx).panel_names();
        let marked = bridge::marked(
            &self.backend.read(cx).presets,
            &self.group,
            PresetMode::Auto,
        );
        let requested = topology.panel_names();
        extra.retain(|panel| {
            requested
                .iter()
                .any(|name| name == panel.panel_name(cx).as_ref())
                && !live
                    .iter()
                    .any(|name| name == panel.panel_name(cx).as_ref())
        });
        for name in requested {
            if !(AUTO_PANEL_ORDER.contains(&name.as_str()) || marked && kind_of(&name).is_some()) {
                continue;
            }
            if live.iter().any(|existing| existing == &name) {
                continue;
            }
            if extra
                .iter()
                .any(|panel| panel.panel_name(cx).as_ref() == name)
            {
                continue;
            }
            if let Some(panel) = self
                .preset_hidden
                .iter()
                .chain(&self.classic_only_panels)
                .find(|p| p.panel_name(cx).as_ref() == name)
            {
                extra.push(panel.clone());
            } else if let Some(saved) = self
                .backend
                .read(cx)
                .dock_states
                .get(&self.group)
                .and_then(|d| d.hidden.get(&name))
                .cloned()
                && let moon_ui::DockItem::Panel(panel) = saved.to_item(window, cx)
            {
                extra.push(panel);
            } else if let Some(panel) =
                crate::window::detached::build_panel(&name, &self.group, &self.backend, window, cx)
            {
                extra.push(panel);
            } else if (marked || matches!(name.as_str(), "Detects" | "ChartTabs"))
                && let moon_ui::DockItem::Panel(panel) =
                    crate::persistence::dock_persist::panel_state_with_group(&name, &self.group)
                        .to_item(window, cx)
            {
                extra.push(panel);
            }
        }
    }

    /// Open or close the rail's ⚙ popup.
    ///
    /// The already-closed guard mirrors the quiet popup's: `Popover` reports `false` twice when the
    /// trigger is clicked while open, and the second report would cost a repaint for nothing.
    ///
    /// Args:
    ///     open: Whether the popup should be showing.
    ///     cx: Shell context used to repaint.
    pub(super) fn set_rail_settings_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.rail_settings_open == open {
            return;
        }
        self.rail_settings_open = open;
        cx.notify();
    }

    /// Fit shared preferred sizes independently for each Auto window.
    fn fit_auto_topology(&mut self, tree: &mut moon_ui::DockTopologyByName, window: &Window) {
        let extent = |size: Size<Pixels>| [size.width.into(), size.height.into()];
        self.auto_fit.fit_host(
            tree,
            extent(self.dock_extent.get()),
            extent(window.viewport_size()),
        );
    }

    /// Dock size once the rail takes its next width, so that a preset's columns are sized for
    /// the dock they will stand in. An unmeasured dock keeps the caller's fallback.
    pub(super) fn extent_beside_rail(
        &self,
        extent: [f32; 2],
        next: f32,
        window: &Window,
        cx: &App,
    ) -> [f32; 2] {
        if self.dock_extent.get().width <= px(0.) {
            return extent;
        }
        let current = self.backend.read(cx).auto_workspace_rail_width();
        let scale = design::ui_value(cx, 1.0).max(0.01);
        let chrome = f32::from(window.viewport_size().width);
        [
            width_beside_rail(extent[0], current, next, chrome, scale),
            extent[1],
        ]
    }

    /// Save the shares beside the shared layout this window has just changed.
    pub(super) fn save_auto_shares(&self, cx: &mut Context<Self>) {
        let shares = self.auto_fit.shares();
        self.backend
            .update(cx, |backend, _| backend.set_auto_dock_shares(shares));
    }

    /// A user drag can resize a nested split without changing the outer host.
    /// Hold the guard until GPUI delivers the layout events generated by this fit.
    pub(super) fn refit_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.dock_extent.get();
        if size.width <= px(0.) || size.height <= px(0.) {
            return;
        }
        let classic = self.applied_workspace_mode == WorkspaceMode::Classic;
        if self.refit_editor([size.width.into(), size.height.into()], window, cx) {
            return;
        }
        let mut fit = if classic {
            self.backend
                .read(cx)
                .manual_fits
                .get(&self.group)
                .cloned()
                .unwrap_or_default()
        } else {
            std::mem::take(&mut self.auto_fit)
        };
        let generation = self.begin_auto_topology_application();
        self.dock.update(cx, |dock, app| {
            super::presets::sections::manual_dock::refit(
                &mut fit,
                dock,
                [size.width.into(), size.height.into()],
                window,
                app,
            );
        });
        if classic {
            self.backend.update(cx, |b, _| {
                b.manual_fits.insert(self.group.clone(), fit);
            });
        } else {
            self.auto_fit = fit;
        }
        self.finish_auto_topology_application(generation, cx);
    }

    /// Render the current workspace body: unchanged Classic dock or Auto rail plus the same dock.
    ///
    /// Args:
    ///     chrome_width: Current rendered window width used by the responsive rail policy.
    ///     p: Active Moon palette.
    ///     cx: Shell context used to derive the live all-config roster.
    ///
    /// Returns:
    ///     Complete body element between toolbar and status bar.
    pub(super) fn workspace_body(
        &mut self,
        chrome_width: f32,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let extent = self.dock_extent.clone();
        let shell = cx.weak_entity();
        let measured_host = dock_host(self.dock.clone()).child(
            canvas(
                move |bounds, window, _| {
                    let size = bounds.size;
                    if extent.replace(size) != size && !bounds.is_empty() {
                        // Changing dock entities during prepaint invalidates the frame being drawn.
                        window.on_next_frame(move |window, app| {
                            let _ = shell.update(app, |this, cx| {
                                if this.dock_extent.get() == size {
                                    // An open picker compared the layout at the previous size.
                                    if this.picker.invalidate() {
                                        cx.notify();
                                    }
                                    this.refit_dock(window, cx);
                                }
                            });
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        if self.applied_workspace_mode == WorkspaceMode::Classic {
            return measured_host.into_any_element();
        }

        let scale = design::ui_value(cx, 1.0).max(0.01);
        let state_id = ElementId::from(SharedString::from(format!(
            "workspace-resizable-{}",
            self.group
        )));
        let preferred = self.backend.read(cx).auto_workspace_rail_width();
        let rail_width = fitted_auto_rail_width(preferred, chrome_width, scale);
        let resize_state = self.rail_split.at(chrome_width, rail_width * scale, cx);
        let density = crate::workspace::workspace_rail_density(rail_width);
        let max_rail_width =
            fitted_auto_rail_width(AUTO_WORKSPACE_RAIL_WIDTH_MAX, chrome_width, scale);
        let backend = self.backend.clone();
        moon_h_resizable(state_id)
            .with_state(resize_state)
            .on_resize(move |state, window, cx| {
                if crate::shell::editor::gate::is_edited(backend.read(cx), window.window_handle()) {
                    return;
                }
                let _stall =
                    crate::diag::stall::span(crate::diag::stall::StallKind::Resize, "splitter");
                let scale = design::ui_value(cx, 1.0).max(0.01);
                let Some(width) = state
                    .read(cx)
                    .sizes()
                    .first()
                    .map(|width| width.as_f32() / scale)
                else {
                    return;
                };
                backend.update(cx, |backend, backend_cx| {
                    backend.set_auto_workspace_rail_width(width, backend_cx);
                });
            })
            .child(
                moon_resizable_panel()
                    .size(design::ui_px(cx, rail_width))
                    .size_range(
                        design::ui_px(cx, AUTO_WORKSPACE_RAIL_WIDTH_MIN)
                            ..design::ui_px(cx, max_rail_width),
                    )
                    .flex_none()
                    .child(self.workspace_rail(density, p, window, cx)),
            )
            .child(moon_resizable_panel().child(measured_host))
            .into_any_element()
    }

    /// Keep the list's scroll state and its summary tooltip scoped to the same group.
    fn rail_ids(&self) -> (String, SharedString) {
        (
            format!("workspace-rail-{}", self.group),
            SharedString::from(format!("workspace-summary-{}", self.group)),
        )
    }

    /// Render the application-wide virtualized core rail for one Auto group window.
    ///
    /// Under the Flat skin the rail is a recessed `gutter` strip with a solid edge. Under Facet it
    /// paints no fill and stands on the window's own ground, and its edge and the rule under the
    /// summary fade toward their ends.
    ///
    /// Args:
    ///     density: Full, compact, or icon rung chosen from the body width.
    ///     p: Active Moon palette.
    ///     cx: Shell context used to read configured and live core state.
    ///
    /// Returns:
    ///     Full-width rail panel with summary, current-group Overview, and the cores grouped by
    ///     server and/or exchange as the ⚙ popup asks.
    pub(super) fn workspace_rail(
        &self,
        density: WorkspaceRailDensity,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let backend = self.backend.read(cx);
        let prefs = rail_settings::RailPrefs::restore(&backend.layout);
        let logos_ready = self.exchange_logos_ready;
        let locale = rust_i18n::locale();
        let live = backend
            .session
            .sessions()
            .iter()
            .map(|session| (session.id, session.group.as_str()));
        let availability = |server: &moon_core::config::ServerConfig| {
            backend.workspace_core_availability_resolved(&server.group, Some(server), false)
        };
        let inputs = RailInputs {
            config: &backend.config,
            store: backend.session.store(),
            venues: backend.session.core_venues(),
            group: &self.group,
            selected: backend.valid_auto_workspace_core(&self.group),
            grouping: prefs.grouping(),
            server_names: &backend.layout.core_server_names,
            availability: &availability,
            locale: locale.as_ref(),
            logos_ready,
            folded: backend.auto_workspace_rail_folded(),
        };
        let roster = self
            .rail_model
            .borrow_mut()
            .resolve(&inputs, live.clone(), || {
                let order = moon_core::session::core_order::CoreOrder::new(&backend.config);
                let venues = backend.session.core_venues();
                let store = backend.session.store();
                let configured_total = backend.config.servers.len();
                // Each core's machine, resolved on a model miss and only while server grouping is on:
                // the fallback inside `core_machine` decodes a key.
                let machines: HashMap<CoreId, std::net::IpAddr> = if prefs.group_by_server {
                    backend
                        .config
                        .servers
                        .iter()
                        .filter_map(|server| {
                            core_machine(server, store.core(server.id)).map(|ip| (server.id, ip))
                        })
                        .collect()
                } else {
                    HashMap::new()
                };
                let roster_inputs = rail_inputs(
                    &backend.config.servers,
                    &order,
                    live,
                    |id| store.core(id),
                    |server| venues.get(&server.id).cloned(),
                    |group, server, live| {
                        backend.workspace_core_availability_resolved(group, server, live)
                    },
                    |server| machines.get(&server.id).copied(),
                );
                let roster = crate::workspace::derive_workspace_roster(
                    &roster_inputs,
                    &self.group,
                    inputs.selected,
                    configured_total,
                    prefs.grouping(),
                );
                // The order `Server N` numbers machines in. Feed-reported addresses first, in address
                // order, across the whole fleet rather than this rail's membership filter: that is
                // exactly what Core Status ranks when it shows the fleet, so a machine reads the same
                // number in both. Machines only a configuration names (offline cores) follow them,
                // numbered after every machine Core Status can show, so they never shift its numbers.
                let (server_order, server_names) = if prefs.group_by_server {
                    let mut reported =
                        crate::panels::reported_server_addresses(&backend.config, store);
                    let mut configured: Vec<std::net::IpAddr> = machines
                        .values()
                        .copied()
                        .filter(|ip| reported.binary_search(ip).is_err())
                        .collect();
                    configured.sort_unstable();
                    configured.dedup();
                    reported.extend(configured);
                    (reported, backend.layout.core_server_names.clone())
                } else {
                    Default::default()
                };
                let mut items = vec![RailItem::Overview {
                    selected: roster.overview_selected,
                }];
                // Linear: a fleet spans a handful of machines, and this runs once per server heading.
                let ordinal = |address| {
                    server_order
                        .iter()
                        .position(|candidate| *candidate == address)
                        .map_or(0, |index| index + 1)
                };
                append_roster_items(
                    &mut items,
                    roster.servers,
                    |server| match server {
                        RosterServer::Address(address) => {
                            let label = crate::panels::server_display_name(
                                address,
                                ordinal(address),
                                &server_names,
                            );
                            // Icon density has room for one glyph. Every default name starts "Server", so
                            // the glyph is its number there; a custom name keeps its own first letter.
                            let short = if server_names.contains_key(&address.to_string()) {
                                label.chars().next().unwrap_or('?').to_string()
                            } else {
                                ordinal(address).to_string()
                            };
                            (SharedString::from(label), SharedString::from(short))
                        }
                        RosterServer::Unknown => (
                            SharedString::from(t!("workspace.server_unknown")),
                            SharedString::from("?"),
                        ),
                    },
                    // The ordinal, not the address: element ids surface in the UI atlas, and an address
                    // there would publish where the user's cores live.
                    |server| match server {
                        RosterServer::Address(address) => ordinal(address).to_string(),
                        RosterServer::Unknown => "unknown".to_string(),
                    },
                    |venue| {
                        logos_ready
                            .then_some(venue)
                            .flatten()
                            .and_then(|venue| venue.brand())
                            .and_then(crate::media::exchange_logos::exchange_logo)
                    },
                    inputs.folded,
                );
                RailModel {
                    items: items.into(),
                    summary: roster.summary,
                }
            });
        // Run controls follow their own revisions, independent of the roster.
        // A pending command also has a wall-clock expiry between notifications.
        let key = (self.can_replay_regions(window, cx)
            && !self.rail_settings_open
            && backend.run_pending.is_empty())
        .then(|| {
            let cores = backend.config.servers.iter().map(|server| server.id);
            let revision = crate::controls::core_run::run_scope_rev(&self.backend, cores, cx);
            (
                super::regions::Snapshot(roster.clone()),
                backend.bars(&self.group).revision,
                revision,
                density,
                prefs,
            )
        });
        // Keep the entire virtual rail lazy, including its summary and settings.
        let build = move |shell: &mut Self, cx: &mut Context<Self>| {
            let _t = crate::diag::scope(&crate::diag::SHELL_DOCK_US);
            let items = roster.items.clone();
            let run = RailRun {
                slots: prefs.slots(density),
                exchange_controls: prefs.exchange_controls,
            };
            let item_count = items.len();
            let row_height = design::ui_value(cx, 30.0);
            let backend = shell.backend.clone();
            let current_group = shell.group.clone();
            let (rail_id, summary_id) = shell.rail_ids();
            let rail =
                MoonVirtualList::new(rail_id, item_count, row_height, move |index, _, app| {
                    items
                        .get(index)
                        .cloned()
                        .map(|item| {
                            render_rail_item(
                                item,
                                density,
                                run,
                                p,
                                backend.clone(),
                                current_group.clone(),
                                app,
                            )
                        })
                        .unwrap_or_else(|| div().into_any_element())
                })
                .surface(false)
                .background_policy(MoonBackgroundPolicy::NoFill)
                .border(false)
                .radius(0.0)
                .scrollbar_visibility(MoonScrollbarVisibility::Hover);

            let mut summary = t!(
                "workspace.summary",
                configured = roster.summary.configured,
                ready = roster.summary.ready,
                problem = roster.summary.problem
            )
            .to_string();
            // The rail's own scope marker: its viewing preset is always Auto, since it only ever
            // renders inside an Auto window (frozen contract §5, the H3 rule's concrete instance).
            let marker = crate::workspace::scope_marker::ScopeMarker::new(
                Some(WorkspaceMode::AutoTrading),
                roster.summary.configured,
                roster.summary.configured_total,
            );
            let marker_facts = marker.facts();
            for fact in &marker_facts {
                summary.push(' ');
                summary.push_str(fact);
            }
            let has_problem = roster.summary.problem > 0;
            let problem_color = if has_problem {
                design::danger_color(p)
            } else {
                p.text_muted
            };
            let marker_tail =
                (!marker_facts.is_empty()).then(|| format!(" {}", marker_facts.join(" ")));
            // Rendered as a LIST of segments that the summary's centered wrapper below takes as its
            // direct children, never as a nested flex row of their own: a nested row measured its
            // truncating children at zero and collapsed the whole line to "...problems..." at full
            // rail width (seen live 2026-09-05). The wrapper's row lays the segments out side by side
            // at their content size, and the shrink priority applies only when it is out of room.
            let summary_content: Vec<AnyElement> = match density {
                WorkspaceRailDensity::Icon => {
                    let icon_color = if has_problem {
                        design::danger_color(p)
                    } else {
                        p.text_soft
                    };
                    vec![
                        div()
                            .min_w_0()
                            .truncate()
                            .text_center()
                            .text_color(rgb(icon_color))
                            .child(icon_workspace_summary(roster.summary.configured))
                            .into_any_element(),
                    ]
                }
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => {
                    let cores_ready = format!(
                        "{}{SUMMARY_SEP}{}{SUMMARY_SEP}",
                        t!("workspace.summary_cores", n = roster.summary.configured),
                        t!("workspace.summary_ready", n = roster.summary.ready)
                    );
                    let problem_seg =
                        t!("workspace.summary_problem", n = roster.summary.problem).to_string();
                    let mut segments = vec![
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(p.text_muted))
                            .child(cores_ready)
                            .into_any_element(),
                        // `RAIL_ALARM_SHRINK` keeps this segment's flex-shrink small against
                        // `cores_ready`'s default 1.0, so `cores_ready` absorbs essentially all of
                        // the shrink first and the alarm stays fully visible until the row is
                        // genuinely out of room. It still shrinks a little rather than 0, so the
                        // bar's `overflow_hidden()` never hard-clips it without an ellipsis in that
                        // last resort. The full text is always in the bar's own tooltip.
                        div()
                            .min_w_0()
                            .truncate()
                            .flex_shrink(design::RAIL_ALARM_SHRINK)
                            .text_color(rgb(problem_color))
                            .child(problem_seg)
                            .into_any_element(),
                    ];
                    if let Some(tail) = marker_tail.clone() {
                        segments.push(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(p.text_muted))
                                .child(tail)
                                .into_any_element(),
                        );
                    }
                    segments
                }
            };
            // The closing hint line lives in the tooltip only — Icon density's bare count never gets
            // it either, since both densities share this one tooltip.
            let summary = if marker_facts.is_empty() {
                summary
            } else {
                marker.tooltip(std::slice::from_ref(&summary))
            };
            let gear = match density {
                // 52 px holds the count and nothing else; the preferences only govern the dot there anyway.
                WorkspaceRailDensity::Icon => {
                    // Narrowing to this width drops an open popup without reporting a close, and the
                    // flag would reopen it on the way back out. Cleared once, after this frame.
                    if shell.rail_settings_open {
                        let shell = cx.entity();
                        cx.defer(move |app| {
                            shell.update(app, |this, cx| this.set_rail_settings_open(false, cx));
                        });
                    }
                    None
                }
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => {
                    Some(rail_settings::rail_settings_popover(
                        &cx.entity(),
                        &shell.backend,
                        shell.rail_settings_open,
                        prefs,
                        p,
                        cx,
                    ))
                }
            };
            // Facet skin: the rail paints no fill, so it stands on the window's own ground like the
            // dock slabs beside it, and its two solid lines — the edge against the dock and the rule
            // under the summary — become rules that fade toward their ends.
            let facet = design::is_facet(cx);
            v_flex()
                .debug_selector(|| "workspace-rail".into())
                .size_full()
                .h_full()
                .w_full()
                .min_h_0()
                // The rail reads as its own recessed surface rather than a strip of the window, the way
                // a desktop navigation pane does. `gutter` is the recessed side-strip token and is the
                // one that steps AWAY from the chrome and toolbar above (both `shell_high`) in the same
                // direction in either theme, so the separation survives a runtime theme switch. The
                // divider uses the stronger `border_hover` token, matching the existing chrome-boundary
                // convention without turning the rail into a framed card.
                .border_r_1()
                .border_color(rgb(p.border_hover))
                .when(!facet, |rail| rail.bg(rgb(p.gutter)))
                .when(facet, |rail| {
                    design::facet_right_rule(rail, design::facet_ink(p, design::FACET_CHROME_RULE))
                })
                .child(
                    div()
                        .flex_none()
                        .h(design::fit_h_px(cx, 38.0, 11.0, 8.0))
                        .overflow_hidden()
                        .px(design::ui_px(cx, 8.0))
                        .flex()
                        .items_center()
                        .gap(design::ui_px(cx, 4.0))
                        .min_w_0()
                        .text_size(design::t_caption(cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .border_b_1()
                        .border_color(rgb(p.border_soft))
                        .when(facet, |summary| {
                            design::facet_bottom_rule(
                                summary,
                                design::facet_ink(p, design::FACET_PANEL_RULE),
                            )
                        })
                        .child(
                            div()
                                .id(summary_id)
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .justify_center()
                                        .children(summary_content),
                                )
                                .tooltip(crate::panels::common::text_tooltip(summary)),
                        )
                        .children(gear),
                )
                .child(div().flex_1().min_h_0().child(rail))
                .into_any_element()
        };
        let owner = cx.entity();
        super::regions::region("auto-core-rail", key, window, cx)
            .show(StyleRefinement::default().size_full(), move |_, cx| {
                owner.update(cx, build)
            })
    }
}

mod rail_settings;

#[cfg(test)]
mod tests;
