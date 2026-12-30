//! Apply a confirmed map position without rebuilding a terminal or replacing its chart entities.

use gpui::{App, DisplayId, Window};

use super::{PresetHost, geometry::Placement, windowing};

#[cfg(test)]
pub(crate) mod tests;

/// Keep at most one placement in flight per native surface. A newer map edit replaces it.
#[derive(Default)]
struct Moves(std::collections::HashMap<gpui::WindowId, Motion>);

impl gpui::Global for Moves {}

/// The OS can acknowledge each request in the same call or several frames later.
struct Motion {
    place: Placement,
    display: DisplayId,
    step: Step,
    queued: bool,
    _watch: gpui::Task<()>,
}

/// Never repeat a toggle while its animation or window manager reply is outstanding.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Begin,
    LeavingFullscreen,
    LeavingZoom,
    Moved,
    Resizing,
    Expanding,
}

/// Do nothing when the normal rectangle, screen and expansion mode are already right.
pub(crate) fn apply(place: Placement, window: &mut Window, cx: &mut App) {
    let Some((display, _)) = place.native(cx) else {
        return;
    };
    let handle = window.window_handle();
    let id = handle.window_id();
    cx.default_global::<Moves>().0.remove(&id);
    if at_target(window, place, display, cx) {
        return;
    }
    // Some compositors coalesce events or refuse a requested size. A short watchdog also
    // resumes the operation if an unrelated drag begins between the native callbacks.
    let watch = cx.spawn(async move |cx| {
        for _ in 0..50 {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            if handle
                .update(cx, |_, w, c| {
                    on_bounds(w, c);
                })
                .is_err()
            {
                cx.update(|c| c.default_global::<Moves>().0.remove(&id));
                return;
            }
        }
        let _ = handle.update(cx, |_, w, c| {
            if let Some(motion) = c.default_global::<Moves>().0.remove(&id) {
                if motion.step != Step::Expanding && !w.is_fullscreen() && !w.is_maximized() {
                    expand(w, motion.place);
                }
                motion.finish(w, c);
                log::warn!("window placement did not finish in time");
            }
        });
    });
    cx.default_global::<Moves>().0.insert(
        id,
        Motion {
            place,
            display,
            step: Step::Begin,
            queued: false,
            _watch: watch,
        },
    );
    on_bounds(window, cx);
}

/// GPUI commands use the window borrow. Native calls must run after releasing it.
enum Next {
    Done,
    Wait,
    Check,
    Native(NativeMove),
}

/// Advance on the foreground turn following a bounds notification. The notification itself
/// can arrive synchronously from a native action, so never re-enter it or hold the App borrow.
pub(crate) fn on_bounds(window: &Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let Some(motion) = cx.try_global::<Moves>().and_then(|m| m.0.get(&id)) else {
        return false;
    };
    if motion.queued {
        return true;
    }
    if let Some(motion) = cx.global_mut::<Moves>().0.get_mut(&id) {
        motion.queued = true;
    }
    window
        .spawn(cx, async move |cx| {
            loop {
                let next = cx.update(|w, c| {
                    let Some(mut motion) = c.global_mut::<Moves>().0.remove(&id) else {
                        return Next::Done;
                    };
                    let next = motion.advance(w, c);
                    if matches!(next, Next::Done) {
                        motion.finish(w, c);
                    } else {
                        motion.queued = !matches!(next, Next::Wait);
                        c.global_mut::<Moves>().0.insert(id, motion);
                    }
                    next
                });
                match next {
                    // No executor yield between handle lookup and native calls.
                    Ok(Next::Native(action)) => action(),
                    Ok(Next::Check) => {}
                    _ => return,
                }
            }
        })
        .detach();
    true
}

/// Native coordinates do not include the editor's content zoom.
fn screen_scale(window: &Window, _cx: &App) -> f32 {
    let scale = window.scale_factor();
    #[cfg(test)]
    let scale = _cx
        .try_global::<tests::Rounding>()
        .map_or(scale, |grid| grid.0);
    scale / window.content_zoom()
}

/// A compositor acknowledges whole device pixels, including at a fractional monitor scale.
fn same_size(
    current: gpui::Size<gpui::Pixels>,
    requested: gpui::Size<gpui::Pixels>,
    scale: f32,
) -> bool {
    current.to_device_pixels(scale) == requested.to_device_pixels(scale)
}

/// Check the restore rectangle rather than the maximized or fullscreen viewport.
fn at_target(window: &Window, place: Placement, display: DisplayId, cx: &App) -> bool {
    let scale = screen_scale(window, cx);
    let current = windowing::window_persisted_bounds(window).0;
    let requested = place.bounds();
    same_size(current.size, requested.size, scale)
        && current.to_device_pixels(scale).origin == requested.to_device_pixels(scale).origin
        && window.display(cx).is_some_and(|d| d.id() == display)
        && expanded_as_requested(window, place)
}

/// Compare the effective flags. Fullscreen takes precedence on systems reporting both.
fn expanded_as_requested(window: &Window, place: Placement) -> bool {
    window.is_fullscreen() == place.rect.fullscreen
        && (place.rect.fullscreen || window.is_maximized() == place.rect.maximized)
}

/// Only expand after a normal-size confirmation, never in the same turn as a queued resize.
fn expand(window: &Window, place: Placement) {
    if place.rect.fullscreen {
        window.toggle_fullscreen();
    } else if place.rect.maximized {
        window.zoom_window();
    }
}

impl Motion {
    /// Bounds events during placement are suppressed. Preserve a final user drag even when
    /// the compositor never produced the requested size or another event after the move.
    fn finish(&self, window: &Window, cx: &mut App) {
        if let moon_core::config::presets::DockId::Window(_) = self.place.target
            && let Some(root) = window.root::<moon_ui::Root>().flatten()
            && let Ok(host) = root.read(cx).view().clone().downcast::<PresetHost>()
        {
            host.update(cx, |host, c| {
                host.geometry = windowing::native_rect(window);
                if host.accepts_input(c) && !at_target(window, self.place, self.display, c) {
                    host.backend.update(c, |b, c| {
                        super::windows::move_sample(b, host.handle, host.geometry, c);
                    });
                }
            });
        }
    }

    /// Wait for confirmation before issuing the next distinct platform request.
    fn advance(&mut self, w: &mut Window, cx: &App) -> Next {
        if cx.has_active_drag() {
            return Next::Wait;
        }
        match self.step {
            Step::Begin if w.is_fullscreen() => {
                self.step = Step::LeavingFullscreen;
                w.toggle_fullscreen();
            }
            Step::LeavingFullscreen if w.is_fullscreen() => return Next::Wait,
            Step::Begin | Step::LeavingFullscreen if w.is_maximized() => {
                self.step = Step::LeavingZoom;
                return restore_zoom(w);
            }
            Step::LeavingZoom if w.is_maximized() => return Next::Wait,
            Step::Begin | Step::LeavingFullscreen | Step::LeavingZoom => {
                self.step = Step::Moved;
                let rect = self.place.rect;
                if self
                    .place
                    .native(cx)
                    .is_some_and(|(display, _)| display == self.display)
                    && let Some(action) = prepare(w, self.display, rect.x, rect.y, cx)
                {
                    return Next::Native(action);
                }
                expand(w, self.place);
                return Next::Done;
            }
            Step::Moved | Step::Resizing
                if !same_size(
                    w.bounds().size,
                    self.place.bounds().size,
                    screen_scale(w, cx),
                ) =>
            {
                if self.step == Step::Resizing {
                    return Next::Wait;
                }
                self.step = Step::Resizing;
                w.resize(self.place.bounds().size);
            }
            Step::Moved | Step::Resizing => {
                if expanded_as_requested(w, self.place) {
                    return Next::Done;
                }
                self.step = Step::Expanding;
                expand(w, self.place);
            }
            Step::Expanding if !expanded_as_requested(w, self.place) => return Next::Wait,
            Step::Expanding => return Next::Done,
        }
        // Synchronous implementations need no second event. Recheck on the next App borrow.
        Next::Check
    }
}

/// Win32's zoom operation only maximizes. Restore with a free App borrow before repositioning.
#[cfg(all(target_os = "windows", not(test)))]
fn restore_zoom(window: &Window) -> Next {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{SW_RESTORE, ShowWindow},
    };
    let Some(raw) = crate::window::windowing::window_hwnd(window) else {
        return Next::Done;
    };
    Next::Native(Box::new(move || {
        // SAFETY: The native handle was looked up for this same foreground turn.
        let _ = unsafe { ShowWindow(HWND(raw as *mut _), SW_RESTORE) };
    }))
}

/// AppKit and X11 may defer the zoom toggle. Recheck before attempting the move.
#[cfg(any(test, not(target_os = "windows")))]
fn restore_zoom(window: &Window) -> Next {
    window.zoom_window();
    Next::Check
}

/// Captures only native data. The operation must run on this same foreground turn.
type NativeMove = Box<dyn FnOnce()>;

/// Invert the frame and workspace offsets used by windowing::windows_current_bounds.
#[cfg(target_os = "windows")]
fn outer_corner(
    x: i32,
    y: i32,
    scale: f32,
    info: &windows::Win32::UI::WindowsAndMessaging::WINDOWINFO,
    monitor: &windows::Win32::Graphics::Gdi::MONITORINFO,
) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW;
    let (left, top) = windowing::frame_inset(info);
    let (mut x, mut y) = (
        (x as f32 * scale).round() as i32,
        (y as f32 * scale).round() as i32,
    );
    if !info.dwExStyle.contains(WS_EX_TOOLWINDOW) {
        x += monitor.rcWork.left - monitor.rcMonitor.left;
        y += monitor.rcWork.top - monitor.rcMonitor.top;
    }
    (x - left, y - top)
}

/// A synchronous DPI change during the move can replace the source monitor's frame.
/// Correct its offset once, before the final bounds can be mistaken for a user drag.
#[cfg(target_os = "windows")]
fn place_on_monitor(
    (x, y): (i32, i32),
    scale: f32,
    monitor: &windows::Win32::Graphics::Gdi::MONITORINFO,
    mut measure: impl FnMut() -> Option<windows::Win32::UI::WindowsAndMessaging::WINDOWINFO>,
    mut move_to: impl FnMut(i32, i32) -> bool,
) {
    let Some(source) = measure() else {
        return;
    };
    let initial = outer_corner(x, y, scale, &source, monitor);
    if !move_to(initial.0, initial.1) {
        return;
    }
    let Some(arrived) = measure() else {
        return;
    };
    let target = outer_corner(x, y, scale, &arrived, monitor);
    if target != initial && target != (arrived.rcWindow.left, arrived.rcWindow.top) {
        move_to(target.0, target.1);
    }
}

/// GPUI uses the target screen's DPI even to the left of the primary screen.
#[cfg(all(target_os = "windows", not(test)))]
fn prepare(window: &Window, display: DisplayId, x: i32, y: i32, cx: &App) -> Option<NativeMove> {
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{
            GetWindowInfo, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WINDOWINFO,
        },
    };
    let raw = crate::window::windowing::window_hwnd(window)?;
    let width = f32::from(cx.find_display(display)?.bounds().size.width);
    if width <= 0. {
        return None;
    }
    Some(Box::new(move || {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = HMONITOR(u64::from(display) as *mut _);
        // SAFETY: The OS checks the display against the current screen list.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return;
        }
        let scale = (info.rcMonitor.right - info.rcMonitor.left) as f32 / width;
        let hwnd = HWND(raw as *mut _);
        let measure = || {
            let mut frame = WINDOWINFO {
                cbSize: size_of::<WINDOWINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: The initialized buffer is valid for this foreground HWND lookup.
            unsafe { GetWindowInfo(hwnd, &mut frame) }.ok()?;
            Some(frame)
        };
        let move_to = |left, top| {
            // SAFETY: The live handle and these synchronous calls share one foreground turn.
            let moved = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    left,
                    top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            if let Err(error) = moved {
                log::warn!("terminal placement failed: {error}");
                return false;
            }
            // SAFETY: Only use the target's scale for a window that reached that monitor.
            unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == monitor }
        };
        place_on_monitor((x, y), scale, &info, measure, move_to);
    }))
}

/// AppKit expects one global bottom-left coordinate system, including for displays above the main.
#[cfg(all(target_os = "macos", not(test)))]
fn prepare(window: &Window, display: DisplayId, x: i32, y: i32, _: &App) -> Option<NativeMove> {
    use core_graphics::display::CGDisplay;
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSView;
    use objc2_foundation::NSPoint;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let _main = MainThreadMarker::new()?;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        return None;
    };
    // SAFETY: Retain the host while the main thread borrows its live GPUI view.
    let view = unsafe { Retained::retain(raw.ns_view.as_ptr().cast::<NSView>()) }?;
    let native = view.window()?;
    Some(Box::new(move || {
        let origin = CGDisplay::new(u64::from(display) as u32).bounds().origin;
        let top = CGDisplay::main().bounds().size.height;
        native.setFrameTopLeftPoint(NSPoint::new(
            origin.x + f64::from(x),
            top - origin.y - f64::from(y),
        ));
    }))
}

/// X11 accepts a top-level position. Wayland keeps its placement policy and still takes the size.
#[cfg(all(target_os = "linux", not(test)))]
fn prepare(window: &Window, _: DisplayId, x: i32, y: i32, _: &App) -> Option<NativeMove> {
    use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use x11::xlib;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Xcb(raw) = handle.as_raw() else {
        return Some(Box::new(|| {}));
    };
    let scale = window.scale_factor() / window.content_zoom();
    let id = raw.window.get();
    Some(Box::new(move || {
        // SAFETY: Use a separate Xlib connection for the still-live window id.
        // GPUI's own XCB connection is not an Xlib display.
        unsafe {
            let connection = xlib::XOpenDisplay(std::ptr::null());
            if !connection.is_null() {
                xlib::XMoveWindow(
                    connection,
                    id.into(),
                    (x as f32 * scale).round() as i32,
                    (y as f32 * scale).round() as i32,
                );
                xlib::XCloseDisplay(connection);
            }
        }
    }))
}

/// Drive the same synchronous moved callback in a headless editor session.
#[cfg(test)]
fn prepare(window: &Window, _: DisplayId, x: i32, y: i32, cx: &App) -> Option<NativeMove> {
    let platform = cx
        .try_global::<tests::Platform>()
        .and_then(|p| p.0.upgrade());
    let handle = window.window_handle();
    Some(Box::new(move || {
        if let Some(platform) = platform {
            platform
                .simulate_window_move(handle, gpui::point(gpui::px(x as f32), gpui::px(y as f32)));
        }
    }))
}

/// Other platforms accept sizing only.
#[cfg(not(any(test, target_os = "linux", target_os = "macos", target_os = "windows")))]
fn prepare(_: &Window, _: DisplayId, _: i32, _: i32, _: &App) -> Option<NativeMove> {
    Some(Box::new(|| {}))
}
