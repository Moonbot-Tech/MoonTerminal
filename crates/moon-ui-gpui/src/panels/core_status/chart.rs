//! Detached-window (and Auto-tab) CPU / memory time chart for ONE subject.
//!
//! Built only when the panel is a full window or an Auto dock tab (`CoreStatusView::chart_visible`);
//! a Classic dock tab never builds it, so that tab pays no canvas cost.
//! The subject — the selected server's machine aggregate, or, once a core is clicked in the expanded
//! server list, that single core's process — contributes two filled-and-stroked series on a fixed
//! 0..100 % Y axis: CPU and memory. Individual cores are NOT overlaid on the server aggregate; the
//! user picks a core to see it on its own. The X axis is the FULL selected window (5 min or 1 hour)
//! and is always drawn at full width — data grows in from the right instead of stretching. Left: %
//! scale. Right: current values. Records continuously, unlike the snapshot table.

use std::collections::VecDeque;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::{ChartWindow, CoreStatusView};
use crate::design;

/// Plot height in design units (the drawing area between legend and X labels).
const PLOT_H: f32 = 110.0;
/// Left gutter for the percent scale.
const AXIS_W: f32 = 26.0;
/// Space between the last sample and its current value.
const VALUE_GAP: f32 = 4.0;
/// Horizontal grid lines on the percent axis.
const GRID: [u8; 5] = [0, 25, 50, 75, 100];
/// Vertical grid divisions across the whole window (same count for 5 min and 1 hour, so 5 min → a
/// line every 10 s, 1 hour → every 2 min).
const GRID_DIVISIONS: usize = 30;
/// A HH:MM:SS time label is placed at every Nth vertical division.
const LABEL_EVERY: usize = 6;
/// Stroke width of the two prominent series.
const SERVER_STROKE: f32 = 1.5;

/// Map a ring to `(x fraction, value)` points for one metric, anchoring the newest sample to the
/// right edge so shorter rings grow in from the right and stay time-aligned with longer ones.
///
/// Args:
///     points: History samples, oldest first (a `(cpu, mem)` pair or a scalar ping `u16`).
///     span: Number of seconds the window covers.
///     pick: Selector turning one sample into the plotted value.
///
/// Returns:
///     Up to `span` points with x in `0.0..=1.0`.
fn to_series<T>(points: &VecDeque<T>, span: usize, pick: impl Fn(&T) -> f32) -> Vec<(f32, f32)> {
    let len = points.len();
    let show = len.min(span);
    let start = len - show;
    let denom = span.saturating_sub(1).max(1) as f32;
    (0..show)
        .map(|j| {
            let x = 1.0 - ((show - 1 - j) as f32) / denom;
            (x, pick(&points[start + j]))
        })
        .collect()
}

/// Render one subject's CPU/memory history — the server aggregate OR a single selected core — as a
/// chart with axes and window buttons. No per-core overlays: exactly one CPU/memory pair is drawn.
///
/// Args:
///     server_points: `(cpu %, memory %)` samples for the subject, oldest first.
///     ping_points: Client↔core round-trip samples (the machine's), oldest first.
///     exch_points: Core→exchange order-latency samples (the machine's), oldest first.
///     title: Subject display name (server or core) shown in the legend.
///     window: Selected time span (5 min or 1 hour).
///     now_sec: Current Unix second for the X-axis labels.
///     view: Panel handle for the window-switch buttons.
///     p: Active Moon palette.
///     cx: Application context for themed text and plot geometry.
///
/// Returns:
///     A fixed-height chart block for the bottom of the detached window.
#[allow(clippy::too_many_arguments)]
pub(super) fn server_chart(
    server_points: &VecDeque<(u8, u8)>,
    ping_points: &VecDeque<u16>,
    exch_points: &VecDeque<u16>,
    title: super::frame_cache::ChartTitle,
    window: ChartWindow,
    now_sec: i64,
    view: WeakEntity<CoreStatusView>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let cpu_line = design::moon(p.blue);
    let cpu_fill = design::moon_alpha(p.blue, 0.14);
    let mem_line = design::moon(p.green);
    let mem_fill = design::moon_alpha(p.green, 0.14);
    let ping_line = design::moon(p.accent);
    let exch_line = design::moon(p.orange);
    let grid = design::moon_alpha(p.text_muted, 0.16);

    let span = window.secs();
    let cpu = to_series(server_points, span, |s| s.0 as f32);
    let mem = to_series(server_points, span, |s| s.1 as f32);
    let cur_cpu = server_points.back().map(|(cpu, _)| *cpu);
    let cur_mem = server_points.back().map(|(_, mem)| *mem);

    // Each ping rides its own auto-scaled ms axis (round-trip is not a percentage), mapped into the
    // 0..100 plot height via the shared ping-axis scale (tidy 50 ms step + headroom).
    let ms_scale = |ring: &VecDeque<u16>| {
        crate::panels::common::ms_axis_scale(ring.iter().copied().max().unwrap_or(0))
    };
    let cur_ping = ping_points.back().copied();
    let ping_scale = ms_scale(ping_points);
    let ping = to_series(ping_points, span, |ms| *ms as f32 / ping_scale * 100.0);
    let cur_exch = exch_points.back().copied();
    let exch_scale = ms_scale(exch_points);
    let exch = to_series(exch_points, span, |ms| *ms as f32 / exch_scale * 100.0);

    let plot = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w < 4.0 || h < 4.0 {
                return;
            }
            let y = |value: f32| bounds.origin.y + px((100.0 - value) / 100.0 * (h - 2.0) + 1.0);
            for line in GRID {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        gpui::point(bounds.origin.x, y(f32::from(line))),
                        gpui::size(px(w), px(1.0)),
                    ),
                    grid,
                ));
            }
            // Vertical time grid: a fixed number of divisions regardless of the window span.
            for k in 1..GRID_DIVISIONS {
                let vx = bounds.origin.x + px(k as f32 / GRID_DIVISIONS as f32 * w);
                window.paint_quad(gpui::fill(
                    Bounds::new(gpui::point(vx, bounds.origin.y), gpui::size(px(1.0), px(h))),
                    grid,
                ));
            }
            // The subject's memory pair below, its CPU pair on top.
            paint_series(
                window,
                bounds.origin,
                w,
                h,
                &mem,
                Some(mem_fill),
                mem_line,
                SERVER_STROKE,
            );
            paint_series(
                window,
                bounds.origin,
                w,
                h,
                &cpu,
                Some(cpu_fill),
                cpu_line,
                SERVER_STROKE,
            );
            // Both pings on top, unfilled (each its own ms scale), so their trend reads over the %.
            paint_series(
                window,
                bounds.origin,
                w,
                h,
                &exch,
                None,
                exch_line,
                SERVER_STROKE,
            );
            paint_series(
                window,
                bounds.origin,
                w,
                h,
                &ping,
                None,
                ping_line,
                SERVER_STROKE,
            );
        },
    )
    .size_full();

    let percent = |value: u8| (f32::from(value), format!("{value}%"));
    let latency = |ms: u16, scale: f32| {
        (
            f32::from(ms) / scale * 100.0,
            format!("{} {}", ms, t!("core_status.ms")),
        )
    };
    let mut labels: Vec<_> = [
        (cur_cpu.map(percent), cpu_line, "cpu"),
        (cur_mem.map(percent), mem_line, "mem"),
        (
            cur_ping.map(|ms| latency(ms, ping_scale)),
            ping_line,
            "ping",
        ),
        (
            cur_exch.map(|ms| latency(ms, exch_scale)),
            exch_line,
            "exch",
        ),
    ]
    .into_iter()
    .filter_map(|(value, color, id)| {
        let (pct, text) = value?;
        Some((pct, text, color, id))
    })
    .collect();
    labels.sort_by(|a, b| b.0.total_cmp(&a.0));
    let value_width = labels
        .iter()
        .map(|(_, text, _, _)| {
            design::mono_caption_text_width(cx, text, FontWeight::NORMAL.0).ceil()
        })
        .fold(0.0_f32, f32::max);
    let gutter = px(value_width) + design::ui_px(cx, VALUE_GAP);
    let height = design::ui_px(cx, PLOT_H);
    let line = design::t_caption(cx).ceil() + design::ui_px(cx, 3.0);
    let mut next = px(0.0);
    let mut remaining = labels.len();
    // Bound each label by the preceding one and leave room below for every later label.
    let values = labels.into_iter().map(|(pct, text, color, id)| {
        let ideal = height * (1.0 - pct / 100.0) - line / 2.0;
        let top = ideal.max(next).min(height - line * remaining);
        remaining -= 1;
        next = top + line;
        div()
            .debug_selector(move || format!("cs-value-{id}"))
            .absolute()
            .right_0()
            .top(top)
            .w(px(value_width))
            .h(line)
            .line_height(line)
            .whitespace_nowrap()
            .font_family(design::mono())
            .text_size(design::t_caption(cx))
            .text_color(color)
            .child(text)
    });

    // Plot area: canvas inset by the axis gutters, with overlay labels aligned to the same Y map.
    let plot_area = div()
        .relative()
        .w_full()
        .h(height)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(design::ui_px(cx, AXIS_W))
                .right(gutter)
                .child(plot),
        )
        .children(GRID.iter().rev().map(|&v| axis_label(v, p, cx)))
        .children(values);

    v_flex()
        .flex_none()
        .w_full()
        .px_2()
        .py_1()
        .gap_1()
        .text_size(design::t_caption(cx))
        .child(legend_row(
            title, window, &view, cpu_line, mem_line, ping_line, exch_line, p,
        ))
        .child(plot_area)
        .child(x_axis_row(now_sec, window, gutter, p, cx))
        .into_any_element()
}

/// Paint one series (x-fraction points) as an optional bottom-filled area plus a stroked line on a
/// 0..100 % Y.
pub(super) fn paint_series(
    window: &mut Window,
    origin: Point<Pixels>,
    w: f32,
    h: f32,
    series: &[(f32, f32)],
    fill_col: Option<Hsla>,
    line_col: Hsla,
    width: f32,
) {
    if series.len() < 2 {
        return;
    }
    let x = |frac: f32| origin.x + px(frac * w);
    let y = |value: f32| origin.y + px((100.0 - value) / 100.0 * (h - 2.0) + 1.0);

    if let Some(fill_col) = fill_col {
        let y0 = y(0.0);
        let mut fill = PathBuilder::fill();
        fill.move_to(gpui::point(x(series[0].0), y0));
        for &(frac, value) in series {
            fill.line_to(gpui::point(x(frac), y(value)));
        }
        fill.line_to(gpui::point(x(series[series.len() - 1].0), y0));
        if let Ok(path) = fill.build() {
            window.paint_path(path, fill_col);
        }
    }

    let mut line = PathBuilder::stroke(px(width));
    for (k, &(frac, value)) in series.iter().enumerate() {
        let pt = gpui::point(x(frac), y(value));
        if k == 0 {
            line.move_to(pt);
        } else {
            line.line_to(pt);
        }
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, line_col);
    }
}

/// One left-gutter percent label aligned to its grid line.
fn axis_label(value: u8, p: MoonPalette, cx: &App) -> impl IntoElement {
    let top = (100.0 - f32::from(value)) / 100.0 * PLOT_H;
    div()
        .absolute()
        .left_0()
        .top(design::ui_px(cx, top - 6.0))
        .w(design::ui_px(cx, AXIS_W - 4.0))
        .flex()
        .justify_end()
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .child(value.to_string())
}

/// The legend keeps its subject's cover kind through the final truncation.
#[allow(clippy::too_many_arguments)]
fn legend_row(
    title: super::frame_cache::ChartTitle,
    window: ChartWindow,
    view: &WeakEntity<CoreStatusView>,
    cpu_line: Hsla,
    mem_line: Hsla,
    ping_line: Hsla,
    exch_line: Hsla,
    p: MoonPalette,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(p.text_soft))
                .child(crate::problem_report::covers::covered(
                    title.cover,
                    title.text,
                )),
        )
        .child(window_button(ChartWindow::Min5, window, view, p))
        .child(window_button(ChartWindow::Hour1, window, view, p))
        .child(legend_chip(
            t!("core_status.chart_cpu").to_string(),
            cpu_line,
            p,
        ))
        .child(legend_chip(
            t!("core_status.chart_mem").to_string(),
            mem_line,
            p,
        ))
        .child(legend_chip(
            t!("core_status.chart_ping").to_string(),
            ping_line,
            p,
        ))
        .child(legend_chip(
            t!("core_status.chart_exch").to_string(),
            exch_line,
            p,
        ))
}

/// One window-selector pill; the active window is accent-tinted.
fn window_button(
    which: ChartWindow,
    current: ChartWindow,
    view: &WeakEntity<CoreStatusView>,
    p: MoonPalette,
) -> impl IntoElement {
    let active = which == current;
    let view = view.clone();
    div()
        .id(SharedString::from(match which {
            ChartWindow::Min5 => "cs-chart-5m",
            ChartWindow::Hour1 => "cs-chart-1h",
        }))
        .px_1p5()
        .rounded(px(4.0))
        .cursor_pointer()
        .when(active, |el| el.bg(design::moon_alpha(p.accent, 0.16)))
        .text_color(rgb(if active { p.accent } else { p.text_soft }))
        .child(t!(which.label_key()).to_string())
        .on_click(move |_, _, app| {
            if let Some(view) = view.upgrade() {
                view.update(app, |this, cx| this.set_chart_window(which, cx));
            }
        })
}

/// One legend entry: a colored dot and its label.
fn legend_chip(label: String, color: Hsla, p: MoonPalette) -> impl IntoElement {
    h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(color))
        .child(div().text_color(rgb(p.text_muted)).child(label))
}

/// X-axis time labels in the selected display zone, placed under the vertical grid divisions.
fn x_axis_row(
    now_sec: i64,
    window: ChartWindow,
    gutter: Pixels,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let span = window.secs() as i64;
    // Reserve the gutters so labels line up with the plot, then place them by fraction inside.
    h_flex()
        .w_full()
        .pl(design::ui_px(cx, AXIS_W))
        .pr(gutter)
        .child(
            div()
                .relative()
                .w_full()
                .h(design::ui_px(cx, 14.0))
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .children((0..=GRID_DIVISIONS).step_by(LABEL_EVERY).map(|k| {
                    let frac = k as f32 / GRID_DIVISIONS as f32;
                    // Right edge (frac 1) is "now"; the left edge is one window back.
                    let secs_ago = ((1.0 - frac) * span as f32).round() as i64;
                    // Nudge end labels inward so neither hangs past the plot. The nudge
                    // compensates the label's own width, which follows the UI zoom, so it
                    // scales with it.
                    let shift = if k == 0 {
                        px(0.0)
                    } else if k == GRID_DIVISIONS {
                        design::ui_px(cx, -48.0)
                    } else {
                        design::ui_px(cx, -24.0)
                    };
                    div()
                        .absolute()
                        .left(relative(frac))
                        .ml(shift)
                        .whitespace_nowrap()
                        .child(hms(now_sec - secs_ago))
                })),
        )
}

/// Format a Unix second as `HH:MM:SS` in the selected display zone.
///
/// Args:
///     unix_sec: Absolute UTC Unix timestamp.
///
/// Returns:
///     Selected-zone wall-clock time, or an empty string outside jiff's range.
fn hms(unix_sec: i64) -> String {
    moon_core::util::display_time::at(unix_sec, &crate::chartdx::axes::display_zone())
        .map(|value| value.strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}
