//! Opt-in Windows PNG export of just the synthetic view. No desktop or account data is read.
//!
//! Run the exact layout test in its own process with MOON_EXCHANGE_BOOKS_SNAPSHOT set to
//! light:112, light:220, light:420, light:Menu, light:Depth or dark:Many and MOON_CHART_DUMP_FRAME naming the output PNG. The Windows
//! platform owns process shutdown, so normal test runs never start its native event loop.

use gpui::{
    AppContext as _, Bounds, Context, Entity, GpuCanvasDrawContext, GpuCanvasDriver,
    GpuFrameDecision, GpuFrameInfo, IntoElement, ParentElement as _, Render, Styled as _, Window,
    WindowBounds, div, gpu_canvas, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::MoonTheme;
use rust_i18n::t;

use super::{CASES, Case, HEIGHT, Probe, TALL_HEIGHT, TWO_BOOKS};

/// The pinned Windows platform cannot render_to_image. Copy the completed GPUI target instead.
struct Readback;

impl GpuCanvasDriver for Readback {
    /// Ask for one presentation of the synthetic scene.
    fn frame(&mut self, _: GpuFrameInfo) -> GpuFrameDecision {
        GpuFrameDecision::RequestPresent
    }

    /// The over-scene pass runs after both the bars and the native text have been painted.
    fn draw(&mut self, ctx: &mut GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        let (device, context, target) = crate::chartdx::gpu::borrow_d3d(&ctx.gpu)
            .ok_or_else(|| anyhow::anyhow!("no D3D11 target for books capture"))?;
        crate::chartdx::gpu::debug_dump_rtv_once(&device, &context, &target);
        Ok(())
    }
}

/// A hidden host for the same view that the layout assertions measured.
struct Snapshot(Entity<super::Host>, bool);

impl Render for Snapshot {
    /// Keep the readback overlay entirely outside the measured panel.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().relative().size_full().child(self.0.clone()).children(
            self.1
                .then(|| gpu_canvas(Readback).over().absolute().inset_0().size_full()),
        )
    }
}

/// Render one explicitly requested state only after the normal layout assertions have passed.
pub(super) fn capture_if_requested() {
    let Ok(request) = std::env::var("MOON_EXCHANGE_BOOKS_SNAPSHOT") else {
        return;
    };
    assert!(
        std::env::args().any(|arg| arg == "--exact"),
        "use an isolated exact test process"
    );
    let (theme, name) = request.split_once(':').expect("theme:Case");
    let mode = match theme {
        "light" => UiThemeMode::Light,
        "dark" => UiThemeMode::Dark,
        _ => panic!("expected light or dark"),
    };
    let depth = name == "Depth";
    let menu = name == "Menu";
    let controls = if menu {
        Some(420.)
    } else {
        name.parse::<f32>().ok()
    };
    let case = CASES
        .into_iter()
        .chain([Case::Routed])
        .find(|case| {
            if controls.is_some() {
                *case == Case::Three
            } else if depth {
                *case == Case::Routed
            } else {
                format!("{case:?}") == name
            }
        })
        .expect("fixture name");
    let output = std::path::PathBuf::from(
        std::env::var_os("MOON_CHART_DUMP_FRAME").expect("output PNG path"),
    );
    assert!(!output.exists(), "choose a fresh snapshot path");
    let _locale = crate::test_locale::force("ru");
    gpui_platform::application()
        .with_assets(moon_ui::MoonAssets)
        .run(move |app| {
            moon_ui::init(app);
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            );
            let width = match case {
                Case::Many => 560.0,
                Case::Two => TWO_BOOKS,
                Case::Routed => TWO_BOOKS - 132.0,
                Case::OneCore
                | Case::SameMarket
                | Case::HiddenByMode
                | Case::NoneFit
                | Case::NoChart
                | Case::WaitingForChart => 420.0,
                _ => TWO_BOOKS + 132.0,
            };
            let width = controls.unwrap_or(width);
            let height = if case == Case::Routed {
                TALL_HEIGHT
            } else {
                HEIGHT + 20.
            };
            let viewport = size(px(width), px(height));
            let mut options = crate::window::windowing::detached_panel_window_options(
                t!("dock.tab.exchange_books").to_string(),
                WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: viewport,
                }),
                None,
                None,
            );
            options.show = false;
            options.focus = false;
            app.open_window(options, move |window, app| {
                // Hidden windows skip Win32's normal post-creation client-size correction.
                window.resize(viewport);
                let probe = app.new(|cx| {
                    if controls.is_some() {
                        Probe::with_controls(width - 2., false, mode, cx)
                    } else if depth {
                        let mut probe = Probe::routed(cx);
                        probe.selector = Some((
                            cx.new(|_| Some(moon_core::config::BookKind::Bars)),
                            mode,
                            width,
                        ));
                        probe
                    } else if case == Case::Routed {
                        Probe::routed(cx)
                    } else {
                        Probe::new(case)
                    }
                });
                let panel = app.new(|_| super::Host(probe.clone()));
                let host = app.new(|_| Snapshot(panel, false));
                let ready = host.clone();
                window.on_next_frame(move |window, app| {
                    if menu {
                        let gear = probe.read(app).controls.as_ref().expect("menu").0.clone();
                        gear.update(app, |gear, cx| gear.open(false, window, cx));
                    }
                    window.refresh();
                    window.on_next_frame(move |window, app| {
                        ready.update(app, |host, cx| {
                            host.1 = true;
                            cx.notify();
                        });
                        window.refresh();
                        window.on_next_frame(|_, app| app.quit());
                    });
                });
                host
            })
            .expect("open hidden books fixture");
        });
}
