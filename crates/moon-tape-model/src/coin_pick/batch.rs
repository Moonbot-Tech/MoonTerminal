//! The auto-pick for EVERY strategy of the tuner's list at once.
//!
//! One scan reads the period's trades for all strategies, grouped per strategy-list row key
//! (`strategyid@core_uid`) in memory, and each group is fitted with the very same
//! [`super::coin_pick_from_rows`] the per-strategy card runs. No second algorithm and no thresholds of
//! its own: a batch verdict is, by construction, what pressing "Pick" on that one strategy with
//! its saved lists would say.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::{CoinPick, CoinPickParams, CoinTrade};

/// The settings every strategy of a batch shares; each strategy brings its own lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickSettings {
    pub min_trades: u32,
    pub holdout_pct: u32,
    pub black: bool,
    pub white: bool,
}

impl PickSettings {
    /// The single-strategy parameters for one strategy's own lists.
    ///
    /// Args:
    ///     lists: The strategy's saved lists, or `None` when it has none to read.
    ///
    /// Returns:
    ///     Parameters equal to the ones the per-strategy card would pass for that strategy.
    pub fn params_for(&self, lists: Option<&ManualLists>) -> CoinPickParams {
        CoinPickParams {
            min_trades: self.min_trades,
            holdout_pct: self.holdout_pct,
            black: self.black,
            white: self.white,
            manual_black: lists.map(|l| l.black.clone()).unwrap_or_default(),
            manual_white: lists.map(|l| l.white.clone()).unwrap_or_default(),
        }
    }
}

/// One strategy's saved lists, as folded coin tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManualLists {
    pub black: HashSet<String>,
    pub white: HashSet<String>,
}

/// One closed trade tagged with the strategy-list row key that made it.
#[derive(Debug, Clone)]
pub struct KeyedTrade {
    pub key: String,
    pub trade: CoinTrade,
}

/// Shared between the caller and the background fit: how far it got, and a stop request.
///
/// The fit is CPU work after the scan has released its snapshot, so the SQLite interrupt that
/// cancels a read cannot reach it; the flag is checked between strategies instead.
#[derive(Debug, Default)]
pub struct BatchProgress {
    done: AtomicUsize,
    total: AtomicUsize,
    cancelled: AtomicBool,
}

impl BatchProgress {
    /// Strategies fitted so far and how many the batch holds (`0` until the scan has landed).
    pub fn counts(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    /// Ask the running batch to stop at the next strategy.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether [`Self::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// Fit every strategy's trades with its own lists.
///
/// Rows are grouped by key in their input order; [`super::coin_pick_from_rows`] sorts each group
/// itself, so the grouping cannot change any answer.
///
/// Args:
///     rows: Every trade of the batch, tagged with its strategy key.
///     lists: Each strategy's saved lists; a key without an entry has empty lists.
///     settings: The pick settings shared by the whole batch.
///     progress: Advanced once per fitted strategy; a cancel stops the loop.
///
/// Returns:
///     One pick per key that has trades, or `None` when the batch was cancelled midway.
pub fn coin_picks_from_rows(
    rows: Vec<KeyedTrade>,
    lists: &HashMap<String, ManualLists>,
    settings: PickSettings,
    progress: &BatchProgress,
) -> Option<HashMap<String, CoinPick>> {
    fit_batch_with_cap(rows, lists, settings, progress, super::MAX_PICK)
}

/// Keep diagnostic cap comparisons on exactly the production grouping and fit path.
pub(super) fn fit_batch_with_cap(
    rows: Vec<KeyedTrade>,
    lists: &HashMap<String, ManualLists>,
    settings: PickSettings,
    progress: &BatchProgress,
    cap: usize,
) -> Option<HashMap<String, CoinPick>> {
    let mut groups: BTreeMap<String, Vec<CoinTrade>> = BTreeMap::new();
    for row in rows {
        groups.entry(row.key).or_default().push(row.trade);
    }
    progress.total.store(groups.len(), Ordering::Relaxed);
    let mut out = HashMap::with_capacity(groups.len());
    for (key, trades) in groups {
        if progress.is_cancelled() {
            return None;
        }
        let pick = super::fit_with_cap(&trades, &settings.params_for(lists.get(&key)), cap);
        out.insert(key, pick);
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    Some(out)
}

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub(super) mod fixtures;
