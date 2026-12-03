//! What a core would load if it were switched to Compact (extreme RAM savings) mode.
//!
//! A Compact core loads only the markets its checked strategies' whitelists name, at most 400 of
//! them (MoonBot's own hint for the mode says so), and with no whitelisted coin at all it keeps
//! only its reference BTC market. The switch dialog reads this summary to warn before the core
//! restarts into a mode where its strategies would see nothing, or not all they name.

use super::StrategyRow;

/// The most markets a Compact core loads from the whitelists.
pub const COMPACT_MARKET_LIMIT: usize = 400;

/// The whitelists of a core's checked strategies, as Compact mode would read them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactWhitelist {
    /// Checked strategies.
    pub checked: usize,
    /// Checked strategies whose whitelist names at least one entry.
    pub with_list: usize,
    /// Distinct plain coin entries across those whitelists, case-folded.
    pub coins: usize,
    /// Distinct entries with a `*` wildcard: each may match many markets, so `coins` is then only
    /// a lower bound of what the core loads.
    pub masks: usize,
}

impl CompactWhitelist {
    /// Whether the core would load no whitelisted market at all — only its reference BTC.
    pub fn loads_nothing(&self) -> bool {
        self.coins == 0 && self.masks == 0
    }

    /// Whether the plain entries alone pass the limit, so the core drops some of them.
    pub fn over_limit(&self) -> bool {
        self.coins > COMPACT_MARKET_LIMIT
    }
}

/// Summarise the whitelists of `strategies`' checked rows.
///
/// Args:
///     strategies: The core's strategy rows, as the store keeps them.
///
/// Returns:
///     Counts of checked strategies, of those with a whitelist, and of distinct entries.
pub fn compact_whitelist(strategies: &[StrategyRow]) -> CompactWhitelist {
    let mut out = CompactWhitelist::default();
    let mut coins = std::collections::BTreeSet::new();
    let mut masks = std::collections::BTreeSet::new();
    for row in strategies.iter().filter(|row| row.checked) {
        out.checked += 1;
        let list = row
            .fields
            .iter()
            .find(|(name, _)| name == crate::feed::FIELD_COINS_WHITE_LIST)
            .map(|(_, value)| value.as_str())
            .unwrap_or_default();
        let mut any = false;
        for entry in crate::symbol::split_coin_list(list) {
            any = true;
            let entry = entry.to_ascii_uppercase();
            if entry.contains('*') {
                masks.insert(entry);
            } else {
                coins.insert(entry);
            }
        }
        if any {
            out.with_list += 1;
        }
    }
    out.coins = coins.len();
    out.masks = masks.len();
    out
}

#[cfg(test)]
mod tests;
