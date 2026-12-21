//! A trade-time plot with a dedicated price gutter. Both share the same vertical transform.

use std::rc::Rc;

use gpui::*;
use moon_chart::axes::format_price;
use moon_ui::{MoonPalette, h_flex};

use super::history::Line;
use crate::design;

/// Four equally spaced prices from the high to the low, including yesterday's reference.
struct Scale {
    high: f64,
    step: f64,
}

impl Scale {
    /// Expand a flat or sub-tick range just enough to print distinct scale labels.
    fn new(line: &Line, tick: Option<f64>) -> Self {
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for price in line.samples.iter().map(|s| s.1).chain(line.day) {
            low = low.min(price);
            high = high.max(price);
        }
        let high = f64::from(high);
        let low = f64::from(low);
        let quantum = tick.unwrap_or_else(|| {
            10_f64.powi(-(moon_chart::axes::format_price_decimals(high, None) as i32))
        });
        let nice = f64::from(moon_chart::axes::nice_interval((high - low) as f32, 3.));
        let unit = if high > low {
            (nice / 5.).max(quantum)
        } else {
            quantum
        };
        let top = (high / unit).ceil();
        let bottom = (low / unit).floor();
        let step = ((top - bottom) / 3.).ceil().max(1.);
        let headroom = ((3. * step - (top - bottom)) / 2.).floor();
        Self {
            high: (top + headroom) * unit,
            step: step * unit,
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
    let labels: [String; 4] =
        std::array::from_fn(|i| format_price(scale.high - i as f64 * scale.step, tick));
    let width = labels
        .iter()
        .chain([&tag])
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
        if (at - y).abs() >= 0.32 {
            axis = axis.child(label(text, y).debug_selector(|| format!("btc-level-{i}")));
        }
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
                            let y = scale.y(day);
                            for x in (0..w as usize).step_by(6) {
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
