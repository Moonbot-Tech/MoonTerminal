//! Metrics of a set of trades, computed in Rust over the filtered rows.
//!
//! Win rate, profit factor and drawdown come from the shared `metrics` formulas, so a figure here
//! matches the Analytics window and Telegram on the same trades.

use anyhow::{Result, bail};
use serde_json::{Value, json};

pub(super) use moon_report_model::stats::{Stats, of, round};

/// Every metric a client may ask for, by name, with the rounding its output gets.
pub const METRICS: &[(&str, Unit)] = &[
    ("trades", Unit::Count),
    ("wins", Unit::Count),
    ("losses", Unit::Count),
    ("winrate_pct", Unit::Pct),
    ("profit_usdt_sum", Unit::Usdt),
    ("profit_factor", Unit::Ratio),
    ("stoploss_share", Unit::Ratio),
    ("profit_usdt_avg", Unit::Usdt),
    ("profit_usdt_median", Unit::Usdt),
    ("gross_win_usdt", Unit::Usdt),
    ("gross_loss_usdt", Unit::Usdt),
    ("profit_pct_avg", Unit::Pct),
    ("profit_pct_median", Unit::Pct),
    ("max_win_usdt", Unit::Usdt),
    ("max_loss_usdt", Unit::Usdt),
    ("stoploss_count", Unit::Count),
    ("liquidations", Unit::Count),
    ("funding_usdt", Unit::Usdt),
    ("avg_hold_sec", Unit::Count),
    ("median_hold_sec", Unit::Count),
    ("volume_usdt", Unit::Usdt),
    ("max_consecutive_losses", Unit::Count),
    ("max_drawdown_usdt", Unit::Usdt),
    ("first_trade_ms", Unit::Count),
    ("last_trade_ms", Unit::Count),
    ("unvalued", Unit::Count),
];

/// Metrics an answer carries when the client names none.
pub const DEFAULT_METRICS: &[&str] = &[
    "trades",
    "winrate_pct",
    "profit_usdt_sum",
    "profit_factor",
    "stoploss_share",
];

/// How a metric is rounded on output; comparisons always use the exact value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Count,
    Usdt,
    Pct,
    Ratio,
}

/// Check names a `having` or a `sort` compares: numeric metrics only, so `native_profit`, an
/// object per currency, is refused rather than silently dropping every group.
///
/// Errors:
///     An unknown or non-numeric metric.
pub fn numeric_metric(name: &str) -> Result<()> {
    if name == "native_profit" {
        bail!("native_profit is per currency and cannot be compared; use profit_usdt_sum");
    }
    metric_names(&[name.to_string()]).map(drop)
}

/// Check client metric names against [`METRICS`], `native_profit` included.
///
/// Errors:
///     An unknown name, listing the known ones so the client need not probe.
pub fn metric_names(asked: &[String]) -> Result<Vec<String>> {
    if asked.is_empty() {
        return Ok(DEFAULT_METRICS.iter().map(|m| m.to_string()).collect());
    }
    for name in asked {
        if name != "native_profit" && !METRICS.iter().any(|(m, _)| m == name) {
            let known: Vec<_> = METRICS.iter().map(|(m, _)| *m).collect();
            bail!(
                "unknown metric {name}; known: {}, native_profit",
                known.join(", ")
            );
        }
    }
    Ok(asked.to_vec())
}

/// One metric as an answer prints it, rounded by its unit.
pub(super) fn output(stats: &Stats, metric: &str) -> Value {
    if metric == "native_profit" {
        return json!(stats.native);
    }
    let unit = METRICS
        .iter()
        .find(|(m, _)| *m == metric)
        .map_or(Unit::Count, |(_, u)| *u);
    match stats.value(metric) {
        None => Value::Null,
        Some(v) => match unit {
            Unit::Count if v.fract() == 0.0 => json!(v as i64),
            Unit::Count => json!(round(v, 0)),
            Unit::Usdt | Unit::Pct => json!(round(v, 2)),
            Unit::Ratio => json!(round(v, 3)),
        },
    }
}

#[cfg(test)]
mod tests;
