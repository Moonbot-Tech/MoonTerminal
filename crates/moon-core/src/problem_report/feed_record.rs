//! Per-core feed epochs and the terminal's optional in-memory recorder.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use moonproto::{Event, LifecycleEvent};

use super::history::{HistorySnapshot, OrderHistory, Turn};
use super::link_drops::{DropSnapshot, LinkDrops};
use crate::feed::live::parked::ParkedOrder;
use crate::session::CoreId;
use crate::util::now_unix_ms_i64;

/// Start of the busy part of this turn, including any oversleep.
pub(crate) struct TurnClock(Instant);

impl TurnClock {
    /// An early wake only spends the actual wait. Excess time counts against the feed.
    pub(crate) fn waited(&mut self, start: Instant, end: Instant, asked: Duration) {
        self.0 = start + asked.min(end.saturating_duration_since(start));
    }

    /// Without a wait, charge work since the last drain to this turn.
    pub(crate) fn drain(&mut self, at: Instant, now_ms: i64, skew_ms: Option<i64>) -> Turn {
        let since = std::mem::replace(&mut self.0, at);
        Turn {
            now_ms,
            at,
            busy: at.saturating_duration_since(since),
            skew_ms,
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
    retired: bool,
    ready: bool,
    orders: OrderHistory,
    drops: LinkDrops,
}

/// A feed owns one epoch across all its retries.
pub(crate) struct HistoryHandle {
    fingerprint: u64,
    epoch: u64,
    inner: Arc<Mutex<CoreHistory>>,
    prices_ms: AtomicI64,
}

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
            state.orders = OrderHistory::new(now_ms);
            state.drops = LinkDrops::default();
            0
        };
    state.epoch = state.epoch.wrapping_add(1);
    state.ready = false;
    state.retired = false;
    let epoch = state.epoch;
    drop(state);
    let handle = Arc::new(HistoryHandle {
        fingerprint,
        epoch,
        inner,
        prices_ms: AtomicI64::new(prices_ms),
    });
    cores.insert(core, handle.clone());
    Some(handle)
}

/// Reconcile with all configured ids, including cores in inactive groups.
pub(crate) fn forget_missing(configured: &[CoreId]) {
    if let Some(registry) = CORES.get() {
        retain_configured(registry, configured);
    }
}

/// A disabled core can be deleted later, when it no longer has a session to drop.
fn retain_configured(registry: &Registry, configured: &[CoreId]) {
    if let Ok(mut cores) = registry.lock() {
        cores.retain(|id, _| configured.contains(id));
    }
}

/// Take a cheap reference and release the registry before copying any events.
pub(super) fn current(core: CoreId) -> Option<Arc<HistoryHandle>> {
    CORES.get()?.lock().ok()?.get(&core).cloned()
}

impl HistoryHandle {
    /// Only the active feed can mutate the retained ring.
    fn write(&self, apply: impl FnOnce(&mut CoreHistory)) {
        if let Ok(mut state) = self.inner.lock() {
            if self.epoch == state.epoch && !state.retired {
                apply(&mut state);
            }
        }
    }

    /// Keep a disabled core readable while shutting out late writes from its feed.
    pub(crate) fn retire(&self) {
        self.write(|state| state.retired = true);
    }

    /// Each retry creates another client, even if the feed handle survives.
    pub(crate) fn begin_client(&self) -> TurnClock {
        self.write(|state| state.orders.fresh_client());
        TurnClock(Instant::now())
    }

    /// A transport resume keeps the order map. Only a new world needs another grace period.
    pub(crate) fn lifecycle(&self, event: &LifecycleEvent) {
        match event {
            LifecycleEvent::Connected { fresh: true } => {
                self.write(|state| state.orders.fresh_client());
            }
            LifecycleEvent::ServerRestart => self.write(|state| state.orders.server_restarted()),
            _ => {}
        }
    }

    /// Link accounting follows every Ready edge, even if the order map survived it.
    pub(crate) fn status(&self, now_ms: i64, ready: bool) {
        self.write(|state| {
            state.drops.status(now_ms, state.ready, ready);
            state.ready = ready;
            if ready {
                state.orders.ready(now_ms, Instant::now());
            }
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
    pub(crate) fn observe(&self, turn: Turn, events: &[Event], waiting: Option<Vec<ParkedOrder>>) {
        self.write(|state| state.orders.drain(turn, events, waiting));
    }

    /// A concurrent respawn must not return another endpoint's history to an old reader.
    pub(super) fn read_orders(&self, now_ms: i64) -> Option<HistorySnapshot> {
        let mut state = self.inner.lock().ok()?;
        (self.epoch == state.epoch).then(|| state.orders.snapshot(now_ms))
    }
}

#[cfg(test)]
mod tests;
