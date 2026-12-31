//! Block command controls before their own capture listeners, leaving native frame actions alone.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, Bounds, DispatchPhase, Div, Edges, Entity, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseEvent, MouseExitEvent, MouseMoveEvent, MousePressureEvent,
    MouseUpEvent, ParentElement as _, PinchEvent, Pixels, Point, ScrollWheelEvent, Size,
    Styled as _, Window, canvas, div, px,
};

use crate::Backend;

/// Actual drag and system-button rectangles of this frame. No title width assumptions:
/// a stacked header can put trading buttons and a drag handle on either row.
#[derive(Clone, Default)]
pub(crate) struct Frame {
    free: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    band: Rc<std::cell::Cell<Edges<Pixels>>>,
}

/// The frame is shared by the root and its title during this edit only.
pub(crate) fn frame(b: &Backend, window: &Window) -> Option<Frame> {
    b.edit_gate
        .windows
        .get(&window.window_handle())
        .map(|e| e.frame.clone())
}

/// Measure the existing control without adding a hitbox or a separate view.
pub(crate) fn mark(control: Div, frame: &Option<Frame>) -> Div {
    let Some(frame) = frame else { return control };
    let free = frame.free.clone();
    control.relative().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                free.borrow_mut()
                    .push(bounds.intersect(&window.content_mask().bounds));
            },
        )
        .absolute()
        .inset(px(0.)),
    )
}

/// Windows' side and bottom resize presses arrive outside the client. The top strip
/// lies inside it. Use the same DPI metrics as the non-client hit test in GPUI.
#[cfg(target_os = "windows")]
fn resize_band(window: &Window) -> Edges<Pixels> {
    use windows::Win32::UI::{
        HiDpi::GetSystemMetricsForDpi,
        WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CXSIZEFRAME},
    };
    let mut band = Edges::all(px(0.));
    if !window.is_maximized() && !window.is_fullscreen() {
        let scale = window.scale_factor();
        let dpi = (96. * scale / window.content_zoom()).round() as u32;
        // SAFETY: Both metrics are scalar system settings for the window's DPI.
        let top = unsafe {
            GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        };
        band.top = px(top as f32 / scale);
    }
    band
}

/// This app removes MoonUI's Linux shadow. Its inner four-pixel resize band
/// survives on each client-decorated side the compositor has not tiled.
#[cfg(not(target_os = "windows"))]
fn resize_band(window: &Window) -> Edges<Pixels> {
    let mut band = Edges::all(px(0.));
    if let gpui::Decorations::Client { tiling } = window.window_decorations()
        && !window.is_fullscreen()
    {
        let edge = |tiled| if tiled { px(0.) } else { px(4.) };
        band.top = edge(tiling.top);
        band.right = edge(tiling.right);
        band.bottom = edge(tiling.bottom);
        band.left = edge(tiling.left);
    }
    band
}

/// Outside-client events, including all four corners, belong to the native frame.
fn resizing(pos: Point<Pixels>, size: Size<Pixels>, band: Edges<Pixels>) -> bool {
    pos.x < band.left
        || pos.x >= size.width - band.right
        || pos.y < band.top
        || (band.top > px(0.) && pos.y == band.top)
        || pos.y >= size.height - band.bottom
}

/// The native frame and MoonUI's modal layer both sit outside the editor's shield.
fn spend(backend: &Entity<Backend>, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let b = backend.read(cx);
    if !super::is_edited(b, window.window_handle()) {
        return;
    }
    let Some(frame) = frame(b, window) else {
        window.prevent_default();
        cx.stop_propagation();
        return;
    };
    if !super::dialog_open(window, cx)
        && !resizing(position, window.viewport_size(), frame.band.get())
        && !frame
            .free
            .borrow()
            .iter()
            .any(|bounds| bounds.contains(&position))
    {
        window.prevent_default();
        cx.stop_propagation();
    }
}

/// Capture the position before a child can spend the event. Only moves, presses
/// and wheel input renew book aim. Pressure can leave GPUI's hit test unchanged.
fn listen<E: MouseEvent, const BOOK_POSITION: bool>(
    backend: &Entity<Backend>,
    window: &mut Window,
    position: fn(&E) -> Point<Pixels>,
) {
    let backend = backend.clone();
    window.on_mouse_event::<E>(move |event, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let pos = position(event);
        let b = backend.read(cx);
        #[cfg(any(target_os = "macos", test))]
        if BOOK_POSITION {
            b.edit_gate
                .pointer_outside
                .borrow_mut()
                .remove(&window.window_handle().window_id());
        }
        b.edit_gate.pointer.moved(window, pos, super::watching(b));
        spend(&backend, pos, window, cx);
    });
}

/// A press identifies its own target too. Only an edit guard accepts that
/// signal. The normal chart switch still needs an active window's movement.
fn hit(
    backend: &Entity<Backend>,
    window: &Window,
    pending: Option<u64>,
    press: bool,
    cx: &mut App,
) {
    let owner = window.window_handle();
    let b = backend.read(cx);
    if super::is_edited(b, owner) {
        backend.update(cx, |b, _| super::note_input(b, owner));
    } else if let Some(generation) = pending
        && b.chart_pointer_guard.waiting(owner) == Some(generation)
        && (b.edit_gate.awaiting_hit.contains(&owner) || (!press && window.is_window_active()))
    {
        backend.update(cx, |b, _| {
            b.chart_pointer_guard.moved(owner, generation);
            b.edit_gate.awaiting_hit.remove(&owner);
        });
    }
}

/// Paint first, before any nested chart, dock, popover or toolbar registers a listener.
pub(crate) fn capture(backend: &Entity<Backend>, group: &str) -> impl IntoElement {
    let backend = backend.clone();
    let group: Rc<str> = Rc::from(group);
    canvas(
        |_, _, _| (),
        move |_, (), window, cx| {
            let owner = window.window_handle();
            let b = backend.read(cx);
            // Reuse the gate's existing listeners. A press that starts at the common
            // zoom still has to delay the first private zoom until its real release.
            let hold = b.window_looks.get(&*group).map(|look| look.hold.clone());
            b.edit_gate.pointer.host(owner, group);
            let pending = b.chart_pointer_guard.waiting(owner);
            if let Some(frame) = frame(b, window) {
                frame.free.borrow_mut().clear();
                frame.band.set(resize_band(window));
            }
            let downs = backend.clone();
            let pressed = hold.clone();
            window.on_mouse_event::<MouseDownEvent>(move |event, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    if let Some(hold) = &pressed {
                        hold.press(owner.window_id(), event.button);
                    }
                    if event.button == MouseButton::Left {
                        downs.read(cx).edit_gate.pointer.pressed(owner);
                    }
                    hit(&downs, window, pending, true, cx);
                }
            });
            let moves = backend.clone();
            let moved = hold.clone();
            window.on_mouse_event::<MouseMoveEvent>(move |event, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    if event.pressed_button.is_none()
                        && let Some(hold) = &moved
                    {
                        hold.release(owner.window_id(), None, &moves, cx);
                    }
                    let gate = &moves.read(cx).edit_gate;
                    if event.pressed_button.is_none() && gate.pointer.owns_press(window) {
                        gate.pointer.released();
                    }
                    hit(&moves, window, pending, false, cx);
                }
            });
            let exit = backend.clone();
            window.on_mouse_event::<MouseExitEvent>(move |event, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    if event.pressed_button.is_none()
                        && let Some(hold) = &hold
                    {
                        hold.release(owner.window_id(), None, &exit, cx);
                    }
                    let gate = &exit.read(cx).edit_gate;
                    #[cfg(any(target_os = "macos", test))]
                    gate.pointer_outside.borrow_mut().insert(owner.window_id());
                    gate.pointer.exited(owner.window_id());
                }
            });
            listen::<MouseDownEvent, true>(&backend, window, |e| e.position);
            listen::<MouseMoveEvent, true>(&backend, window, |e| e.position);
            listen::<MousePressureEvent, false>(&backend, window, |e| e.position);
            listen::<ScrollWheelEvent, true>(&backend, window, |e| e.position);
            listen::<PinchEvent, false>(&backend, window, |e| e.position);
        },
    )
    .absolute()
    .size_0()
}

/// All hosts release a pending look on blur. Normal and floating AppKit windows
/// also need to retire the book hit here because they do not track mouse exits.
pub(crate) fn deactivate(backend: &Entity<Backend>, window: &Window, cx: &mut App) {
    #[cfg(any(target_os = "macos", test))]
    backend
        .read(cx)
        .edit_gate
        .pointer_outside
        .borrow_mut()
        .insert(window.window_handle().window_id());
    release_look(backend, window, None, cx);
}

/// Only the host of the original press may release a deferred appearance change.
fn release_look(
    backend: &Entity<Backend>,
    window: &Window,
    button: Option<MouseButton>,
    cx: &mut App,
) {
    let b = backend.read(cx);
    let owner = window.window_handle();
    if let Some(group) = b.edit_gate.pointer.group(owner)
        && let Some(look) = b.window_looks.get(&*group)
    {
        let hold = look.hold.clone();
        hold.release(owner.window_id(), button, backend, cx);
    }
}

/// GPUI clears the previous frame's pending press during mouse-up capture and
/// activates it during bubble. Run after the cleanup and before any activation.
pub(crate) fn finish_release(backend: &Entity<Backend>) -> impl IntoElement {
    let backend = backend.clone();
    crate::window::input_hook::window_mouse_hook(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture {
            release_look(&backend, window, Some(event.button), cx);
            let b = backend.read(cx);
            let pointer = &b.edit_gate.pointer;
            if event.button == MouseButton::Left {
                pointer.released();
            }
            pointer.moved(window, event.position, super::watching(b));
            spend(&backend, event.position, window, cx);
        }
    })
}

/// Keep the live dock drawing underneath without lending its hover to a command.
pub(crate) fn shield(b: &Backend, window: &Window, top: Pixels) -> Option<Div> {
    super::is_edited(b, window.window_handle()).then(|| {
        let body = div()
            .absolute()
            .top(top)
            .bottom_0()
            .left_0()
            .right_0()
            .occlude();
        // Windows sends the top non-client press through GPUI first. Let it
        // propagate to the native frame while hiding controls in that strip.
        #[cfg(target_os = "windows")]
        let height = resize_band(window).top;
        #[cfg(target_os = "windows")]
        if height > px(0.) {
            return body.child(
                div()
                    .absolute()
                    .top(-top)
                    .left_0()
                    .right_0()
                    .h(height + px(1. / window.scale_factor()))
                    .occlude(),
            );
        }
        body
    })
}

#[cfg(test)]
mod tests;
