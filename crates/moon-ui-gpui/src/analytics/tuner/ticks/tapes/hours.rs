//! The strip right under the list: when the period made money and when it lost it, the strategies as
//! they stand beside V1, every counted coin together whichever one is chosen.
//!
//! It shows the very trades the figures' card adds up ([`Column::closes`]), so its columns come to the
//! card's profit, follow a count under way and go pale with it. A trade stands where it closed; one
//! left open at the end of its tape has no result, and is not here as it is not in that profit.
//!
//! The time runs as on the scrubber under the chart, from the same left edge to the same right one.
//! Over "all time" the two begin apart: this one with the first tape there is, that one with the
//! first of its coin. Beside the large chart ([`super::big`]) it stands under the coins, at their
//! width.
//! The picture is built once per size, theme and figures ([`Picture`]).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use jiff::tz::TimeZone;
use moon_ui::{MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::card::moment;
use super::inks::Side;
use super::pane::list::LIST_W;
use super::pane::strip::NAMES_W;
use super::pane::strip::geom::Axis;
use super::state::{Closes, Counted, TapesState};
use crate::analytics::AnalyticsView;
use crate::analytics::summary::fmt_signed_unit;
use crate::chartdx::axes::{aligned_ticks_ms, display_zone};
use crate::design::{self, moon, moon_alpha};
use crate::trade_window::ticker::Span;

/// The height of the strip and the margin over and under its columns at scale one: two lanes of the
/// scrubber with its own margins.
const STRIP_H: f32 = 38.0;
const MARGIN_H: f32 = 3.0;

/// The narrowest a column is readable at and the widest it is drawn, pixels, and the room between
/// two pairs: in the narrowest one every other pair stands a pixel off the next.
const COLUMN_W: f32 = 3.0;
const COLUMN_MAX_W: f32 = 12.0;
const GAP_W: f32 = 0.5;

const HOUR_MS: i64 = 3_600_000;

/// How many times over the next bucket one has to stand to be cut.
const OUTLIER: f64 = 3.0;

/// How far from its end a cut column is broken, and how wide the break is, pixels.
const BREAK_AT: f32 = 4.0;
const BREAK_H: f32 = 2.0;

/// What one variant made in a bucket.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sum {
    trades: usize,
    made: f64,
}

/// A piece of the period with what was closed in it, as the strategies stand and as V1.
#[derive(Clone, Debug, PartialEq)]
struct Bucket {
    span: Span,
    sides: [Sum; 2],
}

/// The shortest step of the clock whose pair of columns is readable on an axis.
fn step_ms(axis: Axis) -> i64 {
    let readable = |step: &i64| axis.x(axis.period.0 + step) >= 2.0 * COLUMN_W + GAP_W;
    let steps = [1, 2, 3, 4, 6, 12, 24, 48].map(|hours| hours * HOUR_MS);
    let weeks = std::iter::successors(Some(168 * HOUR_MS), |step| step.checked_mul(2));
    (steps.into_iter().chain(weeks))
        .find(readable)
        .unwrap_or(i64::MAX)
}

/// The period in pieces of the clock with the trades that closed in each. The first and the last are
/// as long as the period leaves them, and one too narrow to be read is a part of its neighbour.
fn buckets(axis: Axis, sides: [&[(i64, f64)]; 2]) -> Vec<Bucket> {
    let (first, last) = axis.period;
    let mut from = first;
    let mut spans = Vec::new();
    // A day an hour short of the others is a piece all the same.
    let wide = |from: i64, to: i64| axis.x(to) - axis.x(from) >= 2.0 * COLUMN_W;
    for at in aligned_ticks_ms(first as f64, last as f64, step_ms(axis) as f64) {
        let at = at as i64;
        if wide(from, at) && wide(at, last) {
            spans.push((from, at));
            from = at;
        }
    }
    spans.push((from, last));
    let mut out: Vec<Bucket> = (spans.into_iter())
        .map(|span| Bucket {
            span,
            sides: Default::default(),
        })
        .collect();
    for (side, closes) in sides.into_iter().enumerate() {
        for &(at, made) in closes {
            let place = out.partition_point(|bucket| bucket.span.1 <= at);
            let place = place.min(out.len() - 1);
            let sum = &mut out[place].sides[side];
            sum.trades += 1;
            sum.made += made;
        }
    }
    out
}

/// The period with every trade in it: a tape that reaches over an end of it is played whole.
fn whole((from, to): Span, sides: [&[(i64, f64)]; 2]) -> Span {
    let at = || sides.into_iter().flatten().map(|&(at, _)| at);
    (
        at().min().map_or(from, |first| first.min(from)),
        at().max().map_or(to, |last| last.max(to)),
    )
}

/// The highest result the scale has room for: the tallest bucket's. Where a tenth of the buckets, or
/// the one tallest of a few, stand [`OUTLIER`] times over the next, it is half over that next one,
/// and what is over it is cut: one huge trade leaves the rest readable.
fn ceiling(buckets: &[Bucket]) -> f64 {
    let tallest = |bucket: &Bucket| bucket.sides[0].made.abs().max(bucket.sides[1].made.abs());
    let mut tall: Vec<f64> = (buckets.iter().map(tallest)).filter(|&h| h > 0.0).collect();
    tall.sort_by(|a, b| b.total_cmp(a));
    let next = (1..=(tall.len() / 10).max(1))
        .rev()
        .filter_map(|over| Some((*tall.get(over - 1)?, *tall.get(over)?)))
        .find(|(last, next)| *last > OUTLIER * next);
    match next {
        Some((_, next)) => next * 1.5,
        None => tall.first().copied().unwrap_or(0.0),
    }
}

/// What the strip remembers between two paints: its picture and the bucket under the pointer.
#[derive(Default)]
pub(super) struct HoursState {
    picture: Rc<RefCell<Option<(Key, Rc<Picture>)>>>,
    hovered: Option<usize>,
}

/// Everything a picture depends on.
#[derive(Clone)]
struct Key {
    bounds: Bounds<Pixels>,
    palette: MoonPalette,
    zone: TimeZone,
    period: Span,
    sides: [Option<Closes>; 2],
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        let same = |(a, b): (&Option<Closes>, &Option<Closes>)| match (a, b) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        self.bounds == other.bounds
            && self.palette == other.palette
            && self.zone == other.zone
            && self.period == other.period
            && self.sides.iter().zip(&other.sides).all(same)
    }
}

/// The strip as painted.
struct Picture {
    axis: Axis,
    buckets: Vec<Bucket>,
    ceiling: f64,
    quads: Vec<PaintQuad>,
}

impl Picture {
    fn build(key: &Key, cx: &App) -> Self {
        let (bounds, p) = (key.bounds, key.palette);
        let of = |side: usize| key.sides[side].as_deref().unwrap_or_default();
        let sides = [of(0), of(1)];
        let axis = Axis {
            period: whole(key.period, sides),
            width: f32::from(bounds.size.width).max(1.0),
        };
        let buckets = buckets(axis, sides);
        let ceiling = ceiling(&buckets);
        let made = || (buckets.iter()).flat_map(|bucket| bucket.sides.map(|sum| sum.made));
        let up = made().fold(0.0, f64::max).min(ceiling);
        let down = -made().fold(0.0, f64::min).max(-ceiling);
        let margin = f32::from(design::ui_px(cx, MARGIN_H));
        let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()) + margin);
        let tall = f32::from(bounds.size.height) - 2.0 * margin - 1.0;
        let per = if up + down > 0.0 {
            f64::from(tall) / (up + down)
        } else {
            0.0
        };
        let zero = if per > 0.0 {
            (top + (up * per) as f32).round()
        } else {
            (top + tall / 2.0).round()
        };
        let rect =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let mut quads = vec![
            fill(bounds, moon(p.table_body)),
            fill(
                rect(left, zero, axis.width, 1.0),
                moon_alpha(p.text_muted, 0.35),
            ),
        ];
        let columns = 1 + usize::from(key.sides[1].is_some());
        for bucket in &buckets {
            let (from, to) = (axis.x(bucket.span.0), axis.x(bucket.span.1));
            let w = ((to - from - GAP_W) / columns as f32).floor();
            let w = w.clamp(COLUMN_W, COLUMN_MAX_W);
            let start = (left + (from + to - w * columns as f32) / 2.0).round();
            for (side, sum) in bucket.sides[..columns].iter().enumerate() {
                if sum.trades == 0 {
                    continue;
                }
                let ink = moon(Side::ALL[side].ink(p));
                let h = ((sum.made.abs().min(ceiling) * per) as f32).max(1.0);
                let x = start + side as f32 * w;
                let is_up = sum.made >= 0.0;
                let y = if is_up { zero - h } else { zero + 1.0 };
                quads.push(fill(rect(x, y, w, h), ink));
                if sum.made.abs() > ceiling {
                    let at = if is_up {
                        y + BREAK_AT
                    } else {
                        y + h - BREAK_AT - BREAK_H
                    };
                    quads.push(fill(rect(x, at, w, BREAK_H), moon(p.table_body)));
                }
            }
        }
        Self {
            axis,
            buckets,
            ceiling,
            quads,
        }
    }

    /// The bucket under a pixel of the strip.
    fn at(&self, x: f32) -> Option<usize> {
        (0.0..self.axis.width).contains(&x).then(|| {
            let at = self.axis.at(x);
            let place = self.buckets.partition_point(|bucket| bucket.span.1 <= at);
            place.min(self.buckets.len() - 1)
        })
    }

    /// The words of a bucket.
    fn words(&self, bucket: &Bucket, has_v1: bool) -> String {
        let mut lines = vec![span_text(bucket.span)];
        for (side, sum) in bucket.sides[..1 + usize::from(has_v1)].iter().enumerate() {
            let name = Side::ALL[side].name();
            lines.push(match sum.trades {
                0 => format!("{name}: —"),
                n => {
                    let sum = fmt_signed_unit(sum.made);
                    t!("backtest_hours.side", name = name, sum = sum, n = n).to_string()
                }
            });
        }
        if (bucket.sides.iter()).any(|sum| sum.made.abs() > self.ceiling) {
            lines.push(t!("backtest_hours.cut").to_string());
        }
        lines.join("\n")
    }
}

/// When a bucket is, its last day told and not the midnight after it.
fn span_text((from, to): Span) -> String {
    let (start, end, last) = (moment(from), moment(to), moment(to - 1));
    let split = |text: &str| {
        let (day, clock) = text.split_once(' ').unwrap_or((text, ""));
        (day.to_string(), clock.to_string())
    };
    let ((day, opens), (_, closes), (last_day, _)) = (split(&start), split(&end), split(&last));
    let whole_days = opens == "00:00" && closes == "00:00";
    match (whole_days, day == last_day) {
        (true, true) => day,
        (true, false) => format!("{day} – {last_day}"),
        (false, true) => format!("{start} – {closes}"),
        (false, false) => format!("{start} – {end}"),
    }
}

/// The period the figures are shown over: the page's, which may have been changed since the count
/// and left the same tapes; that of the count while the page is of others.
fn period_of(tapes: &TapesState, counted: &Counted) -> Span {
    let same = counted.asked == tapes.shown().sig;
    let listed = tapes.data().filter(|_| same);
    listed.map_or(counted.period, |listed| listed.period)
}

impl AnalyticsView {
    /// The strip under the list's card.
    pub(in crate::analytics::tuner) fn tapes_hours(
        &self,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.ticks[TicksAxis::Backtest];
        let tapes = &state.tapes;
        let pale = tapes.is_pale(&state.variant_changes());
        let traded = |counted: &&Counted| {
            let v1 = counted.v1.as_ref().map_or(0, |column| column.closes.len());
            counted.now.closes.len() + v1 > 0
        };
        let body = match tapes.counted.as_ref() {
            Some(counted) if traded(&counted) => self.hours_body(counted, p, cx),
            counted => {
                let whole = |counted: &&Counted| counted.seen.done == counted.seen.of;
                let key = if counted.filter(whole).is_some() {
                    "backtest_hours.no_trades"
                } else {
                    "backtest_hours.not_counted"
                };
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .px(design::ui_px(cx, 12.0))
                    .child(t!(key).to_string())
                    .into_any_element()
            }
        };
        h_flex()
            .id("an-tapes-hours")
            .debug_selector(|| "an-tapes-hours".to_string())
            .w_full()
            .flex_none()
            .h(design::ui_px(cx, STRIP_H))
            .items_center()
            .rounded(design::ui_px(cx, 8.0))
            .bg(moon(p.panel))
            .border_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
            })
            .overflow_hidden()
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .child(
                h_flex()
                    .size_full()
                    .items_center()
                    .when(pale, |el| el.opacity(0.5))
                    .child(body),
            )
            .into_any_element()
    }

    /// The names, the columns, and beside the scrubber's end the words for them.
    fn hours_body(&self, counted: &Counted, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let sides = [
            Some(counted.now.closes.clone()),
            counted.v1.as_ref().map(|column| column.closes.clone()),
        ];
        let has_v1 = sides[1].is_some();
        let name = |side: Side| {
            h_flex()
                .items_center()
                .gap(design::ui_px(cx, 4.0))
                .child(side.mark(p, cx))
                .child(side.name())
        };
        let names = v_flex()
            .id("an-tapes-hours-names")
            .flex_none()
            .w(design::font_w_px(cx, NAMES_W))
            .h_full()
            .justify_center()
            .pl(design::ui_px(cx, 8.0))
            .text_color(moon(p.text_soft))
            .tooltip(crate::panels::common::text_tooltip(
                t!("backtest_hours.tip").to_string(),
            ))
            .child(name(Side::Now))
            .children(has_v1.then(|| name(Side::V1)));
        // The scrubber ends where the trades beside it begin. Beside the large chart the strip has
        // no scrubber under it.
        let beside = self.ticks[TicksAxis::Backtest].trade.open
            && !self.has_big_chart()
            && self.has_trades_beside(cx);
        let words = beside.then(|| {
            h_flex()
                .flex_none()
                .w(design::font_w_px(cx, LIST_W))
                .h_full()
                .items_center()
                .px(design::ui_px(cx, 8.0))
                .border_l_1()
                .border_color(moon(p.border))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(t!("backtest_hours.title").to_string()),
                )
        });
        h_flex()
            .size_full()
            .child(names)
            .child(self.hours_columns(&tapes.hours, period_of(tapes, counted), sides, p, cx))
            .children(words)
            .into_any_element()
    }

    /// The columns themselves, with the bucket under the pointer.
    fn hours_columns(
        &self,
        hours: &HoursState,
        period: Span,
        sides: [Option<Closes>; 2],
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let has_v1 = sides[1].is_some();
        let tip = hours.picture.borrow().as_ref().and_then(|(_, picture)| {
            let at = hours.hovered?;
            let bucket = picture.buckets.get(at)?;
            let (from, to) = (picture.axis.x(bucket.span.0), picture.axis.x(bucket.span.1));
            Some(
                div()
                    .id(("an-tapes-hour", at))
                    .absolute()
                    .top_0()
                    .left(px(from))
                    .w(px(to - from))
                    .h_full()
                    .bg(moon_alpha(p.text, 0.08))
                    .tooltip(crate::panels::common::text_tooltip(
                        picture.words(bucket, has_v1),
                    )),
            )
        });
        let kept = hours.picture.clone();
        // What stands under the pointer was told off the picture before.
        let told = tip.is_some().then(|| cx.entity().downgrade());
        let still = canvas(
            move |bounds, _, cx| {
                let key = Key {
                    bounds,
                    palette: p,
                    zone: display_zone(),
                    period,
                    sides,
                };
                let mut kept = kept.borrow_mut();
                match &*kept {
                    Some((known, picture)) if *known == key => picture.clone(),
                    _ => {
                        crate::diag::bump(&crate::diag::BACKTEST_HOURS_PICTURE);
                        let picture = Rc::new(Picture::build(&key, cx));
                        *kept = Some((key, picture.clone()));
                        if let Some(view) = &told {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        }
                        picture
                    }
                }
            },
            |_, picture, window, _| {
                for quad in &picture.quads {
                    window.paint_quad(quad.clone());
                }
            },
        )
        .absolute()
        .size_full();
        div()
            .id("an-tapes-hours-columns")
            .debug_selector(|| "an-tapes-hours-columns".to_string())
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                this.point_hour(Some(ev.position), cx);
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.point_hour(None, cx);
                }
            }))
            .child(still)
            .children(tip)
            .into_any_element()
    }

    /// The pointer is over the strip, or has left it.
    fn point_hour(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hours = &mut self.ticks[TicksAxis::Backtest].tapes.hours;
        let over = at.and_then(|at| {
            let kept = hours.picture.borrow();
            let (key, picture) = kept.as_ref()?;
            picture.at(f32::from(at.x - key.bounds.left()))
        });
        if hours.hovered != over {
            hours.hovered = over;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests;
