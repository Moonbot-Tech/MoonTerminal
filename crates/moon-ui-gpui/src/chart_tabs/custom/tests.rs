//! The comparison tab a Screener click reuses.

use super::same_charts;

/// A tab already holding what the click asks for is only shown: rebuilding it would drop every
/// chart's zoom and reload its history on each repeated click. Order is not part of the question —
/// the lock moves the leading chart to the front.
#[test]
fn only_a_different_set_of_charts_is_rebuilt() {
    let chart = |core: u64, market: &str| (core, market.to_string());
    let wanted = [chart(1, "BTCUSDT"), chart(2, "BTC_USDT")];

    assert!(same_charts(&wanted, &wanted));
    assert!(same_charts(
        &[chart(2, "BTC_USDT"), chart(1, "BTCUSDT")],
        &wanted
    ));
    // The setting named fewer exchanges, more of them, or another core of the same exchange.
    assert!(!same_charts(&wanted[..1], &wanted));
    assert!(!same_charts(&wanted, &wanted[..1]));
    assert!(!same_charts(
        &[chart(1, "BTCUSDT"), chart(3, "BTC_USDT")],
        &wanted
    ));
}
