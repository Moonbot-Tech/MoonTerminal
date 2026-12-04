//! What a Compact core can open and trade, when its provider lists more.
//!
//! Every core of an exchange group reads its catalog from the group's elected provider
//! (`session::coordinator::election`). A MoonBot core in extreme RAM savings mode — a "Compact"
//! core — loads only the markets its checked strategies' whitelists name, at most 400, so the
//! provider's catalog offers it markets it does not have, and the core drops an order for one
//! without an answer. The core's OWN snapshot is the authority on what it holds; this module
//! hands it to the readers that decide what a core is offered (Screener rows, coin-search
//! suggestions) and to the manual-order refusal.
//!
//! The provider-wide readers that caches key by provider — the coin search, `tradable_coins`
//! (which the whitelist distribution reads as the exchange's coins) — deliberately keep the
//! provider's catalog: narrowing them per core would hand one core of a provider another core's
//! cached list, and a coin a trader just whitelisted must still count as tradable before the
//! core loads it.

use super::MarketDataSource;
use crate::session::CoreId;

/// A Compact core's own market list, frozen at one snapshot.
pub struct CompactCatalog {
    snapshot: moonproto::MoonClientSnapshot,
}

impl CompactCatalog {
    /// Whether the core holds `market` — the exact core name, as the provider lists it.
    pub fn carries(&self, market: &str) -> bool {
        self.snapshot.markets().get(market).is_some()
    }
}

impl MarketDataSource {
    /// `core`'s own catalog when it must narrow what the provider lists: a Compact core whose own
    /// market list has arrived.
    ///
    /// `None` for a full core, for a core whose mode is not known (a build older than 7.73 N6
    /// never reports it — a full core), and while the core's own list is still empty: "not listed
    /// yet" is not "does not hold", and refusing then would block a core the moment it connects.
    pub fn compact_catalog(&self, core: CoreId) -> Option<CompactCatalog> {
        self.compact_catalog_with(core, None)
    }

    /// [`Self::compact_catalog`], with the last mode the caller knows standing in while the
    /// core's snapshot reports none.
    ///
    /// moonproto resets the Ping's mode to `None` on a hard reconnect until the next Ping; the
    /// core did not change modes in that gap (a mode change restarts its service), so a caller
    /// that remembers the mode (`CoreData::sys`, which keeps it across an in-session reconnect)
    /// passes it here and the gap does not reopen what the core cannot take.
    ///
    /// Args:
    ///     core: The core whose own list may narrow.
    ///     known_mode: The caller's last known `extreme_memory_mode` for this core, if any.
    pub fn compact_catalog_with(
        &self,
        core: CoreId,
        known_mode: Option<bool>,
    ) -> Option<CompactCatalog> {
        let snapshot = self.core_client(core)?.snapshot_versioned()?;
        let mode = snapshot.kernel_health().extreme_memory_mode.or(known_mode);
        narrows(mode, snapshot.markets().market_count()).then_some(CompactCatalog { snapshot })
    }
}

/// Whether a core's own catalog narrows its provider's: it reported Compact mode and has listed
/// at least one market.
///
/// Args:
///     compact: The core's `extreme_memory_mode`, from its Ping or the caller's memory of it.
///     own_markets: How many markets the core's own snapshot lists.
fn narrows(compact: Option<bool>, own_markets: usize) -> bool {
    compact == Some(true) && own_markets > 0
}

#[cfg(test)]
mod tests;
