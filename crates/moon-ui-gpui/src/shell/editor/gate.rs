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

/// Whether the window itself belongs to an editor.
pub(crate) fn is_edited(b: &Backend, owner: AnyWindowHandle) -> bool {
    b.edit_gate.windows.contains_key(&owner)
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
    backend.update(cx, |b, cx| {
        b.edit_gate.pointer.starting(cx);
        b.edit_gate.windows.insert(
            owner,
            Edit {
                keys,
                frame: Frame::default(),
                auto_offer: None,
                scene: None,
                preview_limit: None,
            },
        );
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
        cx.emit(Started(owner));
    });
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
    let covered = desktop::over(backend, window, Some(owner), cx);
    backend.update(cx, |b, cx| {
        if let Some(group) = b
            .edit_gate
            .windows
            .remove(&owner)
            .and_then(|e| e.auto_offer)
        {
            let backend = cx.entity();
            cx.defer(move |app| {
                crate::workspace::second_core::ask_in_group_window(backend, group, app)
            });
        }
        if covered {
            b.edit_gate.awaiting_hit.insert(owner);
            guard_chart(b, owner, cx);
        }
        note_input(b, owner);
        cx.notify();
    });
    window.refresh();
}

/// A live Main stack keeps its normal inactivity timer while its owner is editing.
fn note_input(b: &mut Backend, owner: AnyWindowHandle) {
    if let Some(group) = b.edit_gate.pointer.group(owner) {
        b.note_main_input(&group);
    }
}

/// Closing a window also releases a hook which might otherwise keep its fields alive.
pub(crate) fn closed(b: &mut Backend, id: WindowId, cx: &mut Context<Backend>) {
    b.edit_gate.windows.retain(|w, _| w.window_id() != id);
    b.edit_gate.keys.closed(id);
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
    !b.edit_gate.windows.is_empty() || !b.edit_gate.awaiting_hit.is_empty()
}

/// Either end of a market command can be covered.
pub(crate) fn blocked(backend: &Entity<Backend>, window: &Window, cx: &mut App) -> bool {
    let b = backend.read(cx);
    watching(b)
        && (is_edited(b, window.window_handle()) || desktop::over(backend, window, None, cx))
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
    if !watching(b) {
        return false;
    }
    is_edited(b, window.window_handle())
        || (action == A::FigAlert && selected_figure_edited(b))
        || ((action.addresses_market()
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
    if let Some(edit) = b.edit_gate.windows.get(&window.window_handle()) {
        let hook = edit.keys.clone();
        backend.update(cx, |b, cx| {
            b.edit_gate
                .keys
                .spend(owner, &ev.keystroke.key, cx.background_executor().now());
            note_input(b, window.window_handle());
        });
        if dialog_open(window, cx) {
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
