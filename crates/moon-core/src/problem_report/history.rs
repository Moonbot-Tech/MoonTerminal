//! What happened to the orders of each core during the last half hour.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moonproto::state::{MarketsEvent, OrderEvent};
use moonproto::{Event, OrderWorkerStatus};

use super::feed_record;
use super::input::Waiting;
use crate::feed::live::parked::Observation;
use crate::session::CoreId;

pub(super) const WINDOW_MS: i64 = 30 * 60_000;
pub(crate) const MAX_EVENTS: usize = 4096;
const DISPLAYED_WAITING: usize = 12;
const WARMUP: Duration = Duration::from_secs(60);
const LATE_MS: i64 = 60_000;
const STALL: Duration = Duration::from_secs(5);

/// A single sample shared by every order in a drain.
#[derive(Clone, Copy)]
pub(crate) struct Turn {
    pub(crate) now_ms: i64,
    pub(super) at: Instant,
    pub(super) busy: Duration,
    pub(super) excess: Duration,
    /// Clock error alone for live UTC orders.
    pub(super) skew_ms: Option<i64>,
    /// Full Ping difference for cores still sending local timestamps.
    pub(super) delta_ms: Option<i64>,
}

impl Turn {
    /// Compare a live UTC stamp first. A local stamp west of UTC may be indistinguishable
    /// from a genuinely old UTC order, so neither interpretation is then a checked clock.
    fn delay(self, created: i64) -> (i64, Option<i64>) {
        let age = |skew| self.now_ms.saturating_sub(created.saturating_sub(skew));
        let utc = age(self.skew_ms.unwrap_or_default());
        if let Some(delta) = self.delta_ms.filter(|&d| Some(d) != self.skew_ms) {
            let local = age(delta);
            if local.unsigned_abs() < LATE_MS as u64 || utc < -LATE_MS {
                return (local, Some(delta));
            }
            if local >= LATE_MS && utc > local {
                return (utc, None);
            }
        }
        (utc, self.skew_ms)
    }
}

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
        /// None when no Ping arrived or the wire clock cannot be identified.
        skew_ms: Option<i64>,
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
        coin: Arc<str>,
    },
    /// The client stopped observing the queue before learning the outcome.
    WaitInterrupted {
        uid: u64,
        coin: Arc<str>,
        since_ms: i64,
    },
    OrderSetReset {
        count: usize,
    },
    Overslept {
        ms: i64,
    },
    FeedStalled {
        ms: i64,
    },
}

/// Part of a catalogue grace period inside the requested window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraceInterval {
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Time when the endpoint was disabled, excluded from both histories' coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unwatched {
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Count only monitored milliseconds after the last history truncation.
pub(super) fn coverage(start: Option<i64>, now: i64, gaps: &[Unwatched]) -> Option<i64> {
    let mut cursor = start?;
    let mut total = 0;
    for gap in gaps {
        total += gap.from_ms.min(now).saturating_sub(cursor).max(0);
        cursor = cursor.max(gap.to_ms);
    }
    Some(total + now.saturating_sub(cursor).max(0))
}

/// A warning observed by the terminal, without any guarantee of completeness after it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderGap {
    pub since_ms: i64,
    pub until_ms: Option<i64>,
}

/// Owned facts for a background reader. Missing coverage means the core was never observed.
#[derive(Clone, Debug, Default)]
pub struct HistorySnapshot {
    pub complete_from_ms: Option<i64>,
    pub unwatched: Vec<Unwatched>,
    pub last_order_set_ms: Option<i64>,
    pub grace_intervals: Vec<GraceInterval>,
    pub events: Vec<HistoryEvent>,
    pub waiting: Option<Waiting>,
    pub order_gaps: Vec<OrderGap>,
}

impl HistorySnapshot {
    /// Return coverage at snapshot time, excluding disabled intervals.
    pub fn covered_ms(&self, now_ms: i64) -> Option<i64> {
        coverage(self.complete_from_ms, now_ms, &self.unwatched)
    }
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
    Removed {
        uid: u64,
        terminal: bool,
    },
    Snapshot,
    GapsChanged(bool),
    NewMarkets(&'a [String]),
}

/// An unplaced entry leg can carry a day-old placeholder on a sale of existing assets.
fn creation_ms(status: OrderWorkerStatus, filled: bool, entry: i64, exit: i64) -> i64 {
    if !filled
        && matches!(
            status,
            OrderWorkerStatus::SellSet | OrderWorkerStatus::SellAlmostDone
        )
    {
        entry.max(exit)
    } else {
        entry
    }
}

/// Keep the raw core timestamps until the drain's Ping sample is available.
fn receipt(event: &Event) -> Option<Receipt<'_>> {
    match event {
        Event::Order(OrderEvent::Created(order)) => Some(Receipt::Created {
            uid: order.uid,
            coin: &order.market_name,
            created_ms: creation_ms(
                order.status,
                crate::feed::order_entry_filled(order),
                order.buy_order.create_time().unix_millis(),
                order.sell_order.create_time().unix_millis(),
            ),
            closed: order.job_is_done || order.status.is_terminal(),
        }),
        Event::Order(OrderEvent::Removed(order)) => Some(Receipt::Removed {
            uid: order.uid,
            terminal: order.status.is_terminal(),
        }),
        Event::Order(OrderEvent::Snapshot) => Some(Receipt::Snapshot),
        Event::Order(OrderEvent::GapsChanged { has_gaps }) => Some(Receipt::GapsChanged(*has_gaps)),
        Event::Markets(MarketsEvent::NewMarketsAdded { names }) => Some(Receipt::NewMarkets(names)),
        _ => None,
    }
}

/// Even a suppressed first observation prevents a replay from looking late.
struct Seen {
    at_ms: i64,
    created: bool,
    reported: bool,
}

/// A restart can arrive just after the lifecycle drain and before the domain drain.
/// Only the following lifecycle drain can reclassify this batch and its catalogue rows.
struct RemovalBatch {
    at_ms: i64,
    count: usize,
    trailing_events: usize,
}

/// The clock is supplied by the feed, so snapshots can expire idle histories too.
#[derive(Default)]
pub(super) struct OrderHistory {
    known: HashMap<u64, Seen>,
    oldest_seen_ms: Option<i64>,
    events: VecDeque<HistoryEvent>,
    complete_from_ms: Option<i64>,
    last_order_set_ms: Option<i64>,
    ready_at: Option<Instant>,
    grace: VecDeque<GraceInterval>,
    awaiting_reset: bool,
    last_removals: Option<RemovalBatch>,
    waiting: BTreeMap<u64, (Arc<str>, i64)>,
    queues: VecDeque<(i64, Option<Waiting>)>,
    order_gaps: VecDeque<OrderGap>,
}

impl OrderHistory {
    /// Coverage begins at attachment, even when the feed has no orders.
    pub(super) fn new(now_ms: i64) -> Self {
        Self {
            complete_from_ms: Some(now_ms),
            ..Self::default()
        }
    }

    /// The new client's lifecycle cannot explain the old client's removals.
    pub(super) fn fresh_client(&mut self) {
        self.ready_at = None;
        self.last_removals = None;
        self.awaiting_reset = false;
    }

    /// Pair the restart with the preceding drain or the next order batch, never both.
    pub(super) fn server_restarted(&mut self) {
        self.ready_at = None;
        self.awaiting_reset = self.last_removals.is_none();
        if let Some(batch) = self.last_removals.take() {
            // The replacement catalogue may already have followed its removals.
            let start = self.events.len().saturating_sub(batch.trailing_events);
            let mut tail = self.events.split_off(start);
            tail.retain(|event| match event.kind {
                EventKind::Removed { .. } => false,
                EventKind::FirstSeen { uid, .. } => {
                    if let Some(seen) = self.known.get_mut(&uid) {
                        seen.reported = false;
                    }
                    false
                }
                _ => true,
            });
            self.push(batch.at_ms, EventKind::OrderSetReset { count: batch.count });
            for event in tail {
                self.push(event.at_ms, event.kind);
            }
        }
    }

    /// Only the first Ready for a new client or process seeds the monotonic grace timer.
    pub(super) fn ready(&mut self, now_ms: i64, at: Instant) {
        if self.ready_at.is_some() {
            return;
        }
        self.ready_at = Some(at);
        self.prune(now_ms);
        let to_ms = now_ms.saturating_add(WARMUP.as_millis() as i64);
        if let Some(last) = self.grace.back_mut() {
            if last.from_ms <= now_ms && last.to_ms >= now_ms {
                last.to_ms = to_ms;
                return;
            }
        }
        self.grace.push_back(GraceInterval {
            from_ms: now_ms,
            to_ms,
        });
    }

    /// Forget expired identities without walking every active order on every price tick.
    fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        // The last observation before the cutoff can still be current.
        while self.queues.get(1).is_some_and(|(at, _)| *at <= cutoff) {
            self.queues.pop_front();
        }
        while self
            .order_gaps
            .front()
            .is_some_and(|gap| gap.until_ms.is_some_and(|end| end < cutoff))
        {
            self.order_gaps.pop_front();
        }
        self.grace.retain(|g| g.to_ms >= cutoff);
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
                let after = lost.at_ms.saturating_add(1);
                self.complete_from_ms =
                    Some(self.complete_from_ms.map_or(after, |old| old.max(after)));
            }
        }
        if let Some(batch) = &mut self.last_removals {
            batch.trailing_events += 1;
        }
        self.events.push_back(HistoryEvent { at_ms, kind });
    }

    /// Project the domain queue once, before publication gates or filtering.
    pub(super) fn drain(&mut self, turn: Turn, events: &[Event], sample: Option<Observation>) {
        self.observe(turn, events.iter().filter_map(receipt), sample);
    }

    /// Consume one drain. A market announcement can follow its orders in the same drain.
    fn observe<'a>(
        &mut self,
        turn: Turn,
        receipts: impl IntoIterator<Item = Receipt<'a>>,
        sample: Option<Observation>,
    ) {
        let Turn {
            now_ms,
            at,
            busy,
            excess,
            ..
        } = turn;
        self.last_removals = None;
        self.complete_from_ms.get_or_insert(now_ms);
        self.prune(now_ms);
        if excess > STALL {
            self.push(
                now_ms,
                EventKind::Overslept {
                    ms: excess.as_millis() as i64,
                },
            );
        } else if busy > STALL {
            self.push(
                now_ms,
                EventKind::FeedStalled {
                    ms: busy.as_millis() as i64,
                },
            );
        }
        let warmed = self
            .ready_at
            .is_some_and(|start| at.saturating_duration_since(start) > WARMUP);
        let mut markets = HashSet::new();
        let mut added = 0;
        let mut receipts = receipts.into_iter().peekable();
        while let Some(receipt) = receipts.next() {
            match receipt {
                Receipt::Created {
                    uid,
                    coin,
                    created_ms,
                    closed,
                } => {
                    self.awaiting_reset = false;
                    let seen = self.seen(uid, now_ms);
                    if std::mem::replace(&mut seen.created, true) {
                        continue;
                    }
                    let (delay, skew_ms) = turn.delay(created_ms);
                    if !warmed
                        || excess > STALL
                        || busy > STALL
                        || closed
                        || created_ms <= 0
                        || delay < LATE_MS
                    {
                        continue;
                    }
                    seen.reported = true;
                    self.push(
                        now_ms,
                        EventKind::FirstSeen {
                            uid,
                            coin: Arc::from(coin),
                            created_ms,
                            with_new_market: false,
                            skew_ms,
                        },
                    );
                    added += 1;
                }
                Receipt::Removed { uid, terminal } => {
                    let mut count = 1;
                    let mut open = !terminal;
                    let mut reported = Vec::new();
                    self.remove(uid, &mut reported);
                    while let Some(&Receipt::Removed { uid, terminal }) = receipts.peek() {
                        receipts.next();
                        count += 1;
                        open |= !terminal;
                        self.remove(uid, &mut reported);
                    }
                    let restart = std::mem::take(&mut self.awaiting_reset);
                    if open && restart {
                        self.push(now_ms, EventKind::OrderSetReset { count });
                        added += 1;
                    } else {
                        // OrderNotFound also removes open orders. Keep ordinary facts until
                        // the adjacent lifecycle drain can confirm a process change.
                        self.last_removals = open.then_some(RemovalBatch {
                            at_ms: now_ms,
                            count,
                            trailing_events: 0,
                        });
                        for uid in reported {
                            self.push(now_ms, EventKind::Removed { uid });
                            added += 1;
                        }
                    }
                }
                Receipt::Snapshot => {
                    self.awaiting_reset = false;
                    self.last_order_set_ms = Some(now_ms);
                }
                Receipt::GapsChanged(active) => self.observe_gap(now_ms, active),
                Receipt::NewMarkets(names) => markets.extend(names.iter().map(String::as_str)),
            }
        }
        if !markets.is_empty() {
            for event in self.events.iter_mut().rev().take(added) {
                if let EventKind::FirstSeen {
                    coin,
                    with_new_market,
                    ..
                } = &mut event.kind
                {
                    *with_new_market = markets.contains(coin.as_ref());
                }
            }
        }
        if let Some(sample) = sample {
            if let Some(active) = sample.initial_gap {
                self.observe_gap(now_ms, active);
            }
            self.observe_waiting(now_ms, sample.waiting);
        }
    }

    /// A parked order can be reported before its first Created arrives.
    fn seen(&mut self, uid: u64, now_ms: i64) -> &mut Seen {
        let oldest = self.oldest_seen_ms.get_or_insert(now_ms);
        *oldest = (*oldest).min(now_ms);
        self.known.entry(uid).or_insert(Seen {
            at_ms: now_ms,
            created: false,
            reported: false,
        })
    }

    /// Stop tracking every removed uid, keeping detail only for previously reported orders.
    fn remove(&mut self, uid: u64, reported: &mut Vec<u64>) {
        if self.known.remove(&uid).is_some_and(|seen| seen.reported) {
            reported.push(uid);
        }
    }

    /// Only compare confirmed queue snapshots, so an unavailable one cannot release orders.
    fn observe_waiting(&mut self, now_ms: i64, mut queue: Waiting) {
        let mut previous = std::mem::take(&mut self.waiting);
        for order in &queue.orders {
            let since_ms = if let Some((_, since)) = previous.remove(&order.uid) {
                since
            } else {
                self.seen(order.uid, now_ms).reported = true;
                self.push(
                    now_ms,
                    EventKind::Waiting {
                        uid: order.uid,
                        coin: order.coin.clone(),
                        created_ms: None,
                    },
                );
                now_ms
            };
            self.waiting
                .insert(order.uid, (order.coin.clone(), since_ms));
        }
        // A missing name in a truncated list is not proof of a release.
        if queue.count == queue.orders.len() {
            for (uid, (coin, _)) in previous {
                self.push(now_ms, EventKind::Released { uid, coin });
            }
        }
        // A worker can read after another change. Keep the counts and displayed names at the press.
        queue.orders.truncate(DISPLAYED_WAITING);
        queue.orders.shrink_to_fit();
        self.record_queue(now_ms, Some(queue));
    }

    /// A new client has no evidence until it reads its own replica.
    pub(super) fn end_observation(&mut self, now_ms: i64) {
        self.observe_gap(now_ms, false);
        self.record_queue(now_ms, None);
        // Carry the start on the event itself: it may already be outside the retained tail.
        for (uid, (coin, since_ms)) in std::mem::take(&mut self.waiting) {
            self.push(
                now_ms,
                EventKind::WaitInterrupted {
                    uid,
                    coin,
                    since_ms,
                },
            );
        }
    }

    /// Retain only changes so a stable queue survives arbitrarily many ordinary turns.
    fn record_queue(&mut self, now_ms: i64, queue: Option<Waiting>) {
        if self.queues.back().and_then(|(_, old)| old.as_ref()) != queue.as_ref() {
            if self.queues.len() == MAX_EVENTS {
                self.queues.pop_front();
            }
            self.queues.push_back((now_ms, queue));
        }
    }

    /// Preserve short gaps even if both edges arrived before the same drain.
    fn observe_gap(&mut self, now_ms: i64, active: bool) {
        if let Some(gap) = self.order_gaps.back_mut().filter(|g| g.until_ms.is_none()) {
            if !active {
                gap.until_ms = Some(now_ms);
            }
        } else if active {
            if self.order_gaps.len() == MAX_EVENTS {
                self.order_gaps.pop_front();
            }
            self.order_gaps.push_back(OrderGap {
                since_ms: now_ms,
                until_ms: None,
            });
        }
    }

    /// Copy the bounded ring, sharing each immutable symbol with its event.
    pub(super) fn snapshot(&mut self, now_ms: i64) -> HistorySnapshot {
        self.prune(now_ms);
        // A backward clock step can leave an expired run behind a newer front.
        self.events
            .retain(|e| e.at_ms >= now_ms.saturating_sub(WINDOW_MS));
        HistorySnapshot {
            waiting: self
                .queues
                .iter()
                .rev()
                .find(|(at, _)| *at <= now_ms)
                .and_then(|(_, queue)| queue.clone()),
            order_gaps: self
                .order_gaps
                .iter()
                .copied()
                .filter(|g| {
                    g.since_ms <= now_ms
                        && g.until_ms
                            .is_none_or(|end| end >= now_ms.saturating_sub(WINDOW_MS))
                })
                .map(|mut g| {
                    g.until_ms = g.until_ms.filter(|&end| end <= now_ms);
                    g
                })
                .collect(),
            complete_from_ms: self
                .complete_from_ms
                .map(|at| at.clamp(now_ms.saturating_sub(WINDOW_MS), now_ms)),
            unwatched: Vec::new(),
            grace_intervals: self
                .grace
                .iter()
                .filter(|g| g.from_ms <= now_ms)
                .map(|g| GraceInterval {
                    from_ms: g.from_ms.max(now_ms.saturating_sub(WINDOW_MS)),
                    to_ms: g.to_ms.min(now_ms),
                })
                .collect(),
            last_order_set_ms: self.last_order_set_ms.filter(|&at| at <= now_ms),
            events: self
                .events
                .iter()
                .filter(|e| e.at_ms <= now_ms)
                .cloned()
                .collect(),
        }
    }
}

/// Read terminal receipts for the last half hour without involving the session thread.
pub fn snapshot(core: CoreId, now_ms: i64) -> HistorySnapshot {
    feed_record::current(core)
        .and_then(|handle| handle.read_orders(now_ms))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
