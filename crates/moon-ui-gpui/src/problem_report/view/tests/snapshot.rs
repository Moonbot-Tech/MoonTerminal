//! Opt-in D3D readback of a single hidden fixture, with no terminal or account.
use super::{Report, STATES, fixture};
use gpui::{
    AppContext as _, Bounds, Context, Entity, GpuCanvasDrawContext, GpuCanvasDriver,
    GpuFrameDecision, GpuFrameInfo, IntoElement, ParentElement as _, Render, Styled as _, Window,
    WindowBounds, div, gpu_canvas, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::MoonTheme;
use rust_i18n::t;
use std::path::PathBuf;

/// The over-scene pass sees the same text and pictures as the user.
struct Readback;
impl GpuCanvasDriver for Readback {
    /// Request a complete frame before the readback.
    fn frame(&mut self, _: GpuFrameInfo) -> GpuFrameDecision {
        GpuFrameDecision::RequestPresent
    }
    /// Save the rendered target, never the desktop.
    fn draw(&mut self, ctx: &mut GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        let (device, context, target) = crate::chartdx::gpu::borrow_d3d(&ctx.gpu)
            .ok_or_else(|| anyhow::anyhow!("no D3D target"))?;
        crate::chartdx::gpu::debug_dump_rtv_once(&device, &context, &target);
        Ok(())
    }
}

/// Delay readback until fonts and controls have settled.
struct Host(Entity<Report>, bool);
impl Render for Host {
    /// Overlay the readback driver without consuming layout space.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().relative().size_full().child(self.0.clone()).children(
            self.1
                .then(|| gpu_canvas(Readback).over().absolute().inset_0().size_full()),
        )
    }
}

/// Run one exact case per process because the native event loop owns shutdown.
#[test]
#[ignore = "native hidden-window pixel fixture"]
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
        _ => panic!("theme"),
    };
    let output = PathBuf::from(std::env::var_os("MOON_CHART_DUMP_FRAME").expect("path"));
    assert!(!output.exists());
    let _locale = crate::test_locale::force(if name == "es" { "es" } else { "ru" });
    gpui_platform::application()
        .with_assets(crate::problem_report::TerminalAssets)
        .run(move |app| {
            moon_ui::init(app);
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, zoom),
                app,
            );
            let viewport = if zoom == 2. {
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
                window.resize(viewport);
                window.set_content_zoom(zoom, app);
                let report = app.new(|cx| fixture(name, window, cx));
                let host = app.new(|_| Host(report, false));
                let ready = host.clone();
                window.on_next_frame(move |window, _| {
                    window.refresh();
                    window.on_next_frame(move |window, app| {
                        ready.update(app, |h, cx| {
                            h.1 = true;
                            cx.notify();
                        });
                        window.refresh();
                        window.on_next_frame(|_, app| app.quit());
                    });
                });
                app.new(|cx| crate::window::windowing::frame(moon_ui::Root::new(host, window, cx)))
            })
            .expect("fixture window");
        });
}
