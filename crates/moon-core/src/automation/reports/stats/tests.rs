//! Metric rules: Funding, unvalued trades, zero results and the shared formulas.

use super::super::filter::Reason;
use super::*;
use crate::automation::reports::trade::Trade;

/// Unknown metric names fail with the known list, so a client does not probe.
#[test]
fn an_unknown_metric_names_the_known_ones() {
    let error = metric_names(&["profit".into()]).unwrap_err().to_string();
    assert!(error.contains("profit_usdt_sum"));
    assert_eq!(metric_names(&[]).unwrap().len(), DEFAULT_METRICS.len());
    assert!(numeric_metric("native_profit").is_err());
}

/// Output rounding: USDT to cents, shares to three places; comparisons stay exact.
#[test]
fn output_rounds_by_unit() {
    let stats = of([Trade::sample(1, 7, "A", 1, 1.23456)].iter());
    assert_eq!(output(&stats, "profit_usdt_sum"), json!(1.23));
}

/// Regression target: an unvalued Funding row summed as zero instead of counted.
#[test]
fn an_unvalued_funding_row_is_counted_not_summed() {
    let mut funding = Trade::sample(1, 0, "ACE", 2, -0.5);
    funding.reason = Reason::Funding;
    funding.profit_usdt = None;
    let stats = of([Trade::sample(1, 7, "ACE", 1, 2.0), funding].iter());
    assert_eq!(
        usdt_coverage(&stats).unwrap()["funding_profit"],
        json!({"observed_rows":0,"missing_rows":1})
    );
}

/// Keep the native-profit JSON object empty when the trade has no native result.
#[test]
fn missing_native_profit_is_omitted_from_json() {
    let mut missing = Trade::sample(1, 1, "X", 2000, -1.0);
    missing.profit_native = None;
    missing.profit_usdt = None;
    assert_eq!(output(&of([&missing]), "native_profit"), json!({}));
}

/// Show missing valuation alongside observed native and converted values.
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
        assert_eq!(output(&only, metric), Value::Null, "{metric}");
    }
    assert_eq!(output(&only, "native_profit"), json!({"USDC":-0.01254138}));
    let observed = output(&only, "native_totals");
    assert_eq!(observed["USDC"]["closed_trade_drawdown"], 0.01254138);
    assert_eq!(observed["USDC"]["entry_volume"], 10.45115);
    let usdt = Trade::sample(79, 1, "DOGE", 2000, 3.0);
    let mixed = of([&hl, &usdt]);
    assert_eq!(output(&mixed, "profit_usdt_sum"), 3.0);
    assert_eq!(output(&mixed, "unvalued"), 1);
    assert_eq!(output(&mixed, "native_totals")["USDT"]["profit_sum"], 3.0);
    assert_eq!(output(&mixed, "max_drawdown_usdt"), Value::Null);
    assert_eq!(
        usdt_coverage(&mixed).unwrap()["entry_volume"],
        json!({"observed_rows":1,"missing_rows":1})
    );
}

/// Coverage JSON marks a missing profit and an observed zero entry volume.
#[test]
fn volume_only_valuation_reports_observed_coverage() {
    let zero = Trade::sample(1, 7, "ACE", 1, 0.0);
    let mut volume_only = zero.clone();
    volume_only.profit_usdt = None;
    volume_only.volume_usdt = Some(0.0);
    let full = of([&zero]);
    assert!(usdt_coverage(&full).is_none());
    let partial = of([&volume_only]);
    assert_eq!(
        usdt_coverage(&partial).unwrap()["entry_volume"],
        json!({"observed_rows":1,"missing_rows":0})
    );
}
