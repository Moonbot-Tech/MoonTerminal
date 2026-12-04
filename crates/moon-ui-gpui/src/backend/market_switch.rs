//! Cores that changed market — exchange, spot currency or Hyperliquid DEX — handed from the
//! session to every window's chart tabs (MoonBot 7.73 N11 `LifecycleEvent::MarketChanged`).
//!
//! A chart of such a core shows a market the core no longer has, and MoonBot asks clients to drop
//! that selection. The session drains each change once, but every group's `ChartTabs` must see it,
//! so the backend keeps a short numbered log that each reader follows by its own last sequence.

use crate::Backend;
use moon_core::session::CoreId;

/// Entries kept in the log. A reader falls behind only while its window is not processing backend
/// notifications at all; past this many switches in that time the oldest are no longer replayed.
const MARKET_SWITCH_LOG_LEN: usize = 64;

impl Backend {
    /// Append the cores the session reported as having changed market.
    ///
    /// Args:
    ///     cores: Cores drained from `SessionManager::take_market_switches`.
    pub(crate) fn note_market_switches(&mut self, cores: Vec<CoreId>) {
        for core in cores {
            self.market_switch_seq += 1;
            self.market_switch_log.push((self.market_switch_seq, core));
            // The fallback ticker is cached while its core stays connected, so it would keep
            // naming the old market; dropping it lets the next refresh pick from the new list.
            if self
                .header_ticker_default
                .as_ref()
                .is_some_and(|(cached, _)| *cached == core)
            {
                self.header_ticker_default = None;
            }
            // So is a ticker the user picked on that core: its market is gone, and the price
            // would read empty until picked again. Dropped, it falls back to the default.
            if let Some(uid) = self.uid_of(core)
                && self
                    .layout
                    .header_ticker
                    .as_ref()
                    .is_some_and(|sel| sel.core_uid == uid)
            {
                self.layout.header_ticker = None;
                self.layout_dirty = true;
            }
        }
        let excess = self
            .market_switch_log
            .len()
            .saturating_sub(MARKET_SWITCH_LOG_LEN);
        self.market_switch_log.drain(..excess);
    }

    /// Sequence of the newest market switch; a new reader starts here so it replays nothing.
    pub(crate) fn market_switch_seq(&self) -> u64 {
        self.market_switch_seq
    }

    /// The cores that changed market after `seen`, oldest first, with the sequence to remember.
    ///
    /// Args:
    ///     seen: The reader's last processed sequence.
    ///
    /// Returns:
    ///     `(cores, newest sequence)`; the cores are empty when nothing new arrived.
    pub(crate) fn market_switches_after(&self, seen: u64) -> (Vec<CoreId>, u64) {
        let cores = self
            .market_switch_log
            .iter()
            .filter(|(seq, _)| *seq > seen)
            .map(|(_, core)| *core)
            .collect();
        (cores, self.market_switch_seq)
    }
}
