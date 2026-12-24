//! Where things stand on the strip: pure arithmetic between the period's time and the strip's
//! pixels, with no element and no state.

use crate::trade_window::ticker::{Span, span_ms};

#[cfg(test)]
mod tests;

/// The narrowest frame that can still be taken by its body and by either edge, pixels.
pub(super) const MIN_FRAME_W: f32 = 16.0;

/// How far from an edge of the frame it is still taken by that edge, pixels.
const EDGE_GRIP: f32 = 5.0;

/// The shortest interval the frame can be drawn to: what the chart itself stops a wheel at.
const MIN_SPAN_MS: i64 = 30_000;

/// The width of a notch and of the column it stands for: trades of one column are one notch.
pub(super) const NOTCH_W: f32 = 3.0;
const COLUMN_W: f32 = 4.0;

/// How far beside a notch it is still hit.
const NOTCH_REACH: f32 = 2.0;

/// The narrowest a stretch of held prints is painted: minutes of a month are no pixel at all.
const MIN_STRETCH_W: f32 = 2.0;

/// The period laid over a width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super::super) struct Axis {
    pub(in super::super::super) period: Span,
    pub(in super::super::super) width: f32,
}

impl Axis {
    fn ms_per_px(&self) -> f64 {
        span_ms(self.period).max(1) as f64 / f64::from(self.width.max(1.0))
    }

    /// Where a moment stands; outside the strip for one outside the period.
    pub(in super::super::super) fn x(&self, at_ms: i64) -> f32 {
        ((at_ms - self.period.0) as f64 / self.ms_per_px()) as f32
    }

    /// The moment under a pixel.
    pub(in super::super::super) fn at(&self, x: f32) -> i64 {
        self.period.0 + (f64::from(x.clamp(0.0, self.width)) * self.ms_per_px()).round() as i64
    }

    /// The frame over an interval: its left and right edge, inside the strip and never too narrow
    /// to be taken.
    pub(super) fn frame(&self, shown: Span) -> (f32, f32) {
        let clamp = |x: f32| x.clamp(0.0, self.width);
        let (left, right) = (clamp(self.x(shown.0)), clamp(self.x(shown.1)));
        let least = MIN_FRAME_W.min(self.width);
        if right - left >= least {
            return (left, right);
        }
        let left = ((left + right - least) / 2.0).clamp(0.0, self.width - least);
        (left, left + least)
    }

    /// An interval dragged by `dx` pixels from where it stood when it was taken.
    ///
    /// By the way the pointer went and not by where it is: a frame wider than its interval would
    /// jump under the hand otherwise.
    pub(super) fn dragged(&self, grip: Grip, from: Span, dx: f32) -> Span {
        let by = (f64::from(dx) * self.ms_per_px()).round() as i64;
        let (first, last) = self.period;
        match grip {
            Grip::Left => {
                let to = from.1;
                (
                    (from.0 + by).min(to - MIN_SPAN_MS).max(first.min(from.0)),
                    to,
                )
            }
            Grip::Right => {
                let start = from.0;
                (
                    start,
                    (from.1 + by).max(start + MIN_SPAN_MS).min(last.max(from.1)),
                )
            }
            Grip::Body => {
                // One that hangs over an end is let back in, never pushed in by a touch.
                let span = span_ms(from);
                let start = (from.0 + by).clamp(first.min(from.0), self.latest(span).max(from.0));
                (start, start + span)
            }
        }
    }

    /// The interval of the same length around a moment, moved to lie in the period. No shorter than
    /// the chart frames one, which would lay the rest to the right of the moment.
    pub(super) fn centred(&self, shown: Span, at_ms: i64) -> Span {
        let span = span_ms(shown).max(MIN_SPAN_MS);
        let from = (at_ms - span / 2).clamp(self.period.0, self.latest(span));
        (from, from + span)
    }

    /// The latest start of an interval of a length that ends in the period; the period's own for
    /// one longer than it.
    fn latest(&self, span: i64) -> i64 {
        (self.period.1 - span).max(self.period.0)
    }

    /// The held stretches as painted, left to right: those that meet on the strip are one.
    pub(super) fn stretches(&self, held: &[Span]) -> Vec<(f32, f32)> {
        let mut out: Vec<(f32, f32)> = Vec::new();
        for &(from, to) in held {
            let (from, to) = (self.x(from), self.x(to));
            if to < 0.0 || from > self.width {
                continue;
            }
            let left = from.clamp(0.0, (self.width - MIN_STRETCH_W).max(0.0));
            let right = to.min(self.width).max(left + MIN_STRETCH_W);
            match out.last_mut() {
                Some(last) if left <= last.1 => last.1 = last.1.max(right),
                _ => out.push((left, right)),
            }
        }
        out
    }

    /// The trades as notches, left to right within a lane. Those of one column are one notch, which
    /// holds them all.
    ///
    /// Args:
    ///     marks: The trades by time.
    pub(super) fn notches(&self, marks: &[Mark]) -> Vec<Notch> {
        let mut out: Vec<(usize, Notch)> = Vec::new();
        let columns = (self.width / COLUMN_W).floor().max(1.0) as usize;
        for mark in marks {
            let x = self.x(mark.at_ms);
            if !(0.0..=self.width).contains(&x) {
                continue;
            }
            let column = ((x / COLUMN_W) as usize).min(columns - 1);
            let lane = mark.lane;
            let known = out
                .iter_mut()
                .rev()
                .take_while(|(of, _)| *of == column)
                .find(|(_, notch)| notch.lane == lane);
            let notch = match known {
                Some((_, notch)) => notch,
                None => {
                    out.push((
                        column,
                        Notch {
                            x: column as f32 * COLUMN_W + (COLUMN_W - NOTCH_W) / 2.0,
                            lane,
                            up: false,
                            down: false,
                            marks: Vec::new(),
                        },
                    ));
                    &mut out.last_mut().expect("just pushed").1
                }
            };
            notch.marks.push(mark.trade);
            notch.up |= mark.is_plus;
            notch.down |= !mark.is_plus;
        }
        out.into_iter().map(|(_, notch)| notch).collect()
    }
}

/// How the frame is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grip {
    Left,
    Right,
    Body,
}

/// Where each part of a frame is taken, the edges before the body. An edge is taken from a little
/// outside too, and leaves the body the middle of the narrowest frame.
pub(super) fn grips((left, right): (f32, f32)) -> [(Grip, (f32, f32)); 3] {
    let middle = (left + right) / 2.0;
    [
        (
            Grip::Left,
            (left - EDGE_GRIP, (left + EDGE_GRIP).min(middle)),
        ),
        (
            Grip::Right,
            ((right - EDGE_GRIP).max(middle), right + EDGE_GRIP),
        ),
        (Grip::Body, (left, right)),
    ]
}

/// What of the frame is under a pixel; `None` beside it.
pub(super) fn grip_at(frame: (f32, f32), x: f32) -> Option<Grip> {
    (grips(frame).into_iter())
        .find(|(_, (from, to))| (*from..=*to).contains(&x))
        .map(|(grip, _)| grip)
}

/// A trade on the strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct Mark {
    /// The trade, by its place among the owner's.
    pub(in super::super) trade: usize,
    pub(in super::super) at_ms: i64,
    /// Which lane it stands in, from the top.
    pub(in super::super) lane: usize,
    /// Whether it made money: up or down.
    pub(in super::super) is_plus: bool,
}

/// The trades of one lane in one column.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Notch {
    pub(super) x: f32,
    pub(super) lane: usize,
    /// Whether any of the trades made money, and whether any lost it: each a half of the notch.
    pub(super) up: bool,
    pub(super) down: bool,
    /// The trades ([`Mark::trade`]).
    pub(super) marks: Vec<usize>,
}

/// The notch of a lane under a pixel, the nearest where two are.
pub(super) fn notch_at(notches: &[Notch], lane: usize, x: f32) -> Option<usize> {
    let off = |notch: &Notch| (notch.x + NOTCH_W / 2.0 - x).abs();
    (notches.iter().enumerate())
        .filter(|(_, notch)| notch.lane == lane && off(notch) <= NOTCH_W / 2.0 + NOTCH_REACH)
        .min_by(|(_, a), (_, b)| off(a).total_cmp(&off(b)))
        .map(|(at, _)| at)
}

/// The price line in pieces, each unbroken in time: `(x, height)` with the height from 0 at the
/// bottom to 1 at the top.
///
/// Args:
///     closes: The closes by time.
///     step_ms: The timeframe they are of; a longer gap is a hole.
pub(super) fn price_line(axis: Axis, closes: &[(i64, f32)], step_ms: i64) -> Vec<Vec<(f32, f32)>> {
    let prices = closes.iter().map(|&(_, price)| price);
    let Some((low, high)) = prices
        .map(|price| (price, price))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    else {
        return Vec::new();
    };
    let height = |price: f32| match high > low {
        true => (price - low) / (high - low),
        false => 0.5,
    };
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut before: Option<i64> = None;
    for &(at_ms, price) in closes {
        let point = (axis.x(at_ms), height(price));
        let holed = before.is_none_or(|before| at_ms - before > step_ms * 2);
        before = Some(at_ms);
        if !(0.0..=axis.width).contains(&point.0) {
            continue;
        }
        match out.last_mut().filter(|_| !holed) {
            Some(piece) => piece.push(point),
            None => out.push(vec![point]),
        }
    }
    out.retain(|piece| piece.len() > 1);
    out
}

/// How far apart the dates under the strip stand: as close as their words let them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DateStep {
    Hours(i64),
    Days(i64),
}

/// The step of the dates.
///
/// Args:
///     label_w: The width a label takes with its gap.
pub(super) fn date_step(axis: Axis, label_w: f32) -> DateStep {
    const HOUR_MS: f64 = 3_600_000.0;
    let least = f64::from(label_w) * axis.ms_per_px() / HOUR_MS;
    let hours = [1, 3, 6, 12].into_iter().find(|&step| step as f64 >= least);
    let days = [1, 2, 4, 7, 14, 30, 90];
    match hours {
        Some(step) => DateStep::Hours(step),
        // A day short of an hour is a day all the same.
        None => (days.into_iter())
            .find(|&step| (step * 24) as f64 >= least)
            .map_or(DateStep::Days(days[days.len() - 1]), DateStep::Days),
    }
}
