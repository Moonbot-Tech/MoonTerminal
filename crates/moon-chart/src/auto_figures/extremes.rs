//! `PeriodExtreme`: the high and/or low of a UTC calendar day, ISO week, month or year, of all
//! history, or of a rolling window of the last hours.
//!
//! A rolling window (`ExtremePeriod::Last24h` and its siblings) is `[reference − hours, reference)`:
//! it moves with the clock, is judged like a current period (covered up to the reference time),
//! and its extreme steps when the bar that set it leaves the window. It is never "previous", so it
//! reports no break: a close beyond it is its new extreme.
//!
//! "Current" is the period that holds the caller's reference time ([`DetectCtx::reference_ms`]:
//! `now_ms`, never earlier than the last valid bar, or that bar when `now_ms` is unusable), and
//! "previous" the one right before it. So just after UTC midnight, before any bar of the new day
//! has closed, `Day` reports nothing — not yesterday — and `PrevDay` reports yesterday. Periods
//! are cut from `t_open_ms` in UTC: a day is `[d·86 400 000, (d+1)·86 400 000)`, an ISO week starts
//! on Monday 00:00 UTC.
//!
//! Only CLOSED bars are read, so the bar still forming is not in the current period's range: a new
//! high it prints shows up when it closes. The lag is at most one bar of the row's timeframe, which
//! is why the shipped extreme rows run on 5-minute bars.
//!
//! A period its own bars do not cover is reported as nothing rather than as a partial extreme
//! ([`super::coverage`]): no empty stretch longer than
//! [`MAX_GAP_MS`](super::coverage::MAX_GAP_MS) from its start to its first bar, between
//! neighbouring bars, or from its last bar's close to its end (the current one's: to the reference
//! time). The cache holds holes of hours, and the bars before
//! the input's first one are not the only ones that can be missing: a day of three bars in the
//! middle of an otherwise long input is three bars, and its real high or low is simply not in
//! them. A quiet market's short stretches without a trade are not holes. Without a usable bar length (`tf_ms <= 0`) nothing can be checked and nothing is
//! found. A previous period's extreme also reports, informationally, the latest later break of it
//! in `broken`; it is never dropped (`DetectorParams::broken_policy` gives this kind the default
//! policy only for the event layer's false-break window). Cost O(n).
//!
//! # Month, year, all history
//!
//! These three are read from DAILY bars ([`ExtremePeriod::reads_days`]), cut in UTC like the day and
//! the week — a month from the 1st 00:00 UTC, a year from January 1st — and not in the reader's
//! display zone, which would need minute bars around every edge. The bar assembly hands them the
//! closed days and, as the newest bar, today so far ([`with_day_so_far`]), so a new high made today
//! counts now; an input that does not reach today, past the first hour of the day, is not covered.
//!
//! Their start follows one archive rule: a period whose start the bars do not reach is
//! nothing — a cut-short archive must not pass for a calendar extreme — unless the market was
//! listed after that start ([`DetectCtx::listed_ms`]); then the period runs from the listing. All
//! history runs from the listing always, and is nothing while the listing is not known.

use moon_core::config::auto_figures::{
    DetectorKind, DetectorParams, ExtremePeriod, ExtremeWhich, PeriodExtremeParams,
};
use moon_core::market::candles::ChartCandle;
use moon_core::market::kline_cache::KIND_5M_MS;
use moon_core::util::time::civil_from_days;

use super::coverage::{MAX_GAP_MS, covered};
use super::{
    DetectCtx, Detector, Found, FoundShape, LineTag, Side, Touch, bar_ok, scan_break, touch_volume,
};

/// One UTC day, ms.
pub const DAY_MS: i64 = 86_400_000;

/// The `PeriodExtreme` registry row.
pub struct PeriodExtreme;

impl Detector for PeriodExtreme {
    fn kind(&self) -> DetectorKind {
        DetectorKind::PeriodExtreme
    }

    fn detect(&self, bars: &[ChartCandle], params: &DetectorParams, ctx: &DetectCtx) -> Vec<Found> {
        let DetectorParams::PeriodExtreme(p) = params else {
            return Vec::new();
        };
        if ctx.tf_ms <= 0 {
            return Vec::new();
        }
        let Some(reference_ms) = ctx.reference_ms(bars) else {
            return Vec::new();
        };
        period_extremes(bars, p, reference_ms, ctx.tf_ms as f64, ctx.listed_ms)
    }
}

/// UTC day number of a moment (days since 1970-01-01), flooring toward the past.
pub fn day_of(t_ms: f64) -> i64 {
    (t_ms / DAY_MS as f64).floor() as i64
}

/// Day number of the Monday that opens the ISO week holding `day`. 1970-01-01 was a Thursday, so
/// a day's weekday counted from Monday is `(day + 3) mod 7`.
pub fn week_start_day(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}

/// The `[start, end)` bounds, ms, of the period `period` names at the reference time
/// `reference_ms`: a calendar period around the reference day, or a rolling window ending at the
/// reference time itself. All history has no calendar edge, `(-∞, +∞)`: it starts at the listing,
/// which is the caller's to know ([`DetectCtx::listed_ms`]).
pub fn period_bounds(period: ExtremePeriod, reference_ms: f64) -> (f64, f64) {
    if let Some(hours) = period.rolling_hours() {
        return (reference_ms - f64::from(hours) * HOUR_MS, reference_ms);
    }
    let reference_day = day_of(reference_ms);
    let (start_day, len_days) = match period {
        ExtremePeriod::Day => (reference_day, 1),
        ExtremePeriod::PrevDay => (reference_day - 1, 1),
        ExtremePeriod::Week => (week_start_day(reference_day), 7),
        ExtremePeriod::PrevWeek => (week_start_day(reference_day) - 7, 7),
        ExtremePeriod::Month => month_of(reference_day),
        ExtremePeriod::Year => year_of(reference_day),
        // No calendar edge: it runs from the listing, which the caller knows or does not.
        ExtremePeriod::AllTime => return (f64::NEG_INFINITY, f64::INFINITY),
        // Answered above: a rolling window has no calendar day.
        ExtremePeriod::Last4h
        | ExtremePeriod::Last12h
        | ExtremePeriod::Last24h
        | ExtremePeriod::Last48h => (reference_day, 1),
    };
    let start = (start_day * DAY_MS) as f64;
    (start, start + (len_days * DAY_MS) as f64)
}

/// Milliseconds in one hour, for the rolling windows.
const HOUR_MS: f64 = 3_600_000.0;

/// Whether `year` of the proleptic Gregorian calendar is a leap year.
fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in `month` (1–12) of `year`.
fn month_len(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `(first day, length in days)` of the UTC calendar month holding `day`.
fn month_of(day: i64) -> (i64, i64) {
    let (year, month, dom) = civil_from_days(day);
    (day - (dom - 1), month_len(year, month))
}

/// `(first day, length in days)` of the UTC calendar year holding `day`.
fn year_of(day: i64) -> (i64, i64) {
    let (year, month, dom) = civil_from_days(day);
    let before: i64 = (1..month).map(|m| month_len(year, m)).sum();
    (
        day - before - (dom - 1),
        if is_leap(year) { 366 } else { 365 },
    )
}

/// `daily` (closed UTC days, ascending) with today so far as its newest bar: the days opening before
/// the UTC day of `now_ms` kept, and today's closed 5-minute bars of `m5` (ascending) folded into one
/// bar opening at today's 00:00 — when they cover today up to `now_ms` the way a current period is
/// covered (`super::coverage`); otherwise no bar of today, and the detector, which then misses today,
/// reports nothing past the day's first hour.
///
/// What a row read from daily bars ([`DetectorParams::reads_day_so_far`]) is handed, on the chart
/// and in the screener's scan alike: its high and low are today's so far, its open and close those
/// of today's first and last 5-minute bar (unknown, as there, for a ring bar). A daily candle of
/// today a chart filed while it was forming is dropped for it — it covers only the minutes before it
/// was filed. Cost O(today's bars).
pub fn with_day_so_far(daily: &mut Vec<ChartCandle>, m5: &[ChartCandle], now_ms: f64) {
    let today = (day_of(now_ms) * DAY_MS) as f64;
    daily.retain(|b| b.t_open_ms < today);
    let step = KIND_5M_MS as f64;
    let from = m5.partition_point(|b| b.t_open_ms < today);
    let rows: Vec<&ChartCandle> = m5[from..]
        .iter()
        .filter(|b| bar_ok(b) && b.t_open_ms + step <= now_ms)
        .collect();
    if !covered(rows.iter().map(|b| b.t_open_ms), today, None, now_ms, step) {
        return;
    }
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return;
    };
    let mut bar = ChartCandle {
        t_open_ms: today,
        open: first.open,
        close: last.close,
        high: first.high,
        low: first.low,
        volume: 0.0,
        quote_volume: 0.0,
    };
    for b in &rows {
        bar.high = bar.high.max(b.high);
        bar.low = bar.low.min(b.low);
        bar.volume += b.volume;
        bar.quote_volume += b.quote_volume;
    }
    daily.push(bar);
}

/// Whether daily bars whose last one opens at `last_open_ms` reach `reference`: that bar is today's
/// so far ([`with_day_so_far`]), or today is still within its first quiet hour.
fn reaches_today(last_open_ms: f64, reference: f64) -> bool {
    let today = (day_of(reference) * DAY_MS) as f64;
    last_open_ms >= today || reference - today <= MAX_GAP_MS
}

/// The extremes `p` asks for, high first, on bars `tf` ms long; nothing when the period's own bars
/// do not cover it (module doc).
fn period_extremes(
    bars: &[ChartCandle],
    p: &PeriodExtremeParams,
    reference_ms: f64,
    tf: f64,
    listed_ms: Option<f64>,
) -> Vec<Found> {
    let (start, end) = period_bounds(p.period, reference_ms);
    // A daily period that began before the listing begins at it; all history only there.
    let start = match (p.period, listed_ms.filter(|l| l.is_finite())) {
        (ExtremePeriod::AllTime, None) => return Vec::new(),
        (period, Some(listed)) if period.reads_days() => start.max(listed),
        _ => start,
    };
    // (index, bar) of the period's bars, and the extremes among them — the first bar to reach the
    // extreme wins a tie, so the touch marks where the level was set.
    let in_period = |b: &ChartCandle| bar_ok(b) && b.t_open_ms >= start && b.t_open_ms < end;
    let mut first_in: Option<f64> = None;
    let mut last_in: Option<f64> = None;
    let mut high: Option<(usize, f32)> = None;
    let mut low: Option<(usize, f32)> = None;
    let mut last_idx_in = 0;
    for (i, b) in bars.iter().enumerate() {
        if !in_period(b) {
            continue;
        }
        first_in.get_or_insert(b.t_open_ms);
        last_in = Some(b.t_open_ms);
        last_idx_in = i;
        if high.is_none_or(|(_, h)| b.high > h) {
            high = Some((i, b.high));
        }
        if low.is_none_or(|(_, l)| b.low < l) {
            low = Some((i, b.low));
        }
    }
    let (Some(first_ms), Some(last_ms)) = (first_in, last_in) else {
        return Vec::new();
    };
    let previous = matches!(p.period, ExtremePeriod::PrevDay | ExtremePeriod::PrevWeek);
    let opens = bars.iter().filter(|b| in_period(b)).map(|b| b.t_open_ms);
    if !covered(opens, start, previous.then_some(end), reference_ms, tf)
        || (p.period.reads_days() && !reaches_today(last_ms, reference_ms))
    {
        return Vec::new();
    }
    let make = |(idx, price): (usize, f32), origin: Side, tag: LineTag| -> Found {
        let price = f64::from(price);
        let touches = vec![Touch {
            t_ms: bars[idx].t_open_ms,
            price,
        }];
        Found {
            shape: FoundShape::Horizontal { price },
            // The one bar that set the extreme is its one touch.
            touch_volume: touch_volume(bars, &touches),
            touches,
            // A period's extreme is a price, not a cluster: there is no band.
            tolerance_frac: 0.0,
            strength: 1.0,
            first_ms,
            last_ms,
            broken: if previous {
                // A period's extreme has no band, so no break buffer.
                scan_break(bars, last_idx_in, origin, 0.0, |_| Some(price))
            } else {
                None
            },
            tag: Some(tag),
            // Never dropped by a break, so the event layer reads it without a held side.
            origin: None,
        }
    };
    let mut out = Vec::with_capacity(2);
    if matches!(p.which, ExtremeWhich::High | ExtremeWhich::Both) {
        if let Some(h) = high {
            out.push(make(h, Side::Below, LineTag::High));
        }
    }
    if matches!(p.which, ExtremeWhich::Low | ExtremeWhich::Both) {
        if let Some(l) = low {
            out.push(make(l, Side::Above, LineTag::Low));
        }
    }
    out
}

#[cfg(test)]
mod tests;
