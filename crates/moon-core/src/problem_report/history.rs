//! What happened to the orders of each core during the last half hour.

use std::collections::{HashMap, VecDeque};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use moonproto::Event;
use moonproto::state::{MarketsEvent, OrderEvent};

use super::link_drops::{DropSnapshot, LinkDrops};
use crate::feed::live::parked::ParkedOrder;
use crate::session::CoreId;
use crate::util::now_unix_ms_i64;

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

/// Read creation from the entry leg, the same anchor the session clock estimator uses.
fn receipt(event: &Event) -> Option<Receipt<'_>> {
    match event {
        Event::Order(OrderEvent::Created(order)) => Some(Receipt::Created {
            uid: order.uid,
            coin: &order.market_name,
            created_ms: order.buy_order.create_time().unix_millis(),
            closed: order.job_is_done,
        }),
        Event::Order(OrderEvent::Removed(order)) => Some(Receipt::Removed(order.uid)),
        Event::Order(OrderEvent::Snapshot) => Some(Receipt::Snapshot),
        Event::Markets(MarketsEvent::NewMarketsAdded { .. }) => Some(Receipt::NewMarkets),
        _ => None,
    }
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
        let gap = self
            .last_drain_ms
            .replace(now_ms)
            .map(|last| now_ms.saturating_sub(last));
        let stalled = gap.filter(|&ms| ms > STALL_MS);
        if let Some(ms) = stalled {
            self.push(now_ms, EventKind::FeedStalled { ms });
        }
        let warmed = self
            .ready_ms
            .is_some_and(|at| now_ms.saturating_sub(at) > WARMUP_MS);
        let mut new_markets = false;
        let mut added = 0;
        for receipt in receipts {
            let kind = match receipt {
                Receipt::Created {
                    uid,
                    coin,
                    created_ms,
                    closed,
                } => {
                    let std::collections::hash_map::Entry::Vacant(slot) = self.known.entry(uid)
                    else {
                        continue;
                    };
                    slot.insert(Seen { at_ms: now_ms });
                    self.oldest_seen_ms.get_or_insert(now_ms);
                    let corrected = created_ms.saturating_sub(skew_ms.unwrap_or_default());
                    if !warmed
                        || stalled.is_some()
                        || closed
                        || created_ms <= 0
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
                            if let EventKind::FirstSeen {
                                with_new_market, ..
                            } = &mut event.kind
                            {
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
                self.push(
                    now_ms,
                    EventKind::Waiting {
                        uid: order.uid,
                        coin: order.coin.clone(),
                        created_ms: order.created_ms,
                    },
                );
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
            complete_from_ms: self
                .complete_from_ms
                .map(|at| at.max(now_ms.saturating_sub(WINDOW_MS))),
            last_order_set_ms: self.last_order_set_ms,
            events: self.events.iter().cloned().collect(),
        }
    }
}

/// The station leaves the registry uninitialized and never receives a handle.
static CORES: OnceLock<Registry> = OnceLock::new();
pub(super) type Registry = Mutex<HashMap<CoreId, Arc<HistoryHandle>>>;

/// Start collecting feed facts for the terminal process.
pub fn enable() {
    CORES.get_or_init(Registry::default);
}

/// One lock serializes feed replacement with the retiring thread's last observation.
#[derive(Default)]
struct CoreHistory {
    epoch: u64,
    orders: OrderHistory,
    drops: LinkDrops,
}

/// A feed owns one epoch across all its retries. Its session publishes skew without locking.
pub(crate) struct HistoryHandle {
    fingerprint: u64,
    epoch: u64,
    inner: Arc<Mutex<CoreHistory>>,
    skew_ms: AtomicI64,
    prices_ms: AtomicI64,
}

/// The estimator accepts only plausible clock offsets, so this value cannot be an estimate.
const NO_ESTIMATE: i64 = i64::MIN;

/// Attach synchronously before spawning, so a slow old thread cannot displace its successor.
pub(crate) fn attach(core: CoreId, endpoint_key: (&str, &str)) -> Option<Arc<HistoryHandle>> {
    register(CORES.get()?, core, endpoint_key, now_unix_ms_i64())
}

/// Keep only a process-local fingerprint of the endpoint override and actual dial key.
pub(super) fn register(
    registry: &Registry,
    core: CoreId,
    endpoint_key: (&str, &str),
    now_ms: i64,
) -> Option<Arc<HistoryHandle>> {
    let mut cores = registry.lock().ok()?;
    let fingerprint = cores.hasher().hash_one(endpoint_key);
    let inner = cores
        .get(&core)
        .map(|h| h.inner.clone())
        .unwrap_or_default();
    let mut state = inner.lock().ok()?;
    let prices_ms =
        if let Some(previous) = cores.get(&core).filter(|h| h.fingerprint == fingerprint) {
            previous.prices_ms.load(Ordering::Relaxed)
        } else {
            state.orders = OrderHistory {
                complete_from_ms: Some(now_ms),
                ..OrderHistory::default()
            };
            state.drops = LinkDrops::default();
            0
        };
    state.epoch = state.epoch.wrapping_add(1);
    state.orders.status(now_ms, false);
    let epoch = state.epoch;
    drop(state);
    let handle = Arc::new(HistoryHandle {
        fingerprint,
        epoch,
        inner,
        skew_ms: AtomicI64::new(NO_ESTIMATE),
        prices_ms: AtomicI64::new(prices_ms),
    });
    cores.insert(core, handle.clone());
    Some(handle)
}

/// Release a removed core, including its endpoint fingerprint.
pub(crate) fn forget(core: CoreId) {
    if let Some(mut cores) = CORES.get().and_then(|registry| registry.lock().ok()) {
        cores.remove(&core);
    }
}

/// Take a cheap reference and release the registry before copying any events.
pub(super) fn current(core: CoreId) -> Option<Arc<HistoryHandle>> {
    CORES.get()?.lock().ok()?.get(&core).cloned()
}

/// Read terminal receipts for the last half hour without involving the session thread.
pub fn snapshot(core: CoreId, now_ms: i64) -> HistorySnapshot {
    current(core)
        .and_then(|handle| handle.read_orders(now_ms))
        .unwrap_or_default()
}

impl HistoryHandle {
    /// Only the active feed can mutate the retained ring.
    fn write(&self, apply: impl FnOnce(&mut CoreHistory)) {
        if let Ok(mut state) = self.inner.lock() {
            if self.epoch == state.epoch {
                apply(&mut state);
            }
        }
    }

    /// Invalidate a retiring feed before its command channels close.
    pub(crate) fn retire(&self) {
        self.write(|state| state.epoch = state.epoch.wrapping_add(1));
    }

    /// Copy an adopted correction, including a confirmed return to zero.
    pub(crate) fn adopt_clock(&self, skew_ms: f64) {
        self.skew_ms.store(skew_ms as i64, Ordering::Relaxed);
    }

    /// Use the same Ready edge for link accounting and the order grace period.
    pub(crate) fn status(&self, now_ms: i64, ready: bool) {
        self.write(|state| {
            state
                .drops
                .status(now_ms, state.orders.ready_ms.is_some(), ready);
            state.orders.status(now_ms, ready);
        });
    }

    /// Serialize the price stamp with its transfer to a replacement feed.
    pub(crate) fn prices_updated(&self, now_ms: i64) {
        self.write(|_| self.prices_ms.store(now_ms, Ordering::Relaxed));
    }

    /// A new endpoint has no price evidence until it sends its own update.
    pub(super) fn last_prices_ms(&self) -> Option<i64> {
        let at = self.prices_ms.load(Ordering::Relaxed);
        (at > 0).then_some(at)
    }

    /// Copy the connection ring only while this handle still represents the requested core.
    pub(super) fn read_drops(&self, now_ms: i64) -> Option<DropSnapshot> {
        let mut state = self.inner.lock().ok()?;
        (self.epoch == state.epoch).then(|| state.drops.snapshot(now_ms))
    }

    /// Read each protocol event once, before publication gates or filtering.
    pub(crate) fn observe(&self, now_ms: i64, events: &[Event], waiting: Option<Vec<ParkedOrder>>) {
        self.record(now_ms, events.iter().filter_map(receipt), waiting);
    }

    /// Sample the adopted clock once so every order in the drain uses the same estimate.
    fn record<'a>(
        &self,
        now_ms: i64,
        receipts: impl IntoIterator<Item = Receipt<'a>>,
        waiting: Option<Vec<ParkedOrder>>,
    ) {
        let skew = self.skew_ms.load(Ordering::Relaxed);
        self.write(|state| {
            state.orders.observe(
                now_ms,
                receipts,
                waiting,
                (skew != NO_ESTIMATE).then_some(skew),
            );
        });
    }

    /// A concurrent respawn must not return another endpoint's history to an old reader.
    fn read_orders(&self, now_ms: i64) -> Option<HistorySnapshot> {
        let mut state = self.inner.lock().ok()?;
        (self.epoch == state.epoch).then(|| state.orders.snapshot(now_ms))
    }
}

#[cfg(test)]
mod tests;
