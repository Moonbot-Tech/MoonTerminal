//! A trade-time plot with a dedicated price gutter. Both share the same vertical transform.

use std::rc::Rc;

use gpui::*;
use moon_chart::axes::format_price;
use moon_ui::{MoonPalette, h_flex};

use super::history::Line;
use crate::design;

/// Four equally spaced prices from the high to the low, fitted to the visible tape.
struct Scale {
    tape: (f64, f64),
    high: f64,
    step: f64,
}

impl Scale {
    /// Expand a flat or sub-tick range just enough to print distinct scale labels.
    fn new(line: &Line, tick: Option<f64>) -> Self {
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for price in line.samples.iter().map(|s| s.1) {
            low = low.min(price);
            high = high.max(price);
        }
        let high = f64::from(high);
        let low = f64::from(low);
        let quantum = tick.unwrap_or_else(|| {
            10_f64.powi(-(moon_chart::axes::format_price_decimals(high, None) as i32))
        });
        // Leave symmetric space for a readable tag even at the tape's extrema.
        // Two ticks keep neighboring labels distinct when a midpoint lands on a rounding tie.
        let step = ((high - low) / 1.8 / quantum).ceil().max(2.) * quantum;
        Self {
            tape: (low, high),
            high: f64::midpoint(high, low) + 1.5 * step,
            step,
        }
    }

    /// Chart padding is not traded range. Pin even a close just beyond the tape.
    fn edge(&self, price: f32) -> Option<f32> {
        if f64::from(price) > self.tape.1 {
            Some(0.)
        } else if f64::from(price) < self.tape.0 {
            Some(1.)
        } else {
            None
        }
    }

    /// The line, day reference and last-price tag use one normalized height.
    fn y(&self, price: f32) -> f32 {
        ((self.high - f64::from(price)) / (3.0 * self.step)).clamp(0.0, 1.0) as f32
    }
}

/// Keep the text out of the plotting canvas at every width, including a six-digit BTC quote.
pub(super) fn chart(line: Rc<Line>, tick: Option<f64>, color: u32, cx: &App) -> Div {
    let p = MoonPalette::active(cx);
    let row = design::t_caption(cx);
    let root = h_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .overflow_hidden()
        .py(row * 0.5);
    let Some(&(_, last)) = line.samples.last() else {
        return root
            .justify_center()
            .font_family(design::mono())
            .text_color(rgb(p.text_muted))
            .child("—");
    };
    let scale = Scale::new(&line, tick);
    let tag = format_price(last, tick);
    let at = scale.y(last);
    let edge = line
        .day
        .and_then(|day| scale.edge(day).map(|pos| (pos, format_price(day, tick))));
    let labels: [String; 4] =
        std::array::from_fn(|i| format_price(scale.high - i as f64 * scale.step, tick));
    let width = labels
        .iter()
        .chain([&tag])
        .chain(edge.iter().map(|(_, text)| text))
        .map(|s| design::mono_caption_text_width(cx, s, 400.))
        .fold(0., f32::max)
        .ceil()
        + 10.;
    let label = |text: String, y: f32| {
        div()
            .absolute()
            .top(relative(y))
            .mt(-row * 0.5)
            .h(row)
            .line_height(row)
            .w_full()
            .text_center()
            .whitespace_nowrap()
            .child(text)
    };
    let mut axis = div()
        .debug_selector(|| "btc-axis".into())
        .relative()
        .flex_none()
        .w(px(width))
        .h_full()
        .text_size(row)
        .font_family(design::mono())
        .text_color(rgb(p.text_muted));
    for (i, text) in labels.into_iter().enumerate() {
        let y = i as f32 / 3.;
        // The tag takes priority where an axis number would sit under it.
        if (at - y).abs() >= 0.24 && edge.as_ref().is_none_or(|(pos, _)| *pos != y) {
            axis = axis.child(label(text, y).debug_selector(|| format!("btc-level-{i}")));
        }
    }
    if let Some((pos, value)) = edge {
        axis = axis.child(
            label(value, pos)
                .debug_selector(|| "btc-day".into())
                .text_color(rgb(p.text)),
        );
    }
    axis = axis.child(
        label(tag, at)
            .debug_selector(|| "btc-last".into())
            .bg(rgb(color))
            .rounded_sm()
            .text_color(rgb(p.ink_on(color))),
    );
    root.child(
        div()
            .debug_selector(|| "btc-plot".into())
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        if w < 2. || h < 2. {
                            return;
                        }
                        let point_at = |x: f32, y: f32| {
                            point(
                                bounds.origin.x + px(x),
                                bounds.origin.y + px(0.5 + y * (h - 1.)),
                            )
                        };
                        let mut grid = PathBuilder::stroke(px(1.));
                        for i in 0..4 {
                            let y = i as f32 / 3.;
                            grid.move_to(point_at(0., y));
                            grid.line_to(point_at(w, y));
                        }
                        if let Ok(path) = grid.build() {
                            window.paint_path(path, rgb(p.border));
                        }
                        if let Some(day) = line.day {
                            let mut dash = PathBuilder::stroke(px(1.));
                            let y = scale.edge(day).unwrap_or_else(|| scale.y(day));
                            let start = if scale.edge(day).is_some() {
                                (w - 24.).max(0.)
                            } else {
                                0.
                            };
                            for x in (start as usize..w as usize).step_by(6) {
                                dash.move_to(point_at(x as f32, y));
                                dash.line_to(point_at(x as f32 + 3., y));
                            }
                            if let Ok(path) = dash.build() {
                                window.paint_path(path, rgb(p.text_muted));
                            }
                        }
                        let start = line.samples[0].0;
                        let duration =
                            (line.samples[line.samples.len() - 1].0 - start).max(1) as f32;
                        let mut stroke = PathBuilder::stroke(px(1.));
                        for (i, &(time, price)) in line.samples.iter().enumerate() {
                            let point =
                                point_at((time - start) as f32 / duration * w, scale.y(price));
                            if i == 0 {
                                stroke.move_to(point);
                            } else {
                                stroke.line_to(point);
                            }
                        }
                        if line.samples.len() > 1
                            && let Ok(path) = stroke.build()
                        {
                            window.paint_path(path, rgb(color));
                        }
                    },
                )
                .size_full(),
            ),
    )
    .child(axis)
}

#[cfg(test)]
mod tests;
