//! The "Backtest" page: Moonbot's own backtest of the whole strategy over the recorded tapes.
//!
//! Its subject is not the report's trades but the tapes themselves: every unbroken stretch of
//! prints the terminal holds, whoever traded on it. A strategy is run over the checked ones as it
//! stands and as V1, and what it makes there is told coin by coin, tape by tape and in one matrix. The real
//! trades on a tape decide nothing; they are its badges, the marks on its chart, and the line that
//! says how far the library is to be trusted ([`trust`]).
//!
//! | what | where |
//! |---|---|
//! | the tapes of the period, the trades and the candles of them, the selected strategies | [`load`] |
//! | what is known of each tape, and what the strategies did on it | [`state`] |
//! | the tree of coins and their stretches: what is listed, played, highlighted, hidden | [`tree`] |
//! | the saved sets: conditions and collections | [`sets`] |
//! | tapes as files: saving, inserting | [`files`] |
//! | the candles the runs look back on: which are missing, and their download | [`fives`] |
//! | "Count": the runs, their progress, the figures | [`count`] |
//! | the search over the same tapes | [`search`] |
//! | the list's card, its rows, the sets beside it | [`card`], [`rows`], [`sets_panel`] |
//! | the mouse and the keys of the list | [`pick`] |
//! | profit and loss over the period under it | [`hours`] |
//! | the figures' card, the chosen ticker with its chart | [`figures`], [`pane`] |
//! | the inks of "now", V1 and the real trades | [`inks`] |
//! | the page with its chart large | [`big`] |
//! | the page with its sets unfolded: their weights, the cleaning, cutting one by conditions | [`manage`] |
//! | the conditions tapes are cut by, as fields | [`conditions`] |
//! | the library: installing, loading, updating it | [`library`] |
//!
//! The parameters, V1, the ranges, the ticks, the search's settings and its answer, and the write
//! are shared with "Entry/Exit" ([`super::axis`]). Nothing here asks an exchange or a station for
//! anything but the candles of [`fives`], and those only at a press: what is not on disk is not on
//! the page.

mod big;
mod card;
mod conditions;
mod count;
pub(crate) mod download;
mod facts;
mod figures;
mod files;
mod fives;
mod ground;
mod hours;
pub(in crate::analytics::tuner) mod inks;
#[cfg(test)]
mod leak_fixture;
pub(crate) mod library;
mod load;
mod manage;
mod pane;
mod pick;
mod rows;
pub(super) mod search;
mod sets;
mod sets_panel;
pub(super) mod state;
mod tree;
mod trust;
mod words;

pub(super) use fives::Sample;

use super::axis::TicksAxis;
use crate::analytics::AnalyticsView;

impl AnalyticsView {
    /// Whether an axis' page is the one on screen.
    pub(in crate::analytics::tuner) fn axis_on_screen(&self, axis: TicksAxis) -> bool {
        self.tab == crate::analytics::Tab::Strategies && self.strat_mode == axis.mode()
    }
}
