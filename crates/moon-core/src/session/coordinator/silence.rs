//! Which market providers are Ready yet deliver no trades.
//!
//! Provider election (`election::elect`) moves a group's tape only when its provider stops being
//! Ready. A core can stay Ready and still send its subscribed client nothing: #1650 had one Binance
//! core whose own MoonBot window with «Терминал» and «Full Proxy» drew no crosses either, while its
//! sibling did. Whichever of the two reached Ready first in a fresh terminal held the seat for the
//! terminal's whole life, and every Binance chart stayed empty.
//!
//! This module watches each provider that subscribes to its core's whole trade stream and marks it
//! silent when no trade arrived for [`SILENCE_LIMIT`]. A silent core is not excluded: the election
//! ranks it after the other Ready cores of its own kind (full or Compact, `election::rank`), so it
//! keeps the seat when no such core is Ready, and a group whose every core is quiet settles
//! instead of rotating. A Compact split is not affected: its owners keep only their own markets'
//! trades and are not watched, and the split takes every Ready Compact core as before.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::session::CoreId;

/// How long a provider may deliver no trade before its group prefers another Ready core of its kind.
///
/// A provider subscribes to its core's WHOLE trade stream, every market the core holds, so on a
/// listed exchange this is many trades a second; half a minute of nothing is not a quiet market.
/// It is long enough to ride out a core's own exchange reconnect and short enough that a terminal
/// started on a silent core fills its charts within the first minute. On a venue whose whole stream
/// can be quiet that long (a Compact core with a few markets, a thin DEX book) the cost of a false
/// mark is bounded: one provider switch per core of the group, then the group stays put.
pub(crate) const SILENCE_LIMIT: Duration = Duration::from_secs(30);

/// The last trade mark seen from one provider and since when it has not changed.
#[derive(Debug, Clone, Copy)]
struct Watch {
    /// Newest per-market trade stamp of the core's client (`MarketSource::trade_tail_mark`).
    mark: Option<i64>,
    /// When `mark` last changed, or when this watch started.
    since: Instant,
}

/// Silence tracking across election passes.
#[derive(Debug, Default)]
pub(crate) struct SilentProviders {
    /// Providers being watched this pass, with their last mark.
    watch: HashMap<CoreId, Watch>,
    /// Cores marked silent. A core leaves the set when it delivers a trade while still watched,
    /// when its feed is rebuilt ([`Self::forget`]) or when it leaves the session. An account-only
    /// core receives no trades, so it cannot prove itself while another core holds the seat; the
    /// mark only orders it after its siblings and never keeps it from serving alone.
    silent: HashSet<CoreId>,
}

impl SilentProviders {
    /// Whether the election should rank `core` after its group's other Ready cores of its kind.
    pub(crate) fn is_silent(&self, core: CoreId) -> bool {
        self.silent.contains(&core)
    }

    /// Record one pass's trade mark of a provider that holds its core's whole trade stream.
    ///
    /// Args:
    ///     core: The watched provider.
    ///     mark: Its newest trade stamp now; `None` while its client lists no market.
    ///     now: This pass's time.
    pub(crate) fn observe(&mut self, core: CoreId, mark: Option<i64>, now: Instant) {
        let Some(watch) = self.watch.get_mut(&core) else {
            // The first pass only sets the baseline: a stamp left over from an earlier role is not
            // a trade of this one.
            self.watch.insert(core, Watch { mark, since: now });
            return;
        };
        // Any change counts, not only a rise: MoonProto stamps with its client's own clock, which
        // starts near zero again when the feed reconnects inside one connection slot with a new
        // client — a rise-only test would read that client's trades as silence. A market leaving
        // the catalog with the newest stamp reads as one false trade, which only restarts the
        // window.
        if mark != watch.mark {
            watch.mark = mark;
            watch.since = now;
            if self.silent.remove(&core) {
                log::info!(
                    "market provider core {} delivers trades again",
                    crate::feed::core_label(core)
                );
            }
            return;
        }
        if now.saturating_duration_since(watch.since) >= SILENCE_LIMIT && self.silent.insert(core) {
            log::warn!(
                "market provider core {} delivered no trade for {} s while Ready; its group \
                 prefers another Ready core of its kind",
                crate::feed::core_label(core),
                SILENCE_LIMIT.as_secs()
            );
        }
    }

    /// Stop watching every core `keep` rejects, leaving its silent mark in place.
    ///
    /// A core that loses the seat or its readiness is not subscribed any more, so its next watch
    /// has to start from a fresh baseline.
    pub(crate) fn watch_only(&mut self, mut keep: impl FnMut(CoreId) -> bool) {
        self.watch.retain(|core, _| keep(*core));
    }

    /// Drop everything known about `core`: its feed was rebuilt, and the new client gets a fresh
    /// chance.
    pub(crate) fn forget(&mut self, core: CoreId) {
        self.watch.remove(&core);
        self.silent.remove(&core);
    }

    /// Forget cores that left the session.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(CoreId) -> bool) {
        self.watch.retain(|core, _| keep(*core));
        self.silent.retain(|core| keep(*core));
    }

    /// Move every watch back by `by`, as if that much time had passed without a trade — tests
    /// only, so a test of the whole session can step past [`SILENCE_LIMIT`] without sleeping.
    #[cfg(test)]
    pub(crate) fn backdate(&mut self, by: Duration) {
        for watch in self.watch.values_mut() {
            watch.since = watch.since.checked_sub(by).unwrap_or(watch.since);
        }
    }
}

#[cfg(test)]
mod tests;
