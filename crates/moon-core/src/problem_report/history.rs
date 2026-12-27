//! What happened to the orders of each core during the last half hour.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::feed::live::parked::ParkedOrder;

pub(super) const WINDOW_MS: i64 = 30 * 60_000;
const MAX_EVENTS: usize = 4096;
const WARMUP_MS: i64 = 60_000;
const LATE_MS: i64 = 60_000;
const STALL_MS: i64 = 5_000;

/// A feed observation in terminal UTC milliseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEvent {
    pub at_ms: i64,
    pub kind: EventKind,
}

/// Creation is always the core's raw timestamp, even when the comparison used a correction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    FirstSeen {
        uid: u64,
        coin: Arc<str>,
        created_ms: i64,
        with_new_market: bool,
        clock_checked: bool,
    },
    Removed {
        uid: u64,
    },
    Waiting {
        uid: u64,
        coin: Arc<str>,
        created_ms: Option<i64>,
    },
    Released {
        uid: u64,
    },
    ReconcileStarted,
    ReconcileFinished,
    FeedStalled {
        ms: i64,
    },
}

/// Owned facts for a background reader. Missing coverage means the core was never observed.
#[derive(Clone, Debug, Default)]
pub struct HistorySnapshot {
    pub complete_from_ms: Option<i64>,
    pub last_order_set_ms: Option<i64>,
    pub events: Vec<HistoryEvent>,
}

/// Borrow just the event fields needed before the feed releases the drain.
#[derive(Clone, Copy)]
enum Receipt<'a> {
    Created {
        uid: u64,
        coin: &'a str,
        created_ms: i64,
        closed: bool,
    },
    Removed(u64),
    Snapshot,
    NewMarkets,
}

/// Even a suppressed first observation prevents a replay from looking late.
struct Seen {
    at_ms: i64,
}

/// The clock is supplied by the feed, so snapshots can expire idle histories too.
#[derive(Default)]
struct OrderHistory {
    known: HashMap<u64, Seen>,
    oldest_seen_ms: Option<i64>,
    events: VecDeque<HistoryEvent>,
    complete_from_ms: Option<i64>,
    last_order_set_ms: Option<i64>,
    ready_ms: Option<i64>,
    last_drain_ms: Option<i64>,
    waiting: HashMap<u64, ParkedOrder>,
}

impl OrderHistory {
    /// Only a transition starts the grace period. A fresh connection has no prior drain.
    fn status(&mut self, now_ms: i64, ready: bool) {
        if ready {
            self.ready_ms.get_or_insert(now_ms);
        } else {
            self.ready_ms = None;
            self.last_drain_ms = None;
        }
    }

    /// Forget expired identities without walking every active order on every price tick.
    fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        while self.events.front().is_some_and(|e| e.at_ms < cutoff) {
            self.events.pop_front();
        }
        if self.oldest_seen_ms.is_some_and(|at| at <= cutoff) {
            self.oldest_seen_ms = None;
            self.known.retain(|_, seen| {
                if seen.at_ms <= cutoff {
                    return false;
                }
                let oldest = self.oldest_seen_ms.get_or_insert(seen.at_ms);
                *oldest = (*oldest).min(seen.at_ms);
                true
            });
        }
    }

    /// A cut through a group of simultaneous receipts makes that whole millisecond incomplete.
    fn push(&mut self, at_ms: i64, kind: EventKind) {
        if self.events.len() == MAX_EVENTS {
            if let Some(lost) = self.events.pop_front() {
                self.complete_from_ms = Some(lost.at_ms.saturating_add(1));
            }
        }
        self.events.push_back(HistoryEvent { at_ms, kind });
    }

    /// Consume one drain. A market announcement can follow its orders in the same drain.
    fn observe<'a>(
        &mut self,
        now_ms: i64,
        receipts: impl IntoIterator<Item = Receipt<'a>>,
        waiting: Option<Vec<ParkedOrder>>,
        skew_ms: Option<i64>,
    ) {
        self.complete_from_ms.get_or_insert(now_ms);
        self.prune(now_ms);
        let gap = self.last_drain_ms.replace(now_ms).map(|last| now_ms.saturating_sub(last));
        let stalled = gap.filter(|&ms| ms > STALL_MS);
        if let Some(ms) = stalled {
            self.push(now_ms, EventKind::FeedStalled { ms });
        }
        let warmed = self.ready_ms.is_some_and(|at| now_ms.saturating_sub(at) > WARMUP_MS);
        let mut new_markets = false;
        let mut added = 0;
        for receipt in receipts {
            let kind = match receipt {
                Receipt::Created { uid, coin, created_ms, closed } => {
                    let std::collections::hash_map::Entry::Vacant(slot) = self.known.entry(uid) else {
                        continue;
                    };
                    slot.insert(Seen { at_ms: now_ms });
                    self.oldest_seen_ms.get_or_insert(now_ms);
                    let corrected = created_ms.saturating_sub(skew_ms.unwrap_or_default());
                    if !warmed || stalled.is_some() || closed || created_ms <= 0
                        || now_ms.saturating_sub(corrected) < LATE_MS
                    {
                        continue;
                    }
                    EventKind::FirstSeen {
                        uid,
                        coin: Arc::from(coin),
                        created_ms,
                        with_new_market: new_markets,
                        clock_checked: skew_ms.is_some(),
                    }
                }
                Receipt::Removed(uid) => {
                    self.known.remove(&uid);
                    EventKind::Removed { uid }
                }
                Receipt::Snapshot => {
                    self.last_order_set_ms = Some(now_ms);
                    continue;
                }
                Receipt::NewMarkets => {
                    if !new_markets {
                        for event in self.events.iter_mut().rev().take(added) {
                            if let EventKind::FirstSeen { with_new_market, .. } = &mut event.kind {
                                *with_new_market = true;
                            }
                        }
                        new_markets = true;
                    }
                    continue;
                }
            };
            self.push(now_ms, kind);
            added += 1;
        }
        if let Some(orders) = waiting {
            self.observe_waiting(now_ms, orders);
        }
    }

    /// Only compare confirmed queue snapshots, so an unavailable one cannot release orders.
    fn observe_waiting(&mut self, now_ms: i64, orders: Vec<ParkedOrder>) {
        let mut previous = std::mem::take(&mut self.waiting);
        for order in orders {
            if previous.remove(&order.uid).is_none() {
                self.push(now_ms, EventKind::Waiting {
                    uid: order.uid,
                    coin: order.coin.clone(),
                    created_ms: order.created_ms,
                });
            }
            self.waiting.insert(order.uid, order);
        }
        for uid in previous.into_keys() {
            self.push(now_ms, EventKind::Released { uid });
        }
    }

    /// Copy the bounded ring, sharing each immutable symbol with its event.
    fn snapshot(&mut self, now_ms: i64) -> HistorySnapshot {
        self.prune(now_ms);
        HistorySnapshot {
            complete_from_ms: self.complete_from_ms.map(|at| at.max(now_ms.saturating_sub(WINDOW_MS))),
            last_order_set_ms: self.last_order_set_ms,
            events: self.events.iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests;
