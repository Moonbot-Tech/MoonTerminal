//! Partition a UTC window into writer days using the offset in force at each instant.

use super::span::{DAY, Span};
use super::{CoreSource, Notes};
use crate::applog;
use crate::db::ReportAxis;

/// Ping rounds to a quarter hour, leaving at most half a step on either side.
const REMAINDER_MS: i64 = 450_000;

/// Producers timestamp before acquiring the writer lock. Allow brief scheduling inversions.
const REORDER_MS: i64 = 3_000;

/// Check UTC order before writer filtering. A distant prefix matters only if its peak
/// is followed by a rollback into the report interval.
pub(super) fn observe(high: &mut Option<i64>, at: i64, window: Span, notes: &mut Notes) {
    let peak = high.get_or_insert(at);
    let near = |t: i64| t.abs_diff(t.clamp(window.from, window.to)) <= REMAINDER_MS as u64;
    notes.clock_ran_back |= peak.saturating_sub(at) > REORDER_MS && (near(*peak) || near(at));
    *peak = (*peak).max(at);
}

/// One contiguous piece of the requested window on the writer's calendar.
#[derive(Clone, Copy)]
pub(super) struct Period {
    pub utc: Span,
    pub shift: i64,
}

/// A ring receipt identifies which side of a repeated interval produced the row.
pub(super) fn received(periods: &[Period], stamp: i64, receipt: i64, live: Span) -> Option<i64> {
    periods
        .iter()
        .filter_map(|period| {
            let at = stamp.saturating_sub(period.shift);
            (period.utc.contains(at) && live.contains(at)).then_some(at)
        })
        .min_by_key(|at| at.abs_diff(receipt))
}

/// Return UTC and whether the row falls in a period. Break ties with a matching
/// receipt, then live ownership. The nearest shift lets rejected rows expose a rollback.
pub(super) fn disk_time(
    periods: &[Period],
    stamp: i64,
    live: Option<Span>,
    allowed: &[Span],
    joined: Option<i64>,
) -> (i64, bool) {
    if let [period] = periods {
        let at = stamp.saturating_sub(period.shift);
        return (at, period.utc.contains(at));
    }
    periods
        .iter()
        .rev()
        .map(|p| {
            let at = stamp.saturating_sub(p.shift);
            let distance = at.abs_diff(at.clamp(p.utc.from, p.utc.to));
            let priority = if distance != 0 || !allowed.iter().any(|span| span.contains(at)) {
                3
            } else if Some(at) == joined {
                0
            } else if live.is_some_and(|span| span.contains(at)) {
                1
            } else {
                2
            };
            (at, distance, priority)
        })
        .min_by_key(|&(_, distance, priority)| (distance, priority))
        .map(|(at, distance, _)| (at, distance == 0))
        .expect("day has a period")
}

/// Split the measured live tail at clock corrections. Within a stable interval the
/// largest delta has the least transport delay. Keep the zone separate for display.
pub(super) fn align(periods: &mut Vec<Period>, core: &CoreSource, live: Option<Span>) {
    let Some(last) = periods.last_mut() else {
        return;
    };
    let active = live.and_then(|span| span.intersect(last.utc));
    let zone = last.shift;
    let mut samples: Vec<_> = core
        .memory
        .iter()
        .skip(core.memory.len().saturating_sub(super::CORE_TAIL))
        .filter(|row| active.is_some_and(|span| span.contains(row.recv_ms)))
        .filter_map(|row| {
            let delta = row.time_ms.saturating_sub(row.recv_ms).saturating_sub(zone);
            (delta.unsigned_abs() <= REMAINDER_MS as u64).then_some((row.recv_ms, delta))
        })
        .collect();
    let Some(utc) = active.filter(|_| !samples.is_empty()) else {
        last.utc.to = last.utc.to.saturating_add(REMAINDER_MS);
        return;
    };
    samples.sort_by_key(|&(recv, _)| recv);
    for (i, part) in samples
        .chunk_by(|a, b| a.1.abs_diff(b.1) <= REORDER_MS as u64)
        .enumerate()
    {
        let delta = part
            .iter()
            .map(|&(_, d)| d)
            .max()
            .expect("nonempty clock segment");
        // The first corrected stamp can precede its receipt by the transport delay.
        let start = if i == 0 {
            utc.from
        } else {
            part[0].0.saturating_sub(delta - part[0].1).max(utc.from)
        };
        let shift = zone + delta;
        let previous = periods.last_mut().expect("measured period");
        if shift == previous.shift {
            continue;
        }
        if start > previous.utc.from {
            previous.utc.to = start - 1;
            periods.push(Period {
                utc: Span {
                    from: start,
                    to: utc.to,
                },
                shift,
            });
        } else {
            previous.shift = shift;
        }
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
