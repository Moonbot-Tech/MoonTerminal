//! Persistence for dock layouts, complementing the separate window-geometry persistence.
//!
//! MoonUI serializes a `DockArea` into serde-backed `DockAreaState` through `DockArea::dump` and
//! restores it through `DockArea::load` plus the application-wide `PanelRegistry`. A factory uses
//! the saved `panel_name` to rebuild each panel. Because the registry is global while each window
//! belongs to a different group, panels store their group and any other reconstruction parameters
//! in `PanelInfo::Panel` JSON from `Panel::dump`, and their factories read those values back. The
//! `group -> DockAreaState` map is stored at [`paths::docks_path`], currently `cfg/docks.json`
//! under the platform data directory.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use gpui::*;
use moon_ui::{DockAreaState, PanelInfo, PanelState, register_panel};

use crate::panels::instance::{BlockCx, InstancePanel};
use moon_core::config::paths;
use moon_core::config::presets::ids::{is_copy, kind_of};
use moon_core::config::presets::{LiveWorkspace, PresetTopology, Sections};

use crate::Backend;
use crate::chart_tabs::ChartTabs;
use crate::panels::DetectsPanel;
use crate::panels::registry;
use crate::shell::presets::DockFit;
use moon_core::session::CoreId;

/// Dock-layout schema version used to accept or reject saved layouts during restoration.
///
/// Increment this for incompatible panel-structure changes. A mismatched `docks.json` entry is
/// ignored and the group receives the default layout.
///
/// - v2 removed the Order panel containing the chart-side BUY/SELL buttons; resetting avoided a
///   missing-panel placeholder in layouts that still referenced it.
/// - v3 added the Alerts bottom tab and reset layouts so the new tab appeared.
/// - v4 added the Core Status bottom tab and reset layouts so the new tab appeared.
/// - v5 temporarily disabled Core Status because, at that time, log-derived data was insufficient
///   and typed moonproto fields were not yet available; resetting removed the previously saved tab.
/// - v6 added the News bottom tab and reset layouts so the new tab appeared.
/// - v7 restored the Core Status bottom tab with typed CPU and memory metrics.
/// - v8 moved the Log tab after News and Core Status.
pub const DOCK_VERSION: usize = 8;

/// Return whether a saved dock layout can be restored by the current panel schema.
///
/// # Arguments
/// * `version` - Schema version stored with the dock layout.
///
/// # Returns
/// `true` when the saved layout matches [`DOCK_VERSION`].
pub(crate) fn is_compatible_version(version: Option<usize>) -> bool {
    version == Some(DOCK_VERSION)
}

/// One sized slot's portable share, saved beside its pixels. The pixels alone cannot tell a
/// row that follows the window from one the user dragged to a height of their own.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SlotShare {
    /// Axis of the split that holds the slot.
    pub(crate) horizontal: bool,
    /// Every panel in the slot, in layout order.
    pub(crate) panels: Vec<String>,
    /// Saved basis this share belongs to. Another basis in the layout voids the share.
    pub(crate) pixels: f32,
    /// Part of the parent slot.
    pub(crate) fraction: f32,
    /// Whether the slot follows the window height, as a preset's untouched row does.
    pub(crate) relative_height: bool,
}

/// Keep omitted panel payloads outside the visible tree so old files load unchanged.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredDock {
    #[serde(flatten)]
    pub dock: DockAreaState,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub hidden: HashMap<String, PanelState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) shares: Vec<SlotShare>,
}

impl StoredDock {
    /// Replace the visible layout with a live dump, free of this window's temporary fit.
    /// Without a fit the saved shares stay, since each is void once its pixels change.
    pub(crate) fn store(&mut self, mut dump: DockAreaState, fit: Option<&DockFit>) {
        if let Some(fit) = fit {
            fit.restore(&mut dump);
            self.shares = fit.shares();
        }
        self.dock = dump;
    }
}

impl From<DockAreaState> for StoredDock {
    /// Wrap a visible-only dump from MoonUI.
    fn from(dock: DockAreaState) -> Self {
        Self {
            dock,
            hidden: HashMap::new(),
            shares: Vec::new(),
        }
    }
}

/// Map each group to its visible dock and dormant payloads.
pub type DockMap = HashMap<String, StoredDock>;

/// Collect every `(group, panel_name)` that a restorable dock layout would put back in a dock.
///
/// This is the authority for "the panel is already in the dock", used to keep a stale
/// `DetachedSpec` from opening a second copy of a panel the dock will restore anyway —
/// `docks.json` and `detached.json` are debounced independently and can disagree after a repin
/// followed by a quick exit. A layout whose version no longer restores (see
/// [`is_compatible_version`]) contributes nothing: its panels will not appear, so they cannot
/// collide.
pub(crate) fn docked_panels(map: &DockMap) -> HashSet<(&str, &str)> {
    fn collect<'a>(node: &'a PanelState, group: &'a str, out: &mut HashSet<(&'a str, &'a str)>) {
        if matches!(node.info, PanelInfo::Panel(_)) && !node.panel_name.is_empty() {
            out.insert((group, node.panel_name.as_str()));
        }
        for c in &node.children {
            collect(c, group, out);
        }
    }
    let mut docked = HashSet::new();
    for (group, stored) in map {
        let state = &stored.dock;
        if !is_compatible_version(state.version) {
            continue;
        }
        collect(&state.center, group, &mut docked);
        for d in [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
        {
            collect(&d.panel, group, &mut docked);
        }
    }
    docked
}

/// Load all dock layouts from `docks.json`.
///
/// A missing or unreadable file returns an empty map. A JSON deserialization failure emits a
/// warning and also returns an empty map, causing each group to build its default layout. Version
/// compatibility is checked later by the shell restoration path.
pub fn load_all() -> DockMap {
    load_all_from_path(&paths::docks_path())
}

/// Load all dock layouts from an exact file, with the fallbacks of [`load_all`].
pub(crate) fn load_all_from_path(path: &Path) -> DockMap {
    moon_core::config::load_json(path, "docks.json")
}

/// Serialize all dock layouts and atomically write an exact destination.
///
/// Args:
///     map: Complete Classic group-to-dock-state map.
///     path: Destination supplied by production or an isolated failure-path regression.
///
/// Returns:
///     `true` only after serialization and the atomic write both succeed.
pub(crate) fn save_all_to_path(map: &DockMap, path: &Path) -> bool {
    match serde_json::to_string_pretty(map) {
        Ok(s) => {
            if let Err(e) = moon_core::config::write_file_atomic(path, s.as_bytes(), "docks.json") {
                log::warn!("could not write docks.json: {e}");
                false
            } else {
                true
            }
        }
        Err(e) => {
            log::warn!("could not serialize docks.json: {e}");
            false
        }
    }
}

/// Read the panel group embedded by [`panel_state_with_group`].
///
/// Missing, non-panel, or non-string metadata falls back to the empty group name.
fn group_of(info: &PanelInfo) -> String {
    if let PanelInfo::Panel(v) = info
        && let Some(g) = v.get("group").and_then(|g| g.as_str())
    {
        return g.to_string();
    }
    String::new()
}

/// Build the `PanelState` dumped by panels that require a group during reconstruction.
///
/// The state preserves `panel_name`, has no child panels, and stores `{"group": ...}` in
/// `PanelInfo::Panel`. The field name is part of the persisted JSON contract consumed by
/// [`group_of`].
pub fn panel_state_with_group(panel_name: &str, group: &str) -> PanelState {
    PanelState {
        panel_name: panel_name.to_string(),
        children: Vec::new(),
        info: PanelInfo::panel(serde_json::json!({ "group": group })),
    }
}

/// Register every dock-panel factory in the application-wide `PanelRegistry`.
///
/// Startup calls this once after creating the backend. Factories capture `backend` and `epoch`,
/// then recover the group and panel-specific view state from persisted panel metadata. Restored
/// ChartTabs intentionally start Main without opening a focus market automatically.
pub fn register_panels(cx: &mut App, backend: Entity<Backend>, epoch: f64) {
    // Chart tabs recover the group from state and obtain their theme from the backend.
    {
        let backend = backend.clone();
        register_panel(cx, "ChartTabs", move |_state, info, window, cx| {
            let group = group_of(info);
            let theme = backend.read(cx).config.chart_theme().clone();
            let backend = backend.clone();
            // Main starts empty; unlike a fresh group window, restoration opens no market.
            let focus: Option<(CoreId, String)> = None;
            Rc::new(cx.new(|cx| ChartTabs::new(backend, group, focus, epoch, theme, window, cx)))
        });
    }
    // The detect tape recovers its group from state and takes only its window's handle, so it
    // stays outside the shared registry alongside ChartTabs.
    {
        let backend = backend.clone();
        register_panel(cx, "Detects", move |_state, info, window, cx| {
            let group = group_of(info);
            let backend = backend.clone();
            let handle = window.window_handle();
            Rc::new(cx.new(|cx| DetectsPanel::new(backend, group, handle, cx)))
        });
    }
    // The one-line strip of the same feed: docked only, registered beside its card panel.
    {
        let backend = backend.clone();
        register_panel(cx, "DetectsStrip", move |_state, info, window, cx| {
            let group = group_of(info);
            let backend = backend.clone();
            let handle = window.window_handle();
            Rc::new(cx.new(|cx| DetectsPanel::new_strip(backend, group, handle, cx)))
        });
    }
    // Every detachable panel registers from the single registry: `build_docked` with persisted
    // `PanelInfo` reapplies saved view state (Orders' sort/kind/filter/columns) and recovers the
    // group.
    for kind in registry::DOCK_PANELS {
        let backend = backend.clone();
        register_panel(cx, kind.name, move |_state, info, window, cx| {
            let group = group_of(info);
            kind.build_docked(&backend, &group, Some(info), window, cx)
        });
    }
}

/// One registry per application, like MoonUI's panel factory map.
#[derive(Default)]
struct RegisteredInstances(HashSet<String>);

impl Global for RegisteredInstances {}

/// Register copies after the bare factories have captured the backend and epoch.
/// Replaying a leaf under its bare name keeps the existing view-state decoders.
pub(crate) fn register_instances(
    cx: &mut App,
    _backend: &Entity<Backend>,
    _epoch: f64,
    names: impl IntoIterator<Item = String>,
) {
    for name in names {
        let Some(kind) = kind_of(&name) else { continue };
        if name == kind.panel_name()
            || !cx
                .default_global::<RegisteredInstances>()
                .0
                .insert(name.clone())
        {
            continue;
        }
        let backend = _backend.clone();
        register_panel(cx, &name, move |state, info, window, cx| {
            use moon_core::config::presets::ids::BlockKind as K;
            let group = group_of(info);
            let block = BlockCx {
                name: state.panel_name.clone(),
                group: group.clone(),
            };
            let inner: Rc<dyn moon_ui::PanelView> = match kind {
                K::Orders => Rc::new(cx.new(|cx| {
                    crate::panels::OrdersPanel::for_block(
                        backend.clone(),
                        block.clone(),
                        info,
                        window,
                        cx,
                    )
                })),
                K::CoreStatus => Rc::new(cx.new(|cx| {
                    crate::panels::CoreStatusView::for_block(
                        backend.clone(),
                        block.clone(),
                        false,
                        window,
                        cx,
                    )
                })),
                K::Assets => Rc::new(cx.new(|cx| {
                    let mut panel = crate::panels::AssetsView::restored_group(
                        backend.clone(),
                        group,
                        window,
                        cx,
                    );
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::Figures => Rc::new(cx.new(|cx| {
                    crate::panels::AlertsPanel::for_block(
                        backend.clone(),
                        block.clone(),
                        Some(info),
                        window,
                        cx,
                    )
                })),
                K::Report => Rc::new(cx.new(|cx| {
                    let mut panel =
                        crate::panels::ReportPanel::new(backend.clone(), group, window, cx);
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::Coins => Rc::new(cx.new(|cx| {
                    let mut panel =
                        crate::panels::CoinsPanel::new(backend.clone(), group, false, cx);
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::News => Rc::new(cx.new(|cx| {
                    crate::panels::NewsView::for_block(backend.clone(), block.clone(), window, cx)
                })),
                K::Log => Rc::new(cx.new(|cx| {
                    let mut panel =
                        crate::panels::LogPanel::new(backend.clone(), group, window, cx);
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::BtcMini => Rc::new(cx.new(|cx| {
                    let mut panel =
                        crate::panels::BtcMiniPanel::new(backend.clone(), group, window, cx);
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::Detects => Rc::new(cx.new(|cx| {
                    let mut panel = crate::panels::DetectsPanel::new(
                        backend.clone(),
                        group,
                        window.window_handle(),
                        cx,
                    );
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::DetectsStrip => Rc::new(cx.new(|cx| {
                    let mut panel =
                        DetectsPanel::new_strip(backend.clone(), group, window.window_handle(), cx);
                    panel.set_block(block.clone(), cx);
                    panel
                })),
                K::Chart => {
                    let theme = backend.read(cx).config.chart_theme().clone();
                    Rc::new(cx.new(|cx| {
                        ChartTabs::for_block(
                            backend.clone(),
                            block.clone(),
                            None,
                            _epoch,
                            theme,
                            window,
                            cx,
                        )
                    }))
                }
                K::Books => {
                    let mut bare = panel_state_with_group(kind.panel_name(), &group);
                    if let PanelInfo::Panel(_) = info {
                        bare.info = info.clone();
                    }
                    let moon_ui::DockItem::Panel(inner) = bare.to_item(window, cx) else {
                        unreachable!("a PanelInfo::Panel leaf always builds a panel")
                    };
                    inner
                }
            };
            InstancePanel::wrap(block, inner)
        });
    }
}

/// Collect names from a single live layer, including parked chart requests.
fn live_names(names: &mut HashSet<String>, live: &LiveWorkspace) {
    names.extend(live.blocks.entries.keys().cloned());
    names.extend(live.blocks.shown.iter().cloned());
    names.extend(live.pending_add.iter().cloned());
}

/// Read identities only from sections that own panel names.
fn section_names(names: &mut HashSet<String>, sections: &Sections) {
    for key in ["manual_dock", "auto_dock"] {
        if let Some(value) = sections.get(key)
            && let Ok(tree) = serde_json::from_value::<PresetTopology>(value.clone())
        {
            names.extend(tree.panel_names());
        }
    }
    for key in ["blocks", "auto_blocks"] {
        if let Some(value) = sections.get(key) {
            if let Some(entries) = value.get("entries").and_then(|v| v.as_object()) {
                names.extend(entries.keys().cloned());
            }
            if let Some(shown) = value.get("shown").and_then(|v| v.as_array()) {
                names.extend(shown.iter().filter_map(|v| v.as_str().map(str::to_owned)));
            }
        }
    }
}

/// Gather all possible restore sources before any of the group windows are opened.
pub(crate) fn instance_names(b: &Backend) -> HashSet<String> {
    let mut names = HashSet::new();
    names.extend(
        docked_panels(&b.dock_states)
            .into_iter()
            .map(|(_, n)| n.to_owned()),
    );
    for stored in b.dock_states.values() {
        names.extend(stored.hidden.keys().cloned());
    }
    names.extend(b.detached.iter().map(|spec| spec.panel.clone()));
    if let Some(auto) = b.auto_dock_topology() {
        names.extend(auto.panel_names());
    }
    let state = &b.presets;
    live_names(&mut names, &state.live_auto);
    for group in state.groups.values() {
        live_names(&mut names, &group.live_manual);
        live_names(&mut names, &group.live_auto);
        if let Some((_, Some(memory))) = &group.deleted_manual {
            section_names(&mut names, memory);
        }
    }
    for sections in state
        .groups
        .values()
        .flat_map(|g| g.memory.values())
        .chain(state.baselines.values().flat_map(|m| m.values()))
        .chain(state.auto_memory.values())
        .chain(state.auto_baselines.values())
        .chain(state.profile_memory.values())
        .chain(state.users.iter().map(|p| &p.sections))
    {
        section_names(&mut names, sections);
    }
    names.retain(|name| is_copy(name));
    names
}

#[cfg(test)]
mod tests;
