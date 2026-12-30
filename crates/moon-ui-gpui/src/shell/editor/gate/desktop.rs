//! Desktop pointer ownership at the instant a market binding is resolved.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gpui::{AnyWindowHandle, App, Bounds, Entity, Pixels, Point, Window, WindowId};

use crate::Backend;

/// The last event is shared across hosts. A move in B supersedes a move in A even if
/// A never got an exit event, as happens with normal AppKit windows.
#[derive(Clone, Copy)]
struct Motion {
    source: AnyWindowHandle,
    local: Point<Pixels>,
    screen: Option<Point<Pixels>>,
}

/// Only a trading host registers here. Other roots keep their own key bindings.
#[derive(Default)]
pub(super) struct Tracker {
    last: Cell<Option<Motion>>,
    press: Cell<Option<AnyWindowHandle>>,
    native_screen: bool,
    groups: RefCell<HashMap<AnyWindowHandle, Rc<str>>>,
}

impl Tracker {
    /// Register the actual OS host when its input listener is first painted.
    pub(super) fn host(&self, owner: AnyWindowHandle, group: Rc<str>) {
        self.groups.borrow_mut().insert(owner, group);
    }

    /// Sibling tool windows do not dispatch chart commands.
    pub(super) fn is_terminal(&self, owner: AnyWindowHandle) -> bool {
        self.groups.borrow().contains_key(&owner)
    }

    /// The group's live Main stack observes activity from all three host types.
    pub(super) fn group(&self, owner: AnyWindowHandle) -> Option<Rc<str>> {
        self.groups.borrow().get(&owner).cloned()
    }

    /// A native AppKit view is present only on a platform that supplies its stack.
    /// Check once on entry, never by enumerating the desktop on every movement.
    pub(super) fn starting(&mut self, cx: &App) {
        self.native_screen = cfg!(target_os = "macos") && cx.window_stack().is_some();
    }

    /// The current drag belongs to its press even if another window takes focus.
    pub(super) fn pressed(&self, owner: AnyWindowHandle) {
        self.press.set(Some(owner));
    }

    /// End the association on release or cancellation.
    pub(super) fn released(&self) {
        self.press.set(None);
    }

    /// Keyboard entry cannot cancel a different terminal's active column drag.
    pub(super) fn owns_press(&self, window: &Window) -> bool {
        self.press.get().map_or_else(
            || window.is_window_active(),
            |w| w == window.window_handle(),
        )
    }

    /// Store the position in native logical pixels, before content zoom.
    pub(super) fn moved(&self, window: &Window, pos: Point<Pixels>, watching: bool) {
        let local = pos * window.content_zoom();
        let screen = (self.native_screen && watching)
            .then(|| screen_bounds(window))
            .flatten()
            .map(|bounds| bounds.origin + local);
        self.last.set(Some(Motion {
            source: window.window_handle(),
            local,
            screen,
        }));
    }

    /// A delayed exit from the previous host must not erase the next one's entry.
    pub(super) fn exited(&self, id: WindowId) {
        if self.last.get().is_some_and(|p| p.source.window_id() == id) {
            self.last.set(None);
        }
    }

    /// Forget the command surface and return the group whose press may need releasing.
    pub(super) fn closed(&mut self, id: WindowId) -> Option<Rc<str>> {
        self.exited(id);
        if self.press.get().is_some_and(|w| w.window_id() == id) {
            self.released();
        }
        let groups = self.groups.get_mut();
        let owner = groups.keys().find(|w| w.window_id() == id).copied()?;
        groups.remove(&owner)
    }
}

/// A stack entry expressed in a common coordinate space, frontmost first.
#[derive(Clone, Copy)]
struct Surface {
    bounds: Option<Bounds<Pixels>>,
    edited: bool,
    hovered: bool,
}

/// A compositor-owned hit outranks all position estimates. On macOS an event can
/// be addressed to the key window even though its position is outside that window.
enum Location {
    Native,
    Screen {
        point: Option<Point<Pixels>>,
        inside_key: bool,
    },
}

/// The first visible surface owns the point. When a screen origin is unavailable,
/// refuse an out-of-window press rather than substituting the keyboard market.
fn covered(at: Location, surfaces: &[Surface]) -> bool {
    match at {
        Location::Native => surfaces.iter().any(|w| w.edited && w.hovered),
        Location::Screen { point, inside_key } => {
            if let Some(point) = point {
                for surface in surfaces {
                    if surface.bounds.is_some_and(|b| b.contains(&point)) {
                        return surface.edited;
                    }
                    if surface.bounds.is_none() {
                        return !inside_key && surfaces.iter().any(|w| w.edited);
                    }
                }
                return false;
            }
            !inside_key && surfaces.iter().any(|w| w.edited)
        }
    }
}

/// Windows, X11 and Wayland report the cursor owner. GPUI's AppKit implementation
/// instead reports focus, so consult its ordered window list. A window system with
/// neither facility can still route a local event to its receiving surface.
pub(super) fn over(
    backend: &Entity<Backend>,
    window: &Window,
    only: Option<AnyWindowHandle>,
    cx: &mut App,
) -> bool {
    let b = backend.read(cx);
    let last = b.edit_gate.pointer.last.get();
    let edited: Vec<_> = b
        .edit_gate
        .windows
        .keys()
        .chain(&b.edit_gate.awaiting_hit)
        .copied()
        .chain(
            b.edit_gate
                .pointer
                .groups
                .borrow()
                .keys()
                .copied()
                .filter(|handle| {
                    !b.edit_gate.windows.contains_key(handle) && super::is_edited(b, *handle)
                }),
        )
        .filter(|handle| only.is_none_or(|own| own == *handle))
        .collect();
    if edited.is_empty() {
        return false;
    }
    let keyboard = window.window_handle();
    let stack = if cfg!(target_os = "macos") {
        cx.window_stack()
    } else {
        None
    };
    let has_native_owner = crate::window::windowing::window_hwnd(window).is_some()
        || matches!(cx.compositor_name(), "X11" | "Wayland");
    let mut point = last.and_then(|m| m.screen);
    let mut inspect = |w: &Window| {
        let owner = w.window_handle();
        let bounds = stack.as_ref().and_then(|_| screen_bounds(w));
        // A stationary pointer can predate the first edit. Its last receiver
        // still provides the origin for the locally remembered position.
        if point.is_none()
            && let (Some(motion), Some(area)) = (last, bounds)
            && motion.source == owner
        {
            point = Some(area.origin + motion.local);
        }
        Surface {
            bounds,
            edited: edited.contains(&owner),
            hovered: if has_native_owner {
                w.is_window_hovered()
            } else {
                last.is_some_and(|e| {
                    e.source == owner
                        && Bounds::new(Point::default(), w.bounds().size).contains(&e.local)
                })
            },
        }
    };
    let mut surfaces = Vec::new();
    for &handle in stack.as_ref().unwrap_or(&edited) {
        if handle == keyboard {
            surfaces.push(inspect(window));
        } else if let Ok(surface) = handle.update(cx, |_, w, _| inspect(w)) {
            surfaces.push(surface);
        }
    }
    let at = if stack.is_some() {
        let inside_key = last.is_some_and(|p| {
            p.source == keyboard
                && Bounds::new(Point::default(), window.bounds().size).contains(&p.local)
        });
        Location::Screen { point, inside_key }
    } else {
        Location::Native
    };
    covered(at, &surfaces)
}

/// AppKit's view-to-screen conversion retains the native monitor origin. GPUI's
/// macOS display bounds have a zero origin even on a secondary display. Flip the
/// global Y axis once, without relying on the primary display's height.
#[cfg(target_os = "macos")]
fn screen_bounds(window: &Window) -> Option<Bounds<Pixels>> {
    use gpui::{point, px};
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let _main_thread = MainThreadMarker::new()?;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI keeps the NSView alive for this handle borrow on the main thread.
    let view = unsafe { Retained::retain(raw.ns_view.as_ptr().cast::<NSView>()) }?;
    let native = view.window()?;
    let rect = native.convertRectToScreen(view.convertRect_toView(view.bounds(), None));
    Some(Bounds::new(
        point(
            px(rect.origin.x as f32),
            px(-(rect.origin.y + rect.size.height) as f32),
        ),
        gpui::size(px(rect.size.width as f32), px(rect.size.height as f32)),
    ))
}

/// These desktops already supply the cursor owner, without a screen conversion.
#[cfg(not(target_os = "macos"))]
fn screen_bounds(_: &Window) -> Option<Bounds<Pixels>> {
    None
}

#[cfg(test)]
mod tests;
