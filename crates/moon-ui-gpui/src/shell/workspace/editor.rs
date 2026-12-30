//! Per-window projection of the editor's portable dock.

use super::*;
use crate::shell::presets::{sections::manual_dock, slots, topology as portable};
use moon_core::config::presets::{PresetId, PresetNode, PresetTopology, Sections, ids::is_copy};

/// Only one pending replay per window, even during a continuous resize.
#[derive(Default)]
pub(in crate::shell) struct EditorState {
    /// Chart hosts suspended by the mode switch, excluded from removal handover.
    pub(in crate::shell) parked_charts: Vec<String>,
    cached: Option<(u64, PresetMode, PresetTopology)>,
    projections: HashMap<(PresetMode, PresetId), bridge::Projection>,
    pub(in crate::shell) press: Option<u64>,
    last_extent: Option<[f32; 2]>,
    pending: Option<u64>,
    reveal: Option<String>,
    activate: bool,
}

/// Insert into the first centre strip in Auto order without ever measuring the dock.
fn reveal_tab(tree: &mut PresetTopology, name: &str) {
    /// Locate the operational strip without including names from its neighbours.
    fn first(node: &PresetNode) -> Option<&[String]> {
        match node {
            PresetNode::Panel { name, .. } => Some(std::slice::from_ref(name)),
            PresetNode::Tabs { panels, .. } if !panels.is_empty() => Some(panels),
            PresetNode::Split { children, .. } => {
                children.iter().find_map(|(child, _)| first(child))
            }
            _ => None,
        }
    }
    if let Some(names) = first(&tree.center) {
        let at = auto_panel_insert_index(names, name);
        let neighbour = names[at.min(names.len() - 1)].clone();
        let before = at < names.len();
        slots::join_strip(tree, &[(&neighbour, before)], name, false);
    } else {
        tree.center = PresetNode::Panel {
            name: name.into(),
            fixed_px: None,
            bare: false,
        };
    }
}

impl Shell {
    /// Cache only the decoded portable tree. Detached membership and extent are window-local.
    fn editor_wish(&mut self, mode: PresetMode, cx: &App) -> Option<PresetTopology> {
        let state = &self.backend.read(cx).presets;
        if !bridge::marked(state, &self.group, mode) {
            self.editor.cached = None;
            self.editor.last_extent = None;
            return None;
        }
        if let Some((revision, m, tree)) = &self.editor.cached
            && *revision == state.revision
            && *m == mode
        {
            return Some(tree.clone());
        }
        let tree = bridge::wish(state, &self.group, mode)?;
        self.editor.cached = Some((state.revision, mode, tree.clone()));
        Some(tree)
    }

    /// Keep a release until the dock's geometry or the portable choice changes.
    fn editor_layout(
        &mut self,
        mode: PresetMode,
        tree: &PresetTopology,
        extent: [f32; 2],
        cx: &App,
    ) -> DockTopologyByName {
        self.editor.last_extent = Some(extent);
        let id = self.backend.read(cx).presets.active(&self.group, mode);
        let key = (mode, id);
        // On mode entry the fallback viewport still includes the rail and chrome.
        let measured = self.dock_extent.get() != Size::default();
        if let Some(projection) = self.editor.projections.get(&key)
            && (!measured || projection.extent == extent)
            && projection.tree == *tree
        {
            return projection.layout.clone();
        }
        let projection = bridge::Projection::new(tree.clone(), extent);
        let layout = projection.layout.clone();
        if measured {
            self.editor.projections.insert(key, projection);
        }
        layout
    }

    /// Save As leaves both selections usable with this window's last release.
    pub(in crate::shell) fn copy_editor_projection(
        &mut self,
        mode: PresetMode,
        source: &PresetId,
        copy: &PresetId,
    ) {
        let projections = &mut self.editor.projections;
        let key = (mode, copy.clone());
        if !projections.contains_key(&key)
            && let Some(local) = projections.get(&(mode, source.clone())).cloned()
        {
            projections.insert(key, local);
        }
    }

    /// A snapshot uses the same bases as a gesture so Save As and a preset
    /// switch cannot reinterpret a previous local release as a new shared edit.
    pub(in crate::shell) fn editor_snapshot(
        &self,
        mode: PresetMode,
        extent: [f32; 2],
        cx: &App,
    ) -> Option<(PresetTopology, bridge::Projection)> {
        let reference = bridge::wish(&self.backend.read(cx).presets, &self.group, mode)?;
        let detached = self.preset_detached(cx);
        let mut tree = reference.clone();
        manual_dock::available(&mut tree, &detached, mode == PresetMode::Auto);
        let id = self.backend.read(cx).presets.active(&self.group, mode);
        let mut projection = match self.editor.projections.get(&(mode, id)) {
            Some(projection) if projection.tree == tree => projection.clone(),
            _ => bridge::Projection::new(tree, self.editor.last_extent.unwrap_or(extent)),
        };
        let tree = projection.snapshot(&self.dock.read(cx).dump(cx), &detached, reference);
        Some((tree, projection))
    }

    /// Resolve the shared Auto tree without consulting a particular window's measured bases.
    pub(super) fn auto_wish(&mut self, cx: &App) -> Option<PresetTopology> {
        let mut tree = self.editor_wish(PresetMode::Auto, cx)?;
        manual_dock::available(&mut tree, &self.preset_detached(cx), true);
        Some(tree)
    }

    /// A window can have the same pixels for different wishes. Its peers still need to refit.
    pub(in crate::shell) fn publish_editor_auto(
        &mut self,
        tree: PresetTopology,
        cx: &mut Context<Self>,
    ) {
        if self.auto_wish(cx).as_ref() == Some(&tree) {
            return;
        }
        let size = self.dock_extent.get();
        let geometry = bridge::project(&tree, [size.width.into(), size.height.into()]);
        self.backend.update(cx, |b, app| {
            let id = b.presets.active_auto.clone();
            b.presets.skip_auto_capture = false;
            b.presets.remember(
                &self.group,
                &id,
                Sections::from([("auto_dock".into(), serde_json::json!(tree))]),
            );
            b.presets.invalidate_rows();
            b.presets_dirty |= b.presets_writable;
            crate::panels::instance::own::slots::republish(b, app);
            if !b.set_auto_dock_topology(geometry, app) {
                b.auto_workspace_layout_revision()
                    .update(app, |_, cx| cx.notify());
            }
        });
    }

    /// A tab click is private even for panels outside the legacy list of Auto surfaces.
    pub(in crate::shell) fn remember_editor_tab(&self, name: &str, cx: &mut Context<Self>) {
        let mode = self.applied_workspace_mode.into();
        if self.applying_auto_topology
            || !bridge::marked(&self.backend.read(cx).presets, &self.group, mode)
        {
            return;
        }
        let layout = self.dock.read(cx).topology_by_name(cx);
        let mut strip = Vec::new();
        /// Use sibling names so another strip's choice survives this activation.
        fn find<'a>(node: &'a DockTopologyNode, name: &str) -> Option<&'a [String]> {
            match node {
                DockTopologyNode::Tabs { names } if names.iter().any(|n| n == name) => Some(names),
                DockTopologyNode::Split { items, .. } => {
                    items.iter().find_map(|child| find(child, name))
                }
                _ => None,
            }
        }
        for root in std::iter::once(&layout.center).chain(
            [&layout.left, &layout.right, &layout.bottom]
                .into_iter()
                .flatten()
                .map(|s| &s.item),
        ) {
            if let Some(names) = find(root, name) {
                strip.extend_from_slice(names);
                break;
            }
        }
        if strip.is_empty() {
            return;
        }
        self.backend.update(cx, |b, _| {
            let group = b.presets.group_mut(&self.group);
            let shown = match mode {
                PresetMode::Manual => &mut group.live_manual.blocks.shown,
                PresetMode::Auto => &mut group.live_auto.blocks.shown,
            };
            let present = layout.panel_names();
            let secondary = b.preset_windows.reserved.get(&self.group);
            shown.retain(|n| {
                !strip.contains(n)
                    && (present.contains(n) || secondary.is_some_and(|panels| panels.contains(n)))
            });
            shown.push(name.into());
            b.presets_dirty |= b.presets_writable;
        });
    }

    /// Manual application can change the layout without ever resizing the host.
    pub(in crate::shell) fn manual_editor_applied(
        &mut self,
        id: &PresetId,
        sections: &Sections,
        detached: &[String],
        extent: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.last_extent = Some(extent);
        let key = (PresetMode::Manual, id.clone());
        if let Some(previous) = self.editor.projections.get(&key)
            && let Some(value) = sections.get("manual_dock")
            && let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value.clone())
        {
            manual_dock::available(&mut tree, detached, false);
            if previous.tree == tree && previous.extent == extent {
                let layout = previous.layout.clone();
                let generation = self.begin_auto_topology_application();
                self.dock.update(cx, |dock, app| {
                    dock.apply_topology_by_name(&layout, Vec::new(), window, app)
                });
                self.finish_auto_topology_application(generation, cx);
            } else {
                self.editor.projections.remove(&key);
            }
        }
        self.restore_manual_tabs(window, cx);
    }

    /// Manual installation runs before the adapter that restores local tab choices.
    fn restore_manual_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.backend.read(cx).presets.groups.get(&self.group) else {
            return;
        };
        if group.live_manual.engine.is_none() || group.live_manual.blocks.shown.is_empty() {
            return;
        }
        let shown = group.live_manual.blocks.shown.clone();
        let mut layout = portable::named_pixels(&self.dock.read(cx).topology_by_name(cx));
        for name in shown {
            layout.select_tab(&name);
        }
        let generation = self.begin_auto_topology_application();
        self.dock.update(cx, |dock, app| {
            manual_dock::activate_layout(&layout, dock, window, app)
        });
        self.finish_auto_topology_application(generation, cx);
    }

    /// Enter Auto with the group's own tab choices over the preset's initial selection.
    pub(super) fn enter_editor_auto(
        &mut self,
        tree: PresetTopology,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.classic_dock_layout = Some(self.dock.read(cx).named_layout(cx));
        self.dock_extent.set(Size::default());
        self.applied_workspace_mode = WorkspaceMode::AutoTrading;
        self.header_core_selector_open = false;
        self.dock.update(cx, |dock, app| {
            dock.set_layout_editable(true, app);
            dock.set_close_allowed(true, app);
        });
        self.sync_editor_auto(tree, None, true, window, cx);
        self.suspend_detached(cx);
    }

    /// Suspend Classic windows only after their local layout has been retained.
    pub(super) fn suspend_detached(&self, cx: &mut Context<Self>) {
        let suspended = self.backend.update(cx, |backend, _| {
            crate::window::detached::take_windows(backend, |owner| owner == self.group.as_str())
        });
        crate::window::windowing::close_all(suspended, cx);
    }

    /// Move Auto-only copies, including those already hidden by a shared edit, to preset storage.
    pub(super) fn park_auto_copies(
        &mut self,
        classic: &moon_ui::DockNamedLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names = classic.panel_names();
        let omitted = |name: &str| is_copy(name) && !names.iter().any(|n| n == name);
        self.classic_only_panels.retain(|panel| {
            if !omitted(&panel.panel_name(cx)) {
                return true;
            }
            crate::shell::docks::park_panel(&mut self.preset_hidden, panel.clone(), cx);
            false
        });
        self.dock.update(cx, |dock, app| {
            for name in dock.topology_by_name(app).panel_names() {
                if omitted(&name)
                    && let Some(panel) = dock.take_panel_by_name(&name, window, app)
                {
                    crate::shell::docks::park_panel(&mut self.preset_hidden, panel, app);
                }
            }
        });
    }

    /// A peer can publish before the first move requests a deferred fit.
    pub(in crate::shell) fn editor_press(&mut self, cx: &App) {
        self.editor.press = Some(self.backend.read(cx).presets.revision);
    }

    /// GPUI drags and releases outside the dock need not emit a final LayoutChanged.
    /// Keep a single frame callback armed until the pointer is free.
    fn defer_editor(
        &mut self,
        reveal: Option<&str>,
        activate: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        if !self.dock_dragging.get() && !cx.has_active_drag() {
            return false;
        }
        if let Some(name) = reveal {
            self.editor.reveal = Some(name.into());
        }
        self.editor.activate |= activate;
        if self.editor.pending.is_none() {
            self.editor.pending = Some(
                self.editor
                    .press
                    .take()
                    .unwrap_or_else(|| self.backend.read(cx).presets.revision),
            );
            let shell = cx.weak_entity();
            window.on_next_frame(move |window, app| {
                let _ = shell.update(app, |this, cx| {
                    this.replay_editor(window, cx);
                });
            });
        }
        true
    }

    /// Only a resize of the same layout can safely capture before replaying.
    /// A new wish or pending reveal supersedes the stale local layout.
    fn replay_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(revision) = self.editor.pending.take() else {
            return false;
        };
        if self.defer_editor(None, false, window, cx) {
            self.editor.pending = Some(revision);
            return true;
        }
        let reveal = self.editor.reveal.take();
        let activate = std::mem::take(&mut self.editor.activate);
        if reveal.is_none() && !activate && revision == self.backend.read(cx).presets.revision {
            self.capture_editor_change(window, cx);
            return true;
        }
        if self.applied_workspace_mode == WorkspaceMode::AutoTrading
            && let Some(tree) = self.auto_wish(cx)
        {
            self.sync_editor_auto(tree, reveal.as_deref(), activate, window, cx);
            if let Some(name) = reveal {
                self.dock.update(cx, |dock, app| {
                    dock.activate_panel_by_name(&name, window, app)
                });
            }
        } else {
            self.refit_dock(window, cx);
        }
        true
    }

    /// Build missing local instances and keep temporarily absent Classic views available.
    pub(in crate::shell) fn sync_editor_auto(
        &mut self,
        mut tree: PresetTopology,
        reveal: Option<&str>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.defer_editor(reveal, activate, window, cx) {
            return;
        }
        let extent = self.lease(PresetMode::Auto, window, cx).extent();
        if let Some(name) = reveal
            && !tree.panel_names().iter().any(|n| n == name)
        {
            if self.backend.read(cx).is_detached(&self.group, name) {
                if !crate::window::detached::raise_existing(&self.backend, &self.group, name, cx)
                    && name == crate::workspace::AutoWorkspaceSurface::Assets.panel_name()
                {
                    self.reveal_reserved_assets(cx);
                }
            } else {
                reveal_tab(&mut tree, name);
                self.publish_editor_auto(tree.clone(), cx);
            }
        }
        let layout = self.editor_layout(PresetMode::Auto, &tree, extent, cx);
        if activate {
            let backend = self.backend.read(cx);
            if let Some(name) = backend.auto_workspace_tab(&self.group) {
                tree.select_tab(name);
            }
            if let Some(group) = backend.presets.groups.get(&self.group) {
                for name in &group.live_auto.blocks.shown {
                    tree.select_tab(name);
                }
            }
        }
        bridge::register(&self.backend, &tree, cx);
        let mut extra = self.auto_only_panels.clone();
        self.push_missing_auto_topology_panels(&layout, &mut extra, window, cx);
        let generation = self.begin_auto_topology_application();
        let detach = crate::shell::presets::windows::can_detach(self.backend.read(cx), &self.group);
        self.dock.update(cx, |dock, app| {
            dock.set_detach_allowed(detach, app);
            dock.set_pinned_leading_panels(Vec::new(), app);
            park_for_layout(
                dock,
                &layout,
                &mut self.classic_only_panels,
                true,
                window,
                app,
            );
            dock.apply_topology_by_name(&layout, extra, window, app);
            if activate {
                manual_dock::activate_layout(&tree, dock, window, app);
            }
        });
        self.finish_auto_topology_application(generation, cx);
    }

    /// Rebuild absent journal panels after a partial flush. An ordinary frame resize
    /// keeps the live tab and zoom by applying only the new bases.
    pub(super) fn refit_editor(
        &mut self,
        extent: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = self.applied_workspace_mode.into();
        let Some(mut tree) = self.editor_wish(mode, cx) else {
            return bridge::marked(&self.backend.read(cx).presets, &self.group, mode);
        };
        if self.defer_editor(None, false, window, cx) {
            return true;
        }
        manual_dock::available(
            &mut tree,
            &self.preset_detached(cx),
            mode == PresetMode::Auto,
        );
        let initial = self.editor.last_extent.is_none();
        let layout = self.editor_layout(mode, &tree, extent, cx);
        let current = self.dock.read(cx).topology_by_name(cx);
        let restore = mode == PresetMode::Manual && initial;
        if layout == current {
            if restore {
                self.restore_manual_tabs(window, cx);
            }
            return true;
        }
        let rebuild = layout.panel_names() != current.panel_names();
        if rebuild && mode == PresetMode::Auto {
            self.sync_editor_auto(tree, None, false, window, cx);
            return true;
        }
        if rebuild {
            if let Some(group) = self.backend.read(cx).presets.groups.get(&self.group) {
                for name in &group.live_manual.blocks.shown {
                    tree.select_tab(name);
                }
            }
            bridge::register(&self.backend, &tree, cx);
        }
        let generation = self.begin_auto_topology_application();
        self.dock.update(cx, |dock, app| {
            if rebuild {
                let saved = self
                    .backend
                    .read(app)
                    .dock_states
                    .get(&self.group)
                    .map(|s| s.hidden.clone());
                manual_dock::install(
                    dock,
                    app,
                    window,
                    &tree,
                    extent,
                    &mut self.preset_hidden,
                    |name| {
                        saved
                            .as_ref()
                            .and_then(|s| s.get(name))
                            .cloned()
                            .unwrap_or_else(|| {
                                crate::persistence::dock_persist::panel_state_with_group(
                                    name,
                                    &self.group,
                                )
                            })
                    },
                );
            } else {
                dock.apply_topology_by_name(&layout, Vec::new(), window, app);
            }
        });
        self.finish_auto_topology_application(generation, cx);
        if restore && !rebuild {
            self.restore_manual_tabs(window, cx);
        }
        true
    }

    /// Record native edits before refitting so subsequent resizes and restarts use the new wish.
    pub(in crate::shell) fn remember_editor_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = self.applied_workspace_mode.into();
        if !bridge::marked(&self.backend.read(cx).presets, &self.group, mode) {
            return false;
        }
        if self.replay_editor(window, cx) {
            return true;
        }
        self.capture_editor_change(window, cx);
        true
    }

    /// Commit only portable choices and retain the released bases in this Shell.
    fn capture_editor_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.applied_workspace_mode.into();
        let extent = self.lease(mode, window, cx).extent();
        let Some((tree, projection)) = self.editor_snapshot(mode, extent, cx) else {
            self.refit_dock(window, cx);
            return;
        };
        let id = self.backend.read(cx).presets.active(&self.group, mode);
        self.editor.projections.insert((mode, id), projection);
        if mode == PresetMode::Auto {
            self.publish_editor_auto(tree, cx);
        } else {
            self.backend.update(cx, |b, app| {
                b.presets.group_mut(&self.group).skip_manual_capture = false;
                slots::remember_dock(&mut b.presets, &self.group, serde_json::json!(tree));
                crate::panels::instance::own::slots::manual_edit(b, &self.group, &tree, app);
                b.presets_dirty |= b.presets_writable;
            });
        }
        self.refit_dock(window, cx);
        if mode == PresetMode::Manual {
            let dump = self.dock.read(cx).dump(cx);
            self.backend
                .update(cx, |b, _| b.store_manual_edit(self.group.clone(), dump));
        }
    }
}
