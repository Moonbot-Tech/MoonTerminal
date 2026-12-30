//! Project the order pass's own primitives through the platform input path.

use std::time::Instant;

use gpui::{AppContext as _, Bounds, GpuFrameInfo, Modifiers, VisualTestContext, point, px, size};
use moon_core::{config::UiThemeMode, session::order_lines::LineKind};
use moon_ui::Root;

use super::super::{ChartPanel, OrderHitMode};
use crate::{design::window_look, test_support::fixtures};

/// Feed an unfilled entry, draw a frame with a non-zero origin and use the cross and
/// segment the renderer actually drew. Neither query sends a command to a core.
#[test]
fn workspace_look_places_the_order_and_cross_under_the_pointer() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_places_the_order_and_cross_under_the_pointer"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let mut order = fixtures::order_row(0, &[]);
                order.status = "BuySet".into();
                order.filled = false;
                order.fill_pct = 0.;
                order.sell_price = 0.;
                let epoch = order.create_time_ms;
                let group = "UNIT_01";
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Light;
                    b.config.ui_scale = 1.;
                    crate::install_moon_theme_for_config(&b.config, cx);
                    let mode = b.workspace_mode(group);
                    b.window_looks
                        .entry(group.into())
                        .or_default()
                        .modes
                        .insert(
                            mode,
                            window_look::Look::new(Some(UiThemeMode::Obsidian), Some(2.)),
                        );
                    let store = b.session.store_mut();
                    store.ensure(1);
                    store
                        .core_mut(1)
                        .expect("fixture core")
                        .order_lines
                        .update(&[order], 0);
                });
                let mut chart = None;
                let handle = app.open_window(size(px(1800.), px(1200.)), |window, cx| {
                    window_look::bind(&backend, group, window, cx);
                    let view = cx.new(|cx| {
                        ChartPanel::new_main(
                            backend.clone(),
                            Some(group.into()),
                            Some((1, "XALPHAUSDT".into())),
                            epoch,
                            Default::default(),
                            cx,
                        )
                    });
                    chart = Some(view.clone());
                    Root::new(view, window, cx)
                });
                let panel = chart.expect("chart");
                let mut visual = VisualTestContext::from_window(handle.into(), &app);
                visual.simulate_frame();
                visual.simulate_frame();
                let origin = point(px(31.), px(17.));
                let (cross, line, dpi) = visual.update(|window, cx| {
                    panel.update(cx, |p, cx| {
                        assert_eq!(window_look::common_zoom(cx), 1.);
                        assert_eq!(window.content_zoom(), 2.);
                        let dpi = window.scale_factor() / window.content_zoom();
                        p.set_scene_visible(true, cx);
                        p.orderbook_enabled = true;
                        let _ = p.chart.prepare_frame_for_tests(GpuFrameInfo {
                            now: Instant::now(),
                            bounds: Bounds::new(origin, size(px(800.), px(480.))),
                            scale_factor: window.scale_factor(),
                            content_zoom: window.content_zoom(),
                            presentable: true,
                        });
                        p.input.pane_rects = p.chart.pane_rects();
                        p.chart.with_container_mut(|layout| {
                            let view = &mut layout.pane_mut(0).expect("pane").view;
                            view.epoch_ms = epoch;
                            view.right_time_ms = epoch;
                            view.right_margin_frac = 0.6;
                            view.px_per_ms = 0.05;
                            view.render_center = 11.;
                            view.render_range = 8.;
                        });
                        p.chart
                            .sync_orders_if_visible(&backend.read(cx).session, true);
                        let (segments, markers) = p.chart.drawn_primitives();
                        let marker = markers
                            .iter()
                            .find(|m| {
                                m.shape == moon_chart::layers::MARKER_SHAPE_CROSS && m.price == 10.
                            })
                            .expect("painted entry cross");
                        let segment = segments
                            .iter()
                            .find(|s| s.p0 == 10. && s.p1 == 10.)
                            .expect("painted entry line");
                        // The fixed view spans prices 15 to 7, with the epoch 40% across.
                        // Project the GPU instances independently of the input mapping.
                        let plot = p.local_plot_rect(0).expect("visible plot");
                        let at = |time: f32, price: f32| {
                            point(
                                px(plot.x + 0.4 * plot.w + time * 0.05),
                                px(plot.y + (15. - price) * plot.h / 8.),
                            )
                        };
                        let cross = at(marker.t_rel, marker.price);
                        let line = at(segment.t0_rel, segment.p1) + point(px(80.), px(0.));
                        (cross, line, dpi)
                    })
                });
                let hits = [(line, false), (cross, true)].map(|(at, cross_only)| {
                    // Platform events carry monitor-logical coordinates. The slot origin is in
                    // content units but the order pass emits its distances in device pixels.
                    let position = origin.map(|p| p * 2.) + at.map(|p| p / dpi);
                    visual.simulate_mouse_move(position, None, Modifiers::none());
                    visual.update(|window, cx| {
                        panel.update(cx, |p, cx| {
                            let (local, within) =
                                p.chart_local(window.mouse_position()).expect("chart");
                            assert!(
                                within,
                                "platform {position:?}, local {local:?}, target {at:?}"
                            );
                            let mode = OrderHitMode::Drag { cross_only };
                            let hit = p.hit_order_line(local, mode, cx);
                            if hit.is_some() {
                                // Landing inside a broad hit band alone is not pixel accuracy.
                                assert!((local.0 - f32::from(at.x)).abs() < 0.001);
                                assert!((local.1 - f32::from(at.y)).abs() < 0.001);
                            }
                            assert!(
                                p.hit_order_line((local.0, local.1 + 20.), mode, cx)
                                    .is_none()
                            );
                            if !cross_only {
                                assert!(
                                    p.hit_order_line(
                                        local,
                                        OrderHitMode::Drag { cross_only: true },
                                        cx
                                    )
                                    .is_none()
                                );
                            }
                            hit.map(|h| (h.core, h.uid, h.kind, h.price, h.on_start_cross))
                        })
                    })
                });
                assert_eq!(
                    hits,
                    [
                        Some((1, 1, LineKind::Buy, 10., false)),
                        Some((1, 1, LineKind::Buy, 10., true)),
                    ],
                    "the painted line and its cross must both be reachable"
                );
                app.quit();
            })
        },
    );
}
