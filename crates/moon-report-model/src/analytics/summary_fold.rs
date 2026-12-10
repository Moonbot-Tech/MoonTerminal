//! Arithmetic for the per-core, per-strategy and per-coin Summary folds.

use std::collections::{HashMap, HashSet};

use moon_tape_model::metrics::profit_factor;

use super::{CoreSeries, DayPoint, GroupStat, group_quote_scope};
use crate::quote::QuoteScope;
use crate::report::row::Cell;

/// Plain money and grouping facts from one ordered report row.
pub struct FoldRow<'a> {
    pub pnl: Option<f64>,
    pub core_uid: Option<i64>,
    pub core_name: Option<&'a str>,
    pub coin: &'a str,
    pub strategy_id: Option<i64>,
    pub raw_profit: Option<f64>,
    pub spent: Option<f64>,
    pub basecurrency: &'a Cell,
    pub is_trade: bool,
}

/// Raw-money fields accumulated independently of the active Analytics lens.
#[derive(Clone, Debug, Default)]
pub struct RawGroup {
    profit: f64,
    spent: f64,
    positive_spent: i64,
    quote_min: Option<i64>,
    quote_max: Option<i64>,
    quote_integral: i64,
    rows: i64,
}

impl RawGroup {
    /// Add one raw-money row using SQLite's aggregate NULL and type rules.
    ///
    /// Args:
    ///     profit: Raw quote-currency profit, or SQL NULL.
    ///     spent: Raw entry spend, or SQL NULL.
    ///     quote: SQLite value carrying the report quote ordinal and storage class.
    pub fn push(&mut self, profit: Option<f64>, spent: Option<f64>, quote: &Cell) {
        self.rows += 1;
        self.profit += profit.unwrap_or(0.0);
        if let Some(spent) = spent.filter(|spent| *spent > 0.0) {
            self.spent += spent;
            self.positive_spent += 1;
        }
        if let Cell::Int(ordinal) = quote {
            self.quote_integral += 1;
            self.quote_min = Some(self.quote_min.map_or(*ordinal, |value| value.min(*ordinal)));
            self.quote_max = Some(self.quote_max.map_or(*ordinal, |value| value.max(*ordinal)));
        }
    }

    /// Return SQLite-compatible average positive spend for this group.
    ///
    /// Returns:
    ///     Average over positive spend values, or zero when no positive value exists.
    fn avg_order(&self) -> f64 {
        if self.positive_spent == 0 {
            0.0
        } else {
            self.spent / self.positive_spent as f64
        }
    }

    /// Classify the group's raw quote identity from its row metadata.
    ///
    /// Returns:
    ///     Empty, single, mixed, or unknown quote scope.
    fn quote(&self) -> QuoteScope {
        group_quote_scope(
            self.quote_min,
            self.quote_max,
            self.quote_integral,
            self.rows,
        )
    }
}

/// Active-lens metrics shared by strategy and coin Summary groups.
#[derive(Clone, Debug, Default)]
pub struct GroupAccumulator {
    /// Whether any row, Funding included, reached this group yet. The strategy-identity check
    /// needs "first row", which `n` no longer answers once Funding rows stay out of it.
    seen: bool,
    /// Trades, Funding rows excluded.
    pub n: i64,
    /// Active-lens profit, Funding money included.
    pub profit: f64,
    wins: i64,
    pub win_sum: f64,
    pub loss_sum: f64,
    pub best: Option<f64>,
    pub worst: Option<f64>,
    pub core_name: Option<String>,
    pub cores: HashSet<i64>,
    pub strategy_id: Option<i64>,
    pub strategy_core: Option<i64>,
    pub raw: RawGroup,
}

impl GroupAccumulator {
    /// Add one active-lens row while preserving SQL aggregate semantics.
    ///
    /// A Funding row is money without a trade: it adds to the group's profit,
    /// raw profit and quote identity, and to nothing that counts or ranks trades — not `n`, the
    /// wins, the profit-factor sums, best/worst, nor the spend behind the average order (the
    /// funded position is not an order the group placed).
    ///
    /// Args:
    ///     row: Chronological report row to aggregate.
    ///     include_raw: Whether raw-money fields belong to this pass instead of a neutral source.
    pub fn push(&mut self, row: &FoldRow<'_>, include_raw: bool) {
        self.seen = true;
        let profit = row.pnl.unwrap_or(0.0);
        self.profit += profit;
        if let Some(name) = row.core_name {
            if self
                .core_name
                .as_ref()
                .is_none_or(|current| name > current.as_str())
            {
                self.core_name = Some(name.to_owned());
            }
        }
        if let Some(core_uid) = row.core_uid {
            self.cores.insert(core_uid);
        }
        if include_raw {
            let spent = if row.is_trade { row.spent } else { None };
            self.raw.push(row.raw_profit, spent, row.basecurrency);
        }
        if !row.is_trade {
            return;
        }
        self.n += 1;
        if profit > 0.0 {
            self.wins += 1;
            self.win_sum += profit;
        } else {
            self.loss_sum -= profit;
        }
        if let Some(value) = row.pnl {
            self.best = Some(self.best.map_or(value, |best| best.max(value)));
            self.worst = Some(self.worst.map_or(value, |worst| worst.min(value)));
        }
    }
    /// Finalize the numeric payload before the reader enriches it with strategy metadata.
    pub fn into_stat(self, raw: Option<&RawGroup>) -> GroupStat {
        let raw = raw.unwrap_or(&self.raw);
        let quote = raw.quote();
        let comparable = matches!(quote, QuoteScope::Single(_));
        GroupStat {
            core: self.core_name.unwrap_or_default(),
            cores_n: self.cores.len() as i64,
            n: self.n,
            profit: self.profit,
            raw_profit: if comparable { raw.profit } else { f64::NAN },
            avg_order: if comparable {
                raw.avg_order()
            } else {
                f64::NAN
            },
            quote,
            wins: self.wins,
            pf: profit_factor(self.win_sum, self.loss_sum),
            best: self.best.unwrap_or(0.0),
            worst: self.worst.unwrap_or(0.0),
            ..GroupStat::default()
        }
    }
}

/// Core-local bucket accumulation before the dense Summary grid is known.
#[derive(Clone, Debug, Default)]
pub struct CoreAccumulator {
    pub name: String,
    pub buckets: HashMap<i64, (f64, i64)>,
    /// Count of strictly profitable trades for the core.
    wins: i64,
    /// Sum of strictly positive trade profits.
    win_sum: f64,
    /// Absolute sum of non-positive trade profits.
    loss_sum: f64,
}

impl CoreAccumulator {
    /// Accumulate the active-lens result in its core's selected display bucket.
    pub fn push(&mut self, row: &FoldRow<'_>, bucket_start: i64) {
        let profit = row.pnl.unwrap_or(0.0);
        let trades = i64::from(row.is_trade);
        if self.name.is_empty() {
            self.name = row.core_name.unwrap_or_default().to_owned();
        }
        let core_bucket = self.buckets.entry(bucket_start).or_default();
        core_bucket.0 += profit;
        core_bucket.1 += trades;
        if row.is_trade {
            if profit > 0.0 {
                self.wins += 1;
                self.win_sum += profit;
            } else {
                self.loss_sum -= profit;
            }
        }
    }
}

/// Fold this row into its strategy and coin groups using borrowed lookup keys.
pub fn push_groups(
    strategies: &mut HashMap<i64, HashMap<String, GroupAccumulator>>,
    coins: &mut HashMap<String, GroupAccumulator>,
    core_uid: i64,
    strategy_text: &str,
    row: &FoldRow<'_>,
    include_raw: bool,
) {
    let groups = strategies.entry(core_uid).or_default();
    let push_strategy = |strategy: &mut GroupAccumulator| {
        if !strategy.seen {
            strategy.strategy_id = row.strategy_id;
            strategy.strategy_core = row.core_uid;
        } else if strategy.strategy_id != row.strategy_id {
            strategy.strategy_id = None;
        }
        strategy.push(row, include_raw);
    };
    if let Some(strategy) = groups.get_mut(strategy_text) {
        push_strategy(strategy);
    } else {
        let mut strategy = GroupAccumulator::default();
        push_strategy(&mut strategy);
        groups.insert(strategy_text.to_owned(), strategy);
    }
    if let Some(coin) = coins.get_mut(row.coin) {
        coin.push(row, include_raw);
    } else {
        let mut coin = GroupAccumulator::default();
        coin.push(row, include_raw);
        coins.insert(row.coin.to_owned(), coin);
    }
}

/// Build display identities once per strategy group instead of allocating one per trade.
pub fn flatten_strategies<T>(groups: HashMap<i64, HashMap<String, T>>) -> HashMap<String, T> {
    groups
        .into_iter()
        .flat_map(|(core, groups)| {
            groups
                .into_iter()
                .map(move |(strategy, group)| (format!("{strategy}@{core}"), group))
        })
        .collect()
}

/// Align each core's sparse buckets to the already-filled Summary time grid.
///
/// Args:
///     cores: Sparse per-core bucket aggregates.
///     days: Dense Summary grid defining output bucket order.
///
/// Returns:
///     Per-core dense series ordered by descending total profit.
pub fn finish_cores(cores: &HashMap<u64, CoreAccumulator>, days: &[DayPoint]) -> Vec<CoreSeries> {
    let mut output = cores
        .iter()
        .map(|(uid, core)| {
            let mut per_bucket = Vec::with_capacity(days.len());
            let mut per_bucket_trades = Vec::with_capacity(days.len());
            for day in days {
                let (profit, trades) = core.buckets.get(&day.start).copied().unwrap_or_default();
                per_bucket.push(profit);
                per_bucket_trades.push(trades);
            }
            CoreSeries {
                uid: *uid,
                name: core.name.clone(),
                total: per_bucket.iter().sum(),
                trades: per_bucket_trades.iter().sum(),
                wins: core.wins,
                win_sum: core.win_sum,
                loss_sum: core.loss_sum,
                per_bucket,
                per_bucket_trades,
            }
        })
        .collect::<Vec<_>>();
    output.sort_by(|left, right| right.total.total_cmp(&left.total));
    output
}
