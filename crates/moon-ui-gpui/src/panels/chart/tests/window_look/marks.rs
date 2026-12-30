//! News and warning colours are frozen into GPU instances outside any window update.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Instant;

use gpui::{Bounds, GpuFrameInfo};
use moon_chart::news_marks::{SHAPE_GEM, SHAPE_WARN};
use moon_core::config::UiThemeMode;
use moon_core::feed::{ConnStatus, CoreEndpoint, CoreSysStatus, FeedMsg, NewsItem, NewsSnapshot};
use moon_ui::MoonPalette;

use super::chart;
use crate::{Backend, design::window_look::Look, panels::ChartPanel, test_support::fixtures};

/// One tagged item and one live CPU warning on the chart's own synthetic server.
fn seed(b: &mut Backend) {
    let now = moon_core::util::now_unix_ms_i64();
    b.warn_store = None;
    b.layout.warn_axes.cpu = true;
    b.layout.warn_params.cpu.chart = true;
    b.layout.warn_params.cpu.hold = 1;
    b.layout.warn_params.cpu.sound = None;
    b.news_tag_settings.set_color("listing", Some("red"));
    let store = b.session.store_mut();
    store.ensure(1);
    let core = store.core_mut(1).expect("fixture core");
    core.endpoint = Some(CoreEndpoint {
        address: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
        port: 9000,
    });
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::News(NewsSnapshot {
        items: vec![NewsItem {
            id: "bulletin".into(),
            time_ms: now - 1_000,
            coins: vec!["XALPHA".into()],
            tags: vec!["listing".into()],
            en: "Listing".into(),
            is_original: true,
            ..Default::default()
        }],
        catalog: Vec::new(),
    }));
    core.apply(FeedMsg::SysStatus(CoreSysStatus {
        system_cpu_percent: Some(99),
        updated_ms: now,
        ..Default::default()
    }));
    b.tick_core_warnings(now, 1_000);
    assert_eq!(b.warn.open_episodes().len(), 1);
}

/// Read colours back from the pass shared by all three chart backends.
fn rgb(marker: &moon_chart::layers::MarkerInstance) -> u32 {
    marker.color[..3].iter().fold(0, |packed, channel| {
        (packed << 8) | (channel * 255.).round() as u32
    })
}

impl ChartPanel {
    /// Use the same live warning and tagged bulletin for the editor's borrowed chart.
    pub(crate) fn seed_test_marks(backend: &mut Backend) {
        seed(backend);
    }

    /// Headless GPUI has no presenting device. Give the real userdata pass a slot.
    pub(crate) fn prepare_test_marks(
        &mut self,
        window: &gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.set_scene_visible(true, cx);
        let _ = self.chart.prepare_frame_for_tests(GpuFrameInfo {
            now: Instant::now(),
            bounds: Bounds::new(Default::default(), window.viewport_size()),
            scale_factor: window.scale_factor(),
            content_zoom: window.content_zoom(),
            presentable: true,
        });
    }

    /// Check the published GPU instances, not the input palette or a redraw request.
    pub(crate) fn expect_test_marks(&self, palette: MoonPalette) {
        let (_, marks) = self.chart.drawn_primitives();
        let colors = |shape| {
            marks
                .iter()
                .filter(|m| m.shape == shape)
                .map(rgb)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (colors(SHAPE_GEM), colors(SHAPE_WARN)),
            (vec![palette.red], vec![palette.amber]),
            "the news gem and warning badge follow the same owner"
        );
    }
}

/// The observer and the warning read complete without a window. A palette-only change
/// must replace both colours even when neither feed moved.
#[test]
fn workspace_look_recolours_retained_news_and_warning_instances() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_recolours_retained_news_and_warning_instances"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let group = "UNIT_01";
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Light;
                    b.config.ui_scale = 1.;
                    crate::install_moon_theme_for_config(&b.config, cx);
                    seed(b);
                });
                let common = app.update(|cx| MoonPalette::active(cx));
                let (panel, mut visual) = chart(&mut app, &backend, group);
                visual.simulate_frame();
                visual.update(|window, cx| {
                    panel.update(cx, |p, cx| p.prepare_test_marks(window, cx));
                });
                for choice in [Some(UiThemeMode::Obsidian), None] {
                    backend.update(&mut app, |b, cx| {
                        let mode = b.workspace_mode(group);
                        b.window_looks
                            .entry(group.into())
                            .or_default()
                            .modes
                            .insert(mode, Look::new(choice, None));
                        cx.notify();
                    });
                    visual.run_until_parked();
                    visual.simulate_frame();
                    visual.run_until_parked();
                    visual.update(|_, cx| {
                        let palette = MoonPalette::active(cx);
                        assert_eq!(palette.is_light(), choice.is_none());
                        if choice.is_some() {
                            assert_ne!(palette.red, common.red);
                            assert_ne!(palette.amber, common.amber);
                        }
                        panel.read(cx).expect_test_marks(palette);
                    });
                }
                app.quit();
            })
        },
    );
}
