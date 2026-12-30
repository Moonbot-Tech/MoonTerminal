//! A live secondary dock. Its logical group comes from the current terminal owner.

pub(crate) mod geometry;
pub(crate) mod main_placement;
mod render;
#[cfg(test)]
pub(crate) mod tests;

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::*;
use moon_core::config::presets::{
    PresetMode, PresetTopology,
    sections::windows::session::{OpenWindow, WindowOrder},
};
use moon_ui::{DockEvent, MoonBackgroundPolicy, MoonHotkeyModifierWatch, Root};

use super::windowing;
use crate::{
    Backend,
    hotkeys::{self, HotkeyAction, HotkeyPress},
    shell::{
        Shell,
        editor::gate,
        presets::windows::{self, WindowDock},
    },
};

/// One selection in one generation of a terminal. Reopening its group retires the old callbacks.
#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub group: String,
    pub mode: PresetMode,
    pub owner: WindowHandle<Root>,
    pub claim: WindowOrder,
}

impl Binding {
    /// Compare the claim as well as the group name to reject a late native event.
    pub(crate) fn current(&self, b: &Backend) -> bool {
        !b.quitting
            && b.group_windows
                .get(&self.group)
                .is_some_and(|handle| handle.window_id() == self.owner.window_id())
            && PresetMode::from(b.workspace_mode(&self.group)) == self.mode
            && windows::session(&b.presets, &self.group, self.mode).and_then(|s| s.claim.as_ref())
                == Some(&self.claim)
    }

    /// Keep a window for a tab or title change, never for a different owner or selection.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.owner.window_id() == other.owner.window_id()
            && self.mode == other.mode
            && self.group == other.group
            && self.claim == other.claim
    }
}

/// The saved rectangle stays distinct from a temporary fit on a replacement display.
pub(crate) struct Live {
    pub handle: WindowHandle<Root>,
    pub binding: Binding,
    pub item: OpenWindow,
}

impl Live {
    /// A same-preset edit can retire a dock without changing its owner's claim.
    /// Reuse the reconciler's identity test while native changes wait for a guard.
    pub(crate) fn current(&self, b: &Backend) -> bool {
        self.binding.current(b)
            && (!b.preset_windows.pending()
                || windows::session(&b.presets, &self.binding.group, self.binding.mode)
                    .is_some_and(|s| s.open.iter().any(|next| self.item.same_host(next))))
    }
}

/// Never use a preset UUID as a native window id. A retiring and a new host can briefly coexist.
#[derive(Default)]
pub(crate) struct Registry {
    pub live: HashMap<WindowId, Live>,
    /// Bounds events only replace the last raw sample and its quiet timer.
    pub pending_bounds: HashMap<WindowId, windows::PendingBounds>,
    pub screens: Option<Vec<moon_core::config::presets::sections::windows::placement::Monitor>>,
    pub waiting_for_display: bool,
    /// A delayed chart restore is shared by all strips in a group.
    pub waiting_charts: HashSet<String>,
    /// Labels of the current selection are shared by all its native windows.
    titles: std::cell::RefCell<HashMap<String, windows::Titles>>,
    /// Keep a detached chart's stable storage address next to its physical id.
    pub charts: HashMap<WindowId, crate::chart_tabs::desktop::Detached>,
    /// Non-durable Add contents travel to the next host without changing the saved tab type.
    pub seeds: HashMap<(String, String), crate::chart_tabs::desktop::Seed>,
    /// A legacy host has no portable id until somebody opens the desktop in the editor.
    pub identities: std::cell::RefCell<HashMap<WindowId, uuid::Uuid>>,
    /// Hand off a complete set, including presets where every window has been turned off.
    pub owners: HashMap<String, Binding>,
    /// An acknowledged map edit applies once to its issuing OS window, never to a replacement.
    pub place_main: HashMap<WindowId, (PresetMode, moon_core::config::presets::PresetId)>,
    pub scheduled: bool,
    /// One cancellable retry for the current desktop. New publications supersede it.
    pub retry: Option<Task<()>>,
    pub retry_delay: std::time::Duration,
    /// Report a failure once until the source recovers or the affected group changes.
    pub failed_capture: Option<String>,
    pub failed_opens: HashSet<(WindowId, uuid::Uuid)>,
    /// True until the serial lane accepts the coordinated save, including a final exit.
    pub files_dirty: bool,
    /// Disabled windows reserve their names too. Replaced with each effective selection.
    pub reserved: HashMap<String, HashSet<String>>,
    /// Captured at enqueue time, so later focus changes cannot redirect an open.
    pub focused: Option<WindowId>,
    retiring: HashSet<WindowId>,
}

impl Registry {
    /// A delayed display retry still owns the outstanding removal, even between scheduled passes.
    fn pending(&self) -> bool {
        self.scheduled || self.waiting_for_display
    }

    /// Only a pending native change can leave a stale surface underneath a different key window.
    pub(crate) fn handing_off(&self) -> bool {
        !self.retiring.is_empty() || (self.pending() && !self.live.is_empty())
    }

    /// Stop retaining typed captions as soon as the terminal is removed.
    pub(crate) fn forget_titles(&mut self, gone: &impl Fn(&str) -> bool) {
        self.titles.get_mut().retain(|group, _| !gone(group));
    }

    /// Find a secondary surface by its unique panel name, including a covered tab.
    pub(crate) fn panel_window(&self, group: &str, name: &str) -> Option<WindowId> {
        self.live.iter().find_map(|(&id, host)| {
            (host.binding.group == group
                && host
                    .item
                    .window
                    .dock
                    .panel_names()
                    .iter()
                    .any(|n| n == name))
            .then_some(id)
        })
    }

    /// Remove callback authority before the native close, which may run after a replacement opens.
    pub(crate) fn take(&mut self, id: WindowId) -> Option<WindowHandle<Root>> {
        let host = self.live.remove(&id)?;
        self.pending_bounds.remove(&id);
        self.focused.take_if(|focus| *focus == id);
        self.retiring.insert(id);
        Some(host.handle)
    }

    /// Only the registered physical host can change this group's local memory.
    pub(crate) fn binding(&self, handle: AnyWindowHandle) -> Option<&Binding> {
        self.live.get(&handle.window_id()).map(|host| &host.binding)
    }
}

/// Revoke callbacks when publication removes the dock, before native retirement.
pub(crate) fn retired(b: &Backend, handle: AnyWindowHandle) -> bool {
    b.preset_windows.retiring.contains(&handle.window_id())
        || b.preset_windows
            .live
            .get(&handle.window_id())
            .is_some_and(|host| !host.current(b))
}

/// A secondary dock has a focus chain and modifier state of its own.
pub(crate) struct PresetHost {
    backend: Entity<Backend>,
    group: String,
    shell: WeakEntity<Shell>,
    handle: AnyWindowHandle,
    dock: WindowDock,
    modifier_watch: MoonHotkeyModifierWatch,
    focus: FocusHandle,
    applying: u64,
    title: String,
    geometry: moon_core::config::layout::GeomRect,
    body: [f32; 2],
    zoom: f32,
}

/// Let the map and the native window agree on the content size under a non-default UI zoom.
fn extent(window: &Window) -> [f32; 2] {
    let size = window.viewport_size();
    moon_core::config::presets::edit::windows::window_body([size.width.into(), size.height.into()])
}

/// The owner label can change independently of the published desktop.
fn title(backend: &Backend, group: &str, item: &OpenWindow) -> String {
    let (caption, owner) = title_parts(backend, group, item);
    format!("{caption} · {owner}")
}

/// Keep the caption separate from the owner. A typed caption can itself contain a separator.
fn title_parts<'a>(
    backend: &Backend,
    group: &'a str,
    item: &OpenWindow,
) -> (String, windows::OwnerLabel<'a>) {
    let mode = backend.workspace_mode(group).into();
    let revision = backend.presets.revision;
    let mut titles = backend.preset_windows.titles.borrow_mut();
    let cache = match titles.get_mut(group) {
        Some(cache) => cache,
        None => titles.entry(group.to_owned()).or_default(),
    };
    let caption = cache
        .get(item.window.id, Some((mode, revision)), || {
            windows::published_titles(backend, group, mode)
        })
        .unwrap_or_else(|| {
            item.window
                .name
                .clone()
                .unwrap_or_else(|| windows::caption(&item.window.visible_kinds()))
        });
    (caption, windows::owner_label(backend, group))
}

impl PresetHost {
    /// Construct the panel entities in the actual native window, without creating another Shell.
    fn new(
        backend: Entity<Backend>,
        shell: WeakEntity<Shell>,
        group: String,
        item: &OpenWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handle = window.window_handle();
        crate::design::window_look::bind(&backend, &group, window, cx);
        windowing::configure_shell_clear_color(window, cx);
        let dock = WindowDock::new(
            &backend,
            &group,
            &item.window.dock,
            extent(window),
            window,
            cx,
        );
        cx.subscribe_in(
            &dock.area,
            window,
            |this, _, event: &DockEvent, window, cx| {
                if this.applying == 0
                    && matches!(
                        event,
                        DockEvent::LayoutChanged | DockEvent::PanelActivated { .. }
                    )
                    && this.accepts_input(cx)
                {
                    let active = match event {
                        DockEvent::PanelActivated { panel_name } => Some(panel_name.as_ref()),
                        _ => None,
                    };
                    let tree = this.dock.capture(active, cx);
                    this.backend.update(cx, |b, c| {
                        windows::changed(b, this.handle, Some(tree), None, c)
                    });
                    cx.notify();
                }
                if let DockEvent::TabContextMenu {
                    panel_name,
                    position,
                } = event
                    && this.accepts_input(cx)
                {
                    crate::panels::tab_menu::open(
                        panel_name,
                        *position,
                        &this.backend,
                        None,
                        window,
                        cx,
                    );
                }
            },
        )
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| {
            let placing = main_placement::on_bounds(window, cx);
            windows::display_event(&this.backend, cx);
            if this.zoom != window.content_zoom() {
                this.zoom = window.content_zoom();
                geometry::sync_minimum(&this.backend, window, cx);
            }
            let area = extent(window);
            if this.body != area {
                this.body = area;
                this.applying += 1;
                this.dock.refit(area, window, cx);
                this.finish_projection(cx);
            }
            let raw = windowing::native_rect(window);
            let moved = std::mem::replace(&mut this.geometry, raw) != raw;
            // AppKit reports identical local rectangles on different screens.
            if !placing && (moved || cfg!(target_os = "macos")) && this.accepts_input(cx) {
                this.backend
                    .update(cx, |b, c| windows::move_sample(b, this.handle, raw, c));
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            gate::activation(&this.backend, window, cx);
            if window.is_window_active() {
                windows::display_event(&this.backend, cx);
                this.activity(cx);
            } else {
                this.modifier_watch.forget();
                this.backend.update(cx, |b, _| {
                    b.preset_windows
                        .focused
                        .take_if(|focus| *focus == this.handle.window_id());
                    if b.cancel_hold.armed_window() == Some(this.handle) {
                        b.cancel_hold.clear();
                    }
                });
            }
        })
        .detach();
        gate::on_window_begin(&backend, handle, cx, |this, _| {
            this.modifier_watch.interrupt()
        });

        // Losing the parent also destroys native children. Only an explicit cross edits the preset.
        let user = Rc::new(Cell::new(false));
        let requested = user.clone();
        let weak = backend.downgrade();
        let owner_group = group.clone();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(b) = weak.upgrade() {
                let b = b.read(cx);
                if b.preset_guards.blocked(&owner_group) || gate::is_edited(b, handle) {
                    return false;
                }
            }
            requested.set(true);
            true
        });
        cx.on_release(move |this, app| {
            let id = this.handle.window_id();
            this.backend.update(app, |b, cx| {
                windows::flush_move(b, id, cx);
                gate::closed(b, id, cx);
                b.preset_windows.focused.take_if(|focus| *focus == id);
                b.preset_windows.retiring.remove(&id);
                if let Some(host) = b.preset_windows.live.remove(&id)
                    && user.get()
                    && host.current(b)
                {
                    windows::user_closed(b, host, cx);
                }
            });
        })
        .detach();
        let title = title(backend.read(cx), &group, item);
        // A rounded or fitted size already reported at open is not a user drag.
        let geometry = windowing::native_rect(window);
        Self {
            backend,
            group,
            shell,
            handle,
            dock,
            title,
            geometry,
            body: extent(window),
            zoom: window.content_zoom(),
            modifier_watch: MoonHotkeyModifierWatch::default(),
            focus: cx.focus_handle().tab_stop(true),
            applying: 0,
        }
    }

    /// Suppress layout events from projection itself through the end of the effect cycle.
    fn finish_projection(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = weak.update(app, |this, _| this.applying -= 1);
        });
    }

    /// An owner handoff and an editor both invalidate commands already in the event queue.
    fn accepts_input(&self, cx: &App) -> bool {
        let b = self.backend.read(cx);
        b.preset_windows.live.contains_key(&self.handle.window_id())
            && !gate::is_edited(b, self.handle)
    }

    /// Include activation as well as mouse movement in the owner's inactivity calculation.
    fn activity(&self, cx: &mut App) {
        if self.accepts_input(cx) {
            self.backend.update(cx, |b, cx| {
                b.preset_windows.focused = Some(self.handle.window_id());
                b.note_main_input(&self.group);
                b.focus_singleton_owner(&self.group, cx);
            });
        }
    }

    /// The chart already ran pre-dispatch. Resolve the owner again on this deferred turn.
    pub(crate) fn dispatch(&self, action: HotkeyAction, window: &mut Window, cx: &mut App) -> bool {
        if !self.accepts_input(cx) {
            return true;
        }
        self.shell
            .update(cx, |shell, scx| {
                shell.dispatch_hotkey(action, HotkeyPress::POINTER, window, scx)
            })
            .unwrap_or(true)
    }

    /// Resolve shortcuts through the group Shell, preserving the child's window and text focus.
    fn key(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
        if self.accepts_input(cx) {
            let _ = self
                .shell
                .update(cx, |shell, scx| shell.on_hotkey(event, window, scx));
        } else {
            cx.stop_propagation();
        }
    }

    /// A modifier may be bound independently in the host where it was pressed.
    fn modifier(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut App) {
        if !self.accepts_input(cx) {
            self.modifier_watch.prime(event.modifiers, event.capslock);
            cx.stop_propagation();
            return;
        }
        let typing = window.is_text_input_active();
        let b = self.backend.read(cx);
        let keys = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
        if let Some(action) =
            hotkeys::resolve_modifiers(&mut self.modifier_watch, event, keys, typing)
            && (hotkeys::pre_dispatch(action, false, &self.backend, window, cx)
                || self.dispatch(action, window, cx))
        {
            cx.stop_propagation();
        }
    }

    /// A navigation-only update keeps the existing native window and GPU canvases.
    pub(crate) fn select(
        &mut self,
        tree: &PresetTopology,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.applying += 1;
        self.dock.activate(tree, window, cx);
        self.finish_projection(cx);
        cx.notify();
    }
}

/// A panel may request its own activation mid-update. Wait for its lease to end
/// and check the physical recipient again before changing its dock or focus.
pub(crate) fn reveal(handle: WindowHandle<Root>, panel: String, raise: bool, cx: &mut App) {
    cx.defer(move |app| {
        let _ = handle.update(app, |root, window, app| {
            let Ok(host) = root.view().clone().downcast::<PresetHost>() else {
                return;
            };
            let host = host.read(app);
            if !host.accepts_input(app) {
                return;
            }
            let area = host.dock.area.clone();
            if area.update(app, |dock, c| {
                dock.activate_panel_by_name(&panel, window, c)
            }) && raise
            {
                window.activate_window();
            }
        });
    });
}

/// Create a real dock only after the owner has returned from its update.
pub(crate) fn spawn(
    backend: &Entity<Backend>,
    binding: Binding,
    item: OpenWindow,
    placement: geometry::Placement,
    cx: &mut App,
) -> anyhow::Result<()> {
    let b = backend.read(cx);
    if !binding.current(b) || b.preset_guards.blocked(&binding.group) {
        return Ok(());
    }
    let shell = binding
        .owner
        .read(cx)?
        .view()
        .clone()
        .downcast::<Shell>()
        .map_err(|_| anyhow::anyhow!("missing preset owner"))?
        .downgrade();
    let (display, bounds) = placement
        .native(cx)
        .ok_or_else(|| anyhow::anyhow!("missing preset display"))?;
    let mut options = windowing::detached_panel_window_options(
        title(b, &binding.group, &item),
        bounds,
        Some(display),
        Some(binding.owner.into()),
    );
    options.focus = false;
    options.window_min_size = Some(placement.minimum_size());
    #[cfg(test)]
    if cx.has_global::<tests::FailNextOpen>() {
        cx.remove_global::<tests::FailNextOpen>();
        anyhow::bail!("native allocation refused");
    }
    let handle = cx.open_window(options, |window, cx| {
        #[cfg(test)]
        if let Some(grid) = cx.try_global::<main_placement::tests::Rounding>() {
            window.resize(grid.report(window.bounds().size));
        }
        // The platform has allocated a window. Only now may this strip take its chart loan.
        windows::reopen(backend, &binding, &item, cx);
        let host = cx.new(|cx| {
            PresetHost::new(
                backend.clone(),
                shell,
                binding.group.clone(),
                &item,
                window,
                cx,
            )
        });
        cx.new(|cx| {
            windowing::frame(
                Root::new(host, window, cx).background_policy(MoonBackgroundPolicy::NoFill),
            )
        })
    })?;
    backend.update(cx, |b, c| {
        let owner = binding.owner.into();
        b.preset_windows.live.insert(
            handle.window_id(),
            Live {
                handle,
                binding,
                item,
            },
        );
        gate::attached(b, owner, handle.into(), c);
    });
    // open_window already painted before the registry could resolve this panel's owner.
    // Background windows may receive neither focus nor a resize to invalidate the dock.
    handle.update(cx, |_, window, _| window.refresh())?;
    let weak = backend.downgrade();
    super::titles::track(
        handle.into(),
        true,
        move |cx| {
            weak.upgrade()
                .and_then(|b| {
                    let b = b.read(cx);
                    let host = b.preset_windows.live.get(&handle.window_id())?;
                    Some(title(b, &host.binding.group, &host.item))
                })
                .unwrap_or_else(|| windowing::APP_ID.to_owned())
        },
        cx,
    );
    Ok(())
}
