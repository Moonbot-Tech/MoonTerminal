//! Position a complete amount or an explicit reason using the real available width. A gap in a daily
//! series breaks the stroke without removing the missing day's horizontal position.

use crate::design;
use gpui::*;
use std::{cell::Cell, rc::Rc};

/// Keep the unit secondary and on the same baseline. A long amount falls through to
/// the measured narrow renderer, which never truncates a digit or a sign.
fn headline(text: &str, width: f32, ink: u32, muted: u32, cx: &App) -> Option<Div> {
    let (value, unit, gap) = if let Some(value) = text.strip_suffix('%') {
        (value, "%", 2.)
    } else if let Some((value, unit)) = text.split_once(' ') {
        (value, unit, 5.)
    } else {
        (text, "", 0.)
    };
    let font = (width / 8.).clamp(13., 24.);
    let digits = design::ui_text_width_zoomed(cx, value, font, 600., true).ceil();
    let suffix = design::mono_caption_text_width(cx, unit, 500.).ceil();
    if digits + suffix + gap + 2. > width {
        return None;
    }
    let mut row = moon_ui::h_flex()
        .w_full()
        .h(px(29.))
        .flex_none()
        .debug_selector(|| "tile-value".into())
        .items_baseline()
        .whitespace_nowrap()
        .gap(px(gap))
        .font_family(design::mono())
        .child(
            div()
                .flex_none()
                .text_size(design::t_body_step_px(cx, font - design::BODY_TEXT))
                .line_height(px(29.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ink))
                .debug_selector(|| "tile-digits".into())
                .child(value.to_owned()),
        );
    if !unit.is_empty() {
        row = row.child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .line_height(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(muted))
                .debug_selector(|| "tile-unit".into())
                .child(unit.to_owned()),
        );
    }
    Some(row)
}

/// Prepaint knows the final content width. Share its decision with the detail line
/// in this same frame, including when a moving splitter changes the fit.
pub(super) fn amount_rows(
    text: String,
    money: bool,
    ink: u32,
    detail: String,
    muted: u32,
    headline_width: Option<f32>,
    cx: &App,
) -> (Div, Div) {
    let line_height = if headline_width.is_some() {
        px(29.)
    } else {
        design::t_title(cx) + px(4.)
    };
    let detail_height = design::t_caption(cx) + px(3.);
    let narrow = Rc::new(Cell::new(false));
    let flag = narrow.clone();
    let value = headline_width
        .and_then(|width| headline(&text, width, ink, muted, cx))
        .unwrap_or_else(|| {
            div()
                .h(line_height)
                .w_full()
                .flex_none()
                .debug_selector(|| "tile-value".into())
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let line = fitting_line(&text, money, ink, bounds.size, window, cx);
                            flag.set(line.is_none());
                            line
                        },
                        move |bounds, line, window, cx| {
                            let Some(line) = line else { return };
                            if let Err(error) = line.paint(
                                bounds.origin,
                                line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            ) {
                                log::debug!("tile value could not be painted: {error}");
                            }
                        },
                    )
                    .size_full(),
                )
        });
    let reason = div()
        .h(detail_height)
        .w_full()
        .flex_none()
        .overflow_hidden()
        .debug_selector(|| "tile-detail".into())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let line =
                        detail_line(&detail, narrow.get(), muted, bounds.size.width, window, cx);
                    if let Err(error) = line.paint(
                        bounds.origin,
                        detail_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    ) {
                        log::debug!("tile detail could not be painted: {error}");
                    }
                },
            )
            .size_full(),
        );
    (value, reason)
}

/// A width warning replaces scope text only while a measured amount cannot be shown.
pub(super) fn detail_line(
    detail: &str,
    narrow: bool,
    ink: u32,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> ShapedLine {
    let notice = rust_i18n::t!("editor.tile.narrow");
    let text = if narrow { notice.as_ref() } else { detail };
    let (text, _) = design::fit_text(text, width.as_f32().floor(), |s| {
        design::ui_caption_text_width(cx, s, 400.)
    });
    let run = TextRun {
        len: text.len(),
        font: font(design::ui_font()),
        color: rgb(ink).into(),
        ..TextRun::default()
    };
    window
        .text_system()
        .shape_line(text.into(), design::t_caption(cx), &[run], None)
}

/// Try the whole figure first. Only the currency suffix may be hidden, never a digit
/// or the sign. Missing data already carries its own dash and reason from the reader.
pub(super) fn fitting_line(
    text: &str,
    money: bool,
    ink: u32,
    available: Size<Pixels>,
    window: &Window,
    cx: &App,
) -> Option<ShapedLine> {
    let shape = |value: &str, size| {
        let run = TextRun {
            len: value.len(),
            font: Font {
                weight: FontWeight::SEMIBOLD,
                ..font(design::mono())
            },
            color: rgb(ink).into(),
            ..TextRun::default()
        };
        window
            .text_system()
            .shape_line(value.to_owned().into(), size, &[run], None)
    };
    let fit = |value: &str| {
        [
            design::t_title(cx),
            design::t_body(cx),
            design::t_caption(cx),
        ]
        .into_iter()
        .map(|size| shape(value, size))
        .find(|line| {
            line.width().ceil() <= available.width && line.ascent + line.descent <= available.height
        })
    };
    fit(text).or_else(|| {
        if money {
            fit(text.rsplit_once(' ')?.0)
        } else {
            None
        }
    })
}

/// Compute all series on one scale, including segments on opposite sides of a gap.
fn vertices(values: &[Option<f64>], bounds: Bounds<Pixels>) -> Vec<Option<Point<Pixels>>> {
    if values.len() < 2 || bounds.size.height < px(6.) || bounds.size.width < px(4.) {
        return Vec::new();
    }
    let (low, high) = values
        .iter()
        .flatten()
        .copied()
        .filter(|v| v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    let range = high - low;
    if !range.is_finite() {
        return Vec::new();
    }
    let width = bounds.size.width - px(2.);
    let height = bounds.size.height - px(4.);
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let v = value.filter(|v| v.is_finite())?;
            let fraction = if range == 0. {
                0.5
            } else {
                ((high - v) / range) as f32
            };
            Some(point(
                bounds.left() + px(1.) + width * (index as f32 / (values.len() - 1) as f32),
                bounds.top() + px(2.) + height * fraction,
            ))
        })
        .collect()
}

/// Two isolated days do not establish a continuous trend.
pub(super) fn sparkline(values: Vec<Option<f64>>, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let points = vertices(&values, bounds);
            let mut path = PathBuilder::stroke(px(1.5));
            let mut traced = false;
            for run in points.split(Option::is_none).filter(|run| run.len() >= 2) {
                let mut line = run.iter().flatten();
                if let Some(first) = line.next() {
                    path.move_to(*first);
                    for &next in line {
                        path.line_to(next);
                        traced = true;
                    }
                }
            }
            if traced && let Ok(path) = path.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests;
