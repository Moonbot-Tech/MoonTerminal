//! Which charts the preview shows: one on a timeframe, or four at once, and which four.
//!
//! How many there are is the header's "1 / 4" alone. The one chart's timeframe is picked beside it and
//! waits while there are four; the four are picked in the Screener's gear.

use moon_core::config::auto_figures::TfId;
use moon_core::config::{ScreenerCoins, WindowLayout};

use super::super::prefs::{CellTf, TIMEFRAMES};

/// What the four charts show as shipped, row by row.
pub(super) const FOUR: [TfId; 4] = [TfId::M1, TfId::M5, TfId::M15, TfId::H1];
/// The four charts stand two in a row.
pub(super) const FOUR_COLS: usize = 2;
/// The timeframe of the one chart until the trader picks another.
pub(super) const DEFAULT_TF: TfId = TfId::H1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Charts {
    pub(super) four: bool,
    /// The one chart's timeframe, kept while there are four.
    pub(super) tf: TfId,
    /// The timeframes of the four, kept while there is one.
    pub(super) of_four: [TfId; 4],
}

impl Charts {
    /// The stored choice, as shipped where nothing usable is stored.
    pub(super) fn saved(layout: &WindowLayout) -> Self {
        let none = ScreenerCoins::default();
        let saved = layout.screener_coins.as_deref().unwrap_or(&none);
        Self {
            four: saved.four.unwrap_or(false),
            tf: saved
                .timeframe
                .as_deref()
                .and_then(timeframe)
                .unwrap_or(DEFAULT_TF),
            of_four: four_timeframes(layout),
        }
    }

    /// Keep what the preview's header chooses.
    pub(super) fn store(self, coins: &mut ScreenerCoins) {
        coins.four = Some(self.four);
        coins.timeframe = Some(CellTf::One(self.tf).key());
    }

    pub(super) fn timeframes(&self) -> &[TfId] {
        match self.four {
            true => &self.of_four,
            false => std::slice::from_ref(&self.tf),
        }
    }

    pub(super) fn cols(self) -> usize {
        match self.four {
            true => FOUR_COLS,
            false => 1,
        }
    }
}

/// The timeframe a stored key names, if a cell can show it.
fn timeframe(key: &str) -> Option<TfId> {
    TIMEFRAMES
        .into_iter()
        .find(|&tf| CellTf::One(tf).key() == key)
}

/// The timeframes of the four charts, row by row: the stored ones, or the shipped ones where what is
/// stored is not four different timeframes a cell can show.
pub(in crate::screener) fn four_timeframes(layout: &WindowLayout) -> [TfId; 4] {
    let coins = layout.screener_coins.as_deref();
    let stored: Vec<TfId> = coins
        .and_then(|coins| coins.four_timeframes.as_deref())
        .unwrap_or_default()
        .iter()
        .filter_map(|key| timeframe(key))
        .collect();
    match <[TfId; 4]>::try_from(stored) {
        Ok(four) if (1..four.len()).all(|ix| !four[..ix].contains(&four[ix])) => four,
        _ => FOUR,
    }
}

/// Put `tf` on the chart at `place` of the four. The chart that had it takes what stood there, so no
/// timeframe is ever shown twice.
pub(in crate::screener) fn set_four_timeframe(layout: &mut WindowLayout, place: usize, tf: TfId) {
    let mut four = four_timeframes(layout);
    match four.iter().position(|&shown| shown == tf) {
        Some(other) => four.swap(place, other),
        None => four[place] = tf,
    }
    let keys = four.map(|tf| CellTf::One(tf).key());
    let coins = layout.screener_coins.get_or_insert_default();
    coins.four_timeframes = Some(keys.to_vec());
}

#[cfg(test)]
mod tests;
