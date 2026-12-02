//! Loading a Compact core's newly whitelisted markets without a restart.
//!
//! A MoonBot core in extreme RAM savings mode — a "Compact" core — loads only the markets the
//! whitelists of its checked strategies name, up to 400. A coin added to such a whitelist stays
//! unknown to the running core until it is told to read the whitelists again: moonproto
//! `markets().expand_compact()`, MoonBot 7.73 N8 and later. The terminal asks for that by itself,
//! with no button: a whitelist saved on a Compact core means the trader wants those coins traded,
//! and a market the core never loaded can be neither shown nor traded.
//!
//! The trigger is the CORE-CONFIRMED strategy state (moonproto's `strategy_snapshots()` never holds
//! an edit the core has not echoed), so the core is asked only after it already has the whitelist
//! it will read — asking earlier would read the old list and add nothing. Whoever made the edit
//! does not matter, as long as this client follows the core's strategies (the connection's
//! strategies feed is on, as it is by default): the terminal, the Station or another MoonBot client
//! all end in the same confirmed state.

use std::collections::BTreeSet;

use crate::feed::{EngineActionKind, EngineActionResult};
use crate::symbol::split_coin_list;

/// The coins the whitelists of one core's checked strategies name, as the core last confirmed them.
///
/// Lives as long as one MoonProto client: a respawned client starts with a fresh baseline.
#[derive(Debug, Default)]
pub(super) struct WhitelistWatch {
    /// Upper-cased coins the core is known to have been asked about; `None` until a baseline.
    ///
    /// The first NON-EMPTY set is the baseline rather than an edit: the core loaded those markets
    /// at its start. An empty set never counts — moonproto clears its strategy list on a hard
    /// reconnect before the core resends it, and a Compact core with no whitelisted coin would
    /// have no markets at all, so an empty list is a list still arriving.
    seen: Option<BTreeSet<String>>,
    /// The baseline as it was before the request in flight, restored if that request fails so the
    /// next strategy change asks again instead of treating the coins as already loaded.
    before_request: Option<BTreeSet<String>>,
}

impl WhitelistWatch {
    /// Record the current whitelists and say whether the core should be asked to load new coins.
    ///
    /// Case-folded because the core matches a whitelist entry to a market case-insensitively, so
    /// re-spelling `btc` as `BTC` loads nothing new. A removal never asks: the core does not unload
    /// a market whose coin left the list, so there is nothing for it to do.
    ///
    /// Args:
    ///     whitelists: The raw `CoinsWhiteList` text of every CHECKED strategy; the core reads only
    ///         those, including checked strategies that have not started.
    ///     eligible: Whether this core can take the request — [`eligibility`]. `None` (not known
    ///         yet) keeps the baseline where it is, so the coins are still new on the next change.
    ///
    /// Returns:
    ///     `true` when the core is eligible and the whitelists name a coin the baseline does not.
    pub(super) fn observe<'a>(
        &mut self,
        whitelists: impl Iterator<Item = &'a str>,
        eligible: Option<bool>,
    ) -> bool {
        let now: BTreeSet<String> = whitelists
            .flat_map(split_coin_list)
            .map(str::to_ascii_uppercase)
            .collect();
        // An empty list is one still arriving (see `seen`) and leaves the baseline alone — also
        // after a baseline exists: the core unloads nothing, so the coins it was asked about stay
        // loaded, and the resent list must not read as new.
        if now.is_empty() {
            return false;
        }
        let Some(prev) = &self.seen else {
            self.seen = Some(now);
            return false;
        };
        match eligible {
            None => false,
            Some(false) => {
                self.seen = Some(now);
                false
            }
            Some(true) => {
                let gained = !now.is_subset(prev);
                if gained {
                    self.before_request = self.seen.replace(now);
                } else {
                    self.seen = Some(now);
                }
                gained
            }
        }
    }

    /// Settle the request [`Self::observe`] asked for: keep the new baseline on success, restore
    /// the one before it on failure, so the next strategy change asks for the same coins again.
    pub(super) fn settled(&mut self, success: bool) {
        if let Some(before) = self.before_request.take() {
            if !success {
                self.seen = Some(before);
            }
        }
    }
}

/// Oldest core build that knows the expansion request: MoonBot 7.73 N8 (`server_version` 773,
/// test-build letter `N`, number 8). The version reaches the wire as a flat number, so the letter
/// is what separates N8 from the N6/N7 builds that already report Compact in Ping.
const EXPAND_MIN_VERSION: u32 = 773;
const EXPAND_MIN_TEST_LETTER: char = 'N';
const EXPAND_MIN_TEST_NUMBER: u32 = 8;

/// Whether the core build takes `ExpandCompactMarkets`.
///
/// MoonProto warns against probing with an unknown Engine request — some older Linux builds crash
/// on one, and a Compact core is a Linux core — so a build that cannot be shown to be 7.73 N8 or
/// newer is never asked. That includes the 7.73 release (`Some("")`), which predates its N tests,
/// and a core that reported no letter at all.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N8")` for a test build.
pub(super) fn supports_expand(version: Option<u32>, suffix: Option<&str>) -> bool {
    match version {
        Some(v) if v > EXPAND_MIN_VERSION => true,
        Some(EXPAND_MIN_VERSION) => suffix
            .and_then(|s| s.trim().strip_prefix(EXPAND_MIN_TEST_LETTER))
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n >= EXPAND_MIN_TEST_NUMBER),
        _ => false,
    }
}

/// Whether the core runs Compact, remembered across the gap after a hard reconnect.
///
/// moonproto resets `extreme_memory_mode` to `None` when it reconnects and fills it again at the
/// first Ping; the core did not change modes in that gap — a mode change restarts its service,
/// which respawns this client — so the last value read stays the answer until a new one arrives.
#[derive(Debug, Default)]
pub(super) struct CompactFlag {
    last: Option<bool>,
}

impl CompactFlag {
    /// The core's mode from its retained Ping value, or the last one this client read; `None`
    /// before the first Ping of this client's life.
    pub(super) fn read(&mut self, health: &moonproto::state::KernelHealth) -> Option<bool> {
        if health.extreme_memory_mode.is_some() {
            self.last = health.extreme_memory_mode;
        }
        self.last
    }
}

/// Whether the core can be asked to load new whitelist coins now.
///
/// Args:
///     compact: [`CompactFlag::read`].
///     supports: [`supports_expand`] for this core's build.
///
/// Returns:
///     `None` while the mode is unknown, `Some(false)` for a full core or an older build,
///     `Some(true)` for a Compact core that knows the request.
pub(super) fn eligibility(compact: Option<bool>, supports: bool) -> Option<bool> {
    compact.map(|compact| compact && supports)
}

/// Whether an engine-action result reaches the toast queue.
///
/// A Compact expansion that added nothing is the ordinary answer to a whitelist edit that named
/// only markets the core already had. The terminal sent it unasked, so a toast for it would report
/// every whitelist save; it goes to the log instead. A failure and a real addition still toast.
///
/// Judged on the terminal's own projection rather than moonproto's event, which only moonproto can
/// construct, so the rule stays testable.
pub(super) fn toasts(r: &EngineActionResult) -> bool {
    !(r.success && r.kind == EngineActionKind::ExpandCompactMarkets { added: Some(0) })
}

#[cfg(test)]
mod tests;
