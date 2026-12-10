//! Metric rules over plain closed-trade facts.

use super::*;
use crate::trade::TradeFacts;

/// Regression target: counting Funding as a trade, or dropping its money.
#[test]
fn funding_is_money_but_not_a_trade() {
    let mut funding = TradeFacts::sample(1, 0, "ACE", 2, -0.5);
    funding.reason = Reason::Funding;
    let stats = of([TradeFacts::sample(1, 7, "ACE", 1, 2.0), funding].iter());
    assert_eq!(stats.value("trades"), Some(1.0));
    assert_eq!(stats.value("winrate_pct"), Some(100.0));
    assert_eq!(stats.value("profit_usdt_sum"), Some(1.5));
    assert_eq!(stats.value("funding_usdt"), Some(-0.5));
}

/// Regression target: reading a trade without a USDT rate as zero, which invents a drawdown.
#[test]
fn an_unvalued_trade_is_counted_apart_and_withholds_drawdown() {
    let mut unvalued = TradeFacts::sample(1, 7, "ACE", 2, -3.0);
    unvalued.profit_usdt = None;
    let stats = of([TradeFacts::sample(1, 7, "ACE", 1, 2.0), unvalued].iter());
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
        TradeFacts::sample(1, 7, "A", 1, 0.0),
        TradeFacts::sample(1, 7, "A", 2, 1.0),
    ]
    .iter());
    assert_eq!(stats.value("winrate_pct"), Some(50.0));
    let winners = of([TradeFacts::sample(1, 7, "A", 1, 1.0)].iter());
    assert_eq!(winners.value("profit_factor"), Some(99.0));
}

/// The drawdown and the losing run follow close order.
#[test]
fn drawdown_and_losing_run_follow_close_order() {
    let trades = [5.0, -2.0, -3.0, 4.0, -1.0];
    let list: Vec<TradeFacts> = trades
        .iter()
        .enumerate()
        .map(|(i, p)| TradeFacts::sample(1, 7, "A", i as i64, *p))
        .collect();
    let stats = of(list.iter());
    assert_eq!(stats.value("max_drawdown_usdt"), Some(5.0));
    assert_eq!(stats.value("max_consecutive_losses"), Some(2.0));
    assert_eq!(stats.value("profit_usdt_median"), Some(-1.0));
}

/// Regression target: an unvalued Funding row summed as zero instead of counted.
#[test]
fn an_unvalued_funding_row_is_counted_not_summed() {
    let mut funding = TradeFacts::sample(1, 0, "ACE", 2, -0.5);
    funding.reason = Reason::Funding;
    funding.profit_usdt = None;
    let stats = of([TradeFacts::sample(1, 7, "ACE", 1, 2.0), funding].iter());
    assert_eq!(stats.value("unvalued"), Some(1.0));
    assert_eq!(stats.value("funding_usdt"), None);
    assert_eq!(
        stats.value("max_drawdown_usdt"),
        Some(0.0),
        "Funding is not on the trade curve"
    );
}

/// A set that never lost has no largest loss, and one that never won has no largest win.
#[test]
fn extremes_exist_only_on_their_side() {
    let winners = of([TradeFacts::sample(1, 7, "A", 1, 3.0)].iter());
    assert_eq!(winners.value("max_loss_usdt"), None);
    assert_eq!(winners.value("max_win_usdt"), Some(3.0));
    let losers = of([TradeFacts::sample(1, 7, "A", 1, -3.0)].iter());
    assert_eq!(losers.value("max_win_usdt"), None);
}

#[test]
fn issue54_finite_ninety_nine_is_distinct_from_zero_gross_loss() {
    let win = TradeFacts::sample(1, 1, "X", 1000, 99.0);
    let loss = TradeFacts::sample(1, 1, "X", 2000, -1.0);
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
    let stats = of([&missing]);
    let (_, native) = stats.native_totals().next().unwrap();
    assert_eq!(native.profit_sum(), None);
}

/// Fold each group's input subsequence, even when tied close times have unsorted recorder ids.
#[test]
fn groups_keep_close_core_record_order() {
    let trade = |close, core, rec, sid, profit| {
        let mut trade = TradeFacts::sample(core, sid, "UNIT", close, profit);
        trade.rec = rec;
        trade
    };
    let trades = [
        trade(10, 1, 5, 7, 5.0),
        trade(11, 1, 4, 7, -3.0),
        trade(11, 1, 3, 8, 6.0),
        trade(11, 1, 2, 7, 4.0),
        trade(11, 2, 1, 7, -2.0),
        trade(12, 1, 1, 7, -1.0),
    ];
    let mut visited = Vec::new();
    let groups = group_stats(&trades, |trade| {
        visited.push((trade.core, trade.rec));
        GroupKey(vec![trade.sid().to_string()])
    });
    assert_eq!(visited, [(1, 5), (1, 4), (1, 3), (1, 2), (2, 1), (1, 1)]);
    assert_eq!(groups.len(), 2);
    let primary = &groups[&GroupKey(vec!["7".into()])];
    assert_eq!(primary.value("max_drawdown_usdt"), Some(3.0));
    assert_eq!(primary.value("max_consecutive_losses"), Some(2.0));
    assert_eq!(
        groups[&GroupKey(vec!["8".into()])].value("profit_usdt_sum"),
        Some(6.0)
    );
}

/// Keep incomplete USDT valuations distinct from available native totals.
#[test]
fn unconverted_usdc_stays_visible_in_native_totals_and_drawdown() {
    let mut usdc = TradeFacts::sample(1, 1, "XALPHA", 1000, -0.01254138);
    usdc.currency = Some("USDC");
    usdc.profit_usdt = None;
    usdc.volume_usdt = None;
    usdc.volume_native = Some(10.45115);
    let only = of([&usdc]);
    for metric in [
        "profit_usdt_sum",
        "gross_win_usdt",
        "gross_loss_usdt",
        "profit_factor",
        "volume_usdt",
    ] {
        assert_eq!(only.value(metric), None, "{metric}");
    }
    assert_eq!(only.profit_factor_state(), "unavailable");
    let (currency, native) = only.native_totals().next().unwrap();
    assert_eq!(currency, "USDC");
    assert_eq!(native.profit_sum(), Some(-0.01254138));
    assert_eq!(native.closed_trade_drawdown(), Some(0.01254138));
    assert_eq!(native.entry_volume(), Some(10.45115));

    let usdt = TradeFacts::sample(2, 1, "XALPHA", 2000, 3.0);
    let mixed = of([&usdc, &usdt]);
    assert_eq!(mixed.value("profit_usdt_sum"), Some(3.0));
    assert_eq!(mixed.value("unvalued"), Some(1.0));
    assert_eq!(mixed.value("max_drawdown_usdt"), None);
    assert_eq!(mixed.profit_factor_state(), "partial_valued_trades");
    let (_, native) = mixed
        .native_totals()
        .find(|&(quote, _)| quote == "USDT")
        .unwrap();
    assert_eq!(native.profit_sum(), Some(3.0));
}

/// Observed zero remains numeric even when other parts of a valuation are missing.
#[test]
fn observed_zero_and_volume_only_valuation_stay_numeric() {
    let zero = TradeFacts::sample(1, 7, "XALPHA", 1, 0.0);
    let mut volume_only = zero.clone();
    volume_only.profit_usdt = None;
    volume_only.volume_usdt = Some(0.0);
    let full = of([&zero]);
    assert_eq!(full.value("gross_win_usdt"), Some(0.0));
    assert_eq!(full.value("gross_loss_usdt"), Some(0.0));
    let partial = of([&volume_only]);
    assert_eq!(partial.value("volume_usdt"), Some(0.0));
    assert_eq!(partial.value("profit_usdt_sum"), None);

    let mut funding_zero = zero;
    funding_zero.reason = Reason::Funding;
    assert_eq!(of([&funding_zero]).value("funding_usdt"), Some(0.0));
}

/// Exact values retain the precision that an output adapter rounds away.
#[test]
fn profit_metric_keeps_unrounded_precision() {
    let stats = of([TradeFacts::sample(1, 7, "XALPHA", 1, 1.23456)].iter());
    assert_eq!(stats.value("profit_usdt_sum"), Some(1.23456));
}
