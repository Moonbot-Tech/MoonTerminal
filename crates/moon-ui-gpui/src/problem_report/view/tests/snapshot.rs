//! Read the synthetic report's own client pixels without capturing the desktop.
use super::{STATES, Shot, attachments, fixture, preview};
use crate::panels::chart::shot::win::own::capture_own_window;
use gpui::{AppContext as _, Bounds, WindowBounds, px, size};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, Root};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rust_i18n::t;
use std::{path::PathBuf, time::Duration};
use windows::Win32::{Foundation::HWND, Graphics::Dwm::DwmFlush, UI::WindowsAndMessaging::*};

/// Print the client on a worker so the UI remains free to service WM_PRINT.
fn save(handle: isize, output: PathBuf) -> anyhow::Result<()> {
    // SAFETY: this worker owns no graphics state and just waits for the compositor.
    unsafe { DwmFlush()? };
    let (_, dib) = capture_own_window(HWND(handle as *mut _))?;
    let image = image::RgbImage::from_raw(dib.width, dib.height, dib.to_rgb_top_down())
        .ok_or_else(|| anyhow::anyhow!("invalid synthetic client dimensions"))?;
    anyhow::ensure!(
        image.pixels().any(|pixel| pixel != image.get_pixel(0, 0)),
        "blank frame"
    );
    image.save(output)?;
    Ok(())
}

/// Run one exact case per process because the native event loop owns shutdown.
#[test]
#[ignore = "native nonactivating client fixture"]
fn capture() {
    let Ok(request) = std::env::var("MOON_REPORT_SNAPSHOT") else {
        return;
    };
    assert!(std::env::args().any(|a| a == "--exact"));
    let (request, zoom) = request
        .strip_suffix("@2")
        .map_or((request.as_str(), 1.), |r| (r, 2.));
    let (theme, name) = request.split_once(':').expect("theme:state");
    let name = *STATES.iter().find(|&&s| s == name).expect("state");
    let mode = match theme {
        "light" => UiThemeMode::Light,
        "dark" => UiThemeMode::Dark,
        "graphite" => UiThemeMode::Graphite,
        "obsidian" => UiThemeMode::Obsidian,
        _ => panic!("theme"),
    };
    let output = PathBuf::from(std::env::var_os("MOON_CHART_DUMP_FRAME").expect("path"));
    assert!(!output.exists());
    let _locale = crate::test_locale::force(if name == "es" || (name == "refused" && zoom == 2.) {
        "es"
    } else {
        "ru"
    });
    gpui_platform::application()
        .with_assets(crate::problem_report::TerminalAssets)
        .run(move |app| {
            moon_ui::init(app);
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, zoom),
                app,
            );
            let viewport = if matches!(name, "team" | "picture") {
                size(px(1094.), px(606.))
            } else if zoom == 2. {
                size(px(1094.), px(544.))
            } else {
                size(px(620.), px(if name == "min" { 568. } else { 700. }))
            };
            let mut opts = crate::window::windowing::tool_window_options(
                t!("problem_report.title").to_string(),
                WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: viewport,
                }),
                None,
                None,
            );
            opts.show = false;
            opts.focus = false;
            app.open_window(opts, move |window, app| {
                window.set_content_zoom(zoom, app);
                let report = app.new(|cx| {
                    let mut report = fixture(name, window, cx);
                    if name == "team" {
                        // Snapshot the indexed preview with one pending source, without
                        // racing the first asynchronous text measurement.
                        let state = report.session.borrow();
                        let text = state.draft.preview.as_ref().unwrap().text.clone();
                        report.lines = Some(preview::Lines::new(
                            text,
                            cx.text_system().clone(),
                            preview::Layout::new(1094., cx),
                        ));
                    }
                    report
                });
                let viewport = if !matches!(name, "team" | "picture" | "min") && zoom == 1. {
                    let editor = report.read(app);
                    let height = super::super::opening_height(
                        &editor.session.borrow(),
                        620.,
                        editor.platform,
                        app,
                    );
                    size(px(620.), px(height))
                } else {
                    viewport
                };
                window.resize(viewport);
                let content = if name == "picture" {
                    let session = report.read(app).session.clone();
                    attachments::tests::snapshot_viewer(session, Shot(0), app)
                } else {
                    report.into()
                };
                let RawWindowHandle::Win32(client) =
                    HasWindowHandle::window_handle(window).unwrap().as_raw()
                else {
                    panic!("expected Win32 window")
                };
                let handle = client.hwnd.get();
                let hwnd = HWND(handle as *mut _);
                // SAFETY: this test owns the new client. Keep it inactive below other windows.
                unsafe {
                    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
                    SetWindowPos(
                        hwnd,
                        Some(HWND_BOTTOM),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                    )
                    .expect("present fixture");
                }
                app.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let result = cx
                        .background_spawn(async move { save(handle, output) })
                        .await;
                    if let Err(error) = result {
                        eprintln!("report capture failed: {error:#}");
                        std::process::exit(1);
                    }
                    eprintln!("captured {name}");
                    cx.update(|app| app.quit());
                })
                .detach();
                app.new(|cx| crate::window::windowing::frame(Root::new(content, window, cx)))
            })
            .expect("fixture window");
        });
}
