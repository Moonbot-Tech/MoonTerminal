//! Per-window projection of the editor's portable dock.

use super::*;
use crate::shell::presets::{PresetCx, sections::manual_dock, topology as portable};
use moon_core::config::presets::{PresetTopology, Sections};

/// Before the first measured frame the group viewport is the only available extent.
pub(super) fn window_extent(window: &Window) -> [f32; 2] {
    let size = window.viewport_size();
    [size.width.into(), size.height.into()]
}

impl Shell {
    /// Resolve the shared Auto tree without consulting a particular window's measured bases.
    pub(super) fn auto_wish(&self, cx: &App) -> Option<PresetTopology> {
        let mut tree = bridge::wish(
            &self.backend.read(cx).presets,
            &self.group,
            PresetMode::Auto,
        )?;
        manual_dock::available(&mut tree, &[], true);
        Some(tree)
    }

    /// The rail is outside this host. Its first measured frame replaces the fallback.
    fn editor_extent(&self, window: &Window) -> [f32; 2] {
        let size = self.dock_extent.get();
        if size.width > px(0.) && size.height > px(0.) {
            [size.width.into(), size.height.into()]
        } else {
            window_extent(window)
        }
    }

    /// Publish the portable wish before waking receivers, even on a change of membership.
    pub(super) fn publish_editor_auto(&self, tree: PresetTopology, cx: &mut Context<Self>) {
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
            b.set_auto_dock_topology(geometry, app);
        });
    }

    /// Build missing local instances and keep all temporarily absent Classic views available.
    pub(in crate::shell) fn sync_editor_auto(
        &mut self,
        tree: PresetTopology,
        reveal: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dock_dragging.get() {
            return;
        }
        let extent = self.editor_extent(window);
        let mut layout = bridge::project(&tree, extent);
        if let Some(name) = reveal
            && !layout.panel_names().iter().any(|n| n == name)
        {
            ensure_auto_topology_contains_panel(&mut layout, name);
            let mut changed = bridge::capture(portable::named_pixels(&layout), &tree, extent);
            changed.rail_width = tree.rail_width;
            self.publish_editor_auto(changed, cx);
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
        });
        self.finish_auto_topology_application(generation, cx);
    }

    /// A frame resize reprojects the wish without interpreting the previous host as a drag.
    pub(super) fn refit_editor(
        &mut self,
        extent: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = self.applied_workspace_mode.into();
        let state = &self.backend.read(cx).presets;
        let Some(mut tree) = bridge::wish(state, &self.group, mode) else {
            return bridge::marked(state, &self.group, mode);
        };
        if !self.dock_dragging.get() {
            manual_dock::available(
                &mut tree,
                &self.preset_detached(cx),
                mode == PresetMode::Auto,
            );
            let layout = bridge::project(&tree, extent);
            let generation = self.begin_auto_topology_application();
            self.dock.update(cx, |dock, app| {
                dock.apply_topology_by_name(&layout, Vec::new(), window, app);
            });
            self.finish_auto_topology_application(generation, cx);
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
        let b = self.backend.read(cx);
        if !bridge::marked(&b.presets, &self.group, mode) {
            return false;
        }
        let dump = self.dock.read(cx).dump(cx);
        let Some(value) = PresetCx::capture_dock(
            dump,
            None,
            self.editor_extent(window),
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
                let id = b.presets.active(&self.group, mode);
                b.presets.group_mut(&self.group).skip_manual_capture = false;
                b.presets.remember(
                    &self.group,
                    &id,
                    Sections::from([("manual_dock".into(), value)]),
                );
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
