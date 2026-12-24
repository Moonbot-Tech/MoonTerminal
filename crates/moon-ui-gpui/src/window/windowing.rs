//! Platform-level window support: `WindowOptions` factories for every terminal window type
//! (trading, tool, independent Profit Monitor, detached panel, detached chart, trade window,
//! login, and debug), display selection from saved geometry or the owner window, theme-aware
//! clear colors, Windows DWM frame configuration, and HWND/geometry helpers. It also provides
//! Windows AppUserModelIDs and group icons embedded in the executable by `build.rs` through
//! `embed_group_icons`.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[cfg(target_os = "windows")]
use std::time::Duration;

use gpui::*;
use moon_core::config::layout::{GeomRect, ScreenRect, first_run_window_rect};

use crate::design;

pub(crate) const APP_ID: &str = "MoonTerminal";

/// Whether this platform reports window coordinates in one desktop-wide space.
///
/// The whole display-identity feature turns on this one fact. Where it holds — Windows, X11 — a
/// saved `x`/`y` already says which monitor a window was on, so containment answers the question
/// for free. macOS reports coordinates RELATIVE to the window's own screen and a zero origin for
/// every display, so there the saved point cannot name a monitor and a separate identity is the
/// only answer. Naming it once keeps the rule from being restated as a bare OS check at each of the
/// places that depend on it.
pub(crate) const WINDOW_COORDS_ARE_GLOBAL: bool = cfg!(not(target_os = "macos"));

/// Close every window in `handles`, ignoring the ones already gone.
///
/// `WindowHandle::update` returns `Err` for a window that has been removed, which is the normal
/// outcome for an OS-owned child whose owner closed first — a teardown enumerates what it means to
/// close and does not care which of them the platform got to first.
pub(crate) fn close_all(handles: Vec<WindowHandle<moon_ui::Root>>, cx: &mut App) {
    for h in handles {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
}

/// Group icons from `assets/icons/<id>.png`, embedded in the executable by the build script's
/// `embed_group_icons` step. Each index is a `GroupConfig.icon` ID, so icons require no runtime
/// filesystem path in either development or deployed builds.
mod group_icons {
    include!(concat!(env!("OUT_DIR"), "/group_icons.rs"));
}

/// Return the embedded PNG bytes for a group icon ID.
///
/// # Arguments
///
/// * `id` - `GroupConfig.icon` ID used as the embedded icon-table index.
///
/// # Returns
///
/// The static PNG bytes, or `None` when the ID is absent or has no embedded icon.
pub(crate) fn group_icon_png(id: u32) -> Option<&'static [u8]> {
    group_icons::GROUP_ICONS.get(id as usize).copied().flatten()
}

/// Build the platform app ID for a group window.
///
/// On Windows the AppUserModelID is the taskbar grouping key, so each non-empty group receives
/// `MoonTerminal.<group>` and separate groups do not collapse into one taskbar button. The live
/// window icon is set separately with `WM_SETICON`. Outside Windows this always returns the base
/// `MoonTerminal` ID: Wayland uses it to match the `.desktop` entry, X11 receives the icon through
/// `_NET_WM_ICON`, and macOS does not use this app ID.
///
/// # Arguments
///
/// * `group` - Group name to append on Windows; an empty name keeps the base ID.
///
/// # Returns
///
/// The group-specific Windows AppUserModelID or the platform-neutral base ID.
pub(crate) fn group_app_id(group: &str) -> String {
    if cfg!(target_os = "windows") && !group.is_empty() {
        format!("{APP_ID}.{group}")
    } else {
        APP_ID.to_string()
    }
}

/// Decode an embedded group icon for `WindowOptions.icon`.
///
/// GPUI applies this field on X11 through `_NET_WM_ICON`. Windows sets the live taskbar and
/// Alt-Tab icon separately through [`set_group_window_icon`]; macOS uses the `.app` bundle icon,
/// and Wayland resolves the `.desktop` icon instead.
///
/// # Arguments
///
/// * `icon_id` - Embedded group-icon ID to decode.
///
/// # Returns
///
/// The decoded RGBA image, or `None` when the ID is absent or decoding fails.
pub(crate) fn app_icon(icon_id: u32) -> Option<Arc<image::RgbaImage>> {
    let png = group_icon_png(icon_id)?;
    image::load_from_memory(png)
        .ok()
        .map(|img| Arc::new(img.to_rgba8()))
}

#[cfg(all(target_os = "windows", not(test)))]
pub(crate) fn window_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::RawWindowHandle;
    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return None;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.hwnd.get())
}

/// A test window has no native handle, and asking it for one panics.
#[cfg(any(not(target_os = "windows"), test))]
pub(crate) fn window_hwnd(_window: &Window) -> Option<isize> {
    None
}

/// Read native minimization even after frame callbacks stop, if the HWND is available.
#[cfg(target_os = "windows")]
pub(crate) fn minimized_state(window: &Window) -> Option<bool> {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsIconic};

    window_hwnd(window).map(|hwnd| {
        // SAFETY: The Window borrow keeps this native HWND alive for the call.
        unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool()
    })
}

/// Read native minimization if the view has a live AppKit window.
#[cfg(target_os = "macos")]
pub(crate) fn minimized_state(window: &Window) -> Option<bool> {
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let _main_thread = MainThreadMarker::new()?;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI guarantees that this AppKit view lives for the window-handle borrow.
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
        .and_then(|view| view.window())
        .map(|window| window.isMiniaturized())
}

/// Report unavailable native state so callers can observe whether a render follows a wake.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(crate) fn minimized_state(_window: &Window) -> Option<bool> {
    None
}

/// Build shared native options without letting a minimum-size hint undo repaired geometry.
///
/// The restore rectangle is already fitted by restored-window callers. Cap each supplied minimum
/// to that rectangle so native size validation cannot enlarge it past a small display's work area,
/// including when the window initially opens maximized or fullscreen. Other option values pass
/// through unchanged, and a window without a minimum keeps that policy.
fn app_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    min_size: Option<Size<Pixels>>,
    app_id: String,
    icon: Option<Arc<image::RgbaImage>>,
    transparent_titlebar: bool,
) -> WindowOptions {
    let restore_size = match &window_bounds {
        WindowBounds::Windowed(bounds)
        | WindowBounds::Maximized(bounds)
        | WindowBounds::Fullscreen(bounds) => bounds.size,
    };
    let min_size = min_size.map(|minimum| {
        size(
            minimum.width.min(restore_size.width),
            minimum.height.min(restore_size.height),
        )
    });
    WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: transparent_titlebar,
            ..Default::default()
        }),
        app_id: Some(app_id),
        window_min_size: min_size,
        window_decorations: design::platform_window_decorations(),
        icon,
        ..Default::default()
    }
}

fn rgb_to_rgba(rgb_hex: u32) -> Rgba {
    rgba((rgb_hex << 8) | 0xFF)
}

/// Width of the transparent margin MoonUI leaves around a client-decorated window for its drop
/// shadow. Zero: this application's windows have none.
///
/// MoonUI's default on Linux is 12 px, and only Linux decorates on the client side. The margin
/// can show a shadow only where the window is see-through there, and it is not: a window is
/// cleared to an opaque ground over its whole surface, margin included, and that ground cannot
/// be replaced by a painted fill inside the frame — the chart draws UNDER the scene and would be
/// covered. So the margin showed as a solid band around every dialog, and after a light/dark
/// switch as a band of the previous theme, because a tool window's clear colour is set once.
/// Without the margin a window ends at its one-pixel frame, as it does on Windows.
///
/// One cost, accepted: MoonUI's resize band is centred on the frame edge, so with no margin only
/// its inner half lies inside the window — the grab strip for resizing is the frame plus four
/// pixels, where it was that on both sides of the frame before.
const CLIENT_FRAME_SHADOW: Pixels = px(0.0);

/// Give a window's MoonUI root the frame every window of this application has.
///
/// Every `Root::new` goes through here; a contract test holds that, so a new window cannot
/// reintroduce the band by forgetting.
///
/// Args:
///     root: The root as its opener configured it.
///
/// Returns:
///     The same root with the client-side shadow margin removed.
pub(crate) fn frame(root: moon_ui::Root) -> moon_ui::Root {
    root.window_shadow_size(CLIENT_FRAME_SHADOW)
}

pub(crate) fn configure_shell_clear_color(window: &Window, cx: &App) {
    window.set_clear_color(Some(rgb_to_rgba(moon_ui::MoonPalette::active(cx).shell)));
}

pub(crate) fn configure_chart_clear_color(window: &Window, cx: &App) {
    window.set_clear_color(Some(rgb_to_rgba(moon_ui::MoonPalette::active(cx).chart_bg)));
}

pub(crate) fn trading_window_options(
    title: impl Into<SharedString>,
    group: &str,
    icon_id: u32,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    min_size: Option<Size<Pixels>>,
) -> WindowOptions {
    app_window_options(
        title,
        window_bounds,
        display_id,
        min_size,
        group_app_id(group),
        app_icon(icon_id),
        true,
    )
}

/// First-open limits follow the content. Tables can use more width than a form or a monitor.
/// Calendar is part of Analytics and shares its native window.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ToolWindow {
    Settings,
    Analytics,
    Strategies,
    ProfitMonitor,
    Screener,
    Assets,
    CoreExpert,
    Report,
    CoreCommands,
    ConnectWizard { zoom: f32 },
}

impl ToolWindow {
    /// Cap only the opening size. Users may resize past this and keep that size on restore.
    fn maximum(self) -> (f32, f32) {
        match self {
            Self::Analytics | Self::Strategies | Self::Screener | Self::Report => (2200.0, 1400.0),
            Self::Assets | Self::CoreExpert => (1920.0, 1200.0),
            Self::Settings => (1680.0, 1120.0),
            Self::ProfitMonitor => (1440.0, 1080.0),
            Self::CoreCommands => (1200.0, 960.0),
            Self::ConnectWizard { zoom } => (1200.0 * zoom, 960.0 * zoom),
        }
    }

    /// Keep a saved rectangle for the existing reachability check. Otherwise size against
    /// the selected monitor's work area and centre again on any axis that hit its cap.
    fn opening_rect(
        self,
        saved: Option<ScreenRect>,
        owner_work: Option<ScreenRect>,
        primary_work: impl FnOnce() -> Option<ScreenRect>,
        minimum: (f32, f32),
    ) -> ScreenRect {
        if let Some(saved) = saved {
            return saved;
        }
        let Some(work) = owner_work
            .or_else(primary_work)
            .filter(|w| w.w > 0.0 && w.h > 0.0 && w.w.is_finite() && w.h.is_finite())
        else {
            // No monitor metrics are available. Leave the origin to the platform.
            return ScreenRect {
                x: 0.0,
                y: 0.0,
                w: minimum.0.max(1024.0),
                h: minimum.1.max(720.0),
            };
        };
        let mut rect = first_run_window_rect(work, minimum.0, minimum.1);
        let (max_w, max_h) = self.maximum();
        let w = rect.w.min(max_w.max(minimum.0));
        let h = rect.h.min(max_h.max(minimum.1));
        rect.x += (rect.w - w) * 0.5;
        rect.y += (rect.h - h) * 0.5;
        ScreenRect { w, h, ..rect }
    }

    /// Translate the selected work area and the native minimum into platform pixels.
    pub(crate) fn bounds(
        self,
        saved: Option<Bounds<Pixels>>,
        work: Option<Bounds<Pixels>>,
        primary: impl FnOnce() -> Option<Bounds<Pixels>>,
        minimum: Size<Pixels>,
    ) -> Bounds<Pixels> {
        let rect = self.opening_rect(
            saved.map(screen_rect),
            work.map(screen_rect),
            || primary().map(screen_rect),
            (minimum.width.into(), minimum.height.into()),
        );
        Bounds {
            origin: point(px(rect.x), px(rect.y)),
            size: size(px(rect.w), px(rect.h)),
        }
    }

    /// Only persisted coordinates may influence display selection. A first open follows the
    /// captured owner display even while the owner's handle is borrowed by its click handler.
    pub(crate) fn placement(
        self,
        saved: Option<GeomRect>,
        minimum: Size<Pixels>,
        owner: Option<AnyWindowHandle>,
        owner_display: Option<DisplayId>,
        cx: &mut App,
    ) -> (WindowBounds, Option<DisplayId>) {
        let remembered = saved.map(|g| Bounds {
            origin: point(px(g.x as f32), px(g.y as f32)),
            size: size(px(g.w as f32), px(g.h as f32)),
        });
        let display_id = saved_or_owner_display_id(
            saved.and_then(|g| g.display_uuid),
            remembered,
            owner,
            owner_display,
            cx,
        );
        let work = if saved.is_none() {
            display_id
                .and_then(|id| cx.find_display(id))
                .map(|display| display.visible_bounds())
        } else {
            None
        };
        let bounds = self.bounds(
            remembered,
            work,
            || cx.primary_display().map(|d| d.visible_bounds()),
            minimum,
        );
        let bounds = if saved.is_some() {
            reachable_window_bounds(bounds, display_id, None, cx)
        } else {
            bounds
        };
        (restored_window_bounds(saved, bounds), display_id)
    }

    /// Pair placement with the same minimum passed to the owned-window factory.
    pub(crate) fn tool_window_options(
        self,
        title: impl Into<SharedString>,
        saved: Option<GeomRect>,
        minimum: Size<Pixels>,
        owner: Option<AnyWindowHandle>,
        owner_display: Option<DisplayId>,
        cx: &mut App,
    ) -> WindowOptions {
        let (bounds, display_id) = self.placement(saved, minimum, owner, owner_display, cx);
        let mut options = tool_window_options(title, bounds, Some(minimum), owner);
        options.display_id = display_id;
        options
    }
}

/// Keep the owned native frame for tools with a caller-provided rectangle.
pub(crate) fn tool_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    min_size: Option<Size<Pixels>>,
    owner: Option<AnyWindowHandle>,
) -> WindowOptions {
    owned_window_options(title, window_bounds, None, min_size, owner, true)
}

/// Build options for the independent desktop Profit Monitor.
///
/// The normal independent relationship keeps the monitor usable while every Main window is
/// minimized and preserves its Alt+Tab entry. The caller completes the terminal's single-icon
/// taskbar policy with [`hide_window_from_taskbar_soon`].
///
/// Args:
///     title: Native window title.
///     window_bounds: Initial or restored geometry.
///     display_id: Display chosen from saved geometry or the launching window.
///     min_size: Smallest responsive monitor size.
///
/// Returns:
///     Independent normal-window options prepared for shared taskbar suppression.
pub(crate) fn profit_monitor_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    min_size: Option<Size<Pixels>>,
) -> WindowOptions {
    let mut options = app_window_options(
        title,
        window_bounds,
        display_id,
        min_size,
        APP_ID.to_string(),
        app_icon(0),
        true,
    );
    options.relationship = WindowRelationship::default();
    options.taskbar_visibility = WindowTaskbarVisibility::Hidden;
    options
}

/// Build options for a detached non-chart panel such as Orders, Assets, Log, or Report.
///
/// When an owner is present, the panel is an owned floating window that follows the group window
/// and has no separate taskbar entry. During restoration the owner may be unavailable; in that
/// case the relationship falls back to independent so the restored panel is not lost.
///
/// # Arguments
///
/// * `title` - Window title.
/// * `window_bounds` - Initial or restored window state and geometry.
/// * `display_id` - Display selected for the window, if known.
/// * `owner` - Optional group-window owner.
///
/// # Returns
///
/// Floating window options with an owner relationship when one is available.
pub(crate) fn detached_panel_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    owner: Option<AnyWindowHandle>,
) -> WindowOptions {
    owned_window_options(title, window_bounds, display_id, None, owner, true)
}

/// Build options for an independent detached chart window.
///
/// The project keeps chart windows neither owned nor tool windows so PowerToys FancyZones can
/// discover and snap them. `WindowTaskbarVisibility::Hidden` avoids an app-window taskbar style,
/// while [`hide_window_from_taskbar_soon`] removes the taskbar item after the native window appears.
/// Keeping the window independent also avoids raising the group window when the chart is clicked.
///
/// # Arguments
///
/// * `title` - Window title.
/// * `window_bounds` - Initial or restored window state and geometry.
/// * `display_id` - Display selected for the window, if known.
///
/// # Returns
///
/// Independent chart-window options with hidden taskbar visibility.
pub(crate) fn detached_chart_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
) -> WindowOptions {
    let mut options = app_window_options(
        title,
        window_bounds,
        display_id,
        None,
        APP_ID.to_string(),
        None,
        true,
    );
    options.taskbar_visibility = WindowTaskbarVisibility::Hidden;
    options
}

/// Build options for a trade-detail window: one closed trade replayed in its market context.
///
/// It inherits the DETACHED-CHART policy exactly — independent rather than owned, taskbar hidden,
/// transparent titlebar — and for the same reasons: it draws a chart in its own GPU pass, and an
/// owned window on Windows raises its owner when clicked, which would drag the user's Main chart
/// across monitors every time they looked at a trade. It is opened from the Report, sits beside
/// Main and is clicked constantly, so it is the worst possible ownership candidate.
///
/// It is a SEPARATE factory rather than a wider `detached_chart_window_options` because its
/// contract differs in one way that must not leak: a transient viewer has a floor below which its
/// figures rail and chart stop being legible, and putting that floor on detached charts would
/// constrain a window nobody asked to constrain.
///
/// # Arguments
///
/// * `title` - Window title, naming the coin and the trade's close time.
/// * `window_bounds` - Initial geometry: the geometry remembered for trade windows when one has
///   been saved and still lands on an attached display, otherwise the default placement. One
///   rectangle is shared by every trade window, so the caller applies its own cascade on top.
/// * `display_id` - Display selected for the window, if known.
/// * `min_size` - Smallest size at which the chart and the figures rail both stay readable.
///
/// # Returns
///
/// Independent trade-window options with hidden taskbar visibility and a size floor.
pub(crate) fn trade_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    min_size: Size<Pixels>,
) -> WindowOptions {
    let mut options = app_window_options(
        title,
        window_bounds,
        display_id,
        Some(min_size),
        APP_ID.to_string(),
        None,
        true,
    );
    options.taskbar_visibility = WindowTaskbarVisibility::Hidden;
    options
}

/// Build options for the startup login window.
///
/// Deliberately a standalone application window rather than a tool window: it can be the FIRST and
/// only window of the session, opened before any group window exists, so an owned floating window
/// would have nothing to be owned by and no taskbar entry to be found under while the user goes
/// looking for the password prompt.
///
/// # Arguments
///
/// * `title` - Native window title.
/// * `window_bounds` - Initial geometry.
/// * `min_size` - Smallest size that still fits the prompt.
///
/// # Returns
///
/// Standalone window options carrying the application icon and taskbar identity.
pub(crate) fn login_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    min_size: Option<Size<Pixels>>,
) -> WindowOptions {
    app_window_options(
        title,
        window_bounds,
        None,
        min_size,
        APP_ID.to_string(),
        app_icon(0),
        true,
    )
}

pub(crate) fn debug_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    min_size: Option<Size<Pixels>>,
    owner: Option<AnyWindowHandle>,
    transparent_titlebar: bool,
) -> WindowOptions {
    owned_window_options(
        title,
        window_bounds,
        None,
        min_size,
        owner,
        transparent_titlebar,
    )
}

fn owned_window_options(
    title: impl Into<SharedString>,
    window_bounds: WindowBounds,
    display_id: Option<DisplayId>,
    min_size: Option<Size<Pixels>>,
    owner: Option<AnyWindowHandle>,
    transparent_titlebar: bool,
) -> WindowOptions {
    // Owned tool, detached, and debug windows are absent from the taskbar, so they need no icon.
    let mut options = app_window_options(
        title,
        window_bounds,
        display_id,
        min_size,
        APP_ID.to_string(),
        None,
        transparent_titlebar,
    );
    options.kind = WindowKind::Floating;
    options.relationship = owner.map(WindowRelationship::owned).unwrap_or_default();
    options
}

/// Read the display a window currently sits on, as the `DisplayId` its options factory wants.
///
/// Every route that opens a secondary window from inside another window's event handler needs this
/// exact value, because the handle-based [`owner_display_id`] cannot resolve while that window's
/// slot is borrowed. One spelling so the contract test can name it, and one place to fix when the
/// fork grows a direct `Window::display_id()` accessor — today's `Window::display` walks every
/// monitor to hand back an id the window already holds (see `docs-internal/FORK_BUGS.md`).
///
/// # Arguments
///
/// * `window` - Window whose display should be read.
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// The window's display, or `None` when the platform reports none.
pub(crate) fn window_display_id(window: &Window, cx: &App) -> Option<DisplayId> {
    window.display(cx).map(|display| display.id())
}

/// Place a first-time window's fallback origin on the display it is about to open on.
///
/// A cascade point like (200, 160) is expressed relative to a display, but Windows reads window
/// coordinates as global: handed a `display_id` whose area does not contain the point, its platform
/// layer silently discards the whole rectangle and substitutes the display's default bounds — the
/// window loses its intended SIZE as well as its position (fork: `moon-gpui-windows/src/window.rs`,
/// `WindowsWindow::new`). Offsetting by the target display's origin keeps the point inside
/// it. On macOS displays report a zero origin, which is correct there for the opposite reason: its
/// window coordinates are already display-relative.
///
/// # Arguments
///
/// * `offset` - Cascade point relative to the target display.
/// * `display` - Display the window will open on, when one was resolved.
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// The origin to open with, unchanged when no display resolved.
pub(crate) fn cascade_origin_on(
    offset: Point<Pixels>,
    display: Option<DisplayId>,
    cx: &App,
) -> Point<Pixels> {
    let Some(bounds) = display.and_then(|id| {
        cx.displays()
            .into_iter()
            .find(|d| d.id() == id)
            .map(|d| d.bounds())
    }) else {
        return offset;
    };
    bounds.origin + offset
}

/// Resolve the display currently containing an owner window.
///
/// This is the LAST resort of [`saved_or_owner_display_id`], not its normal route: a caller running
/// inside the owner window's own update cannot use it at all, because that window's slot in
/// `cx.windows` is taken and the update below returns `Err`. Such callers capture the display at the
/// call site instead. This resolves only for a caller running outside any owner-window update.
///
/// # Arguments
///
/// * `owner` - Optional owner-window handle.
/// * `cx` - Application context used to update and inspect the owner window.
///
/// # Returns
///
/// The owner's current display ID, or `None` if the owner or display cannot be resolved.
pub(crate) fn owner_display_id(owner: Option<AnyWindowHandle>, cx: &mut App) -> Option<DisplayId> {
    owner?
        .update(cx, |_, window, cx| window.display(cx).map(|d| d.id()))
        .ok()
        .flatten()
}

/// Resolve the display for a secondary window with saved geometry.
///
/// On backends with global window coordinates, such as Windows and X11, the saved rectangle names
/// its monitor: the one it covers most ([`moon_core::config::layout::most_covered_display`]), not
/// the one holding its top-left corner, which misfiled a window whose corner sat a few pixels past
/// its monitor's edge onto the primary. macOS reports display-relative coordinates, so this skips
/// the coordinate route there and uses the owner display. Wayland placement is
/// compositor-controlled and coordinates may be surface-local, so callers may need to rely on the
/// owner-display fallback instead of a saved rectangle.
///
/// `owner_display` is a display ID captured at the call site with `window.display(cx)`. Pass it
/// when this function runs inside an owner-window event handler, because that window's slot in
/// `cx.windows` is already borrowed and the `owner.update()` fallback will fail.
///
/// # Arguments
///
/// * `saved_uuid` - Display identity saved beside the geometry, tried before anything else.
/// * `saved_bounds` - Saved window rectangle, matched against the displays outside macOS. `None`
///   for a fabricated position (a first-open cascade), which must not pick a monitor.
/// * `owner` - Optional owner handle used as the final fallback.
/// * `owner_display` - Owner display captured by the caller when direct owner access is unavailable.
/// * `cx` - Application context used to enumerate displays and inspect the owner.
///
/// # Returns
///
/// The display selected from saved geometry, owner state, or the primary display as a last resort.
/// Returns `None` only when the platform cannot resolve any of those displays.
pub(crate) fn saved_or_owner_display_id(
    saved_uuid: Option<uuid::Uuid>,
    saved_bounds: Option<Bounds<Pixels>>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) -> Option<DisplayId> {
    // The identity comes first because it is the only one that means the same thing on every
    // platform and survives the monitors being rearranged. It is also the ONLY answer macOS can
    // give: there the saved point is relative to the window's own screen, so the coordinate pass
    // below is skipped entirely. Failing to resolve — an unplugged or replaced monitor — falls
    // through to exactly the routes that ran before this existed.
    if let Some(id) = saved_uuid.and_then(|saved| display_id_for_uuid(saved, cx)) {
        return Some(id);
    }
    if WINDOW_COORDS_ARE_GLOBAL
        && let Some(id) = saved_bounds.and_then(|bounds| most_covered_display_id(bounds, cx))
    {
        return Some(id);
    }
    let owner_id = owner_display.or_else(|| owner_display_id(owner, cx));
    owner_id.or_else(|| cx.primary_display().map(|display| display.id()))
}

/// The attached display a window rectangle covers the most.
///
/// The toolkit side of [`moon_core::config::layout::most_covered_display`]: both rectangles go
/// through the same [`int_rect`], so the comparison is between like and like.
///
/// # Arguments
///
/// * `bounds` - Window rectangle in the coordinates it was saved in.
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// The most-covered display, or `None` when the rectangle touches no attached display.
pub(crate) fn most_covered_display_id(bounds: Bounds<Pixels>, cx: &App) -> Option<DisplayId> {
    let displays = cx.displays();
    let rects: Vec<_> = displays.iter().map(|d| int_rect(d.bounds())).collect();
    moon_core::config::layout::most_covered_display(int_rect(bounds), &rects)
        .and_then(|index| displays.get(index))
        .map(|display| display.id())
}

/// Check a restored rectangle against attached displays, then fit it into the chosen work area.
///
/// `fallback` supplies an owner cascade for detached windows; other windows use first-run
/// placement. Display selection is already final, so a matching saved UUID is never overridden.
/// If the platform cannot describe a usable display, retain the candidate rather than inventing
/// monitor coordinates. Returns only geometry; callers retain state via [`window_bounds_for`].
pub(crate) fn reachable_window_bounds(
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
    fallback: Option<Bounds<Pixels>>,
    cx: &App,
) -> Bounds<Pixels> {
    let Some(display) = display_id
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display())
    else {
        return bounds;
    };
    let work = screen_rect(display.visible_bounds());
    if ![work.x, work.y, work.w, work.h]
        .iter()
        .all(|v| v.is_finite())
        || work.w <= 0.0
        || work.h <= 0.0
    {
        return bounds;
    }
    let (x, y, w, h) = int_rect(bounds);
    let geom = GeomRect {
        x,
        y,
        w,
        h,
        maximized: false,
        fullscreen: false,
        display_uuid: None,
    }
    .restored_on(
        &display_rects(cx),
        work,
        fallback
            .map(screen_rect)
            .unwrap_or_else(|| first_run_window_rect(work, 0.0, 0.0)),
    );
    Bounds {
        origin: point(px(geom.x as f32), px(geom.y as f32)),
        size: size(px(geom.w as f32), px(geom.h as f32)),
    }
}

/// Convert toolkit bounds to the core geometry used by pure placement rules.
fn screen_rect(bounds: Bounds<Pixels>) -> moon_core::config::layout::ScreenRect {
    moon_core::config::layout::ScreenRect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        w: f32::from(bounds.size.width),
        h: f32::from(bounds.size.height),
    }
}

/// Build a detached window's fallback one header below its owner, or on the owner's display.
///
/// An owner currently borrowed by an event callback cannot be read by handle; in that case the
/// already captured target display anchors the cascade. The caller subsequently clamps it.
pub(crate) fn detached_fallback_bounds(
    owner: Option<AnyWindowHandle>,
    display_id: Option<DisplayId>,
    window_size: Size<Pixels>,
    cx: &mut App,
) -> Bounds<Pixels> {
    let origin = owner
        .and_then(|owner| owner.update(cx, |_, window, _| window.bounds().origin).ok())
        .map(|origin| origin + point(px(34.0), px(34.0)))
        .unwrap_or_else(|| cascade_origin_on(point(px(200.0), px(160.0)), display_id, cx));
    Bounds {
        origin,
        size: window_size,
    }
}

/// Resolve a saved display identity against the monitors attached right now.
///
/// # Arguments
///
/// * `saved` - Display identity read from persisted geometry.
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// The matching display, or `None` when that monitor is no longer present.
pub(crate) fn display_id_for_uuid(saved: uuid::Uuid, cx: &App) -> Option<DisplayId> {
    cx.displays()
        .into_iter()
        .find(|d| d.uuid().is_ok_and(|current| current == saved))
        .map(|d| d.id())
}

/// Read the identity of the display a window currently sits on, where that identity is needed.
///
/// Persisted beside the window's geometry so a later launch can put it back on the SAME monitor —
/// but ONLY on macOS, and the platform gate is a cost decision, not a portability one. Every caller
/// sits in an `observe_window_bounds` callback, which fires continuously while a window is dragged,
/// and `Window::display` walks every monitor to answer (on Windows: `EnumDisplayMonitors` plus a
/// `GetMonitorInfoW`/`GetDpiForMonitor` pair and an allocation per monitor). Where window
/// coordinates are global — Windows, X11 — the saved x/y ALREADY name the monitor and
/// [`saved_or_owner_display_id`] resolves it by the area the rectangle covers, so paying that sweep per drag event
/// would buy exactly nothing. macOS reports coordinates relative to the window's own screen and a
/// zero origin for every display, so there the identity is the only answer and worth its cost.
///
/// `None` is therefore the ordinary result off macOS, and also what a platform that cannot name the
/// display returns; neither is an error — the geometry is still saved and still places the window.
///
/// # Arguments
///
/// * `window` - Window whose display should be identified.
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// The display's stable identity where it is needed to restore the window, otherwise `None`.
pub(crate) fn window_display_uuid(window: &Window, cx: &App) -> Option<uuid::Uuid> {
    if WINDOW_COORDS_ARE_GLOBAL {
        return None;
    }
    window.display(cx).and_then(|d| d.uuid().ok())
}

/// Identity of a display chosen for a window that does not exist yet.
///
/// The open-time counterpart of [`window_display_uuid`], and gated for the same reason: off macOS
/// the saved coordinates already name the monitor, so recording an identity there would only make
/// the first bounds event overwrite it with `None`.
///
/// # Arguments
///
/// * `display` - Display resolved for the window about to open.
/// * `cx` - Application context used to look the display up.
///
/// # Returns
///
/// The display's stable identity where it is needed to restore the window, otherwise `None`.
pub(crate) fn display_identity(display: Option<DisplayId>, cx: &App) -> Option<uuid::Uuid> {
    if WINDOW_COORDS_ARE_GLOBAL {
        return None;
    }
    display
        .and_then(|id| cx.find_display(id))
        .and_then(|d| d.uuid().ok())
}

/// Read a window's geometry together with the display it sits on.
///
/// Every tool window persists this same pair, so it is built in one place: a saved rectangle whose
/// display identity was forgotten reopens on the wrong monitor, and that is invisible until someone
/// runs two of them.
///
/// # Arguments
///
/// * `window` - Window whose placement should be captured.
/// * `cx` - Application context used to enumerate displays.
///
/// A MAXIMIZED or FULLSCREEN window is captured too, and that is the whole point: the platform
/// reports the RESTORE rectangle for both, so the rectangle stays what the window returns to and
/// the state rides beside it as a flag. Reading `window.bounds()` here instead would remember the
/// screen-sized rectangle and the window would never un-maximize to anything else again.
///
/// In Windows windowed mode, capture the current geometry so snapped windows retain their zone.
///
/// One platform does not hold up its end: the X11 backend reports the CURRENT bounds inside
/// `WindowBounds::Maximized`, keeping no restore rectangle of its own, so there a maximized window
/// remembers its maximized size. Windows, macOS and Wayland all carry the restore rectangle. The
/// X11 discrepancy belongs in the platform layer rather than here.
///
/// # Returns
///
/// The persistable rectangle, for every window state.
pub(crate) fn window_geom_rect(window: &Window, cx: &App) -> moon_core::config::layout::GeomRect {
    let (bounds, maximized, fullscreen) = window_persisted_bounds(window);
    let (x, y, w, h) = int_rect(bounds);
    moon_core::config::layout::GeomRect {
        x,
        y,
        w,
        h,
        maximized,
        fullscreen,
        display_uuid: window_display_uuid(window, cx),
    }
}

/// Capture the shared rectangle and native state used by group and tool window saves.
pub(crate) fn window_persisted_bounds(window: &Window) -> (Bounds<Pixels>, bool, bool) {
    let placement = window.window_bounds();
    #[cfg(target_os = "windows")]
    let current = match placement {
        WindowBounds::Windowed(_) => windows_current_bounds(window),
        _ => None,
    };
    #[cfg(not(target_os = "windows"))]
    let current = None;
    bounds_for_persistence(placement, current)
}

/// Prefer current windowed geometry because Windows Snap can leave the normal placement stale.
/// Expanded windows retain their restore rectangle so they can unmaximize or exit fullscreen.
fn bounds_for_persistence(
    placement: WindowBounds,
    current: Option<Bounds<Pixels>>,
) -> (Bounds<Pixels>, bool, bool) {
    match placement {
        WindowBounds::Windowed(bounds) => (current.unwrap_or(bounds), false, false),
        WindowBounds::Maximized(bounds) => (bounds, true, false),
        WindowBounds::Fullscreen(bounds) => (bounds, false, true),
    }
}

/// Read the current outer position and client size in GPUI's logical placement coordinates.
/// Win32 supplies both rectangles together, even while GPUI is processing separate move and
/// resize notifications. Minimized windows and failed reads fall back to the normal placement.
#[cfg(target_os = "windows")]
fn windows_current_bounds(window: &Window) -> Option<Bounds<Pixels>> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowInfo, USER_DEFAULT_SCREEN_DPI, WINDOWINFO, WS_EX_TOOLWINDOW, WS_MINIMIZE,
    };

    let hwnd = HWND(window_hwnd(window)? as *mut _);
    let mut info = WINDOWINFO {
        cbSize: size_of::<WINDOWINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The GPUI window keeps the HWND alive and the output buffer has the required size.
    unsafe { GetWindowInfo(hwnd, &mut info) }.ok()?;
    let client_width = info.rcClient.right - info.rcClient.left;
    let client_height = info.rcClient.bottom - info.rcClient.top;
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if info.dwStyle.contains(WS_MINIMIZE) || client_width <= 0 || client_height <= 0 || dpi == 0 {
        return None;
    }
    let mut x = info.rcWindow.left;
    let mut y = info.rcWindow.top;
    if !info.dwExStyle.contains(WS_EX_TOOLWINDOW) {
        // SetWindowPlacement expects workspace coordinates for top-level non-tool windows.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut monitor_info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool() {
            return None;
        }
        x -= monitor_info.rcWork.left - monitor_info.rcMonitor.left;
        y -= monitor_info.rcWork.top - monitor_info.rcMonitor.top;
    }
    // GPUI adds half the frame delta on save and subtracts it on open. Keep that convention
    // so invisible resize borders do not shift an ordinary or snapped window on every restart.
    x += (info.rcWindow.right - info.rcWindow.left - client_width) / 2;
    y += (info.rcWindow.bottom - info.rcWindow.top - client_height) / 2;
    let scale = dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32;
    Some(Bounds {
        origin: point(px(x as f32 / scale), px(y as f32 / scale)),
        size: size(
            px(client_width as f32 / scale),
            px(client_height as f32 / scale),
        ),
    })
}

/// The logical width a window currently OCCUPIES, for responsive chrome.
///
/// `viewport_size()`, not `window_bounds()`: the latter is the RESTORE rectangle, which for a
/// maximized or fullscreen window names the size it will return to rather than the width being
/// laid out. And the viewport rather than `bounds()`, because layout happens in content space:
/// under UI zoom the window has fewer content pixels than screen pixels, and the thresholds must
/// compare against the width the row is actually laid out in. One home for that distinction,
/// because five surfaces ask the same question and a window that now OPENS maximized would lay
/// out against the wrong number from its very first frame.
///
/// # Arguments
///
/// * `window` - Window whose responsive width is required.
///
/// # Returns
///
/// The width in content pixels.
pub(crate) fn responsive_width(window: &Window) -> f32 {
    f32::from(window.viewport_size().width)
}

/// Turn remembered window-state flags into the bounds a window should open with.
///
/// The ONE place that mapping lives for every tool, detached and trade window, mirroring what
/// `group_window` does for the Main window. Fullscreen is tested FIRST for the reason stated on
/// `GeomRect::fullscreen`: the green macOS button produces Fullscreen, and restoring it as
/// Maximized would open an ordinary window.
///
/// # Arguments
///
/// * `maximized` - Whether the window was left maximized.
/// * `fullscreen` - Whether the window was left fullscreen.
/// * `bounds` - Restore rectangle the window occupies once it leaves that state.
///
/// # Returns
///
/// The matching `WindowBounds` variant, carrying the restore rectangle in every case.
pub(crate) fn window_bounds_for(
    maximized: bool,
    fullscreen: bool,
    bounds: Bounds<Pixels>,
) -> WindowBounds {
    if fullscreen {
        WindowBounds::Fullscreen(bounds)
    } else if maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// [`window_bounds_for`], reading the flags off saved geometry.
///
/// The rectangle is passed separately because a caller may have replaced a saved one it judged
/// unreachable, or offset it by a cascade: the state is remembered even when the coordinates are
/// not, since a maximized window lands on a screen by construction whatever rectangle it carries.
///
/// # Arguments
///
/// * `saved` - Geometry remembered for this window, if any.
/// * `bounds` - Rectangle the window will actually open with.
///
/// # Returns
///
/// The matching `WindowBounds` variant; windowed when nothing was saved.
pub(crate) fn restored_window_bounds(
    saved: Option<moon_core::config::layout::GeomRect>,
    bounds: Bounds<Pixels>,
) -> WindowBounds {
    window_bounds_for(
        saved.is_some_and(|geom| geom.maximized),
        saved.is_some_and(|geom| geom.fullscreen),
        bounds,
    )
}

/// Minimize Settings without closing it, preserving any unsaved draft for the user's return.
pub(crate) fn minimize_settings(backend: &Entity<crate::Backend>, cx: &mut App) {
    let handle = backend.read(cx).settings_window;
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| window.minimize_window());
    }
}

/// Activate a newly created window in response to an explicit user action.
///
/// On macOS a window created on another display — owned or independent — may otherwise remain
/// hidden until the next application activation, making click N+1 reveal the window requested by
/// click N. Do not call this during bulk startup restoration, where activating each window would
/// steal focus, nor from a machine-driven route that no gesture asked for.
///
/// # Arguments
///
/// * `handle` - Handle of the newly created window.
/// * `cx` - Application context used to update and activate the window.
pub(crate) fn activate_new_window(handle: AnyWindowHandle, cx: &mut App) {
    // A closed window is the ordinary case here, not a fault: the user can close a just-opened
    // window before this runs. Logged rather than dropped so a silently unraised window — the very
    // defect this helper exists to remove — leaves a trace.
    if handle
        .update(cx, |_, window, _| window.activate_window())
        .is_err()
    {
        log::debug!("activate_new_window: window {handle:?} was gone before activation");
    }
}

/// One rectangle of logical pixels, truncated to integers.
///
/// The SINGLE conversion behind both [`window_geom_rect`] and [`display_rects`], and it exists because
/// those two results are COMPARED: a saved window rectangle is tested for overlap against the
/// attached displays. Two hand-written copies of this arithmetic would agree today and drift on the
/// first edit, and a comparison between two coordinate spaces agrees or disagrees by accident.
///
/// # Arguments
///
/// * `bounds` - Rectangle in logical pixels.
///
/// # Returns
///
/// The same rectangle as `(x, y, width, height)` integers.
fn int_rect(bounds: Bounds<Pixels>) -> (i32, i32, u32, u32) {
    (
        f32::from(bounds.origin.x) as i32,
        f32::from(bounds.origin.y) as i32,
        f32::from(bounds.size.width) as u32,
        f32::from(bounds.size.height) as u32,
    )
}

/// The attached displays as integer rectangles `(x, y, width, height)`.
///
/// Read against a rectangle produced by [`window_geom_rect`], and converted by the SAME [`int_rect`]
/// both of them call — the two results are compared, so sharing the conversion is what makes them
/// comparable by construction rather than by two copies happening to match.
///
/// The caller is `moon_core::config::layout::GeomRect::is_reachable_on`, which asks whether a
/// remembered window position still lands somewhere the user can reach. An EMPTY result means the
/// platform named no displays, which that function reads as "unknown" and not as "nowhere".
///
/// # Arguments
///
/// * `cx` - Application context used to enumerate displays.
///
/// # Returns
///
/// One rectangle per attached display.
pub(crate) fn display_rects(cx: &App) -> Vec<(i32, i32, u32, u32)> {
    cx.displays()
        .into_iter()
        .map(|display| int_rect(display.bounds()))
        .collect()
}

/// Configure an opaque Windows DWM frame with square corners and fixed dark border/caption colors.
///
/// Each native call is best effort. Other platforms use a no-op counterpart.
///
/// # Arguments
///
/// * `window` - Window whose native DWM attributes should be configured.
#[cfg(target_os = "windows")]
pub(crate) fn configure_dwm_window(window: &Window) {
    use raw_window_handle::RawWindowHandle;
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        },
    };

    window.set_background_appearance(WindowBackgroundAppearance::Opaque);

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };

    let hwnd = HWND(handle.hwnd.get() as *mut _);
    let corner = DWMWCP_DONOTROUND;
    let colorref_header = 0x001F1C1A_u32;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &colorref_header as *const _ as *const _,
            std::mem::size_of_val(&colorref_header) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &colorref_header as *const _ as *const _,
            std::mem::size_of_val(&colorref_header) as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
/// Leave DWM-specific configuration unchanged on non-Windows platforms.
///
/// # Arguments
///
/// * `_` - Window accepted for API parity with the Windows implementation.
pub(crate) fn configure_dwm_window(_: &Window) {}

/// Set a Windows group window's large and small native icons from embedded icon bytes.
///
/// The function asks `CreateIconFromResourceEx` for 32-pixel and 16-pixel `HICON` handles using
/// resource version `0x00030000`, then sends them with `WM_SETICON` for the live taskbar and
/// Alt-Tab representations. X11 receives the same group image through `WindowOptions.icon` instead.
///
/// # Arguments
///
/// * `window` - Group window whose native icons should be replaced.
/// * `icon_id` - Embedded group-icon ID.
#[cfg(target_os = "windows")]
pub(crate) fn set_group_window_icon(window: &Window, icon_id: u32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, SendMessageW, WM_SETICON,
    };

    let Some(png) = group_icon_png(icon_id) else {
        return;
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    unsafe {
        for (size, which) in [(32_i32, ICON_BIG), (16_i32, ICON_SMALL)] {
            if let Ok(hicon) =
                CreateIconFromResourceEx(png, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR)
            {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(which as usize)),
                    Some(LPARAM(hicon.0 as isize)),
                );
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
/// Leave the native window icon unchanged outside Windows.
///
/// # Arguments
///
/// * `_` - Window accepted for API parity with the Windows implementation.
/// * `_` - Embedded icon ID accepted for API parity.
pub(crate) fn set_group_window_icon(_: &Window, _: u32) {}

/// Cancellation authority for one background taskbar-suppression burst.
///
/// Dropping or replacing the token prevents an old activation from continuing after a window is
/// released or a newer burst takes ownership of the same native window.
pub(crate) struct TaskbarHideTask {
    cancelled: Arc<AtomicBool>,
}

impl TaskbarHideTask {
    /// A token with no burst behind it, for a window that is keeping its taskbar button.
    ///
    /// Returns:
    ///     Token whose cancellation is a no-op.
    pub(crate) fn idle() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Cancel this burst without waiting for its worker thread to finish.
    ///
    /// Returns:
    ///     Nothing; the worker observes the flag before its next native call.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Return whether cancellation has been requested.
    ///
    /// Returns:
    ///     Current cancellation state exposed only to lifecycle regressions.
    #[cfg(test)]
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for TaskbarHideTask {
    /// Cancel a still-running burst when its owning view is released or re-armed.
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Copy a Win32 HWND value while the GPUI window is leased on the application thread.
///
/// Args:
///     window: Live independent window whose taskbar item should be suppressed.
///
/// Returns:
///     Integer HWND safe to move to the dedicated native worker, or `None` off Win32.
#[cfg(target_os = "windows")]
fn taskbar_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return None;
    };
    Some(h.hwnd.get())
}

/// Maximum deletion attempts in one bounded taskbar-suppression burst.
#[cfg(target_os = "windows")]
const TASKBAR_HIDE_ATTEMPTS: u32 = 20;

/// Delay between deletion attempts inside one taskbar-suppression burst.
#[cfg(target_os = "windows")]
const TASKBAR_HIDE_RETRY: Duration = Duration::from_millis(150);

/// Run one complete taskbar burst inside a dedicated COM apartment thread.
///
/// The COM interface is created, used, and dropped without an await or thread hop. The worker owns
/// no GPUI entity; a per-window cancellation token is its only lifetime input.
///
/// Args:
///     hwnd_value: Integer HWND copied while the GPUI window was live.
///     cancelled: Exact owning view's cancellation flag.
///
/// Returns:
///     Nothing; failures remain best-effort because taskbar visibility is cosmetic.
#[cfg(target_os = "windows")]
fn run_taskbar_hide_worker(hwnd_value: isize, cancelled: Arc<AtomicBool>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        struct ComApartment;
        impl Drop for ComApartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() };
            }
        }
        let _apartment = ComApartment;
        let taskbar: ITaskbarList = match CoCreateInstance(&TaskbarList, None, CLSCTX_ALL) {
            Ok(taskbar) => taskbar,
            Err(_) => return,
        };
        if taskbar.HrInit().is_err() {
            return;
        }
        let hwnd = HWND(hwnd_value as *mut _);
        for attempt in 0..TASKBAR_HIDE_ATTEMPTS {
            if cancelled.load(Ordering::Acquire) || !IsWindow(Some(hwnd)).as_bool() {
                break;
            }
            let _ = taskbar.DeleteTab(hwnd);
            if attempt + 1 < TASKBAR_HIDE_ATTEMPTS {
                std::thread::sleep(TASKBAR_HIDE_RETRY);
            }
        }
    }
}

/// Delete a window's taskbar item over the next few seconds.
///
/// Detached charts and the Profit Monitor remain independent so a minimized Main window does not
/// minimize them and PowerToys FancyZones can snap them, while the terminal still presents one
/// taskbar icon. `ITaskbarList::DeleteTab` removes an item that already exists; it is not durable
/// window state, and `WindowTaskbarVisibility::Hidden` only omits `WS_EX_APPWINDOW`, which an
/// unowned top-level window never needed to earn a taskbar button.
///
/// The shell publishes the item shortly after the native window is shown and republishes it when
/// an iconic window is restored. Callers therefore arm this burst at construction and after every
/// activation, replacing the token stored by the owning view. Replacement cancels an older burst,
/// so synchronous COM calls never accumulate on the application thread.
///
/// Args:
///     window: Live independent window used only to copy its integer HWND.
///
/// Returns:
///     Cancellation token that must remain owned by the exact window view.
#[cfg(target_os = "windows")]
pub(crate) fn hide_window_from_taskbar_soon(window: &Window) -> TaskbarHideTask {
    let task = TaskbarHideTask {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    if let Some(hwnd) = taskbar_hwnd(window) {
        let cancelled = task.cancelled.clone();
        let _ = std::thread::Builder::new()
            .name("moon-taskbar-hide".to_string())
            .spawn(move || run_taskbar_hide_worker(hwnd, cancelled));
    }
    task
}

/// Leave taskbar state unchanged outside Windows.
///
/// Args:
///
///     window: Window accepted for API parity.
///
/// Returns:
///     Inert cancellation token with the same ownership contract as Windows.
#[cfg(not(target_os = "windows"))]
pub(crate) fn hide_window_from_taskbar_soon(_: &Window) -> TaskbarHideTask {
    TaskbarHideTask {
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

/// Give an independent window back the taskbar button a hide burst deleted.
///
/// A detached chart whose group stopped following its main window (#850,
/// [`crate::window::chart_follow::ChartFollow::Independent`]) must be raisable on its own, so the
/// button `hide_window_from_taskbar_soon` removed is re-added once. `ITaskbarList::AddTab` on a
/// window that already has its button is harmless, so callers need no record of whether a burst
/// ran. COM runs on its own short-lived apartment thread, like the hide burst.
///
/// Args:
///     window: Live independent window used only to copy its integer HWND.
///
/// Returns:
///     Nothing; failure is cosmetic and silent.
#[cfg(target_os = "windows")]
pub(crate) fn show_window_in_taskbar(window: &Window) {
    if let Some(hwnd) = taskbar_hwnd(window) {
        let _ = std::thread::Builder::new()
            .name("moon-taskbar-show".to_string())
            .spawn(move || run_taskbar_show_worker(hwnd));
    }
}

/// Leave taskbar state unchanged outside Windows.
///
/// Args:
///     window: Window accepted for API parity.
#[cfg(not(target_os = "windows"))]
pub(crate) fn show_window_in_taskbar(_: &Window) {}

/// Add one window's taskbar button inside a dedicated COM apartment thread.
///
/// Args:
///     hwnd_value: Integer HWND copied while the GPUI window was live.
#[cfg(target_os = "windows")]
fn run_taskbar_show_worker(hwnd_value: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        struct ComApartment;
        impl Drop for ComApartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() };
            }
        }
        let _apartment = ComApartment;
        let taskbar: ITaskbarList = match CoCreateInstance(&TaskbarList, None, CLSCTX_ALL) {
            Ok(taskbar) => taskbar,
            Err(_) => return,
        };
        if taskbar.HrInit().is_err() {
            return;
        }
        let hwnd = HWND(hwnd_value as *mut _);
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = taskbar.AddTab(hwnd);
        }
    }
}

/// Raise detached chart windows in place, just beneath the main window that was activated (#850).
///
/// Each chart is inserted directly after `main` in the z-order, so it comes out from under the
/// apps that covered it while the main window, which the user just activated, stays on top and
/// keeps focus. `SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE` makes this a pure z-order change: no
/// move, no cascade, no activation. A minimized chart is skipped, never restored. The charts stay
/// unowned windows, so a click on a chart does not pull the main window across monitors and
/// FancyZones keeps seeing them; nor does minimizing the main window minimize them.
///
/// Args:
///     main: HWND of the group window that was just activated.
///     charts: HWNDs of that group's detached charts, in the order they should end up stacked
///         under `main` (first = nearest the main window).
#[cfg(target_os = "windows")]
pub(crate) fn raise_charts_below(main: isize, charts: &[isize]) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SetWindowPos,
    };

    let main = HWND(main as *mut _);
    // Inserting each one right after `main` would reverse the list, so walk it backwards.
    for &chart in charts.iter().rev() {
        let hwnd = HWND(chart as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
            {
                continue;
            }
            let _ = SetWindowPos(
                hwnd,
                Some(main),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// No in-place raise outside Windows.
///
/// GPUI's only cross-platform way to bring a window forward is `activate_window`, which also takes
/// focus away from the main window the user just clicked; the charts are left as they are there.
///
/// Args:
///     main: Accepted for API parity.
///     charts: Accepted for API parity.
#[cfg(not(target_os = "windows"))]
pub(crate) fn raise_charts_below(_main: isize, _charts: &[isize]) {}

#[cfg(test)]
mod tests;

/// Restore a Windows window and move it into an on-screen cascade near the primary origin.
///
/// `SW_RESTORE` unmaximizes or restores the window, and `SetWindowPos` moves it without changing
/// its size. This recovers detached windows left off-screen, on a disconnected display, or
/// minimized. The GPUI fork has no position setter, so the move uses Win32 directly.
///
/// # Arguments
///
/// * `window` - Window to restore and reposition.
/// * `index` - Cascade index used to offset this window from its peers.
#[cfg(target_os = "windows")]
pub(crate) fn reset_window_onscreen(window: &Window, index: usize) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOP, SW_RESTORE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
    };

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    // Offset by 40 pixels and wrap every eight windows so the first windows do not fully overlap.
    let off = 60 + (index as i32 % 8) * 40;
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            off,
            off,
            0,
            0,
            SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(not(target_os = "windows"))]
/// Leave window geometry unchanged outside Windows.
///
/// # Arguments
///
/// * `_` - Window accepted for API parity with the Windows implementation.
/// * `_` - Cascade index accepted for API parity.
pub(crate) fn reset_window_onscreen(_: &Window, _: usize) {}

/// Reset every application window into an on-screen cascade for the Ctrl+Shift+F10 recovery action.
///
/// Enumerating `App::windows()` avoids dependence on the backend's detached-window registry, so
/// the action covers group windows and detached panel windows alike. The per-window operation is
/// effective only on Windows.
///
/// # Arguments
///
/// * `cx` - Application context used to enumerate and update every window.
pub(crate) fn reset_all_windows_onscreen(cx: &mut App) {
    for (i, handle) in cx.windows().into_iter().enumerate() {
        let _ = handle.update(cx, |_, window, _| reset_window_onscreen(window, i));
    }
}
