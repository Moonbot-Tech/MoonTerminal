//! Crop and header checks against the same CPU frame the GPU pass consumes.

use gpui::{AppContext as _, Bounds, GpuFrameInfo, point, px, size};
use moon_core::config::{ChartTabKind, UiThemeMode};
use std::time::Instant;

use super::{ShotRect, slot_capture_rect};
use crate::panels::ChartPanel;
use crate::test_support::fixtures;

/// At double common zoom a platform-only origin captures the neighbouring panel.
/// A draft changed after the frame must not recolour its burnt-in header either.
#[test]
fn shot_matches_the_last_frame_at_double_common_zoom() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::shot_matches_the_last_frame_at_double_common_zoom"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, cx| {
                b.config.ui_theme_mode = UiThemeMode::Light;
                b.config.ui_scale = 2.;
                crate::install_moon_theme_for_config(&b.config, cx);
            });
            let chart = cx.new(|cx| {
                ChartPanel::preview(
                    backend.clone(),
                    "UNIT_01",
                    &(1, "XALPHAUSDT".into()),
                    None,
                    ChartTabKind::Main,
                    cx,
                )
            });
            chart.update(cx, |panel, cx| {
                panel.set_scene_visible(true, cx);
                let zoom = moon_ui::MoonTheme::content_zoom(cx);
                let _ = panel.chart.prepare_frame_for_tests(GpuFrameInfo {
                    now: Instant::now(),
                    bounds: Bounds::new(point(px(13.), px(31.)), size(px(201.), px(97.))),
                    scale_factor: 1.5 * zoom,
                    content_zoom: zoom,
                    presentable: true,
                });
            });
            let (bounds, scale, size) = chart.read(cx).shot_geometry().expect("visible chart");
            assert_eq!(
                slot_capture_rect(bounds, scale, size),
                Some(ShotRect {
                    x: 39,
                    y: 93,
                    width: 603,
                    height: 291
                }),
                "the crop must start at the canvas origin in physical pixels"
            );
            backend.update(cx, |b, _| {
                let mut preview = b.config.clone();
                preview.ui_theme_mode = UiThemeMode::Obsidian;
                b.preview = Some(preview);
            });
            let b = backend.read(cx);
            let inputs = chart.read(cx).shot_inputs(b);
            assert_eq!(inputs.bg, b.config.theme.light.bg);
            assert_eq!(inputs.text, b.config.theme.light.axis_label);
        },
    );
}
