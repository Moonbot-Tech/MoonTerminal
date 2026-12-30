//! Native synthetic clients, using the same inventory, stamp checks and PNG writer as a report.

use super::*;
use crate::{
    analytics::{leak_fixture as analytics, profit_monitor::leak_fixture as monitor},
    problem_report::{TerminalAssets, covers},
    screener::leak_fixture as screener,
    strategies::{StrategiesView, leak_fixture::Scene},
    window::windowing,
};
use gpui::{AnyView, AppContext as _, Bounds, Entity, Window, WindowBounds, px, size};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, Root};
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;

/// Compare the title ink under the old stamp with an ordinary draw of the same client.
/// Only the finished report is written. The unarmed body never leaves this worker.
fn title(native: isize, scale: f32) -> image::RgbImage {
    let (_, client) =
        crate::panels::chart::shot::win::own::capture_own_window(HWND(native as *mut _))
            .expect("unarmed client");
    image::RgbImage::from_fn((178. * scale) as u32, (28. * scale) as u32, |x, y| {
        image::Rgb(client.pixel(x, y).expect("title pixel"))
    })
}

/// Mount the same registered content as the paired glyph tests.
fn tool(name: &str, window: &mut Window, cx: &mut App) -> (AnyView, Entity<crate::Backend>) {
    if name == "main" {
        let (shell, backend) = covers::leak_tests::shell::fixture('A', window, cx);
        return (shell.into(), backend);
    }
    if name == "strategies" {
        let (view, backend) = StrategiesView::report_fixture(Scene::Full, 'A', window, cx);
        return (view.into(), backend);
    }
    let backend = fixtures::backend_with_cores(1, cx);
    let view = match name {
        "screener" => screener::window(screener::Scene::Single, 'A', backend.clone(), window, cx),
        "monitor" => monitor::window(monitor::Scene::Core, 'A', backend.clone(), window, cx),
        "analytics" => analytics::window(backend.clone(), "summary", 'A', window, cx),
        "calendar" => analytics::window(backend.clone(), "month", 'A', window, cx),
        "day" | "year" => analytics::window(backend.clone(), name, 'A', window, cx),
        "tuner" => analytics::window(backend.clone(), "filter", 'A', window, cx),
        _ => panic!("unknown client"),
    };
    (view, backend)
}

/// Select one client per process. Write only the finished, covered PNG to a fresh path.
#[test]
#[ignore = "native nonactivating tool-window capture"]
fn covered_tool() {
    let Ok(request) = std::env::var("MOON_REPORT_SNAPSHOT") else {
        return;
    };
    assert!(std::env::args().any(|a| a == "--exact"));
    let (theme, name) = request.split_once(':').expect("theme:tool");
    let mode = match theme {
        "light" => UiThemeMode::Light,
        "dark" => UiThemeMode::Dark,
        _ => panic!("theme"),
    };
    let name = name.to_owned();
    let output = PathBuf::from(std::env::var_os("MOON_CHART_DUMP_FRAME").expect("output path"));
    assert!(!output.exists());
    let root = std::env::var_os("MOON_TEST_DATA_ROOT").expect("isolated data directory");
    assert!(paths::set_data_dir_override(root.into()));
    let _locale = crate::test_locale::force("ru");
    gpui_platform::application()
        .with_assets(TerminalAssets)
        .run(move |app| {
            moon_ui::init(app);
            covers::observe_layers(app);
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.),
                app,
            );
            let display = app.primary_display().expect("display");
            let bounds = Bounds::new(display.bounds().origin, size(px(500.), px(300.)));
            let mut opts = windowing::tool_window_options(
                name.clone(),
                WindowBounds::Windowed(bounds),
                None,
                None,
            );
            opts.show = false;
            opts.focus = false;
            opts.display_id = Some(display.id());
            let mut owner = None;
            let handle = app
                .open_window(opts, |window, cx| {
                    let (w, h) = match name.as_str() {
                        "monitor" => (780, 500),
                        "analytics" | "calendar" | "day" | "year" | "tuner" => (1480, 960),
                        "main" => (1700, 960),
                        "strategies" => (1580, 900),
                        _ => (1340, 640),
                    };
                    four::show(window, w, h);
                    window.bounds_changed(cx);
                    let (content, backend) = tool(&name, window, cx);
                    backend.update(cx, |b, _| b.config.ui_theme_mode = mode);
                    owner = Some(backend);
                    cx.new(|cx| windowing::frame(Root::new(content, window, cx).bordered(false)))
                })
                .expect("tool client");
            let backend = owner.expect("registered owner");
            let ui = ui::Ui::new(backend.clone(), Default::default(), app);
            app.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let (native, scale) = cx.update(|app| {
                    handle
                        .update(app, |_, window, _| {
                            (
                                four::native_handle(window).expect("tool handle"),
                                window.scale_factor(),
                            )
                        })
                        .expect("tool window")
                });
                let ordinary = cx
                    .background_spawn(async move { title(native, scale) })
                    .await;
                let start = Instant::now();
                let windows = cx.update(|app| ui::inventory(&backend, Some(handle.into()), app).0);
                assert_eq!(windows.len(), 1);
                cx.background_spawn(async move {
                    let shots = shots::capture_all(
                        &ui,
                        windows,
                        start,
                        moon_core::util::now_unix_ms_i64(),
                        || {},
                    );
                    let shot = &shots[0];
                    let Some(body) = &shot.body else {
                        eprintln!("{name} refused: {:?}", shot.offer.picture.as_ref().err());
                        std::process::exit(1);
                    };
                    let png = body.caption(None).expect("caption").png;
                    let report = image::load_from_memory(&png)
                        .expect("decode PNG")
                        .into_rgb8();
                    let top = (8. * scale) as u32;
                    let differs = ordinary
                        .enumerate_pixels()
                        .filter(|(x, y, pixel)| *y >= top && **pixel != *report.get_pixel(*x, *y))
                        .count();
                    assert_eq!(differs, 0, "title ink changed on capture");
                    eprintln!("matched unarmed title at scale {scale}");
                    std::fs::write(output, &png).expect("save covered picture");
                    eprintln!("captured {name} {} bytes", png.len());
                })
                .await;
                cx.update(|app| app.quit());
            })
            .detach();
        });
}
