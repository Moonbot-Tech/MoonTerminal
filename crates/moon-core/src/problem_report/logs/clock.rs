//! Partition a UTC window into writer days using the offset in force at each instant.

use super::CoreSource;
use super::span::{DAY, Span};
use crate::applog;
use crate::db::ReportAxis;

/// One contiguous piece of the requested window on the writer's calendar.
#[derive(Clone, Copy)]
pub(super) struct Period {
    pub utc: Span,
    pub shift: i64,
}

impl Period {
    /// Resolve a wall stamp only within the segment that produced it.
    pub fn resolve(self, stamp: i64) -> Option<i64> {
        let at = stamp.saturating_sub(self.shift);
        self.utc.contains(at).then_some(at)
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
