//! Pure Profit Monitor payloads and metrics.

use crate::quote::{ProfitScope, QuoteCurrency};

/// One core's additive metrics over the selected monitor period.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfitMonitorCore {
    /// Stable report-side core identifier.
    pub core_uid: u64,
    /// Name carried by the latest trade in the selected period.
    pub report_name: String,
    /// Profit projected into the enclosing [`ProfitScope`] unit.
    pub profit: f64,
    /// Number of closed trades.
    pub trades: i64,
    /// Number of trades with positive projected profit.
    pub wins: i64,
    /// Sum of strictly positive trade profits, retained so a merged row divides sums, not ratios.
    pub win_sum: f64,
    /// Absolute sum of non-positive trade profits.
    pub loss_sum: f64,
    /// Sum of positive order spends, retained so grouped rows remain exact.
    pub positive_spent: f64,
    /// Number of trades contributing to `positive_spent`.
    pub positive_orders: i64,
    /// Projected profit of the NEWEST closed trade in the period, in the same unit as `profit`.
    ///
    /// `None` when that trade carries no projected profit at all — the same NULL the additive sum
    /// wraps in `COALESCE`. It stays an option rather than becoming zero because a displayed
    /// `(+0)` is a claim about a trade, and a trade whose profit is unknown made no such claim.
    pub last_profit: Option<f64>,
    /// Close date of the newest trade, or zero when absent or not stored as integer seconds.
    ///
    /// Grouping merges cores by taking the largest of these, and the monitor's arrival highlight
    /// fires on this value CHANGING — an authoritative timestamp rather than a guess from a count.
    pub last_close: i64,
}

impl ProfitMonitorCore {
    /// Return the percentage of profitable trades.
    ///
    /// Returns:
    ///     A percentage in `0..=100`, or zero when the row has no trades.
    pub fn win_rate(&self) -> f64 {
        if self.trades == 0 {
            0.0
        } else {
            self.wins as f64 * 100.0 / self.trades as f64
        }
    }

    /// Return the average positive order spend.
    ///
    /// Returns:
    ///     The exact additive sum divided by its contributing count, or zero when no positive
    ///     spend exists.
    pub fn average_order(&self) -> f64 {
        if self.positive_orders == 0 {
            0.0
        } else {
            self.positive_spent / self.positive_orders as f64
        }
    }
}

/// Compact monitor payload produced by one grouped database scan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfitMonitorSummary {
    /// One additive row per report core.
    pub cores: Vec<ProfitMonitorCore>,
}

/// One native currency partition; unknown denominations carry counts but no money.
#[derive(Clone, Debug)]
pub struct ProfitMonitorCurrency {
    /// Trusted denomination, absent for unknown report currency values.
    pub currency: Option<QuoteCurrency>,
    /// Per-core metrics from this partition only.
    pub data: ProfitMonitorSummary,
}

/// Scalar coverage and native fallback rows read from the same committed snapshot.
pub struct ProfitMonitorSnapshot {
    /// Existing comparability contract, including exact split totals.
    pub scope: ProfitScope<ProfitMonitorSummary>,
    /// Populated only when the whole scope cannot publish comparable money.
    pub currencies: Vec<ProfitMonitorCurrency>,
}
