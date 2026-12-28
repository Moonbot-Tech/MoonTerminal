//! When each core lost its connection and when it came back.

use std::collections::VecDeque;

use super::feed_record;
use super::history::{Unwatched, WINDOW_MS, coverage};
use crate::session::CoreId;

const MAX_DROPS: usize = 64;
const MINUTE_MS: i64 = 60_000;
/// A rolling half hour can touch two partial minutes. Bound even a jumping system clock.
const MAX_MINUTES: usize = (WINDOW_MS / MINUTE_MS) as usize + 1;

/// One loss of an operational connection, still open until the next Ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkDrop {
    pub lost_ms: i64,
    pub back_ms: Option<i64>,
    /// Observation stopped without a confirmed recovery.
    pub ended_ms: Option<i64>,
}

impl LinkDrop {
    /// An open loss is measured through the report time without inventing a recovery.
    fn duration_ms(self, now_ms: i64) -> i64 {
        self.back_ms
            .or(self.ended_ms)
            .unwrap_or(now_ms)
            .saturating_sub(self.lost_ms)
            .max(0)
    }
}

/// Count and worst loss include the minutes whose individual details have been evicted.
#[derive(Clone, Debug, Default)]
pub struct DropSnapshot {
    pub complete_from_ms: Option<i64>,
    pub unwatched: Vec<Unwatched>,
    pub drops: Vec<LinkDrop>,
    pub count: u64,
    pub longest_ms: Option<i64>,
}

impl DropSnapshot {
    /// Do not count disabled time as evidence of connectivity.
    pub fn covered_ms(&self, now_ms: i64) -> Option<i64> {
        coverage(self.complete_from_ms, now_ms, &self.unwatched)
    }
}

/// Only evicted details need aggregation. Keep recent losses exact at the window boundary.
struct Minute {
    first_back_ms: i64,
    last_back_ms: i64,
    count: u64,
    longest_ms: i64,
}

/// Per-core detail ring and its overflow, all protected by the same feed epoch.
#[derive(Default)]
pub(super) struct LinkDrops {
    watching_since_ms: Option<i64>,
    recent: VecDeque<LinkDrop>,
    overflow: VecDeque<Minute>,
}

impl LinkDrops {
    /// Drop complete minutes outside the window. An open outage can predate the window.
    fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        self.overflow.retain(|m| m.last_back_ms >= cutoff);
        self.recent
            .retain(|d| d.back_ms.or(d.ended_ms).is_none_or(|back| back >= cutoff));
    }

    /// End an observed loss on recovery or retirement, without inventing a first Ready.
    pub(super) fn close(&mut self, now_ms: i64, retired: bool) {
        if let Some(last) = self
            .recent
            .back_mut()
            .filter(|last| last.back_ms.is_none() && last.ended_ms.is_none())
        {
            if retired {
                last.ended_ms = Some(now_ms);
            } else {
                last.back_ms = Some(now_ms);
            }
        }
    }

    /// Repeated failure statuses during backoff describe the same lost link.
    pub(super) fn status(&mut self, now_ms: i64, was_ready: bool, ready: bool) {
        self.prune(now_ms);
        if ready {
            self.watching_since_ms.get_or_insert(now_ms);
            self.close(now_ms, false);
        } else if was_ready {
            if self.recent.len() == MAX_DROPS {
                if let Some(old) = self.recent.pop_front() {
                    self.summarize(old);
                }
            }
            self.recent.push_back(LinkDrop {
                lost_ms: now_ms,
                back_ms: None,
                ended_ms: None,
            });
        }
    }

    /// Fold a completed loss into its recovery minute before freeing its slot.
    fn summarize(&mut self, old: LinkDrop) {
        let Some(back_ms) = old.back_ms.or(old.ended_ms) else {
            return;
        };
        let duration = old.duration_ms(back_ms);
        if let Some(minute) = self
            .overflow
            .iter_mut()
            .find(|m| m.first_back_ms.div_euclid(MINUTE_MS) == back_ms.div_euclid(MINUTE_MS))
        {
            minute.first_back_ms = minute.first_back_ms.min(back_ms);
            minute.last_back_ms = minute.last_back_ms.max(back_ms);
            minute.count += 1;
            minute.longest_ms = minute.longest_ms.max(duration);
            return;
        }
        if self.overflow.len() == MAX_MINUTES {
            self.overflow.pop_front();
        }
        self.overflow.push_back(Minute {
            first_back_ms: back_ms,
            last_back_ms: back_ms,
            count: 1,
            longest_ms: duration,
        });
    }

    /// Never attribute a partial overflow minute to the window. Report where exact counts begin.
    pub(super) fn snapshot(&mut self, now_ms: i64) -> DropSnapshot {
        self.prune(now_ms);
        let mut from = now_ms.saturating_sub(WINDOW_MS);
        let drops: Vec<_> = self
            .recent
            .iter()
            .copied()
            .filter(|d| d.lost_ms <= now_ms)
            .map(|mut d| {
                d.back_ms = d.back_ms.filter(|&t| t <= now_ms);
                d.ended_ms = d.ended_ms.filter(|&t| t <= now_ms);
                d
            })
            .collect();
        let mut count = drops.len() as u64;
        let mut longest_ms = drops.iter().map(|d| d.duration_ms(now_ms)).max();
        for minute in &self.overflow {
            if minute.last_back_ms > now_ms {
                continue;
            }
            if minute.first_back_ms < from {
                from = from.max(minute.last_back_ms.saturating_add(1));
                continue;
            }
            count += minute.count;
            longest_ms = longest_ms.max(Some(minute.longest_ms));
        }
        DropSnapshot {
            complete_from_ms: self
                .watching_since_ms
                .map(|since| since.max(from).min(now_ms)),
            unwatched: Vec::new(),
            drops,
            count,
            longest_ms,
        }
    }
}

/// Return the core's recent link losses, with no coverage before its first Ready.
pub fn snapshot(core: CoreId, now_ms: i64) -> DropSnapshot {
    feed_record::current(core)
        .and_then(|handle| handle.read_drops(now_ms))
        .unwrap_or_default()
}

/// The last market-list price receipt, independent of status pings.
pub fn last_prices_ms(core: CoreId) -> Option<i64> {
    feed_record::current(core)?.last_prices_ms()
}

#[cfg(test)]
mod tests;
