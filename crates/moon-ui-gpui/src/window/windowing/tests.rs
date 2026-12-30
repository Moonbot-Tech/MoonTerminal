//! Regression tests for native-window geometry and taskbar suppression lifetime.

use std::sync::{Arc, atomic::AtomicBool};

use gpui::{Bounds, WindowBounds, point, px, size};

use super::{TaskbarHideTask, bounds_for_persistence, window_bounds_for};

/// A pre-upgrade restore rectangle must not permanently cap the new native resize hint.
#[gpui::test]
fn group_window_restores_at_least_the_chart_minimum(cx: &mut gpui::TestAppContext) {
    use crate::design::window_look::Look;
    use crate::window::group_window::{
        GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W, group_window_bounds, minimum,
    };
    cx.update(|app| {
        let display = app.primary_display().expect("display");
        let work = display.visible_bounds();
        let small = Bounds {
            origin: work.origin,
            size: size(px(520.), px(340.)),
        };
        let normal = minimum(Look::default(), Some(work.size), app);
        let restored = group_window_bounds(small, Some(display.id()), normal, app);
        assert_eq!(restored.origin, work.origin);
        assert_eq!(
            restored.size,
            size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H))
        );
        assert_eq!(
            group_window_bounds(work, Some(display.id()), normal, app),
            work
        );
        assert_eq!(
            minimum(Look::new(None, Some(0.5)), Some(work.size), app),
            restored.size
        );
        let hint = minimum(Look::new(None, Some(2.)), Some(work.size), app);
        let doubled = group_window_bounds(small, Some(display.id()), hint, app);
        assert_eq!(
            doubled.size.width,
            (restored.size.width * 2.).min(work.size.width)
        );
        assert_eq!(
            doubled.size.height,
            (restored.size.height * 2.).min(work.size.height)
        );
        for (maximized, fullscreen) in [(false, false), (true, false), (false, true)] {
            let options = super::trading_window_options(
                "Example",
                "UNIT_01",
                0,
                window_bounds_for(maximized, fullscreen, doubled),
                Some(display.id()),
                Some(hint),
            );
            assert_eq!(options.window_min_size, Some(doubled.size));
            assert_eq!(options.window_min_size, Some(hint));
        }
    });
}

/// Growing with the application would make an untouched user's window larger after restart.
#[gpui::test]
fn preset_look_native_hint_ignores_common_zoom(cx: &mut gpui::TestAppContext) {
    use crate::design::window_look::Look;
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W, minimum};
    use moon_core::config::UiThemeMode;
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            moon_ui::MoonThemeConfig::moon_light().with_zoom(2.),
            app,
        );
        let base = size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H));
        let large = size(base.width * 3., base.height * 3.);
        for theme in [None, Some(UiThemeMode::Dark)] {
            let hint = minimum(Look::new(theme, None), Some(large), app);
            let bounds = Bounds {
                origin: point(px(0.), px(0.)),
                size: large,
            };
            let options = super::trading_window_options(
                "Example",
                "UNIT_01",
                0,
                WindowBounds::Windowed(bounds),
                None,
                Some(hint),
            );
            assert_eq!(options.window_min_size, Some(base));
        }
    });
}

/// A live hint has no restore rectangle to cap it. Exercise each work-area axis alone
/// and then both together, including the native options used when reopening the window.
#[gpui::test]
fn preset_look_native_hint_obeys_both_work_area_axes(cx: &mut gpui::TestAppContext) {
    use crate::design::window_look::Look;
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W, minimum};
    cx.update(|app| {
        let base = size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H));
        let own = Look::new(None, Some(2.));
        for (x, y) in [(1.4, 3.), (3., 1.3), (1.25, 1.5)] {
            let work = size(base.width * x, base.height * y);
            let hint = minimum(own, Some(work), app);
            let expected = size(
                (base.width * 2.).min(work.width),
                (base.height * 2.).min(work.height),
            );
            assert_eq!(hint, expected);
            let bounds = Bounds {
                origin: point(px(-300.), px(40.)),
                size: work,
            };
            let options = super::trading_window_options(
                "Example",
                "UNIT_01",
                0,
                WindowBounds::Windowed(bounds),
                None,
                Some(hint),
            );
            assert_eq!(options.window_min_size, Some(expected));
        }
    });
}

/// The same owner work area drives every kind, including its nonzero taskbar inset and
/// negative monitor origin. A saved rectangle on the other display bypasses all size limits.
#[test]
fn tool_windows_follow_the_owner_work_area_only_on_first_open() {
    use super::ToolWindow::*;
    use moon_core::config::layout::ScreenRect;

    let primary = ScreenRect {
        x: 0.0,
        y: 0.0,
        w: 3840.0,
        h: 2080.0,
    };
    let owner = ScreenRect {
        x: -1600.0,
        y: 40.0,
        w: 1600.0,
        h: 1120.0,
    };
    let saved = ScreenRect {
        x: 30.0,
        y: 54.0,
        w: 2700.0,
        h: 300.0,
    };
    for (tool, minimum, maximum) in [
        (Settings, (620.0, 420.0), (1680.0, 1120.0)),
        (Analytics, (860.0, 520.0), (2200.0, 1400.0)),
        (Strategies, (920.0, 560.0), (2200.0, 1400.0)),
        (ProfitMonitor, (310.0, 320.0), (1440.0, 1080.0)),
        (Screener, (990.0, 480.0), (2200.0, 1400.0)),
        (Assets, (900.0, 560.0), (1920.0, 1200.0)),
        (CoreExpert, (860.0, 480.0), (1920.0, 1200.0)),
        (Report, (900.0, 520.0), (2200.0, 1400.0)),
        (CoreCommands, (520.0, 400.0), (1200.0, 960.0)),
        (ConnectWizard { zoom: 1.0 }, (900.0, 780.0), (1200.0, 960.0)),
    ] {
        assert_eq!(
            tool.opening_rect(None, Some(owner), || Some(primary), minimum),
            ScreenRect {
                x: -1400.0,
                y: 180.0,
                w: 1200.0,
                h: 840.0,
            },
            "{tool:?}"
        );
        let capped = tool.opening_rect(None, None, || Some(primary), minimum);
        assert_eq!((capped.w, capped.h), maximum, "{tool:?}");
        assert_eq!(2.0 * capped.x + capped.w, primary.w, "{tool:?}");
        assert_eq!(2.0 * capped.y + capped.h, primary.h, "{tool:?}");

        let small = ScreenRect {
            w: minimum.0 + 80.0,
            h: minimum.1 + 60.0,
            ..owner
        };
        let fitted = tool.opening_rect(None, Some(small), || Some(primary), minimum);
        assert_eq!((fitted.w, fitted.h), minimum, "{tool:?}");
        assert_eq!((fitted.x, fitted.y), (-1560.0, 70.0), "{tool:?}");
        assert_eq!(
            tool.opening_rect(Some(saved), Some(owner), || Some(primary), minimum),
            saved
        );
    }
}

/// The native options must use the selected monitor and keep the restore rectangle and
/// maximized state even when the size is outside the first-open limits.
#[gpui::test]
fn settings_window_options_keep_saved_geometry_and_selected_display(cx: &mut gpui::TestAppContext) {
    use moon_core::config::layout::GeomRect;

    cx.update(|app| {
        let display = app.primary_display().expect("test display");
        let minimum = size(px(620.0), px(420.0));
        let options = |saved, app: &mut gpui::App| {
            super::ToolWindow::Settings.tool_window_options(
                "Settings",
                saved,
                minimum,
                None,
                Some(display.id()),
                app,
            )
        };
        let initial = options(None, app);
        assert_eq!(initial.display_id, Some(display.id()));
        let Some(WindowBounds::Windowed(bounds)) = initial.window_bounds else {
            panic!("first open must be windowed");
        };
        assert_eq!(bounds.center(), display.visible_bounds().center());
        assert_eq!(bounds.size, size(px(1440.0), px(810.0)));

        let saved = GeomRect {
            x: 20,
            y: 75,
            w: 1810,
            h: 396,
            maximized: true,
            fullscreen: false,
            display_uuid: None,
        };
        let restored = options(Some(saved), app);
        let Some(WindowBounds::Maximized(bounds)) = restored.window_bounds else {
            panic!("saved maximized state was lost");
        };
        assert_eq!(bounds.origin, point(px(20.0), px(75.0)));
        assert_eq!(bounds.size, size(px(1810.0), px(396.0)));
        assert_eq!(restored.window_min_size, Some(size(px(620.0), px(396.0))));
    });
}

/// Persisting the normal placement for an arranged window loses the snap zone on restart.
#[test]
fn snapped_window_saves_its_current_rectangle() {
    let normal = gpui::bounds(point(px(120.0), px(80.0)), size(px(1500.0), px(1100.0)));
    let snapped = gpui::bounds(point(px(0.0), px(0.0)), size(px(2076.0), px(1390.0)));
    assert_eq!(
        bounds_for_persistence(WindowBounds::Windowed(normal), Some(snapped)),
        (snapped, false, false),
    );
}

/// An ordinary window keeps its placement, including when no live rectangle is available.
#[test]
fn ordinary_window_keeps_its_placement() {
    let normal = gpui::bounds(point(px(-160.0), px(50.0)), size(px(900.0), px(700.0)));
    for current in [Some(normal), None] {
        assert_eq!(
            bounds_for_persistence(WindowBounds::Windowed(normal), current),
            (normal, false, false),
        );
    }
}

/// Substituting the live screen-sized bounds would lose the unmaximize/fullscreen exit geometry.
#[test]
fn expanded_windows_save_restore_geometry_and_flags() {
    let normal = gpui::bounds(point(px(100.0), px(60.0)), size(px(1000.0), px(700.0)));
    let expanded = gpui::bounds(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
    for (placement, maximized, fullscreen) in [
        (WindowBounds::Maximized(normal), true, false),
        (WindowBounds::Fullscreen(normal), false, true),
    ] {
        assert_eq!(
            bounds_for_persistence(placement, Some(expanded)),
            (normal, maximized, fullscreen),
        );
    }
}

/// Removing the minimum-size cap lets native validation regrow fitted windows past small displays.
#[test]
fn native_minimum_respects_fitted_window_rectangle() {
    for (width, height, expected) in [
        (800.0, 600.0, size(px(800.0), px(560.0))),
        (800.0, 400.0, size(px(800.0), px(400.0))),
        (1200.0, 800.0, size(px(900.0), px(560.0))),
    ] {
        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(width), px(height)),
        };
        for (maximized, fullscreen) in [(false, false), (true, false), (false, true)] {
            let options = super::app_window_options(
                "test",
                window_bounds_for(maximized, fullscreen, bounds),
                None,
                Some(size(px(900.0), px(560.0))),
                super::APP_ID.to_string(),
                None,
            );
            assert!(options.titlebar.unwrap().appears_transparent);
            assert_eq!(options.window_min_size, Some(expected));
        }
    }
}

/// `windowing.rs:TaskbarHideTask::drop` must cancel the exact background burst; removing the Drop
/// call makes this assertion fail and lets a released/replaced window keep issuing COM calls.
#[test]
fn dropping_taskbar_authority_cancels_its_worker() {
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let _task = TaskbarHideTask {
            cancelled: cancelled.clone(),
        };
    }
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
}

/// `windowing.rs:TaskbarHideTask::cancel` must be idempotent; replacing an activation burst calls
/// cancel before Drop and a non-idempotent transition could panic while the native window is live.
#[test]
fn taskbar_authority_can_be_cancelled_more_than_once() {
    let task = TaskbarHideTask {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    task.cancel();
    task.cancel();
    assert!(task.is_cancelled());
}

/// `windowing.rs:window_bounds_for` must test fullscreen before maximized; reversing that order
/// would reopen a macOS fullscreen window as an ordinary maximized window instead.
#[test]
fn window_bounds_for_preserves_every_saved_state_with_fullscreen_precedence() {
    let bounds = Bounds {
        origin: point(px(120.0), px(80.0)),
        size: size(px(1024.0), px(768.0)),
    };

    for (maximized, fullscreen, expected_state) in [
        (false, false, "windowed"),
        (true, false, "maximized"),
        (false, true, "fullscreen"),
        (true, true, "fullscreen"),
    ] {
        let (actual_state, actual_bounds) = match window_bounds_for(maximized, fullscreen, bounds) {
            WindowBounds::Windowed(actual_bounds) => ("windowed", actual_bounds),
            WindowBounds::Maximized(actual_bounds) => ("maximized", actual_bounds),
            WindowBounds::Fullscreen(actual_bounds) => ("fullscreen", actual_bounds),
        };
        assert_eq!(
            (actual_state, actual_bounds),
            (expected_state, bounds),
            "maximized={maximized}, fullscreen={fullscreen} must restore the independently specified state and rectangle"
        );
    }
}

/// Discarding saved state with an off-screen rectangle would reopen maximized tools as windowed.
#[test]
fn restored_window_fallback_keeps_native_state() {
    use moon_core::config::layout::{GeomRect, ScreenRect, first_run_window_rect};
    let work = ScreenRect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 800.0,
    };
    for (maximized, fullscreen, expected) in
        [(true, false, "maximized"), (false, true, "fullscreen")]
    {
        let saved = GeomRect {
            x: 5000,
            y: 5000,
            w: 2000,
            h: 1500,
            maximized,
            fullscreen,
            display_uuid: None,
        };
        let fitted = saved.restored_on(
            &[(0, 0, 1000, 800)],
            work,
            first_run_window_rect(work, 0.0, 0.0),
        );
        let bounds = Bounds {
            origin: point(px(fitted.x as f32), px(fitted.y as f32)),
            size: size(px(fitted.w as f32), px(fitted.h as f32)),
        };
        let (state, actual) = match super::restored_window_bounds(Some(saved), bounds) {
            WindowBounds::Windowed(b) => ("windowed", b),
            WindowBounds::Maximized(b) => ("maximized", b),
            WindowBounds::Fullscreen(b) => ("fullscreen", b),
        };
        assert_eq!(state, expected);
        assert_eq!(
            actual,
            Bounds {
                origin: point(px(125.0), px(100.0)),
                size: size(px(750.0), px(600.0))
            }
        );
    }
}
