//! Metric rules: Funding, unvalued trades, zero results and the shared formulas.

use super::*;
use crate::automation::reports::trade::Trade;

/// Regression target: counting Funding as a trade, or dropping its money.
#[test]
fn funding_is_money_but_not_a_trade() {
    let mut funding = Trade::sample(1, 0, "ACE", 2, -0.5);
    funding.reason = Reason::Funding;
    let stats = of([Trade::sample(1, 7, "ACE", 1, 2.0), funding].iter());
    assert_eq!(stats.value("trades"), Some(1.0));
    assert_eq!(stats.value("winrate_pct"), Some(100.0));
    assert_eq!(stats.value("profit_usdt_sum"), Some(1.5));
    assert_eq!(stats.value("funding_usdt"), Some(-0.5));
}

/// Regression target: reading a trade without a USDT rate as zero, which invents a drawdown.
#[test]
fn an_unvalued_trade_is_counted_apart_and_withholds_drawdown() {
    let mut unvalued = Trade::sample(1, 7, "ACE", 2, -3.0);
    unvalued.profit_usdt = None;
    let stats = of([Trade::sample(1, 7, "ACE", 1, 2.0), unvalued].iter());
    assert_eq!(stats.value("trades"), Some(2.0));
    assert_eq!(stats.value("unvalued"), Some(1.0));
    assert_eq!(stats.value("profit_usdt_sum"), Some(2.0));
    assert_eq!(
        stats.value("losses"),
        Some(1.0),
        "the sign is read in native money"
    );
    assert_eq!(stats.value("max_drawdown_usdt"), None);
}

/// A zero result is a loss and profit factor without losses is 99, as in Analytics.
#[test]
fn zero_is_a_loss_and_no_losses_is_99() {
    let stats = of([
        Trade::sample(1, 7, "A", 1, 0.0),
        Trade::sample(1, 7, "A", 2, 1.0),
    ]
    .iter());
    assert_eq!(stats.value("winrate_pct"), Some(50.0));
    let winners = of([Trade::sample(1, 7, "A", 1, 1.0)].iter());
    assert_eq!(winners.value("profit_factor"), Some(99.0));
}

/// The drawdown and the losing run follow close order.
#[test]
fn drawdown_and_losing_run_follow_close_order() {
    let trades = [5.0, -2.0, -3.0, 4.0, -1.0].map(|p| p);
    let list: Vec<Trade> = trades
        .iter()
        .enumerate()
        .map(|(i, p)| Trade::sample(1, 7, "A", i as i64, *p))
        .collect();
    let stats = of(list.iter());
    assert_eq!(stats.value("max_drawdown_usdt"), Some(5.0));
    assert_eq!(stats.value("max_consecutive_losses"), Some(2.0));
    assert_eq!(stats.value("profit_usdt_median"), Some(-1.0));
}

/// Unknown metric names fail with the known list, so a client does not probe.
#[test]
fn an_unknown_metric_names_the_known_ones() {
    let error = metric_names(&["profit".into()]).unwrap_err().to_string();
    assert!(error.contains("profit_usdt_sum"));
    assert_eq!(metric_names(&[]).unwrap().len(), DEFAULT_METRICS.len());
}

/// Output rounding: USDT to cents, shares to three places; comparisons stay exact.
#[test]
fn output_rounds_by_unit() {
    let stats = of([Trade::sample(1, 7, "A", 1, 1.23456)].iter());
    assert_eq!(stats.output("profit_usdt_sum"), json!(1.23));
    assert_eq!(stats.value("profit_usdt_sum"), Some(1.23456));
}

/// Regression target: an unvalued Funding row summed as zero instead of counted.
#[test]
fn an_unvalued_funding_row_is_counted_not_summed() {
    let mut funding = Trade::sample(1, 0, "ACE", 2, -0.5);
    funding.reason = Reason::Funding;
    funding.profit_usdt = None;
    let stats = of([Trade::sample(1, 7, "ACE", 1, 2.0), funding].iter());
    assert_eq!(stats.value("unvalued"), Some(1.0));
    assert_eq!(stats.value("funding_usdt"), None);
    assert_eq!(
        stats.usdt_coverage().unwrap()["funding_profit"],
        json!({"observed_rows":0,"missing_rows":1})
    );
    assert_eq!(
        stats.value("max_drawdown_usdt"),
        Some(0.0),
        "Funding is not on the trade curve"
    );
}

/// A set that never lost has no largest loss, and one that never won has no largest win.
#[test]
fn extremes_exist_only_on_their_side() {
    let winners = of([Trade::sample(1, 7, "A", 1, 3.0)].iter());
    assert_eq!(winners.value("max_loss_usdt"), None);
    assert_eq!(winners.value("max_win_usdt"), Some(3.0));
    let losers = of([Trade::sample(1, 7, "A", 1, -3.0)].iter());
    assert_eq!(losers.value("max_win_usdt"), None);
    assert!(numeric_metric("native_profit").is_err());
}

#[test]
fn issue54_finite_ninety_nine_is_distinct_from_zero_gross_loss() {
    let win = Trade::sample(1, 1, "X", 1000, 99.0);
    let loss = Trade::sample(1, 1, "X", 2000, -1.0);
    let mut missing = loss.clone();
    missing.profit_native = None;
    missing.profit_usdt = None;
    let finite = of([&win, &loss]);
    let winners = of([&win]);
    assert_eq!(
        finite.value("profit_factor"),
        winners.value("profit_factor")
    );
    assert_eq!(finite.profit_factor_state(), "finite");
    assert_eq!(winners.profit_factor_state(), "unbounded_no_gross_loss");
    assert_eq!(
        Stats::default().profit_factor_state(),
        "undefined_zero_over_zero"
    );
    assert_eq!(of([&missing]).value("losses"), None);
    assert_eq!(of([&missing]).output("native_profit"), json!({}));
}

#[test]
fn unconverted_usdc_stays_visible_in_native_totals_and_drawdown() {
    let mut hl = Trade::sample(81, 1, "DOGE", 1000, -0.01254138);
    hl.currency = Some("USDC");
    hl.profit_usdt = None;
    hl.volume_usdt = None;
    hl.volume_native = Some(10.45115);
    let only = of([&hl]);
    for metric in [
        "profit_usdt_sum",
        "gross_win_usdt",
        "gross_loss_usdt",
        "profit_factor",
        "volume_usdt",
    ] {
        assert_eq!(only.output(metric), Value::Null, "{metric}");
    }
    assert_eq!(only.profit_factor_state(), "unavailable");
    assert_eq!(only.output("native_profit"), json!({"USDC":-0.01254138}));
    let observed = only.output("native_totals");
    assert_eq!(observed["USDC"]["closed_trade_drawdown"], 0.01254138);
    assert_eq!(observed["USDC"]["entry_volume"], 10.45115);
    let usdt = Trade::sample(79, 1, "DOGE", 2000, 3.0);
    let mixed = of([&hl, &usdt]);
    assert_eq!(mixed.output("profit_usdt_sum"), 3.0);
    assert_eq!(mixed.output("unvalued"), 1);
    assert_eq!(mixed.output("native_totals")["USDT"]["profit_sum"], 3.0);
    assert_eq!(mixed.output("max_drawdown_usdt"), Value::Null);
    assert_eq!(mixed.profit_factor_state(), "partial_valued_trades");
    assert_eq!(
        mixed.usdt_coverage().unwrap()["entry_volume"],
        json!({"observed_rows":1,"missing_rows":1})
    );
}

#[test]
fn observed_zero_and_volume_only_valuation_stay_numeric() {
    let zero = Trade::sample(1, 7, "ACE", 1, 0.0);
    let mut volume_only = zero.clone();
    volume_only.profit_usdt = None;
    volume_only.volume_usdt = Some(0.0);
    let full = of([&zero]);
    assert_eq!(full.value("gross_win_usdt"), Some(0.0));
    assert_eq!(full.value("gross_loss_usdt"), Some(0.0));
    assert!(full.usdt_coverage().is_none());
    let partial = of([&volume_only]);
    assert_eq!(partial.value("volume_usdt"), Some(0.0));
    assert_eq!(partial.value("profit_usdt_sum"), None);
    assert_eq!(
        partial.usdt_coverage().unwrap()["entry_volume"],
        json!({"observed_rows":1,"missing_rows":0})
    );

    let mut funding_zero = zero;
    funding_zero.reason = Reason::Funding;
    assert_eq!(of([&funding_zero]).value("funding_usdt"), Some(0.0));
}
