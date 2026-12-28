//! Partition a UTC window into writer days using the offset in force at each instant.

use super::span::{DAY, Span};
use super::{CoreSource, Notes};
use crate::applog;
use crate::db::ReportAxis;

/// Ping rounds to a quarter hour, leaving at most half a step on either side.
const REMAINDER_MS: i64 = 450_000;

/// Producers timestamp before acquiring the writer lock. Allow brief scheduling inversions.
const REORDER_MS: i64 = 3_000;

/// Compare every parsed stamp against the high water mark, including rejected rows.
pub(super) fn observe(high: &mut Option<i64>, stamp: i64, notes: &mut Notes) {
    let peak = high.get_or_insert(stamp);
    notes.clock_ran_back |= peak.saturating_sub(stamp) > REORDER_MS;
    *peak = (*peak).max(stamp);
}

/// One contiguous piece of the requested window on the writer's calendar.
#[derive(Clone, Copy)]
pub(super) struct Period {
    pub utc: Span,
    pub shift: i64,
}

/// Use receipt time to break ties in a repeated hour. An ordinary older disk prefix
/// is expected, but a missed tail or a missed in-window receipt is evidence of loss.
pub(super) fn resolve(
    periods: &[Period],
    stamp: i64,
    receipt: Option<i64>,
    core: bool,
    notes: &mut Notes,
) -> Option<i64> {
    let mut near = receipt.is_some();
    let mut best = None;
    for period in periods {
        let at = stamp.saturating_sub(period.shift);
        if period.utc.contains(at) {
            let Some(recv) = receipt else { return Some(at) };
            if best.is_none_or(|old: i64| old.abs_diff(recv) > at.abs_diff(recv)) {
                best = Some(at);
            }
        } else if at > period.utc.to && at.abs_diff(period.utc.to) <= REMAINDER_MS as u64 {
            near = true;
        }
    }
    if core && near && best.is_none() {
        notes.unresolved_near_window += 1;
    }
    best
}

/// Estimate only the live part of the current segment. The largest plausible delta
/// has the least transport delay. Keep the measured zone separate for display.
pub(super) fn align(periods: &mut Vec<Period>, core: &CoreSource, live: Option<Span>) {
    let Some(last) = periods.last_mut() else {
        return;
    };
    let active = live.and_then(|span| span.intersect(last.utc));
    let remainder = core
        .memory
        .iter()
        .rev()
        .take(200)
        .filter(|row| active.is_some_and(|span| span.contains(row.recv_ms)))
        .map(|row| {
            row.time_ms
                .saturating_sub(row.recv_ms)
                .saturating_sub(last.shift)
        })
        .filter(|delta| delta.unsigned_abs() <= REMAINDER_MS as u64)
        .max();
    if let (Some(utc), Some(delta)) = (active, remainder) {
        let shift = last.shift + delta;
        if utc.from > last.utc.from && delta != 0 {
            last.utc.to = utc.from - 1;
            periods.push(Period { utc, shift });
        } else {
            last.shift = shift;
        }
    } else {
        last.utc.to = last.utc.to.saturating_add(REMAINDER_MS);
    }
}

/// A repeated day after a clock change is opened only once.
pub(super) struct Day {
    pub midnight: i64,
    pub periods: Vec<Period>,
}

impl Day {
    /// The backward scan must pass the earliest local bound of every segment.
    pub fn since(&self) -> i64 {
        self.periods
            .iter()
            .map(|p| {
                p.utc
                    .from
                    .saturating_add(p.shift)
                    .saturating_sub(self.midnight)
            })
            .min()
            .unwrap_or_default()
    }

    /// Keep a file in its first writer position, even across a repeated hour.
    fn append(days: &mut Vec<Day>, period: Period) {
        let first = period.utc.from.saturating_add(period.shift).div_euclid(DAY);
        let last = period.utc.to.saturating_add(period.shift).div_euclid(DAY);
        for day in first..=last {
            let midnight = day.saturating_mul(DAY);
            let start = midnight.saturating_sub(period.shift);
            let Some(utc) = period.utc.intersect(Span {
                from: start,
                to: start.saturating_add(DAY - 1),
            }) else {
                continue;
            };
            let part = Period { utc, ..period };
            if let Some(existing) = days.iter_mut().find(|d| d.midnight == midnight) {
                existing.periods.push(part);
            } else {
                days.push(Day {
                    midnight,
                    periods: vec![part],
                });
            }
        }
    }
}

/// Resolve boundaries in UTC, before applying a shift. A wall stamp alone cannot select
/// its offset on either side of a step across midnight.
pub(super) fn periods(core: Option<&CoreSource>, window: Span) -> Vec<Period> {
    let Some(core) = core else {
        return vec![Period {
            utc: window,
            shift: 0,
        }];
    };
    let mut axis = ReportAxis::default();
    let mut offsets = core.offsets.clone();
    offsets.sort_by_key(|s| s.from_utc);
    for segment in offsets {
        axis.observe(core.uid, segment);
    }
    applog::clock::observe(&mut axis, core.uid, core.clock);
    let mut parts = Vec::new();
    let mut to = window.to;
    while let Some(segment) = axis.segment_at(core.uid, to.div_euclid(1000)) {
        let boundary = segment.from_utc.saturating_mul(1000);
        let from = if boundary <= window.from
            || boundary > to
            || axis.segment_at(core.uid, segment.from_utc.saturating_sub(1)) == Some(segment)
        {
            window.from
        } else {
            boundary
        };
        parts.push(Period {
            utc: Span { from, to },
            shift: i64::from(segment.offset_secs) * 1000,
        });
        if from == window.from {
            break;
        }
        to = from - 1;
    }
    parts.reverse();
    parts
}

/// Compute the dated filenames in writer order, including both sides of midnight.
pub(super) fn days(periods: &[Period]) -> Vec<Day> {
    let mut days = Vec::new();
    for period in periods {
        Day::append(&mut days, *period);
    }
    days
}
