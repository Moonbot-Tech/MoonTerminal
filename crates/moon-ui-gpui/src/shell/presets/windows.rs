//! The same named panel factories and divider wishes for the main and secondary docks.

mod attachment;
mod capture;
mod charts;
mod legacy;
mod movement;
mod native;
mod planning;
pub(crate) use attachment::{can_detach, managed};
pub(in crate::shell) use capture::project_dock;
pub(super) use capture::{active, destination};
pub(crate) use capture::{open_windows, take_open};
pub(crate) use charts::{claimed, detach_chart, held_chart, reopen};
pub(in crate::shell) use legacy::{remember_sources, restore_sources, retain_desktop};
pub(crate) use movement::{
    PendingBounds, display_event, display_tick, flush_move, flush_moves, move_sample,
};
pub(crate) use native::{after_drag, retire_groups, schedule};

/// A reopened terminal joins behind the remaining claimants. Batch rebuilds and a
/// tray hide preserve order because all of their native handles go away together.
pub(crate) fn leave(b: &mut Backend, group: &str) {
    let mode = b.workspace_mode(group).into();
    let Some(order) = session(&b.presets, group, mode).and_then(|s| s.claim.as_ref()) else {
        return;
    };
    if b.group_windows.keys().any(|g| {
        PresetMode::from(b.workspace_mode(g)) == mode
            && session(&b.presets, g, mode)
                .and_then(|s| s.claim.as_ref())
                .is_some_and(|other| other.preset == order.preset)
    }) {
        rejoin(&mut b.presets, group, mode);
        b.presets_dirty |= b.presets_writable;
    }
}

/// Keep the saved desktop on a mode flip, but join behind terminals that stayed on that preset.
/// A process restart and a silent rebuild reuse the original selection order instead.
pub(super) fn rejoin(state: &mut PresetState, group: &str, mode: PresetMode) {
    if session(state, group, mode).is_some()
        && let Some(next) = state.next_window_entry()
        && let Some(order) = local(state, group, mode)
            .as_mut()
            .and_then(|s| s.claim.as_mut())
    {
        order.entered = next;
    }
}

/// Keep the desired session in the very snapshot published by the picker or editor.
pub(super) fn publish(b: &mut Backend, group: &str, cx: &mut Context<Backend>) {
    let Some(owners) = planning::prepare(b, Some(group), cx) else {
        schedule(b, cx);
        return;
    };
    if !owners.is_empty()
        || !b.preset_windows.place_main.is_empty()
        || !b.preset_windows.live.is_empty()
        || !b.preset_windows.owners.is_empty()
    {
        schedule(b, cx);
    }
}

use gpui::{AnyWindowHandle, App, AppContext as _, Context, Entity, Window};
use moon_core::config::{
    layout::GeomRect,
    presets::{
        PresetMode, PresetState, PresetTopology, Sections, WindowsSection,
        sections::windows::{self as model, WindowBlock, session::WindowSession},
    },
};
use moon_ui::{DockArea, MoonBackgroundPolicy};
use rust_i18n::t;

use super::{bridge, sections::manual_dock, topology};
use crate::{
    Backend,
    persistence::{dock_persist, panel_meta},
    shell::Shell,
    window::preset_window::{Binding, Live},
};

/// The initiating shell can still be leased when the native host reports the failure.
fn notice(b: &Backend, group: &str, message: Option<String>, cx: &mut Context<Backend>) {
    let Some(&owner) = b.group_windows.get(group) else {
        return;
    };
    cx.defer(move |app| {
        let _ = owner.update(app, |root, _, app| {
            if let Ok(shell) = root.view().clone().downcast::<Shell>() {
                shell.update(app, |s, c| match message {
                    Some(text) => s.inform(text, c),
                    None => s.editor_problem(None, c),
                });
            }
        });
    });
}

/// Supply the same gap to the preview, work-area fitting and live native projections.
pub(crate) fn divider() -> f32 {
    crate::shell::editor::GAP
}

/// The header and monitor map share the localized name, independent of the stored identity.
pub(crate) fn caption(kinds: &[WindowBlock]) -> String {
    if kinds.is_empty() {
        return t!("presets.window.empty").to_string();
    }
    let names = kinds
        .iter()
        .take(2)
        .map(|kind| match kind {
            WindowBlock::Panel(k) => panel_meta::panel_title(k.panel_name()).to_string(),
            WindowBlock::Buttons => t!("presets.window.buttons").to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if kinds.len() <= 2 {
        names
    } else {
        t!(
            "presets.window.more",
            names = names,
            count = kinds.len() - 2
        )
        .to_string()
    }
}

/// A published desktop changes by mode and revision. A draft invalidates its cache
/// explicitly on an accepted gesture. A language change invalidates both.
#[derive(Default)]
pub(crate) struct Titles {
    source: Option<(PresetMode, u64)>,
    locale: String,
    names: std::collections::HashMap<uuid::Uuid, String>,
}

impl Titles {
    /// Resolve all siblings together so an unmounted row still reserves its title.
    pub(crate) fn get(
        &mut self,
        id: uuid::Uuid,
        source: Option<(PresetMode, u64)>,
        compute: impl FnOnce() -> Vec<(uuid::Uuid, String)>,
    ) -> Option<String> {
        let locale = rust_i18n::locale();
        if self.locale != *locale || self.source != source {
            self.names = compute().into_iter().collect();
            self.locale = locale.to_string();
            self.source = source;
        }
        self.names.get(&id).cloned()
    }
}

/// A mounted tab or freshly detached chart can be newer than the definition. Preserve
/// the saved order including disabled rows and use live captions for mounted entries.
pub(crate) fn published_titles(
    b: &Backend,
    group: &str,
    mode: PresetMode,
) -> Vec<(uuid::Uuid, String)> {
    let Some(image) = session(&b.presets, group, mode) else {
        return Vec::new();
    };
    let saved = effective(&b.presets, group, mode).unwrap_or_default();
    let live = image
        .open
        .iter()
        .map(|w| (w.window.id, &w.window))
        .collect::<std::collections::HashMap<_, _>>();
    let ordered = saved
        .windows
        .iter()
        .map(|w| live.get(&w.id).copied().unwrap_or(w))
        .chain(
            image
                .open
                .iter()
                .map(|o| &o.window)
                .filter(|w| saved.get(w.id).is_none()),
        );
    WindowsSection::titles_for(ordered, caption)
}

/// The native title needs the full name. A narrow drawn header reserves the core first.
pub(crate) struct OwnerLabel<'a> {
    pub group: &'a str,
    pub core: Option<String>,
}

impl std::fmt::Display for OwnerLabel<'_> {
    /// Keep a core out of an overview title even if another tab still has a chart target.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.group)?;
        if let Some(core) = &self.core {
            write!(f, " · {core}")?;
        }
        Ok(())
    }
}

/// A title identifies the group whose controls are used, including the selected AUTO core.
pub(crate) fn owner_label<'a>(b: &Backend, group: &'a str) -> OwnerLabel<'a> {
    let core = (!b.is_auto_overview_scope(group))
        .then(|| b.active_trade_core(group))
        .flatten()
        .map(|core| crate::shell::core_settings::group_core_name(b, group, core));
    OwnerLabel { group, core }
}

/// A dock owns only its projection. The journal stores the portable wishes, never fitted pixels.
pub(crate) struct WindowDock {
    pub area: Entity<DockArea>,
    projection: bridge::Projection,
}

impl WindowDock {
    /// Build in the target OS window so each panel observes the correct native bounds and focus.
    pub(crate) fn new(
        backend: &Entity<Backend>,
        group: &str,
        tree: &PresetTopology,
        extent: [f32; 2],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let mut available = tree.clone();
        let auto =
            backend.read(cx).workspace_mode(group) == moon_core::config::WorkspaceMode::AutoTrading;
        manual_dock::available(&mut available, &[], auto);
        let tree = &available;
        bridge::register(backend, tree, cx);
        let area = cx.new(|cx| {
            let mut dock =
                DockArea::new("preset-dock", Some(dock_persist::DOCK_VERSION), window, cx)
                    .background_policy(MoonBackgroundPolicy::NoFill)
                    .tab_background_policy(MoonBackgroundPolicy::NoFill);
            dock.set_panel_control_tooltips(Shell::resolved_dock_control_tooltips(), cx);
            // A panel already in a secondary window has no second home in the group dock.
            dock.set_detach_allowed(false, cx);
            dock.set_close_allowed(false, cx);
            dock
        });
        let saved = backend
            .read(cx)
            .dock_states
            .get(group)
            .map(|s| s.hidden.clone());
        area.update(cx, |dock, app| {
            manual_dock::install(dock, app, window, tree, extent, &mut Vec::new(), |name| {
                saved
                    .as_ref()
                    .and_then(|s| s.get(name))
                    .cloned()
                    .unwrap_or_else(|| dock_persist::panel_state_with_group(name, group))
            });
        });
        if let Some(style) = backend
            .read(cx)
            .preset_books
            .get(group)
            .and_then(|kind| kind.upgrade())
        {
            manual_dock::apply_book(tree, &style, cx);
        }
        Self {
            area,
            projection: bridge::Projection::new(available, extent),
        }
    }

    /// Refit without rebuilding chart entities or changing the user's preferred fractions.
    pub(crate) fn refit(&mut self, extent: [f32; 2], window: &mut Window, cx: &mut App) {
        if self.projection.extent == extent {
            return;
        }
        let next = bridge::Projection::new(self.projection.tree.clone(), extent);
        self.area.update(cx, |area, app| {
            if area.topology_by_name(app) != next.layout {
                area.apply_topology_by_name(&next.layout, Vec::new(), window, app);
            }
        });
        self.projection = next;
    }

    /// Restore tab selections on an existing host without changing the physical chart stacks.
    pub(crate) fn activate(&mut self, tree: &PresetTopology, window: &mut Window, cx: &mut App) {
        self.area.update(cx, |dock, app| {
            manual_dock::activate_layout(tree, dock, window, app)
        });
        self.projection.tree.clone_from(tree);
    }

    /// Divider recovery preserves the prior selection. An actual activation supersedes
    /// that choice in this physical dock, including for the following layout event.
    pub(crate) fn capture(&mut self, active: Option<&str>, cx: &App) -> PresetTopology {
        let dump = self.area.read(cx).dump(cx);
        let mut saved = self.projection.capture(topology::raw_pixels(&dump));
        if let Some(name) = active {
            saved.select_tab(name);
            self.projection.tree.select_tab(name);
        }
        saved
    }
}

/// Only the selected mode may hold the group's first parked desktop.
fn other_mode(mode: PresetMode) -> PresetMode {
    match mode {
        PresetMode::Manual => PresetMode::Auto,
        PresetMode::Auto => PresetMode::Manual,
    }
}

/// Each mode remembers its own desktop. AUTO shares a definition, never a physical arrangement.
pub(crate) fn session<'a>(
    state: &'a PresetState,
    group: &str,
    mode: PresetMode,
) -> Option<&'a WindowSession> {
    let entry = state.groups.get(group)?;
    match mode {
        PresetMode::Manual => entry.live_manual.window_session.as_ref(),
        PresetMode::Auto => entry.live_auto.window_session.as_ref(),
    }
}

/// Keep claims and local placements out of AUTO's profile layer.
fn local<'a>(
    state: &'a mut PresetState,
    group: &str,
    mode: PresetMode,
) -> &'a mut Option<WindowSession> {
    let entry = state.group_mut(group);
    match mode {
        PresetMode::Manual => &mut entry.live_manual.window_session,
        PresetMode::Auto => &mut entry.live_auto.window_session,
    }
}

/// A clean MANUAL follower can be editing an unrelated draft. Keep its actual desktop
/// and owner claim until the deferred primary dock can follow the same definition.
fn held_by_draft(state: &PresetState, group: &str, mode: PresetMode) -> bool {
    mode == PresetMode::Manual
        && state.drafts.open.contains_key(group)
        && state
            .groups
            .get(group)
            .is_some_and(|g| g.pending_manual_apply)
}

/// Capture a window from local memory without changing the preset's shared definition.
pub(in crate::shell) fn effective(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
) -> Option<WindowsSection> {
    let id = state.active(group, mode);
    let sections = state.resolved(group, &id, |id| super::factory(mode, id));
    model::effective(&sections, mode).ok().flatten()
}

/// A local AUTO panel can coexist with the user's chart windows. Only a defined
/// window set replaces the native desktop, including a deliberately empty set.
fn replaces_desktop(state: &PresetState, group: &str, mode: PresetMode) -> bool {
    let id = &state.active_auto;
    if mode == PresetMode::Manual
        || !session(state, group, mode).is_some_and(|s| s.has_panel_change(id))
    {
        return true;
    }
    let defaults = state.defaults(group, id, |p| super::factory(mode, p));
    defaults.contains_key("windows")
        || defaults.contains_key("auto_windows")
        || state
            .auto_memory
            .get(id)
            .is_some_and(|m| m.get("auto_windows").is_some_and(|v| !v.is_null()))
}

/// Keep the owner's picker and saved override in step with the live window image.
fn remember(b: &mut Backend, binding: &Binding, cx: &mut Context<Backend>) {
    let Binding {
        group, mode, claim, ..
    } = binding;
    let previous = effective(&b.presets, group, *mode);
    if let Some(capture) = session(&b.presets, group, *mode)
        .and_then(|s| s.capture(&PresetTopology::default(), previous.as_ref()))
    {
        b.presets.remember(
            group,
            &claim.preset,
            Sections::from([("windows".into(), serde_json::json!(capture.windows))]),
        );
        b.preset_windows.files_dirty |= b.presets_writable;
        b.presets.invalidate_rows();
        b.presets_dirty |= b.presets_writable;
        b.mark_backend_dirty(cx);
    }
}

/// One journal path for a settled native move and an explicit layout change.
pub(crate) fn changed(
    b: &mut Backend,
    handle: AnyWindowHandle,
    tree: Option<PresetTopology>,
    rect: Option<GeomRect>,
    cx: &mut Context<Backend>,
) {
    let Some(binding) = b
        .preset_windows
        .binding(handle)
        .filter(|c| c.current(b))
        .cloned()
    else {
        return;
    };
    let Some(host) = b.preset_windows.live.get_mut(&handle.window_id()) else {
        return;
    };
    let Some(session) = local(&mut b.presets, &binding.group, binding.mode) else {
        return;
    };
    let Some(item) = session
        .open
        .iter_mut()
        .find(|w| w.window.id == host.item.window.id)
    else {
        return;
    };
    let layout_changed = tree.is_some();
    if let Some(tree) = tree {
        item.window.dock = tree;
    }
    if let Some(rect) = rect {
        item.window.rect = rect;
    }
    if host.item != *item {
        host.item.clone_from(item);
        let backend = cx.entity().downgrade();
        cx.defer(move |app| {
            if let Some(backend) = backend.upgrade() {
                let _ = handle.update(app, |_, w, c| {
                    crate::window::preset_window::geometry::sync_minimum(&backend, w, c);
                });
            }
        });
        if layout_changed {
            // A native selection supersedes preview navigation in this dock alone.
            let panels = host.item.window.dock.panel_names();
            let group = b.presets.group_mut(&binding.group);
            let live = match binding.mode {
                PresetMode::Manual => &mut group.live_manual,
                PresetMode::Auto => &mut group.live_auto,
            };
            live.blocks.shown.retain(|name| !panels.contains(name));
        }
        remember(b, &binding, cx);
        if layout_changed {
            crate::panels::instance::own::slots::register(b, &binding.group, cx);
        }
    }
}

/// A deliberate close is the only way a host disappears from the saved list.
pub(crate) fn user_closed(b: &mut Backend, host: Live, cx: &mut Context<Backend>) {
    let binding = &host.binding;
    let mode = binding.mode;
    let home = host.item.slot.as_ref().and_then(|slot| {
        let key = capture::dock_key(mode);
        if super::definition(&b.presets, mode, &slot.preset).is_none()
            && !b
                .presets
                .baselines
                .get(&binding.group)
                .is_some_and(|s| s.contains_key(&slot.preset))
            && !b.presets.auto_baselines.contains_key(&slot.preset)
        {
            return None;
        }
        if let Some(tree) = session(&b.presets, &binding.group, mode)
            .and_then(|image| image.homes.get(&host.item.window.id))
        {
            return Some((&slot.preset, tree.clone()));
        }
        let mut sections = b
            .presets
            .defaults(&binding.group, &slot.preset, |id| super::factory(mode, id));
        let tree = serde_json::from_value::<PresetTopology>(sections.remove(key)?).ok()?;
        Some((&slot.preset, tree))
    });
    let Some(session) = local(&mut b.presets, &binding.group, mode) else {
        return;
    };
    let key = host.item.window.id;
    let chart = session.origins.get(&key).and_then(|o| o.chart.clone());
    let slot = session.close(
        host.item.window.id,
        home.as_ref().map(|(id, tree)| (*id, tree)),
    );
    if let Some(address) = chart
        && b.preset_charts
            .get(&binding.group)
            .is_some_and(|h| h.order.contains(&address.host))
    {
        session
            .closed
            .insert(key, model::session::WindowClose::Returned);
        charts::release(b, &host, &address, cx);
        b.chart_repin_request.push((
            binding.group.clone(),
            address.host,
            address.num,
            address.bucket,
        ));
    }
    remember(b, binding, cx);
    crate::panels::instance::own::slots::register(b, &binding.group, cx);
    b.preset_switch_pending |= b.presets_writable;
    if let (Some(slot), Some((_, tree))) = (slot, home) {
        attachment::restore_slot(binding.clone(), slot.panel, tree, cx);
    }
    schedule(b, cx);
}
