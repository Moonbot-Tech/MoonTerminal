//! Partition a UTC window into writer days using the offset in force at each instant.

use super::span::{DAY, Span};
use super::{CoreSource, Notes};
use crate::applog;
use crate::db::{OffsetSegment, ReportAxis};

/// Ping rounds to a quarter hour, leaving at most half a step on either side.
pub(super) const REMAINDER_MS: i64 = 450_000;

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

/// A backward change can repeat a wall stamp even outside the clipped report interval.
#[derive(Default)]
pub(super) struct Order {
    previous: Option<i64>,
    turns: Vec<(u64, i64, i64)>,
}

impl Order {
    /// A drop larger than a scheduling inversion can separate the two occurrences.
    pub fn observe(&mut self, offset: u64, stamp: i64, periods: &[Period]) {
        let Some(prev) = self.previous.replace(stamp) else {
            return;
        };
        if prev.saturating_sub(stamp) <= REORDER_MS {
            return;
        }
        for pair in periods.windows(2) {
            let [a, b] = pair else { continue };
            if a.shift > b.shift
                && a.utc.contains(prev.saturating_sub(a.shift))
                && b.utc.contains(stamp.saturating_sub(b.shift))
                && prev.saturating_sub(a.shift) <= stamp.saturating_sub(b.shift)
            {
                self.turns.push((offset, a.utc.to, b.utc.from));
            }
        }
    }

    /// Reject a candidate on the wrong side of an observed clock change.
    fn permits(&self, offset: u64, at: i64) -> bool {
        self.turns.iter().all(|&(turn, before, after)| {
            if offset < turn {
                at <= before
            } else {
                at >= after
            }
        })
    }
}

/// A receipt decides a repeated minute. Without one, require a unique occurrence in file order.
pub(super) fn disk_time(
    periods: &[Period],
    stamp: i64,
    joined: Option<i64>,
    order: &Order,
    offset: u64,
    window: Span,
) -> Option<(i64, bool)> {
    if let Some(at) = joined.filter(|at| order.permits(offset, *at)) {
        return Some((at, true));
    }
    if let [period] = periods {
        let at = stamp.saturating_sub(period.shift);
        return Some((at, period.utc.contains(at) && window.contains(at)));
    }
    let mut valid = periods.iter().filter_map(|p| {
        let at = stamp.saturating_sub(p.shift);
        p.utc.contains(at).then_some(at)
    });
    let mut candidates = valid.clone().filter(|&at| order.permits(offset, at));
    if let Some(at) = candidates.next() {
        if candidates.next().is_none() {
            return Some((at, window.contains(at)));
        }
    }
    if valid.any(|at| window.contains(at)) {
        return None;
    }
    let at = periods
        .iter()
        .map(|p| {
            let at = stamp.saturating_sub(p.shift);
            (at.abs_diff(at.clamp(p.utc.from, p.utc.to)), at)
        })
        .min()?
        .1;
    Some((at, false))
}

/// Split the measured live tail at clock corrections. Within a stable interval the
/// largest delta has the least transport delay. Return the number of uncertain tail rows.
pub(super) fn align(
    periods: &mut Vec<Period>,
    core: &CoreSource,
    live: Option<Span>,
    earlier_launch: bool,
) -> usize {
    let Some(last) = periods.last_mut() else {
        return 0;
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
    let Some(utc) = active else { return 0 };
    samples.sort_by_key(|&(recv, _)| recv);
    let groups: Vec<_> = samples
        .chunk_by(|a, b| a.1.abs_diff(b.1) <= REORDER_MS as u64)
        .collect();
    for (i, part) in groups.iter().enumerate() {
        let delta = part
            .iter()
            .map(|&(_, d)| d)
            .max()
            .expect("nonempty clock segment");
        let previous = periods.last_mut().expect("measured period");
        let prior = previous.shift - zone;
        // Delay can only make rows look older. A later positive group proves a
        // clock lead, but a queue draining in steps below baseline proves none.
        if i > 0
            && i + 1 < groups.len()
            && delta < prior
            && delta <= 0
            && groups[i + 1..]
                .iter()
                .flat_map(|group| group.iter())
                .all(|&(_, d)| d < prior && d <= 0)
        {
            return groups[i..].iter().map(|group| group.len()).sum();
        }
        // Only a sustained return towards zero on both clocks can overturn a
        // previously fast baseline in the final group.
        if delta < prior && i > 0 && i + 1 == groups.len() {
            let drop = prior - delta;
            let (first, first_delta) = part[0];
            let (last, last_delta) = part[part.len() - 1];
            let receipts = last.saturating_sub(first);
            let stamps = receipts.saturating_add(last_delta - first_delta);
            if prior <= 0 || delta.abs() >= prior || receipts <= drop || stamps <= drop {
                return part.len();
            }
        }
        if part.len() < 2 {
            continue;
        }
        if delta < prior
            && groups[i + 1..]
                .iter()
                .any(|g| g[0].1.abs_diff(prior) <= REORDER_MS as u64)
        {
            continue;
        }
        // The first corrected stamp can precede its receipt by the transport delay.
        let start = if i == 0 && !earlier_launch {
            // The unowned prefix is scanned for losses, not a second clock period.
            previous.utc.from
        } else if i == 0 {
            utc.from
        } else {
            part[0].0.saturating_sub(delta - part[0].1).max(utc.from)
        };
        let shift = zone + delta;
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
    0
}

/// A repeated day after a clock change is opened only once.
pub(super) struct Day {
    pub midnight: i64,
    pub periods: Vec<Period>,
}

impl Day {
    /// Only a repeated wall interval needs a preliminary read for file order.
    pub fn repeats(&self) -> bool {
        self.periods.windows(2).any(|p| p[0].shift > p[1].shift)
    }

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
fn periods(core: Option<&CoreSource>, window: Span) -> Vec<Period> {
    let Some(core) = core else {
        return vec![Period {
            utc: window,
            shift: 0,
        }];
    };
    measured(core.uid, &core.offsets, Some(core.clock), window)
}

/// Selected writers can add a live observation to their stored offset history.
pub(super) fn measured(
    uid: u64,
    offsets: &[OffsetSegment],
    live: Option<super::CoreTimeOffsetStatus>,
    window: Span,
) -> Vec<Period> {
    let mut axis = ReportAxis::default();
    let mut offsets = offsets.to_vec();
    offsets.sort_by_key(|s| s.from_utc);
    for segment in offsets {
        axis.observe(uid, segment);
    }
    if let Some(clock) = live {
        applog::clock::observe(&mut axis, uid, clock);
    }
    let mut parts = Vec::new();
    let mut to = window.to;
    while let Some(segment) = axis.segment_at(uid, to.div_euclid(1000)) {
        let boundary = segment.from_utc.saturating_mul(1000);
        let from = if boundary <= window.from
            || boundary > to
            || axis.segment_at(uid, segment.from_utc.saturating_sub(1)) == Some(segment)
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

/// Only widen the file scan when a past period can repeat a requested wall stamp.
pub(super) fn for_window(core: Option<&CoreSource>, window: Span, history: i64) -> Vec<Period> {
    let mut parts = periods(
        core,
        Span {
            from: history,
            to: window.to,
        },
    );
    let Some(earliest) = parts
        .iter()
        .filter_map(|p| Some(p.utc.intersect(window)?.from.saturating_add(p.shift)))
        .min()
    else {
        return parts;
    };
    parts.retain_mut(|p| {
        p.utc.from = p
            .utc
            .from
            .max(earliest.saturating_sub(p.shift).min(window.from));
        p.utc.from <= p.utc.to
    });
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
