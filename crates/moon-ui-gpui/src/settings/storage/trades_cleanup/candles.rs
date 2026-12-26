//! Startup claim on the kline cache's one-minute days: the days a closed trade's window lies in
//! are kept past their 30 days (`moon_core::market::kline_cache`, the `kept` module), so a trade
//! window opened on the trade later still has bars when the venue no longer serves them.
//! Hyperliquid serves only its last 5 000 one-minute bars, about three and a half days.
//!
//! Built much as the tape claim is ([`super::build_keep`]): the report's rows resolved to the
//! markets the cache holds, each lifted onto UTC on every axis. Three differences, all because bars
//! are not prints:
//! - a row no catalog places claims only the markets the coin's own spellings lead to
//!   ([`super::Resolver`]), and not every one it may be of: every row of the report claims here, and
//!   on each of dozens of markets that is millions of days to name. Bars of a row whose market is
//!   spelled otherwise go after their 30 days; most venues still have them, Hyperliquid does not.
//! - every closed row claims, not only the tuner's: a trade window opens on any row of the
//!   report, and a day of one-minute bars is some 40 KB a market. A service row (funding) claims
//!   nothing — it has no trade to draw.
//! - the claim is the window's whole span, not its focus: a long position's middle is drawn in
//!   bars, only its two ends in prints.

use std::collections::{HashMap, HashSet};

use moon_core::db::ReportAxis;
use moon_core::db::tape_owners::TapeOwner;
use moon_core::db::tuner::ticks::is_service_row;
use moon_core::market::kline_cache::{KeptDay, MinuteInventory};

use super::{CleanupContext, Margins, Resolver, claim_windows, owners_around, persisted_axis};

/// One UTC day, ms — the bucket the kline cache files a chunk under.
const DAY_MS: i64 = 86_400_000;

/// The widest window, in days, a claim keeps. A window longer than this comes from a broken stamp,
/// not from a position, and would otherwise keep years of bars of one market.
const MAX_WINDOW_DAYS: i64 = 366;

/// What one pass claimed, for the startup log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CandleClaim {
    /// Closed rows let claim.
    pub claimants: usize,
    /// Of those, rows that resolved to no market; any makes the pass add to the list rather than
    /// replace it.
    pub unresolved: usize,
    /// Distinct `(exchange, market, day)` the list now holds.
    pub days: usize,
}

impl CleanupContext {
    /// Replace the kline cache's list of kept one-minute days with the days the report's closed
    /// trades lie in. Blocking; call from the background executor.
    ///
    /// Fails closed: a pass that cannot read the report or the cache leaves the last list in
    /// place, and one that could not resolve every row adds to it, so nothing a trade still
    /// needs is lost to a bad start.
    ///
    /// Returns:
    ///     The counts for the log; zero claims when kind 1 is empty.
    pub(super) fn keep_candles(&self) -> anyhow::Result<CandleClaim> {
        let klines = self
            .source
            .kline_cache()
            .ok_or_else(|| anyhow::anyhow!("kline cache is not open"))?;
        let inventory = klines
            .minute_inventory()
            .ok_or_else(|| anyhow::anyhow!("kline cache did not answer"))??;
        let Some(floor_day) = inventory.floor_day else {
            return Ok(CandleClaim::default());
        };
        let margins = Margins::live();
        let owners = owners_around(floor_day * DAY_MS, now_ms(), margins)?;
        let claimants: Vec<&TapeOwner> = owners
            .iter()
            .filter(|owner| !is_service_row(owner.strategy_id, &owner.sell_reason))
            .collect();
        let (days, unresolved) = claim_days(
            &inventory,
            &claimants,
            &self.axes(&persisted_axis()?),
            &self.quotes,
            margins,
            |owner| self.live_address(owner),
        );
        // The list is replaced only by a complete claim. A row that resolved to no market — its
        // core offline, its coin a spelling the name fallback cannot match — claims nothing this
        // time, and an empty report claims nothing at all; replacing would drop the days such
        // rows kept last time. Those days are added to instead, and a trade the report forgot
        // keeps its days until a complete pass.
        let replace = unresolved == 0 && !claimants.is_empty();
        let held = klines
            .keep_minute_days(days, replace)
            .ok_or_else(|| anyhow::anyhow!("kline cache did not answer"))??;
        Ok(CandleClaim {
            claimants: claimants.len(),
            unresolved,
            days: held,
        })
    }
}

/// The wall clock in Unix ms; a clock before the epoch reads as the epoch.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX / 4))
        .unwrap_or(0)
}

/// Every day a claimant's window touches, on each market of the cache it resolves to.
///
/// Args:
///     inventory: What the cache holds of kind 1 — the markets a claim may land on, and the name
///         fallback's list.
///     claimants: The rows let claim.
///     axes: The core clocks a claim is lifted on, each claiming its own window.
///     quotes: Each core's quote, for spelling a coin by name.
///     margins: The margins in force.
///     live: The catalog's answer for a row, or `None` — see [`CleanupContext::live_address`].
///
/// Returns:
///     The distinct days, sorted, and how many claimants resolved to no market.
fn claim_days(
    inventory: &MinuteInventory,
    claimants: &[&TapeOwner],
    axes: &[ReportAxis],
    quotes: &HashMap<u64, String>,
    margins: Margins,
    mut live: impl FnMut(&TapeOwner) -> Option<(String, String)>,
) -> (Vec<KeptDay>, usize) {
    let held: HashSet<&(String, String)> = inventory.keys.iter().collect();
    let mut resolver = Resolver::new(&inventory.keys, quotes);
    let mut days: HashSet<KeptDay> = HashSet::new();
    let mut unresolved = 0;
    for owner in claimants {
        let keys = resolver.resolve(owner, &mut live).0.clone();
        if keys.is_empty() {
            unresolved += 1;
        }
        for window in claim_windows(axes, owner, margins) {
            let first = window.from_ms.div_euclid(DAY_MS);
            let last = window.to_ms.div_euclid(DAY_MS);
            if last - first > MAX_WINDOW_DAYS {
                continue;
            }
            for key in keys.iter().filter(|key| held.contains(key)) {
                for day in first..=last {
                    days.insert((key.0.clone(), key.1.clone(), day));
                }
            }
        }
    }
    let mut days: Vec<KeptDay> = days.into_iter().collect();
    days.sort();
    (days, unresolved)
}

#[cfg(test)]
mod tests;
