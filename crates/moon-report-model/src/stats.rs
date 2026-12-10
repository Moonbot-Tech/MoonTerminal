//! Statistics and grouping for closed trades in report order.

use std::collections::BTreeMap;

use moon_tape_model::metrics::{Tally, winrate};

use crate::trade::{ClosedTrade, Reason};

/// The figures of one set of trades.
#[derive(Debug, Default, Clone)]
pub struct Stats {
    /// Trades, Funding rows excluded: Funding is money, not a trade.
    pub trades: i64,
    pub wins: i64,
    pub unknown_native_outcomes: i64,
    /// Trades without a USDT rate; while any exist, drawdown is withheld.
    pub unvalued: i64,
    /// Valued trades in close order: USDT sums, profit factor, drawdown.
    pub tally: Tally,
    pub funding_usdt: f64,
    pub funding_rows: i64,
    /// Funding rows without a USDT rate: left out of the USDT sums; the `unvalued` METRIC adds
    /// them, while the field above, which withholds drawdown, counts trades only.
    pub funding_unvalued: i64,
    usdt: Vec<f64>,
    pct: Vec<f64>,
    hold: Vec<f64>,
    pub stoploss: i64,
    pub liquidations: i64,
    volume_usdt: f64,
    /// Trades whose entry volume could not be valued in USDT.
    volume_unvalued: i64,
    pub max_win: Option<f64>,
    pub max_loss: Option<f64>,
    pub max_losing_run: i64,
    run: i64,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    /// Per-currency native totals and coverage.
    native_stats: BTreeMap<&'static str, NativeTotals>,
    /// Trades and funding rows with unknown native currency.
    unknown_currency_rows: i64,
}

/// The observed native profit, drawdown and volume for one quote.
#[derive(Debug, Default, Clone)]
pub struct NativeTotals {
    tally: Tally,
    missing_profit: i64,
    funding: f64,
    funding_known: i64,
    funding_missing: i64,
    volume: f64,
    volume_known: i64,
    volume_missing: i64,
}

impl NativeTotals {
    /// Update the native totals from one trade or funding row.
    fn push(&mut self, trade: &impl ClosedTrade) {
        if trade.reason() == Reason::Funding {
            if let Some(profit) = trade.profit_native() {
                self.funding += profit;
                self.funding_known += 1;
            } else {
                self.funding_missing += 1;
            }
        } else {
            if let Some(profit) = trade.profit_native() {
                self.tally.push(profit);
            } else {
                self.missing_profit += 1;
            }
            if let Some(volume) = trade.volume_native() {
                self.volume += volume;
                self.volume_known += 1;
            } else {
                self.volume_missing += 1;
            }
        }
    }

    /// Profit observed in the native quote, including funding when present.
    pub fn profit_sum(&self) -> Option<f64> {
        (self.profit_rows() > 0).then_some(self.tally.profit + self.funding)
    }

    /// Number of rows with native profit.
    pub fn profit_rows(&self) -> i64 {
        self.tally.n + self.funding_known
    }

    /// Number of rows missing native profit.
    pub fn profit_rows_missing(&self) -> i64 {
        self.missing_profit + self.funding_missing
    }

    /// Drawdown over closed trades when every trade has native profit.
    pub fn closed_trade_drawdown(&self) -> Option<f64> {
        (self.tally.n > 0 && self.missing_profit == 0).then_some(self.tally.max_dd)
    }

    /// Observed entry volume in the native quote.
    pub fn entry_volume(&self) -> Option<f64> {
        (self.volume_known > 0).then_some(self.volume)
    }

    /// Number of rows with native entry volume.
    pub fn entry_volume_rows(&self) -> i64 {
        self.volume_known
    }

    /// Number of rows missing native entry volume.
    pub fn entry_volume_rows_missing(&self) -> i64 {
        self.volume_missing
    }
}

impl Stats {
    /// Native totals in ascending quote order.
    pub fn native_totals(&self) -> impl Iterator<Item = (&'static str, &NativeTotals)> + '_ {
        self.native_stats
            .iter()
            .map(|(&quote, totals)| (quote, totals))
    }

    /// Count trades and funding rows with unknown native currency.
    pub fn unknown_currency_rows(&self) -> i64 {
        self.unknown_currency_rows
    }

    /// Count trades whose entry volume could not be valued in USDT.
    pub fn volume_unvalued(&self) -> i64 {
        self.volume_unvalued
    }

    /// Interpret the compatibility number using its actual operands (99 can be a finite ratio).
    pub fn profit_factor_state(&self) -> &'static str {
        if self.unvalued > 0 {
            return if self.tally.n == 0 {
                "unavailable"
            } else {
                "partial_valued_trades"
            };
        }
        if self.tally.lsum > 0.0 {
            "finite"
        } else if self.tally.wsum > 0.0 {
            "unbounded_no_gross_loss"
        } else {
            "undefined_zero_over_zero"
        }
    }

    /// Add one trade; trades must arrive in close order, as `load` returns them.
    pub fn push(&mut self, trade: &impl ClosedTrade) {
        if let Some(currency) = trade.currency() {
            self.native_stats.entry(currency).or_default().push(trade);
        } else {
            self.unknown_currency_rows += 1;
        }
        if trade.reason() == Reason::Funding {
            self.funding_rows += 1;
            // Unknown is never zero: an unvalued Funding row is counted, not summed.
            match trade.profit_usdt() {
                Some(usdt) => self.funding_usdt += usdt,
                None => self.funding_unvalued += 1,
            }
            return;
        }
        self.trades += 1;
        // The sign is read in the trade's own money, so an unvalued trade still counts as a win
        // or a loss; zero is a loss, as in every other report aggregate.
        if trade.profit_native().is_none() {
            self.unknown_native_outcomes += 1;
            self.run = 0;
        } else if trade.profit_native().is_some_and(|profit| profit > 0.0) {
            self.wins += 1;
            self.run = 0;
        } else {
            self.run += 1;
            self.max_losing_run = self.max_losing_run.max(self.run);
        }
        match trade.profit_usdt() {
            Some(usdt) => {
                self.tally.push(usdt);
                self.usdt.push(usdt);
                // The biggest win among the wins and the biggest loss among the losses: a set
                // that never lost has no largest loss.
                if usdt > 0.0 {
                    self.max_win = Some(self.max_win.map_or(usdt, |m| m.max(usdt)));
                } else {
                    self.max_loss = Some(self.max_loss.map_or(usdt, |m| m.min(usdt)));
                }
            }
            None => self.unvalued += 1,
        }
        if let Some(pct) = trade.profit_pct() {
            self.pct.push(pct);
        }
        if let Some(hold) = trade.hold_sec() {
            self.hold.push(hold as f64);
        }
        match trade.reason() {
            Reason::Stoploss => self.stoploss += 1,
            Reason::Liquidation => self.liquidations += 1,
            _ => {}
        }
        match trade.volume_usdt() {
            Some(volume) => self.volume_usdt += volume,
            None => self.volume_unvalued += 1,
        }
        self.first_ms = Some(
            self.first_ms
                .map_or(trade.close_ms(), |f| f.min(trade.close_ms())),
        );
        self.last_ms = Some(
            self.last_ms
                .map_or(trade.close_ms(), |l| l.max(trade.close_ms())),
        );
    }

    /// The exact value of one metric; `None` where it does not exist for this set.
    pub fn value(&self, metric: &str) -> Option<f64> {
        let n = self.trades;
        let ratio = |a: i64| (n > 0).then(|| a as f64 / n as f64);
        let observed = |sum, missing, total| (missing == 0 || missing < total).then_some(sum);
        Some(match metric {
            "trades" => n as f64,
            "wins" | "losses" | "winrate_pct" | "max_consecutive_losses"
                if self.unknown_native_outcomes > 0 =>
            {
                return None;
            }
            "wins" => self.wins as f64,
            "losses" => (n - self.wins) as f64,
            "winrate_pct" => winrate(self.wins, n),
            "profit_usdt_sum" => {
                return observed(
                    self.tally.profit + self.funding_usdt,
                    self.unvalued + self.funding_unvalued,
                    self.trades + self.funding_rows,
                );
            }
            "profit_factor" => return observed(self.tally.profit_factor(), self.unvalued, n),
            "stoploss_share" => return ratio(self.stoploss),
            "profit_usdt_avg" => return (self.tally.n > 0).then(|| self.tally.avg()),
            "profit_usdt_median" => return median(&self.usdt),
            "gross_win_usdt" => return observed(self.tally.wsum, self.unvalued, n),
            "gross_loss_usdt" => return observed(-self.tally.lsum, self.unvalued, n),
            "profit_pct_avg" => {
                return (!self.pct.is_empty())
                    .then(|| self.pct.iter().sum::<f64>() / self.pct.len() as f64);
            }
            "profit_pct_median" => return median(&self.pct),
            "max_win_usdt" => return self.max_win,
            "max_loss_usdt" => return self.max_loss,
            "stoploss_count" => self.stoploss as f64,
            "liquidations" => self.liquidations as f64,
            "funding_usdt" => {
                return observed(self.funding_usdt, self.funding_unvalued, self.funding_rows);
            }
            "avg_hold_sec" => {
                return (!self.hold.is_empty())
                    .then(|| self.hold.iter().sum::<f64>() / self.hold.len() as f64);
            }
            "median_hold_sec" => return median(&self.hold),
            "volume_usdt" => return observed(self.volume_usdt, self.volume_unvalued, n),
            "max_consecutive_losses" => self.max_losing_run as f64,
            // The curve skips the unvalued trades, so its fall would be invented.
            "max_drawdown_usdt" => return (self.unvalued == 0).then_some(self.tally.max_dd),
            "first_trade_ms" => return self.first_ms.map(|v| v as f64),
            "last_trade_ms" => return self.last_ms.map(|v| v as f64),
            "unvalued" => (self.unvalued + self.funding_unvalued) as f64,
            _ => return None,
        })
    }
}

/// Median of the values, or `None` when there are none.
fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    Some(if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    })
}

/// Round half away from zero to `digits` decimals, for output only.
pub fn round(value: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    let rounded = (value * scale).round() / scale;
    // `-0.004` rounds to negative zero, which prints as `-0.0`.
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Fold a set of trades, already in close order.
pub fn of<'a, T: ClosedTrade + 'a>(trades: impl IntoIterator<Item = &'a T>) -> Stats {
    let mut stats = Stats::default();
    for trade in trades {
        stats.push(trade);
    }
    stats
}

/// Ordered group labels selected by the caller, in the requested dimension order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GroupKey(pub Vec<String>);

/// Fold trades into group statistics, preserving input order within each group.
///
/// Drawdown and losing streaks follow each group's input subsequence. The Automation reader
/// supplies chronological trades by sorting on `(close_ms, core, rec)`.
/// The returned groups are ordered by their keys.
pub fn group_stats<'a, T: ClosedTrade + 'a>(
    trades: impl IntoIterator<Item = &'a T>,
    mut key: impl FnMut(&T) -> GroupKey,
) -> BTreeMap<GroupKey, Stats> {
    let mut groups = BTreeMap::<_, Stats>::new();
    for trade in trades {
        groups.entry(key(trade)).or_default().push(trade);
    }
    groups
}

#[cfg(test)]
mod tests;
