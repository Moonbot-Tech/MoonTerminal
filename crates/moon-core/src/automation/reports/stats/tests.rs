//! Metric name validation and JSON formatting at the Automation boundary.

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
    assert_eq!(stats.value("profit_usdt_sum"), Some(1.23456));
}
