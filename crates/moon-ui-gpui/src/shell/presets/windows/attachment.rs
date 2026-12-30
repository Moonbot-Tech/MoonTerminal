//! Detaching from a managed dock is a reversible change to the owner's preset.

use gpui::Context;
use moon_core::config::{
    WorkspaceMode,
    presets::{
        PresetMode, PresetTopology, Sections,
        sections::windows::session::{OpenWindow, PanelSlot, WindowSession},
    },
};

use super::{Binding, capture::dock_key, effective, legacy, local, session};
use crate::{
    Backend,
    shell::{Shell, presets::slots},
    window::{detached, preset_window::geometry},
};

/// Ordinary Classic windows still use detached.json. AUTO can detach only under the editor mark.
pub(crate) fn managed(b: &Backend, group: &str) -> bool {
    let mode = b.workspace_mode(group).into();
    session(&b.presets, group, mode).is_some_and(|s| s.claim.is_some())
        || (mode == PresetMode::Auto && b.editor_chart_layout(group))
}

/// A standby terminal must not attach a second copy to the first terminal's physical desktop.
pub(crate) fn can_detach(b: &Backend, group: &str) -> bool {
    let mode = b.workspace_mode(group).into();
    if session(&b.presets, group, mode).is_some_and(|s| s.claim.is_some()) {
        return b
            .preset_windows
            .owners
            .get(group)
            .is_some_and(|o| o.current(b));
    }
    b.workspace_mode(group) == WorkspaceMode::Classic || b.editor_chart_layout(group)
}

impl Shell {
    /// Only the elected owner may enable a reserved AUTO window. A standby can focus an
    /// already open Assets tab but must never schedule a surprise opening at handoff.
    pub(in crate::shell) fn reveal_reserved_assets(&mut self, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let mode = PresetMode::Auto;
        let id = &b.presets.active_auto;
        let name = crate::workspace::AutoWorkspaceSurface::Assets.panel_name();
        let registry = &b.preset_windows;
        let owner = registry
            .owners
            .values()
            .find(|owner| owner.mode == mode && &owner.claim.preset == id && owner.current(b));
        if !owner.is_some_and(|o| o.group == self.group) {
            let live = owner
                .and_then(|o| registry.panel_window(&o.group, name))
                .and_then(|key| registry.live.get(&key))
                .filter(|host| !crate::shell::editor::gate::is_edited(b, host.handle.into()));
            if let Some(host) = live {
                crate::window::preset_window::reveal(host.handle, name.into(), true, cx);
            } else {
                self.inform(rust_i18n::t!("presets.window.assets_owner").to_string(), cx);
            }
            return;
        }
        if let Some(reason) = self.preset_refusal(mode, cx) {
            self.editor_problem(Some(reason), cx);
            return;
        }
        let Some(mut set) = effective(&b.presets, &self.group, mode) else {
            return;
        };
        let Some(child) = set
            .windows
            .iter_mut()
            .find(|w| !w.enabled && w.dock.panel_names().iter().any(|panel| panel == name))
        else {
            return;
        };
        child.enabled = true;
        child.dock.select_tab(name);
        let group = self.group.clone();
        let backend = self.backend.clone();
        let id = id.clone();
        backend.update(cx, |b, c| {
            b.presets.remember(
                &group,
                &id,
                Sections::from([("windows".into(), serde_json::json!(set))]),
            );
            b.presets.invalidate_rows();
            b.presets_dirty = true;
            super::publish(b, &group, c);
        });
        cx.defer(move |app| {
            let b = backend.read(app);
            if b.presets.active_auto == id && b.workspace_mode(&group) == WorkspaceMode::AutoTrading
            {
                detached::raise_existing(&backend, &group, name, app);
            }
        });
    }

    /// Capture the initiating claim, then recheck it once the native tab callback has returned.
    pub(in crate::shell) fn detach_in_preset(
        &self,
        name: String,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        let handle = self.window_handle;
        let shell = cx.weak_entity();
        let mode = self.applied_workspace_mode.into();
        let id = self.backend.read(cx).presets.active(&self.group, mode);
        cx.defer(move |app| {
            let _ = handle.update(app, |_, window, app| {
                let _ = shell.update(app, |s, c| {
                    let b = s.backend.read(c);
                    if b.quitting
                        || c.has_active_drag()
                        || s.preset_refusal(mode, c).is_some()
                        || !can_detach(b, &s.group)
                        || !managed(b, &s.group)
                        || b.presets.active(&s.group, mode) != id
                        || !detached::supports_panel(&name)
                        || crate::shell::editor::gate::is_edited(b, handle)
                    {
                        return;
                    }
                    if b.is_detached(&s.group, &name) {
                        if activate {
                            detached::raise_existing(&s.backend, &s.group, &name, c);
                        }
                        return;
                    }
                    let spec = detached::DetachedSpec::with_saved_geom(
                        &s.backend,
                        c,
                        s.group.clone(),
                        name.clone(),
                    );
                    let raw = legacy::absolute(&spec);
                    let owner = window.display(c).and_then(|d| d.uuid().ok());
                    let Some(rect) =
                        geometry::detached(raw, spec.cascade_origin, owner, &geometry::monitors(c))
                    else {
                        return;
                    };
                    let Ok(key) = legacy::identity(b, None) else {
                        return;
                    };
                    let mut child = legacy::panel(key, name.clone(), rect);
                    child.dock.exchange_books = spec.book_kind;
                    let group = s.group.clone();
                    let mut ctx = s.lease(mode, window, c);
                    let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
                    let mut set = effective(&state, &group, mode).unwrap_or_default();
                    let Some(mut tree) = ctx
                        .capture_live_dock(mode)
                        .and_then(|d| serde_json::from_value::<PresetTopology>(d).ok())
                    else {
                        return;
                    };
                    if !tree.panel_names().contains(&name) {
                        return;
                    }
                    let home = tree.clone();
                    tree.retain_panels(|n| n != name);
                    let slot = Some(PanelSlot {
                        panel: name.clone(),
                        preset: id.clone(),
                    });
                    let item = OpenWindow {
                        window: child.clone(),
                        slot,
                    };
                    let image =
                        local(&mut state, &group, mode).get_or_insert_with(WindowSession::default);
                    image.homes.insert(key, home);
                    image.open.push(item);
                    set.windows.push(child);
                    if mode == PresetMode::Manual {
                        let fields = Sections::from([
                            (dock_key(mode).into(), serde_json::json!(tree)),
                            ("windows".into(), serde_json::json!(set)),
                        ]);
                        state.remember(&group, &id, fields.clone());
                        ctx.apply(mode, &id, &fields, true);
                    } else {
                        state.remember(
                            &group,
                            &id,
                            Sections::from([("windows".into(), serde_json::json!(set))]),
                        );
                        // Only the owner projects the missing panel. Its peers retain the shared dock.
                        ctx.shell
                            .sync_editor_auto(tree, None, true, ctx.window, ctx.app);
                    }
                    ctx.publish(state);
                    if activate {
                        let backend = ctx.shell.backend.clone();
                        ctx.app.defer(move |app| {
                            detached::raise_existing(&backend, &group, &name, app);
                        });
                    }
                });
            });
        });
    }
}

/// A detached panel returns to the surviving slot in its own definition. A stale close must
/// never use the generic home strip or insert a panel into a subsequently selected preset.
pub(super) fn restore_slot(
    binding: Binding,
    panel: String,
    home: PresetTopology,
    cx: &mut Context<Backend>,
) {
    let backend = cx.entity();
    cx.defer(move |app| {
        if !binding.current(backend.read(app)) {
            return;
        }
        let _ = binding.owner.update(app, |root, w, app| {
            let Ok(shell) = root.view().clone().downcast::<Shell>() else {
                return;
            };
            shell.update(app, |s, c| {
                let mode = binding.mode;
                let group = &binding.group;
                let id = &binding.claim.preset;
                let mut ctx = s.lease(mode, w, c);
                let mut state = backend.read(ctx.app).presets.clone();
                let Some(tree) = ctx
                    .capture_live_dock(mode)
                    .and_then(|d| serde_json::from_value::<PresetTopology>(d).ok())
                else {
                    return;
                };
                let restored = slots::keep(tree, home, &[panel], ctx.extent());
                if mode == PresetMode::Manual {
                    let mut sections =
                        Sections::from([(dock_key(mode).into(), serde_json::json!(restored))]);
                    state.remember(group, id, sections.clone());
                    if let Some(set) = effective(&state, group, mode) {
                        sections.insert("windows".into(), serde_json::json!(set));
                    }
                    ctx.apply(mode, id, &sections, true);
                } else {
                    ctx.shell
                        .sync_editor_auto(restored, None, true, ctx.window, ctx.app);
                }
                ctx.publish(state);
            });
        });
    });
}
