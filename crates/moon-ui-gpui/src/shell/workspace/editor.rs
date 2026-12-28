//! Per-window projection of the editor's portable dock.

use super::*;
use crate::shell::presets::{PresetCx, sections::manual_dock, slots, topology as portable};
use moon_core::config::presets::{PresetTopology, Sections, ids::is_copy};

/// Only one pending replay per window, even during a continuous resize.
#[derive(Default)]
pub(in crate::shell) struct EditorState {
    /// Chart hosts suspended by the mode switch, excluded from removal handover.
    pub(in crate::shell) parked_charts: Vec<String>,
    cached: Option<(u64, PresetMode, PresetTopology)>,
    pending: bool,
    reveal: Option<String>,
    activate: bool,
}

impl Shell {
    /// Cache only the decoded portable tree. Detached membership and extent are window-local.
    fn editor_wish(&mut self, mode: PresetMode, cx: &App) -> Option<PresetTopology> {
        let state = &self.backend.read(cx).presets;
        if !bridge::marked(state, &self.group, mode) {
            self.editor.cached = None;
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

    /// Resolve the shared Auto tree without consulting a particular window's measured bases.
    pub(super) fn auto_wish(&mut self, cx: &App) -> Option<PresetTopology> {
        let mut tree = self.editor_wish(PresetMode::Auto, cx)?;
        manual_dock::available(&mut tree, &[], true);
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
            if !b.set_auto_dock_topology(geometry, app) {
                b.auto_workspace_layout_revision()
                    .update(app, |_, cx| cx.notify());
            }
        });
    }

    /// A tab click is private even for panels outside the legacy list of Auto surfaces.
    pub(in crate::shell) fn remember_editor_tab(&self, name: &str, cx: &mut Context<Self>) {
        if self.applying_auto_topology || self.backend.read(cx).presets.live_auto.engine.is_none() {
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
            let shown = &mut b.presets.group_mut(&self.group).live_auto.blocks.shown;
            let present = layout.panel_names();
            shown.retain(|n| !strip.contains(n) && present.contains(n));
            shown.push(name.into());
            b.presets_dirty |= b.presets_writable;
        });
    }

    /// Enter Auto with the group's own tab choices over the preset's initial selection.
    pub(super) fn enter_editor_auto(
        &mut self,
        mut tree: PresetTopology,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.read(cx);
        if let Some(name) = backend.auto_workspace_tab(&self.group) {
            tree.select_tab(name);
        }
        if let Some(group) = backend.presets.groups.get(&self.group) {
            for name in &group.live_auto.blocks.shown {
                tree.select_tab(name);
            }
        }
        self.classic_dock_layout = Some(self.dock.read(cx).named_layout(cx));
        self.dock_extent.set(Size::default());
        self.applied_workspace_mode = WorkspaceMode::AutoTrading;
        self.header_core_selector_open = false;
        self.dock.update(cx, |dock, app| {
            dock.set_layout_editable(true, app);
            dock.set_detach_allowed(false, app);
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
        if !self.editor.pending {
            self.editor.pending = true;
            let shell = cx.weak_entity();
            window.on_next_frame(move |window, app| {
                let _ = shell.update(app, |this, cx| {
                    this.replay_editor(window, cx);
                });
            });
        }
        true
    }

    /// Always resolve the newest revision before a stale dock can publish over it.
    fn replay_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !std::mem::take(&mut self.editor.pending) {
            return false;
        }
        if self.defer_editor(None, false, window, cx) {
            return true;
        }
        let reveal = self.editor.reveal.take();
        let activate = std::mem::take(&mut self.editor.activate);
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
        let mut layout = bridge::project(&tree, extent);
        if let Some(name) = reveal
            && !layout.panel_names().iter().any(|n| n == name)
        {
            ensure_auto_topology_contains_panel(&mut layout, name);
            let mut changed = bridge::capture(portable::named_pixels(&layout), &tree, extent);
            changed.rail_width = tree.rail_width;
            tree = changed;
            self.publish_editor_auto(tree.clone(), cx);
            layout = bridge::project(&tree, extent);
        }
        bridge::register(&self.backend, &tree, cx);
        let mut extra = self.auto_only_panels.clone();
        self.push_missing_auto_topology_panels(&layout, &mut extra, window, cx);
        let generation = self.begin_auto_topology_application();
        self.dock.update(cx, |dock, app| {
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
        let layout = bridge::project(&tree, extent);
        let current = self.dock.read(cx).topology_by_name(cx);
        if layout == current {
            return true;
        }
        let rebuild = layout.panel_names() != current.panel_names();
        if rebuild && mode == PresetMode::Auto {
            self.sync_editor_auto(tree, None, false, window, cx);
            return true;
        }
        if rebuild {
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
        let extent = self.lease(mode, window, cx).extent();
        let b = self.backend.read(cx);
        let dump = self.dock.read(cx).dump(cx);
        let Some(value) = PresetCx::capture_dock(
            dump,
            None,
            extent,
            &b.presets,
            &self.group,
            mode,
            &self.preset_detached(cx),
        ) else {
            return true;
        };
        if mode == PresetMode::Auto {
            if let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value) {
                tree.rail_width = self.auto_wish(cx).and_then(|tree| tree.rail_width);
                self.publish_editor_auto(tree, cx);
            }
        } else {
            self.backend.update(cx, |b, _| {
                b.presets.group_mut(&self.group).skip_manual_capture = false;
                slots::remember_dock(&mut b.presets, &self.group, value);
                b.presets.invalidate_rows();
                b.presets_dirty |= b.presets_writable;
            });
        }
        self.refit_dock(window, cx);
        if mode == PresetMode::Manual {
            let dump = self.dock.read(cx).dump(cx);
            self.backend
                .update(cx, |b, _| b.store_manual_edit(self.group.clone(), dump));
        }
        true
    }
}
