//! Group-window support: enumerate active groups and open or focus their windows. Ported from egui
//! `App::show_group` and extracted from `main.rs`.

use gpui::*;

use moon_ui::{MoonBackgroundPolicy, Root};

use moon_core::config::{AppConfig, WindowLayout, layout};
use moon_core::session::CoreId;

use crate::chart_tabs::CHART_SLOT_SIZE;
use crate::persistence::panel_meta::min_extent;
use crate::shell::Shell;
use crate::window::windowing;
use crate::{Backend, design};

/// MoonUI's private DOCK_RESIZE_HIT_SIZE occupies space between adjacent dock panes.
const DOCK_SPLITTER_W: f32 = 6.;

/// Reserve both splitters and the chart's one-pixel borders between the coin column and books.
pub(crate) const GROUP_WINDOW_MIN_W: f32 = min_extent("Coins")
    + DOCK_SPLITTER_W
    + CHART_SLOT_SIZE.0
    + 2.
    + DOCK_SPLITTER_W
    + crate::panels::ExchangeBooksPanel::MIN_WIDTH;
/// Keep one chart slot and the bottom dock below the header and trading toolbar.
pub(crate) const GROUP_WINDOW_MIN_H: f32 = design::HEADER_TOP_H
    + design::TOOLBAR_H
    + CHART_SLOT_SIZE.1
    + min_extent("Orders")
    + design::STATUS_H;

/// Whether the one deliberate first-run placement has already been spent this process.
///
/// `is_first_run_profile` stays true for the whole process — it describes the profile, not the
/// window — and `offset == 0.0` does not mean "first window" either: the Settings Show Group route
/// passes a literal zero every time it runs. Without a latch a brand-new user who adds a core to a
/// new group mid-session and shows it would get a SECOND window centred exactly on top of the
/// first, since `layout.toml` has not necessarily been written by then and nothing else has moved.
static FIRST_RUN_WINDOW_PLACED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Returns unique active configuration groups in encounter order, or a single `default` fallback.
pub(crate) fn groups(cfg: &AppConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in &cfg.servers {
        if s.active && cfg.group(&s.group).active && !out.contains(&s.group) {
            out.push(s.group.clone());
        }
    }
    if out.is_empty() {
        out.push("default".into());
    }
    out
}

/// Opens a group window or focuses it when already open. Startup calls this once per group, and the
/// settings Show Group action calls it on demand, matching egui `App::show_group`. Geometry comes
/// from the saved layout or uses a cascade derived from `offset`.
///
/// Args:
///     cx: Application context used to create or focus the native window.
///     backend: Shared runtime state that owns group-window lifecycle registries.
///     cfg: Committed configuration used to construct the Shell and window appearance.
///     group: Unique group name to open or focus.
///     epoch: Shared chart/session time origin.
///     layout: Persisted geometry and window state.
///     offset: Cascade offset applied when no geometry was saved.
///
/// Returns:
///     Nothing; a successful new window publishes its final workspace transition immediately.
pub(crate) fn spawn_group_window(
    cx: &mut App,
    backend: &Entity<Backend>,
    cfg: &AppConfig,
    group: String,
    epoch: f64,
    layout: &WindowLayout,
    offset: f32,
) {
    spawn_group_window_inner(cx, backend, cfg, group, epoch, layout, offset, true);
}

/// Open one settings-managed group window without publishing an intermediate workspace revision.
///
/// Settings pre-registers every intended group as Opening, calls this for each group, and publishes
/// once after the complete registry is restored. All arguments otherwise match
/// [`spawn_group_window`].
///
/// Args:
///     cx: Application context used to create the native window.
///     backend: Shared runtime state with the pre-registered Opening group.
///     cfg: Committed configuration used to construct the Shell and window appearance.
///     group: Unique group name to create during the batch.
///     epoch: Shared chart/session time origin.
///     layout: Persisted geometry and window state.
///     offset: Cascade offset applied when no geometry was saved.
///
/// Returns:
///     Nothing; the caller owns the single publication after every intended open completes.
pub(crate) fn spawn_group_window_deferred(
    cx: &mut App,
    backend: &Entity<Backend>,
    cfg: &AppConfig,
    group: String,
    epoch: f64,
    layout: &WindowLayout,
    offset: f32,
) {
    spawn_group_window_inner(cx, backend, cfg, group, epoch, layout, offset, false);
}

/// Use the same work-area fraction and minimum for a first launch and a lost monitor.
fn first_group_bounds(visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let placed = layout::first_run_window_rect(
        layout::ScreenRect {
            x: f32::from(visible.origin.x),
            y: f32::from(visible.origin.y),
            w: f32::from(visible.size.width),
            h: f32::from(visible.size.height),
        },
        GROUP_WINDOW_MIN_W,
        GROUP_WINDOW_MIN_H,
    );
    Bounds {
        origin: point(px(placed.x), px(placed.y)),
        size: size(px(placed.w), px(placed.h)),
    }
}

/// Raise old restore sizes before fitting to the display. The native hint is capped to that
/// fitted size, so a small display still wins and a small saved window cannot lower the hint.
pub(super) fn group_window_bounds(
    mut bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
    cx: &App,
) -> Bounds<Pixels> {
    bounds.size.width = bounds.size.width.max(px(GROUP_WINDOW_MIN_W));
    bounds.size.height = bounds.size.height.max(px(GROUP_WINDOW_MIN_H));
    let fallback = display_id
        .and_then(|id| cx.find_display(id))
        .map(|display| first_group_bounds(display.visible_bounds()));
    windowing::reachable_window_bounds(bounds, display_id, fallback, cx)
}

/// Open an immediate or settings-batched group window with the same floor on restore and resize.
///
/// Args:
///     cx: Application context used to create or focus the native window.
///     backend: Shared runtime state that owns group-window lifecycle registries.
///     cfg: Committed configuration used to construct the Shell and window appearance.
///     group: Unique group name to create or focus.
///     epoch: Shared chart/session time origin.
///     layout: Persisted geometry and window state.
///     offset: Cascade offset applied when no geometry was saved.
///     publish_workspace_change: Whether a successful open publishes immediately.
///
/// Returns:
///     Nothing; failed opens remove their Opening marker without registering a handle.
fn spawn_group_window_inner(
    cx: &mut App,
    backend: &Entity<Backend>,
    cfg: &AppConfig,
    group: String,
    epoch: f64,
    layout: &WindowLayout,
    offset: f32,
    publish_workspace_change: bool,
) {
    // Focus an existing live window. handle.update returns an error for a window already closed.
    if let Some(handle) = backend.read(cx).group_windows.get(&group).copied()
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    // Do not open a Main market automatically at startup. Main starts empty until the user selects
    // one; the former behavior used server.market with BTCUSDT as fallback.
    let focus: Option<(CoreId, String)> = None;
    let saved = layout.groups.get(&group);
    // A brand-new profile gets its FIRST window placed deliberately rather than cascaded from a
    // corner at a size that fits nobody's monitor in particular. Four conditions, each carrying its
    // own weight: no saved geometry (a restore always wins), `offset == 0.0` so ADDITIONAL windows
    // of a batch keep cascading, the shared launch-time provenance fact — never `groups.is_empty()`,
    // which is persistence data written long after a window opens and reads as "brand new" for any
    // established profile that simply never had geometry recorded — and the one-shot latch, which
    // is what makes this the FIRST window rather than merely A window of a first-run profile.
    //
    // The latch is spent inside `filter`, AFTER a display is actually in hand — deliberately NOT
    // alongside the three cheap conditions. Spending it there would forfeit the placement
    // permanently on a launch where BOTH display lookups happened to fail: the window would fall
    // through to the cascade having placed nothing, and no later window of that session could take
    // the branch either. `filter` runs its closure only on `Some`, which is exactly the moment the
    // placement is about to happen.
    //
    // The display is resolved FIRST and its identity carried into the options below, instead of
    // sizing from the primary display and re-deriving the identity by origin containment. Both
    // halves matter: the pre-login window may sit on a secondary monitor, and on macOS every
    // display reports its bounds relative to its own origin, so a containment lookup there can
    // answer with a different display from the one whose work area produced the rectangle.
    let first_run_display = if saved.is_none() && offset == 0.0 && layout.is_first_run_profile() {
        cx.active_window()
            .and_then(|owner| windowing::owner_display_id(Some(owner), cx))
            .and_then(|id| cx.find_display(id))
            .or_else(|| cx.primary_display())
            .filter(|_| !FIRST_RUN_WINDOW_PLACED.swap(true, std::sync::atomic::Ordering::Relaxed))
    } else {
        None
    };
    let win_bounds = match (saved, first_run_display.as_ref()) {
        (Some(g), _) => Bounds {
            origin: point(px(g.x as f32), px(g.y as f32)),
            size: size(px(g.w as f32), px(g.h as f32)),
        },
        (None, Some(display)) => first_group_bounds(display.visible_bounds()),
        (None, None) => Bounds {
            origin: point(px(80.0 + offset), px(80.0 + offset)),
            size: size(px(1280.0), px(720.0)),
        },
    };
    // A first-run placement already CHOSE a display and sized the window from that display's own
    // work area, so its identity is carried straight through rather than re-derived below: the
    // containment pass would be answering a question that has already been answered, and on macOS
    // it can answer it differently.
    //
    // Otherwise: prefer the saved display UUID, which is stable across launches. If it is absent or
    // unmatched, try saved-origin containment on every platform. This is reliable where origins use
    // global coordinates; on macOS, display-relative x/y makes the fallback ambiguous but it still
    // provides a best-effort match for legacy layouts. Without a display_id, GPUI restores using the
    // primary display's scale, shifting or shrinking windows on displays with different DPI.
    // MoonUI's GPUI uses the target scale only when display_id is set, matching the detached-window
    // round trip.
    let origin = win_bounds.origin;
    let saved_uuid = saved.and_then(|g| g.display_uuid.as_deref());
    let display_id = first_run_display.map(|d| d.id()).or_else(|| {
        saved_uuid
            .and_then(|u| {
                cx.displays()
                    .into_iter()
                    .find(|d| d.uuid().ok().is_some_and(|du| du.to_string() == u))
            })
            .or_else(|| {
                cx.displays()
                    .into_iter()
                    .find(|d| d.bounds().contains(&origin))
            })
            .map(|d| d.id())
    });
    let display_id = display_id.or_else(|| cx.primary_display().map(|display| display.id()));
    let win_bounds = group_window_bounds(win_bounds, display_id, cx);
    let window_bounds = windowing::window_bounds_for(
        saved.map(|g| g.maximized).unwrap_or(false)
            || (backend.read(cx).firetest.is_some() && crate::firetest::dense::selected()),
        saved.map(|g| g.fullscreen).unwrap_or(false),
        win_bounds,
    );
    // Load the configured group-window icon from embedded `assets/icons/<id>.png`.
    let icon_id = cfg.group(&group).icon;
    let mut opts = windowing::trading_window_options(
        "MoonTerminal",
        &group,
        icon_id,
        window_bounds,
        display_id,
        Some(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H))),
    );
    opts.window_background = WindowBackgroundAppearance::Opaque;
    // Clear with the theme's chart background. Otherwise scene-uncovered pixels use the renderer's
    // white default and flash during startup or resize and beneath the chart, where an own-pass
    // UnderScene layer cannot be covered by a later background.
    let cbg = cfg.chart_theme().bg;
    opts.window_clear_color = Some(gpui::rgb(
        ((cbg[0] as u32) << 16) | ((cbg[1] as u32) << 8) | cbg[2] as u32,
    ));
    // `open_window` constructs Shell before returning its handle. Record that narrow lifecycle
    // interval so a restored Auto core remains available during the first render.
    backend.update(cx, |bk, _| {
        bk.opening_group_windows.insert(group.clone());
    });
    let theme = cfg.chart_theme().clone();
    let b = backend.clone();
    let g = group.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "group-window");
    let opened = cx.open_window(opts, move |window, cx| {
        windowing::configure_dwm_window(window);
        windowing::configure_shell_clear_color(window, cx);
        windowing::set_group_window_icon(window, icon_id);
        // Ask before this window's close quits the terminal, when the user turned that on (#1170).
        crate::window::quit_confirm::install(window, b.clone(), cx);
        let view = cx.new(|cx| Shell::new(b, g, focus, epoch, theme, window, cx));
        cx.new(|cx| {
            windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::NoFill),
            )
        })
    });
    drop(open_span);
    if let Ok(handle) = opened {
        backend.update(cx, |bk, bcx| {
            bk.opening_group_windows.remove(&group);
            bk.group_windows.insert(group.clone(), handle);
            if publish_workspace_change {
                bk.publish_workspace_window_change(&[], bcx);
            }
        });
        // A group window owns the detached panel windows of its group: they are OS-owned children
        // and died with the previous one, while their `DetachedSpec`s survived and the restored
        // dock does NOT contain those panels. Reclaiming them here rather than at the call sites is
        // what keeps every route whole — startup, the Settings rebuild and reconcile, and the
        // Settings "show group" button, which is reached by no other restore path. The reopen is
        // deferred and skips panels that already have a window, so the routes that also restore
        // panels themselves cannot produce a duplicate.
        crate::window::detached::respawn_all(backend, cx);
    } else {
        backend.update(cx, |bk, _| {
            bk.opening_group_windows.remove(&group);
        });
    }
}
