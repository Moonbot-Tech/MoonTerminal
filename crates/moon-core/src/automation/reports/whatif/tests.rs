//! The holdout split and the before/after window of an edit.

use super::*;

/// The held-out part is the LATER trades: a check on the past would prove nothing.
#[test]
fn the_holdout_is_the_latest_part() {
    let trades: Vec<Trade> = (0..10).map(|i| Trade::sample(1, 7, "A", i, 1.0)).collect();
    let (train, holdout) = split(&trades, 30);
    assert_eq!((train.len(), holdout.len()), (7, 3));
    assert!(train.iter().all(|t| t.close_ms < holdout[0].close_ms));
    let (all, none) = split(&trades, 0);
    assert_eq!((all.len(), none.len()), (10, 0));
}

/// Regression target: an extreme `valid_from_ms` overflowing the window arithmetic.
#[test]
fn an_extreme_edit_time_is_refused_not_overflowed() {
    let scope = super::super::Scope {
        cores: vec![1],
        ..Default::default()
    };
    let args = EffectArgs {
        core: "1".into(),
        strategy_id: "7".into(),
        valid_from_ms: i64::MAX,
        window_days: 90,
        include_emulator: false,
        include_funding: true,
    };
    let error = effect(&scope, args).unwrap_err().to_string();
    assert!(error.contains("future"), "{error}");
}

/// Both tools keep their established arithmetic. The counts in #53 are reproducible even on
/// an identical, stable all-valued fixture, without proving the live replica stayed unchanged.
#[test]
fn issue54_fractional_split_and_equal_close_boundaries_follow_actual_fitters() {
    use crate::db::tuner::coin_pick::{CoinPickParams, CoinTrade, coin_pick_from_rows};
    let trades: Vec<_> = (0..1342)
        .map(|i| Trade::sample(1, 7, "A", i, 1.0))
        .collect();
    let (train, held) = split(&trades, 30);
    assert_eq!((train.len(), held.len()), (940, 402));
    assert_eq!(held[0].close_ms, 940);
    let mut coins: Vec<_> = trades
        .iter()
        .map(|t| CoinTrade {
            token: t.coin.to_string(),
            close: t.close_ms,
            profit: 1.0,
        })
        .collect();
    let params = CoinPickParams {
        min_trades: 5,
        holdout_pct: 30,
        black: true,
        white: false,
        manual_black: Default::default(),
        manual_white: Default::default(),
    };
    let pick = coin_pick_from_rows(&coins, &params);
    assert_eq!((pick.train_n, pick.holdout_n), (939, 403));
    assert_eq!(coins[pick.train_n].close, 939);
    for c in &mut coins {
        c.close = 123;
    }
    let unsplit = coin_pick_from_rows(&coins, &params);
    assert_eq!((unsplit.train_n, unsplit.holdout_n), (1342, 0));
}
