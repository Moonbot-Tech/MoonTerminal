//! Per-core feed epochs and the terminal's optional in-memory recorder.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use moonproto::{Event, LifecycleEvent};

use super::history::{HistorySnapshot, OrderHistory, Turn, Unwatched, WINDOW_MS};
use super::link_drops::{DropSnapshot, LinkDrops};
use crate::feed::live::parked::Observation;
use crate::session::CoreId;
use crate::util::now_unix_ms_i64;

/// Previous drain advanced only by time legitimately spent waiting.
pub(crate) struct TurnClock {
    since: Instant,
    previous: Option<(Instant, i64)>,
    excess: Duration,
}

impl TurnClock {
    /// An early wake only spends the actual wait. Preserve work before the wait.
    pub(crate) fn waited(&mut self, start: Instant, end: Instant, asked: Duration) {
        let slept = end.saturating_duration_since(start);
        self.since += slept.min(asked);
        self.excess = slept.saturating_sub(asked);
    }

    /// Start the next interval with no inherited scheduler delay.
    pub(crate) fn drain(&mut self, at: Instant, now_ms: i64, ping: Option<(i64, i64)>) -> Turn {
        let since = std::mem::replace(&mut self.since, at);
        let suspended =
            self.previous
                .replace((at, now_ms))
                .map_or(Duration::ZERO, |(instant, wall)| {
                    Duration::from_millis(now_ms.saturating_sub(wall).max(0) as u64)
                        .saturating_sub(at.saturating_duration_since(instant))
                });
        Turn {
            now_ms,
            at,
            busy: at.saturating_duration_since(since),
            excess: std::mem::take(&mut self.excess).max(suspended),
            skew_ms: ping
                .map(|(delta, minutes)| delta.saturating_sub(minutes.saturating_mul(60_000))),
            delta_ms: ping.map(|(delta, _)| delta),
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
    gap_start: Option<i64>,
    rebuilding: bool,
    unwatched: Vec<Unwatched>,
    ready: bool,
    orders: OrderHistory,
    drops: LinkDrops,
}

impl CoreHistory {
    /// Clip completed and ongoing gaps to the report window even during a long retirement.
    fn gaps(&mut self, now_ms: i64) -> Vec<Unwatched> {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        self.unwatched.retain(|gap| gap.to_ms > cutoff);
        self.unwatched
            .iter()
            .copied()
            .chain(self.gap_start.map(|from_ms| Unwatched {
                from_ms,
                to_ms: now_ms,
            }))
            .filter_map(|gap| {
                let from_ms = gap.from_ms.max(cutoff);
                let to_ms = gap.to_ms.min(now_ms);
                (from_ms < to_ms).then_some(Unwatched { from_ms, to_ms })
            })
            .collect()
    }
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
    let fingerprint = fingerprint(cores.hasher(), endpoint_key);
    let inner = cores
        .get(&core)
        .map(|h| h.inner.clone())
        .unwrap_or_default();
    let mut state = inner.lock().ok()?;
    let prices_ms =
        if let Some(previous) = cores.get(&core).filter(|h| h.fingerprint == fingerprint) {
            state.orders.end_observation(now_ms);
            if !state.retired && state.ready {
                state.drops.status(now_ms, true, false);
            }
            previous.prices_ms.load(Ordering::Relaxed)
        } else {
            state.unwatched.clear();
            state.gap_start = Some(now_ms);
            state.orders = OrderHistory::new(now_ms);
            state.drops = LinkDrops::default();
            0
        };
    state.epoch = state.epoch.wrapping_add(1);
    state.ready = false;
    state.retired = false;
    state.rebuilding = false;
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

/// Match the parsed endpoint used by session reconnection, including cosmetic edits.
fn fingerprint(hasher: &impl BuildHasher, (endpoint, key): (&str, &str)) -> u64 {
    hasher.hash_one((crate::config::parse_endpoint_override(endpoint), key))
}

/// Inactive cores have no feed to discard evidence when their connection changes.
pub(crate) fn forget_missing(configured: &[crate::config::ServerConfig]) {
    if let Some(registry) = CORES.get() {
        retain_configured(
            registry,
            configured
                .iter()
                .map(|s| (s.id, (s.endpoint_override.as_str(), s.key.expose()))),
        );
    }
}

/// A disabled core can be deleted or assigned a different endpoint before it runs again.
fn retain_configured<'a>(
    registry: &Registry,
    configured: impl IntoIterator<Item = (CoreId, (&'a str, &'a str))>,
) {
    if let Ok(mut cores) = registry.lock() {
        let expected: HashMap<_, _> = configured
            .into_iter()
            .map(|(id, key)| (id, fingerprint(cores.hasher(), key)))
            .collect();
        cores.retain(|id, handle| expected.get(id) == Some(&handle.fingerprint));
    }
}

/// Copy handles first so a busy feed never blocks registry lookups during a snapshot.
pub(super) fn all_drops(registry: &Registry, now_ms: i64) -> Vec<(CoreId, DropSnapshot)> {
    let Ok(cores) = registry.lock() else {
        return Vec::new();
    };
    let handles: Vec<_> = cores
        .iter()
        .map(|(&id, handle)| (id, handle.clone()))
        .collect();
    drop(cores);
    handles
        .into_iter()
        .filter_map(|(id, handle)| Some((id, handle.read_drops(now_ms)?)))
        .collect()
}

/// Only a terminal with recording enabled has feed evidence to publish.
pub(super) fn registered_drops(now_ms: i64) -> Vec<(CoreId, DropSnapshot)> {
    CORES
        .get()
        .map(|registry| all_drops(registry, now_ms))
        .unwrap_or_default()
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
        self.retire_at(now_unix_ms_i64());
    }

    /// Stop timing an outage exactly when observation stops.
    fn retire_at(&self, now_ms: i64) {
        self.write(|state| {
            state.drops.close(now_ms, true);
            state.orders.end_observation(now_ms);
            state.gap_start.get_or_insert(now_ms);
            state.retired = true;
        });
    }

    /// Each retry creates another client, even if the feed handle survives.
    pub(crate) fn begin_client(&self) -> TurnClock {
        self.write(|state| {
            state.orders.end_observation(now_unix_ms_i64());
            state.orders.fresh_client();
        });
        TurnClock {
            since: Instant::now(),
            previous: None,
            excess: Duration::ZERO,
        }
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

    /// An intentional resubscription has no loss edge, even during its initial handshake.
    pub(crate) fn rebuilding(&self) {
        self.write(|state| state.rebuilding = true);
    }

    /// An actual failed attempt ends a deliberate rebuild too.
    pub(crate) fn failed(&self, now_ms: i64) {
        self.write(|state| state.rebuilding = false);
        self.status(now_ms, false);
    }

    /// Link accounting follows every Ready edge, even if the order map survived it.
    pub(crate) fn status(&self, now_ms: i64, ready: bool) {
        self.write(|state| {
            if state.rebuilding && !ready {
                return;
            }
            state.rebuilding = false;
            state.drops.status(now_ms, state.ready, ready);
            state.ready = ready;
            if ready {
                if let Some(from_ms) = state.gap_start.take().filter(|&start| start < now_ms) {
                    state
                        .unwatched
                        .retain(|gap| gap.to_ms > now_ms.saturating_sub(WINDOW_MS));
                    state.unwatched.push(Unwatched {
                        from_ms,
                        to_ms: now_ms,
                    });
                }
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
        (self.epoch == state.epoch).then(|| {
            let mut snapshot = state.drops.snapshot(now_ms);
            snapshot.unwatched = state.gaps(now_ms);
            snapshot
        })
    }

    /// Record the drain and any refreshed waiting list before publication gates or filtering.
    pub(crate) fn observe(&self, turn: Turn, events: &[Event], sample: Option<Observation>) {
        self.write(|state| state.orders.drain(turn, events, sample));
    }

    /// A concurrent respawn must not return another endpoint's history to an old reader.
    pub(super) fn read_orders(&self, now_ms: i64) -> Option<HistorySnapshot> {
        let mut state = self.inner.lock().ok()?;
        (self.epoch == state.epoch).then(|| {
            let mut snapshot = state.orders.snapshot(now_ms);
            snapshot.unwatched = state.gaps(now_ms);
            snapshot
        })
    }
}

#[cfg(test)]
mod tests;
