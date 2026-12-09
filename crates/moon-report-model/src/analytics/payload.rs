//! Typed results of the Analytics readers.

use moon_tape_model::metrics::{profit_factor, winrate};

use super::{GroupStat, TopTrade};
use crate::quote::QuoteBreakdown;
use crate::rounding::round_to;

/// Period totals: counters and metrics computed from the trade sequence ordered by
/// `closedate`, including profit factor, maximum drawdown, streaks, and duration.
///
/// Funding rows are money, not trades (`calendar::NOT_A_TRADE`, the Calendar's rule for the
/// same rows): they are in `profit` and on the curve behind `max_dd`, and in no other field.
#[derive(Clone, Debug, Default)]
pub struct PeriodStats {
    /// Trades, Funding rows excluded.
    pub n: i64,
    pub wins: i64,
    pub losses: i64,
    /// Everything the period booked: trades plus Funding money.
    pub profit: f64,
    /// Sum of wins divided by the sum of losses (99 when there are wins but no losses).
    pub pf: f64,
    /// Profit per trade: `profit` (Funding money included, as the holding cost of the trades)
    /// over `n` (Funding rows excluded) — the quotient `GroupStat::avg` gives each group too.
    pub avg: f64,
    /// Maximum drawdown of the cumulative profit curve over the period, Funding included.
    pub max_dd: f64,
    pub win_streak: i64,
    pub loss_streak: i64,
    /// Average trade duration in minutes, computed as `closedate - buydate`.
    pub avg_dur_min: f64,
}

impl PeriodStats {
    /// Win percentage of the period's trades, or zero for an empty period.
    pub fn winrate(&self) -> f64 {
        winrate(self.wins, self.n)
    }

    /// Profit divided by drawdown, absent when drawdown is non-finite or rounds to zero.
    pub fn recovery_factor(&self) -> Option<f64> {
        let rounded = round_to(self.max_dd, 2)?;
        (rounded != 0.0).then(|| self.profit / self.max_dd)
    }
}

/// A point in an hourly, daily, or weekly series; see `Summary::bucket_secs`.
#[derive(Clone, Debug)]
pub struct DayPoint {
    /// Bucket start in UTC Unix seconds.
    pub start: i64,
    pub profit: f64,
    pub trades: i64,
}

/// One core's profit and trade-count series in the same buckets as `Summary::days`.
#[derive(Clone, Debug, Default)]
pub struct CoreSeries {
    pub uid: u64,
    pub name: String,
    pub per_bucket: Vec<f64>,
    /// Trades in the SAME bucket — same grid and same length as `per_bucket`, filled in
    /// one pass with it (the Summary popups print profit and count on one line).
    pub per_bucket_trades: Vec<i64>,
    pub total: f64,
    /// The core's trades over the whole period = sum of `per_bucket_trades`.
    pub trades: i64,
    /// Trades with strictly positive profit; zero-profit trades count as losses.
    pub wins: i64,
    /// Sum of strictly positive trade profits over the period.
    pub win_sum: f64,
    /// Absolute sum of non-positive trade profits over the period.
    pub loss_sum: f64,
}

impl CoreSeries {
    /// Win percentage using the same rule as the period aggregate.
    pub fn winrate(&self) -> f64 {
        winrate(self.wins, self.trades)
    }

    /// Profit factor using the period aggregate's no-loss convention.
    pub fn pf(&self) -> f64 {
        profit_factor(self.win_sum, self.loss_sum)
    }
}

/// Data for the Summary tab, returned as one aggregate result.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub cur: PeriodStats,
    /// The preceding period of equal length, used for KPI comparisons.
    ///
    /// A failed comparison scan is non-fatal and yields `None`, preserving a
    /// readable current period while making its unavailable deltas explicit.
    pub prev: Option<PeriodStats>,
    /// Series bucket size: one hour for periods up to a day, one day normally, or one week
    /// for very long periods.
    pub bucket_secs: i64,
    pub days: Vec<DayPoint>,
    pub best: Vec<TopTrade>,
    pub worst: Vec<TopTrade>,
    /// Strategy groups keyed by `strategyid@core_uid`, so the same id on different cores
    /// stays separate and distinct strategies sharing a name do not merge; profit descends.
    pub strategies: Vec<GroupStat>,
    /// Coin groups sorted by descending profit.
    pub coins: Vec<GroupStat>,
    /// Per-core series on the `days` grid, sorted by descending total profit, for the
    /// Summary charts and their popups.
    pub core_days: Vec<CoreSeries>,
    /// Most profitable selected-zone hour as `(hour, profit, trades)`.
    pub best_hour: Option<(u32, f64, i64)>,
    /// Cores found in the replica for the filter combo box, WITHOUT applying filters so a
    /// selection cannot collapse the list.
    pub cores: Vec<(u64, String)>,
    /// Effective period bounds after resolving the All period.
    pub from: i64,
    pub to: i64,
}

/// Closed trades that also have no usable close date, split safely by quote currency.
///
/// A row is closed only when `closedate` is a positive number — the same partition the
/// Report uses — and open otherwise. An open position is stored with `closedate` 0 and a
/// floating profit already filled in. Counting every non-positive `closedate` called that
/// floating profit a closed trade the core never dated, which is the notice this used to
/// raise. Open rows are excluded. A closed row already has a positive `closedate`, so it
/// belongs to a period (including all history) and is not in this set either. While that
/// partition holds, nothing is both closed and undated, the totals stay empty, and the
/// window stays silent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UndatedCloses {
    /// Raw-money totals and complete row count for undated closes.
    pub totals: QuoteBreakdown,
}

/// Minimal base required by the Strategies tab.
#[derive(Clone, Debug, Default)]
pub struct StrategyBase {
    /// Strategy rows keyed by strategy and core.
    pub strategies: Vec<GroupStat>,
    /// Total trades represented by the strategy rows.
    pub trades: i64,
    /// Coin groups used by the By-coin axis.
    pub coins: Vec<GroupStat>,
    /// Effective lower period bound.
    pub from: i64,
    /// Effective exclusive upper period bound.
    pub to: i64,
}

impl UndatedCloses {
    /// Nothing to report — the usual case, and the one the UI must stay silent about.
    ///
    /// Returns:
    ///     `true` when no undated closed rows exist in the selected scope.
    pub fn is_empty(&self) -> bool {
        self.totals.orders == 0
    }
}
