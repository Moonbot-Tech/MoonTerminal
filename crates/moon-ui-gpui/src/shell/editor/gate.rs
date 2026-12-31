//! Window-local ownership of command input during a workspace edit.

mod desktop;
mod keys;
mod pointer;

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{AnyWindowHandle, App, Context, Entity, EventEmitter, KeystrokeEvent, Window, WindowId};
use moon_core::config::presets::sections::look::LookSection;

use crate::{Backend, panels::instance::PanelSubscription as _};
pub(crate) use pointer::{Frame, capture, finish_release, frame, mark, release_look, shield};

/// Return true only to let the focused editor field process this keystroke.
pub(crate) type KeyHook = Rc<dyn Fn(&KeystrokeEvent, &mut Window, &mut App) -> bool>;

/// State which lives exactly as long as this window's editor.
struct Edit {
    /// Physical owner at entry. An independently edited secondary is its own root.
    root: AnyWindowHandle,
    keys: Option<KeyHook>,
    frame: Frame,
    auto_offer: Option<String>,
    /// An undersized client constrains only this preview, never the draft journal.
    preview_limit: Option<u16>,
    scene: Option<SceneMarket>,
}

/// A preview can describe a market but never has a tradable pane. Explicit absence
/// distinguishes a draft with no chart from a window that has no mounted editor.
#[derive(Clone, PartialEq)]
pub(crate) struct SceneMarket(pub Option<(moon_core::session::CoreId, String)>);

/// Store preview data with the input lock so it cannot survive closing the editor.
pub(super) fn set_scene_market(
    b: &mut Backend,
    window: AnyWindowHandle,
    next: SceneMarket,
    cx: &mut Context<Backend>,
) {
    if let Some(edit) = b.edit_gate.windows.get_mut(&window)
        && edit.scene.as_ref() != Some(&next)
    {
        edit.scene = Some(next);
        cx.notify();
    }
}

/// The panel, inspector, cards and strip all read the same scene snapshot.
pub(crate) fn scene_market<'a>(b: &'a Backend, group: &str) -> Option<&'a SceneMarket> {
    let owner = AnyWindowHandle::from(*b.group_windows.get(group)?);
    b.edit_gate.windows.get(&owner)?.scene.as_ref()
}

/// One entry per edited OS window, including detached hosts.
#[derive(Default)]
pub(crate) struct EditGate {
    windows: HashMap<AnyWindowHandle, Edit>,
    pointer: desktop::Tracker,
    /// An explicit exit leaves GPUI's cached position intact. Normal and floating
    /// AppKit windows do not request these events, so this cannot detect a focus change.
    #[cfg(any(target_os = "macos", test))]
    pointer_outside: std::cell::RefCell<HashSet<WindowId>>,
    /// Auto-repeat can outlive the editor and move between terminal windows.
    keys: keys::Keys,
    /// Edits removed under a stationary pointer still own market refusals until a
    /// hit in the next live frame, including a key received by a different window.
    awaiting_hit: HashSet<AnyWindowHandle>,
}

/// Popup and gesture owners retire their own state without committing a pending value.
struct Started(AnyWindowHandle);

impl EventEmitter<Started> for Backend {}

/// A scene copy cannot own an open popup, even when its live counterpart does.
pub(crate) fn on_begin<T: 'static>(
    block: &crate::panels::instance::BlockCx,
    backend: &Entity<Backend>,
    owner: AnyWindowHandle,
    cx: &mut Context<T>,
    dismiss: impl Fn(&mut T, &mut Context<T>) + 'static,
) {
    if block.is_preview() {
        return;
    }
    on_window_begin(backend, owner, cx, dismiss);
}

/// Window owners without a block are bound to the host that created them.
pub(crate) fn on_window_begin<T: 'static>(
    backend: &Entity<Backend>,
    owner: AnyWindowHandle,
    cx: &mut Context<T>,
    dismiss: impl Fn(&mut T, &mut Context<T>) + 'static,
) {
    on_begin_in(backend, cx, move |_| Some(owner), dismiss);
}

/// A chart follows the owner of its last rendered slot and drops the listener on release.
pub(crate) fn on_begin_in<T: 'static>(
    backend: &Entity<Backend>,
    cx: &mut Context<T>,
    host: impl Fn(&T) -> Option<AnyWindowHandle> + 'static,
    dismiss: impl Fn(&mut T, &mut Context<T>) + 'static,
) {
    cx.subscribe(backend, move |this, _, event: &Started, cx| {
        if host(this) == Some(event.0) {
            dismiss(this, cx);
            cx.notify();
        }
    })
    .until_release(cx);
}

/// One input rule for editors, removed docks waiting on a guard and retiring native hosts.
pub(crate) fn is_edited(b: &Backend, owner: AnyWindowHandle) -> bool {
    b.edit_gate.windows.contains_key(&owner) || crate::window::preset_window::retired(b, owner)
}

/// An exit invalidates the stored coordinates until a move in that same window.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn pointer_outside(b: &Backend, owner: AnyWindowHandle) -> bool {
    b.edit_gate
        .pointer_outside
        .borrow()
        .contains(&owner.window_id())
}

/// The workspace and the editor's slider must show the same temporary zoom.
pub(crate) fn preview_look(
    b: &Backend,
    owner: AnyWindowHandle,
    requested: LookSection,
) -> LookSection {
    let Some(limit) = b
        .edit_gate
        .windows
        .get(&owner)
        .and_then(|e| e.preview_limit)
    else {
        return requested;
    };
    LookSection::new(requested.theme(), requested.scale().map(|s| s.min(limit)))
}

/// Wake the existing window binding only when a constraint changes. The limit
/// disappears with this edit, including on Cancel, without queuing a journal write.
pub(super) fn set_preview_limit(
    backend: &Entity<Backend>,
    owner: AnyWindowHandle,
    limit: Option<u16>,
    cx: &mut App,
) -> bool {
    if backend
        .read(cx)
        .edit_gate
        .windows
        .get(&owner)
        .is_none_or(|e| e.preview_limit == limit)
    {
        return false;
    }
    backend.update(cx, |b, cx| {
        if let Some(edit) = b.edit_gate.windows.get_mut(&owner) {
            edit.preview_limit = limit;
            cx.notify();
        }
    });
    true
}

/// A quit or move confirmation takes input ahead of both the scene and the terminal.
pub(super) fn dialog_open(window: &Window, cx: &App) -> bool {
    window
        .root::<moon_ui::Root>()
        .flatten()
        .is_some_and(|root| root.read(cx).active_dialog_count() != 0)
}

/// Keep one invitation on its window until the MANUAL draft releases the mode.
pub(crate) fn defer_auto_offer(b: &mut Backend, owner: AnyWindowHandle, group: String) {
    if let Some(edit) = b.edit_gate.windows.get_mut(&owner) {
        edit.auto_offer = Some(group);
    }
}

/// Take this window's input before closing anything that can write on blur.
pub(crate) fn begin(
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
    keys: Option<KeyHook>,
) {
    let owner = window.window_handle();
    if is_edited(backend.read(cx), owner) {
        return;
    }
    let children = backend.update(cx, |b, cx| {
        b.edit_gate.pointer.starting(cx);
        lock(b, owner, owner, keys, cx);
        let children = b
            .preset_windows
            .live
            .values()
            .filter(|w| w.binding.owner.window_id() == owner.window_id())
            .map(|w| AnyWindowHandle::from(w.handle))
            .filter(|w| !b.edit_gate.windows.contains_key(w))
            .collect::<Vec<_>>();
        for &child in &children {
            lock(b, owner, child, None, cx);
        }
        children
    });
    // Install every capture veto first. Dismissal can run a blur listener in another host.
    dismiss(backend, window, cx);
    for child in children {
        let _ = child.update(cx, |_, w, c| dismiss(backend, w, c));
    }
}

/// A new owner may already be editing when the previous owner releases the desktop.
pub(crate) fn attached(
    b: &mut Backend,
    root: AnyWindowHandle,
    child: AnyWindowHandle,
    cx: &mut Context<Backend>,
) {
    if is_edited(b, root) && !is_edited(b, child) {
        lock(b, root, child, None, cx);
        let backend = cx.entity();
        cx.defer(move |app| {
            if is_edited(backend.read(app), child) {
                let _ = child.update(app, |_, w, c| dismiss(&backend, w, c));
            }
        });
    }
}

/// Retire the listeners and held gestures addressed to this physical window alone.
fn lock(
    b: &mut Backend,
    root: AnyWindowHandle,
    owner: AnyWindowHandle,
    keys: Option<KeyHook>,
    cx: &mut Context<Backend>,
) {
    // The first draft frame needs the market to explain missing orders. Initialize
    // just that value with the lock, without waking other windows' input observers.
    let scene = b
        .terminal_group(owner.window_id())
        .filter(|group| b.group_window_id(group) == Some(owner.window_id()))
        .and_then(|group| b.button_chart(group))
        .map(|target| SceneMarket(Some(target.chart.market.clone())));
    b.edit_gate.windows.insert(
        owner,
        Edit {
            root,
            keys,
            frame: Frame::default(),
            auto_offer: None,
            scene,
            preview_limit: None,
        },
    );
    revoke(b, owner, cx);
}

/// Drop held gestures at publication even when a native close has to wait.
pub(crate) fn revoke(b: &mut Backend, owner: AnyWindowHandle, cx: &mut Context<Backend>) {
    if b.cancel_hold.armed_window() == Some(owner) {
        use crate::hotkeys::cancel_hold::HoldKey;
        if let Some(key) = b.cancel_hold.armed_key() {
            b.edit_gate.keys.spend(
                owner.window_id(),
                match key {
                    HoldKey::Tab => "tab",
                    HoldKey::Delete => "delete",
                },
                cx.background_executor().now(),
            );
        }
        b.cancel_hold.clear();
    }
    if let Some(chart) = b.last_chart.remove(&owner)
        && b.hovered_chart
            .as_ref()
            .is_some_and(|h| h.entity_id() == chart.entity_id())
    {
        b.hovered_chart = None;
        guard_chart(b, owner, cx);
    }
    b.refresh_window_mark(owner.window_id(), cx);
    cx.emit(Started(owner));
}

/// Release input capture after the lock is visible to the popup and gesture callbacks.
fn dismiss(backend: &Entity<Backend>, window: &mut Window, cx: &mut App) {
    window.release_pointer();
    if backend.read(cx).edit_gate.pointer.owns_press(window) {
        backend.read(cx).edit_gate.pointer.released();
        if cx.has_active_drag() {
            cx.stop_active_drag(window);
        }
    }
    if let Some(root) = window.root::<moon_ui::Root>().flatten() {
        root.update(cx, |root, cx| {
            root.close_context_menu(window, cx);
            root.close_all_dialogs(window, cx);
            root.close_sheet(window, cx);
        });
    }
    window.blur();
    window.refresh();
}

/// A covered order book has no safe fallback until the replacement frame gets a hit.
fn guard_chart(b: &mut Backend, owner: AnyWindowHandle, cx: &mut Context<Backend>) {
    b.chart_pointer_guard.switched(owner, true);
    cx.emit(crate::hotkeys::ChartHoverLost(owner));
}

/// Let the window receive commands again and wake any deferred offers.
pub(crate) fn end(backend: &Entity<Backend>, window: &mut Window, cx: &mut App) {
    let owner = window.window_handle();
    if !is_edited(backend.read(cx), owner) {
        return;
    }
    let released = backend
        .read(cx)
        .edit_gate
        .windows
        .iter()
        .filter_map(|(&handle, edit)| (edit.root == owner).then_some(handle))
        .collect::<Vec<_>>();
    let covered: HashSet<_> = released
        .iter()
        .copied()
        .filter(|w| desktop::over(backend, window, Some(*w), cx))
        .collect();
    backend.update(cx, |b, cx| {
        for &handle in &released {
            if let Some(group) = b
                .edit_gate
                .windows
                .remove(&handle)
                .and_then(|e| e.auto_offer)
            {
                let backend = cx.entity();
                cx.defer(move |app| {
                    crate::workspace::second_core::ask_in_group_window(backend, group, app)
                });
            }
            if covered.contains(&handle) {
                b.edit_gate.awaiting_hit.insert(handle);
                guard_chart(b, handle, cx);
            }
            note_input(b, handle);
            b.refresh_window_mark(handle.window_id(), cx);
        }
        cx.notify();
    });
    for handle in released {
        if handle == owner {
            window.refresh();
        } else {
            let _ = handle.update(cx, |_, w, _| w.refresh());
        }
    }
}

/// A live Main stack keeps its normal inactivity timer while its owner is editing.
fn note_input(b: &mut Backend, owner: AnyWindowHandle) {
    if let Some(group) = b.edit_gate.pointer.group(owner) {
        b.note_main_input(&group);
    }
}

/// Closing a window also releases a hook which might otherwise keep its fields alive.
pub(crate) fn closed(b: &mut Backend, id: WindowId, cx: &mut Context<Backend>) {
    b.retire_chart_window(id);
    b.refresh_window_mark(id, cx);
    b.preset_windows.identities.get_mut().remove(&id);
    b.preset_windows.place_main.remove(&id);
    if b.cancel_hold
        .armed_window()
        .is_some_and(|handle| handle.window_id() == id)
    {
        b.cancel_hold.clear();
    }
    b.edit_gate.windows.retain(|w, _| w.window_id() != id);
    b.edit_gate.keys.closed(id);
    #[cfg(any(target_os = "macos", test))]
    b.edit_gate.pointer_outside.get_mut().remove(&id);
    if let Some(group) = b.edit_gate.pointer.closed(id)
        && b.window_looks
            .get(&*group)
            .is_some_and(|look| look.hold.closed(id))
    {
        cx.notify();
    }
    if b.fig_selected_host.is_some_and(|w| w.window_id() == id) {
        b.fig_selected_host = None;
    }
    b.edit_gate.awaiting_hit.retain(|w| w.window_id() != id);
}

/// The keyboard can be over a different group, or over no chart at all.
pub(crate) fn selected_figure_edited(b: &Backend) -> bool {
    b.fig_selected_host.is_some_and(|owner| is_edited(b, owner))
}

/// Keep market commands gated across the gap between uncovering and the next hit.
fn watching(b: &Backend) -> bool {
    !b.edit_gate.windows.is_empty()
        || !b.edit_gate.awaiting_hit.is_empty()
        || b.preset_windows.handing_off()
}

/// Either end of a market command can be covered.
pub(crate) fn blocked(backend: &Entity<Backend>, window: &Window, cx: &mut App) -> bool {
    let b = backend.read(cx);
    is_edited(b, window.window_handle())
        || (watching(b) && desktop::over(backend, window, None, cx))
}

/// Delete can cancel an order, and Undo can delete an armed figure on the core.
pub(crate) fn spends(
    action: crate::hotkeys::HotkeyAction,
    backend: &Entity<Backend>,
    window: &Window,
    cx: &mut App,
) -> bool {
    use crate::hotkeys::HotkeyAction as A;
    let b = backend.read(cx);
    is_edited(b, window.window_handle())
        || (action == A::FigAlert && selected_figure_edited(b))
        || (watching(b)
            && (action.addresses_market()
                || matches!(
                    action,
                    A::NewLong
                        | A::NewShort
                        | A::CancelHoveredOrder
                        | A::FigAlert
                        | A::FigDelete
                        | A::FigUndo
                        | A::CancelAllBuys
                        | A::CancelAllBuysAllCores
                ))
            && desktop::over(backend, window, None, cx))
}

/// The application interceptor gets only presses. Both terminal roots report releases
/// during capture, even when an input field or the editor will consume the event.
pub(crate) fn release_key(backend: &Entity<Backend>, key: &str, cx: &mut App) {
    if backend.read(cx).edit_gate.keys.watching {
        let now = cx.background_executor().now();
        backend.update(cx, |b, _| b.edit_gate.keys.release(key, now));
    }
}

/// Losing focus can redirect the only physical release to another application.
pub(crate) fn activation(backend: &Entity<Backend>, window: &Window, cx: &mut App) {
    if !window.is_window_active() {
        release_look(backend, window, None, cx);
    }
    if backend.read(cx).edit_gate.keys.watching {
        backend.update(cx, |b, _| {
            b.edit_gate.keys.activation(
                window.window_handle().window_id(),
                window.is_window_active(),
            )
        });
    }
}

/// Take repeats before focus navigation, key bindings and the terminal's own Tab handling.
pub(crate) fn intercept(
    backend: &Entity<Backend>,
    ev: &KeystrokeEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let b = backend.read(cx);
    let owner = window.window_handle().window_id();
    if is_edited(b, window.window_handle()) {
        let edit = b.edit_gate.windows.get(&window.window_handle());
        let allow_dialog =
            edit.is_some_and(|e| e.root == window.window_handle()) && dialog_open(window, cx);
        let hook = edit.and_then(|edit| edit.keys.clone());
        backend.update(cx, |b, cx| {
            b.edit_gate
                .keys
                .spend(owner, &ev.keystroke.key, cx.background_executor().now());
            note_input(b, window.window_handle());
        });
        if allow_dialog {
            return true;
        }
        if !hook.is_some_and(|hook| hook(ev, window, cx) && window.is_text_input_active()) {
            window.prevent_default();
            cx.stop_propagation();
        }
        return true;
    }
    if b.edit_gate.keys.watching {
        let now = cx.background_executor().now();
        let x11 = cx.compositor_name() == "X11";
        if backend.update(cx, |b, _| {
            b.edit_gate
                .keys
                .blocks(owner, &ev.keystroke.key, ev.is_held, x11, now)
        }) {
            window.prevent_default();
            cx.stop_propagation();
            return true;
        }
    }
    let b = backend.read(cx);
    let typing = window.is_text_input_active();
    if !watching(b) || typing {
        return false;
    }
    // A tool window (for example Strategies) must keep its own Delete and Tab,
    // including the root action that runs before a terminal's key listener.
    if !b.edit_gate.pointer.is_terminal(window.window_handle()) {
        return ev.keystroke.key == "tab" && desktop::over(backend, window, None, cx);
    }
    let keys = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
    let action = crate::hotkeys::resolve_ahead(&ev.keystroke, keys, typing);
    if action.is_some_and(|a| spends(a, backend, window, cx))
        || (ev.keystroke.key == "tab"
            && !ev.keystroke.modifiers.modified()
            && blocked(backend, window, cx))
    {
        backend.update(cx, |b, cx| {
            b.edit_gate
                .keys
                .spend(owner, &ev.keystroke.key, cx.background_executor().now());
        });
        window.prevent_default();
        cx.stop_propagation();
        return true;
    }
    false
}
