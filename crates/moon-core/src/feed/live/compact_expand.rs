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
//!
//! The opposite edit cannot be served the same way: the running core never unloads a market whose
//! coin left every checked whitelist. Only a process restart does (moonproto
//! `settings().request_core_restart()`, MoonBot 7.73 N10+, which rebuilds a Compact catalog from
//! the current whitelists), and a restart stops the core's strategies, so the terminal OFFERS it —
//! `WhitelistChange::unloaded` becomes a toast with a button — and never restarts by itself.

use std::collections::BTreeSet;

use crate::feed::{EngineActionKind, EngineActionResult};
use crate::symbol::split_coin_list;

/// The coins the whitelists of one core's checked strategies name, as the core last confirmed them.
///
/// Lives as long as one core process on one MoonProto client: a respawned client, and a restart
/// the client survives, start with a fresh baseline.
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
    /// Whether moonproto applied a FULL strategy snapshot during this client's life.
    ///
    /// A fresh client may see strategies before the core's full snapshot lands (the core sends it
    /// in reply to the client's own at connect); a list read then can lack strategies still to
    /// come, and a coin missing from it would read as a narrowing nobody's edit caused. Only a
    /// full snapshot replaces the whole list. moonproto never clears the list again during the
    /// client's life (it empties it only on a manual core-authoritative replacement, which this
    /// terminal does not send), so the flag is never reset. A gain is safe to act on from any
    /// list, a loss only from a complete one.
    complete: bool,
}

/// What one confirmed strategy change asks of a Compact core.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct WhitelistChange {
    /// The whitelists name a coin the core was never asked about: request an expansion.
    pub(super) expand: bool,
    /// Coins no checked whitelist names any more, upper-cased and sorted. The core keeps their
    /// markets until its process restarts, so the operator is offered a restart; empty when there
    /// is nothing to offer — no loss, an incomplete list, or a core that cannot restart on request.
    pub(super) unloaded: Vec<String>,
}

impl WhitelistWatch {
    /// Note that moonproto applied a full strategy snapshot (`StratEvent::SnapshotFull`): the list
    /// it now holds is the core's whole list, so a coin missing from it is really gone.
    pub(super) fn note_full_snapshot(&mut self) {
        self.complete = true;
    }

    /// Record the current whitelists and say what the core should be asked or offered.
    ///
    /// Case-folded because the core matches a whitelist entry to a market case-insensitively, so
    /// re-spelling `btc` as `BTC` loads nothing new. A removal never asks the core for anything —
    /// it does not unload a market whose coin left the list — but it is offered to the operator as
    /// a restart, the one thing that does unload it, when the core can restart on request.
    ///
    /// Args:
    ///     whitelists: The raw `CoinsWhiteList` text of every CHECKED strategy; the core reads only
    ///         those, including checked strategies that have not started.
    ///     eligible: Whether this core can take the expansion — [`eligibility`]. `None` (not known
    ///         yet) keeps the baseline where it is, so the coins are still new on the next change.
    ///     restartable: Whether the core restarts its process on request (MoonBot 7.73 N10+,
    ///         `feed::core_restart_supported`); without it a loss is recorded but not offered.
    ///
    /// Returns:
    ///     The expansion to request and the coins to offer a restart for.
    pub(super) fn observe<'a>(
        &mut self,
        whitelists: impl Iterator<Item = &'a str>,
        eligible: Option<bool>,
        restartable: bool,
    ) -> WhitelistChange {
        let now: BTreeSet<String> = whitelists
            .flat_map(split_coin_list)
            .map(str::to_ascii_uppercase)
            .collect();
        // An empty list leaves the baseline alone. Before the first one it is a list still
        // arriving; afterwards it is the operator unchecking everything, and the core still keeps
        // the coins it was asked about, so checking them again must not read as new. Neither case
        // touches `complete`.
        if now.is_empty() {
            return WhitelistChange::default();
        }
        let Some(prev) = &self.seen else {
            self.seen = Some(now);
            return WhitelistChange::default();
        };
        match eligible {
            None => WhitelistChange::default(),
            Some(false) => {
                self.seen = Some(now);
                WhitelistChange::default()
            }
            Some(true) => {
                let gained = !now.is_subset(prev);
                let unloaded: Vec<String> = if self.complete && restartable {
                    prev.difference(&now).cloned().collect()
                } else {
                    Vec::new()
                };
                // An incomplete list can only add to the baseline: a coin absent from it may be in
                // a strategy that has not arrived yet, and dropping it would ask for it again as
                // "new" when that strategy lands.
                let next = if self.complete {
                    now
                } else {
                    prev.union(&now).cloned().collect()
                };
                if gained {
                    self.before_request = self.seen.replace(next);
                } else {
                    self.seen = Some(next);
                }
                WhitelistChange {
                    expand: gained,
                    unloaded,
                }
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
/// and the feed starts a fresh flag on that restart — so the last value read stays the answer
/// until a new one arrives.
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
