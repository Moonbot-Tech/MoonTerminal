//! Regression coverage for the Screener retained-range delta projection.

use moonproto::state::DerivedDeltaSnapshot;

use super::{
    FIFTEEN_MINUTES_MS, FIVE_MINUTES_MS, RangeEvidence, ScreenerRow, measured_signed_delta,
    narrow_to_catalog,
};

/// A current candle spanning a big move keeps the final price from looking like a split.
#[test]
fn signed_price_change_uses_the_wrapped_ring_and_the_running_candle() {
    use crate::config::LabelWindow;
    use crate::market::{MarketDataSource, MarketStore};

    let source = MarketDataSource::new(MarketStore::shared(0.0));
    assert_eq!(
        source.signed_price_change(1, "XALPHAUSDT", LabelWindow::H1),
        None
    );

    let now = 1_700_000_000_000;
    // The opening price and the redenomination are on opposite halves of the ring.
    // The unfinished bar spans 200 to 400, a real move rather than a second split.
    let first = [(now - 3_540_000, 100., 100.)];
    let last = [(now - 60_000, 200., 200.)];
    let change = |front: &[(i64, f64, f64)], back: &[(i64, f64, f64)], running| {
        let (scan, _) = super::DayScan::for_window(now, LabelWindow::H1).unwrap();
        super::signed_price_change(scan, (front, back), |bar| *bar, running, now, 400.)
    };
    let running = Some((195., 405.));
    assert_eq!(change(&first, &last, None), Some(0.));
    assert_eq!(change(&first, &last, running), Some(100.));
    assert_eq!(change(&[], &last, running), None);
    assert_ne!(change(&first, &[], running), Some(100.));
    assert_eq!(change(&[], &[], running), None);
}

/// Sharing a market must not share mutable member fields or copy market strings for each core.
#[test]
fn shared_market_rows_keep_account_values_independent() {
    use super::SharedScreenerRow;
    use std::sync::Arc;
    let market = Arc::new(ScreenerRow {
        provider: 3,
        market: "XALPHAUSDT".into(),
        coin: "XALPHA".into(),
        vol_24h: 123.0,
        ..Default::default()
    });
    let first = SharedScreenerRow::of_market(market.clone(), 5);
    let mut second = SharedScreenerRow::of_market(market.clone(), 7);
    second.core_pnl = -2.0;
    second.session = Some(4.0);
    second.pos_size = 6.0;
    second.leverage_x = 8;
    second.isolated = Some(true);
    second.orders = 10;
    assert!(Arc::ptr_eq(&first.market_data, &second.market_data));
    assert_eq!(
        (first.provider, first.core, second.provider, second.core),
        (3, 5, 3, 7)
    );
    assert_eq!(
        (
            first.market.as_str(),
            second.market.as_str(),
            second.vol_24h
        ),
        ("XALPHAUSDT", "XALPHAUSDT", 123.0)
    );
    assert_eq!(
        (
            first.core_pnl,
            first.session,
            first.pos_size,
            first.leverage_x,
            first.isolated,
            first.orders
        ),
        (0.0, None, 0.0, 0, None, 0)
    );
    assert_eq!(
        (
            second.core_pnl,
            second.session,
            second.pos_size,
            second.leverage_x,
            second.isolated,
            second.orders
        ),
        (-2.0, Some(4.0), 6.0, 8, Some(true), 10)
    );
}

/// Full evidence: three sealed candles, the newest a minute old, and two fresh price points.
fn full_evidence() -> RangeEvidence {
    RangeEvidence {
        sealed_candles: 3,
        newest_candle_age_ms: Some(60_000),
        price_ages_ms: [Some(1_000), Some(2_000)],
    }
}

/// Removing or swapping any assignment in `screener.rs:ScreenerRow::apply_range_deltas` must fail
/// the distinct-value assertion; otherwise a Screener column displays zero or another period's
/// movement instead of its matching retained-range delta.
#[test]
fn every_screener_delta_uses_its_matching_range_period() {
    let mut row = ScreenerRow::default();
    row.apply_range_deltas(
        Some(DerivedDeltaSnapshot {
            one_minute: 1.0,
            fifteen_minutes: 15.0,
            one_hour: 60.0,
            three_hours: 180.0,
            twenty_four_hours: 1_440.0,
            seventy_two_hours: 4_320.0,
            ..DerivedDeltaSnapshot::default()
        }),
        full_evidence(),
    );

    assert_eq!(
        [
            row.d_24h, row.d_3h, row.d_1h, row.d_15m, row.d_1m, row.d_72h
        ],
        [1_440.0, 180.0, 60.0, 15.0, 1.0, 4_320.0]
    );
}

/// The row build carries the 5m range and marks both windows measured on full evidence; the
/// signed hour and day deltas keep their sign.
#[test]
fn row_build_carries_5m_range_and_signed_hour_day_deltas() {
    let mut row = ScreenerRow::default();
    row.apply_range_deltas(
        Some(DerivedDeltaSnapshot {
            five_minutes: 5.0,
            fifteen_minutes: 15.0,
            ..DerivedDeltaSnapshot::default()
        }),
        full_evidence(),
    );
    row.apply_signed_deltas(Some(moonproto::state::MarketDeltaState {
        coin_1h_avg: 1.0,
        coin_24h_avg: 1.0,
        coin_1h_delta: -1.5,
        coin_24h_delta: 7.25,
        ..Default::default()
    }));
    assert_eq!(
        (
            row.d_5m,
            row.d_15m,
            row.range_5m_measured,
            row.range_15m_measured
        ),
        (5.0, 15.0, true, true)
    );
    assert_eq!(
        (row.coin_delta_1h, row.coin_delta_24h),
        (Some(-1.5), Some(7.25))
    );
}

/// A market without retained history or delta state says so, never poses as a real zero move.
#[test]
fn row_without_history_flags_it_and_leaves_signed_deltas_none() {
    let mut row = ScreenerRow {
        range_5m_measured: true,
        range_15m_measured: true,
        coin_delta_1h: Some(1.0),
        coin_delta_24h: Some(1.0),
        ..ScreenerRow::default()
    };
    row.apply_range_deltas(None, full_evidence());
    row.apply_signed_deltas(None);
    assert!(!row.range_5m_measured && !row.range_15m_measured);
    assert_eq!((row.coin_delta_1h, row.coin_delta_24h), (None, None));
}

/// The Screener's own range columns keep their neutral zero fallback without history.
#[test]
fn screener_range_columns_unchanged_without_history() {
    let mut row = ScreenerRow {
        d_5m: 9.0,
        d_15m: 9.0,
        d_24h: 9.0,
        ..ScreenerRow::default()
    };
    row.apply_range_deltas(None, RangeEvidence::default());
    assert_eq!(
        [
            row.d_24h, row.d_3h, row.d_1h, row.d_15m, row.d_5m, row.d_1m, row.d_72h
        ],
        [0.0; 7]
    );
}

/// An allocated store that retained nothing publishes an all-zero snapshot: still no history.
#[test]
fn allocated_empty_store_has_no_history() {
    let mut row = ScreenerRow::default();
    row.apply_range_deltas(
        Some(DerivedDeltaSnapshot::default()),
        RangeEvidence::default(),
    );
    assert!(!row.range_5m_measured && !row.range_15m_measured);
}

/// Each window stands on its own evidence, as MoonProto's accumulator does: fewer than three
/// sealed candles is no candle path at all; an older candle covers 15m but not 5m; a single price
/// point is no range.
#[test]
fn short_ranges_need_evidence_in_their_own_window() {
    let two_candles = RangeEvidence {
        sealed_candles: 2,
        newest_candle_age_ms: Some(60_000),
        price_ages_ms: [None, None],
    };
    assert!(!two_candles.measures(FIVE_MINUTES_MS));
    let ten_min_old = RangeEvidence {
        sealed_candles: 3,
        newest_candle_age_ms: Some(10 * 60_000),
        price_ages_ms: [Some(1_000), None],
    };
    assert!(!ten_min_old.measures(FIVE_MINUTES_MS));
    assert!(ten_min_old.measures(FIFTEEN_MINUTES_MS));
    let prices_only = RangeEvidence {
        sealed_candles: 0,
        newest_candle_age_ms: None,
        price_ages_ms: [Some(1_000), Some(4 * 60_000)],
    };
    assert!(prices_only.measures(FIVE_MINUTES_MS));
    let mut row = ScreenerRow::default();
    row.apply_range_deltas(Some(DerivedDeltaSnapshot::default()), ten_min_old);
    assert_eq!(
        (row.range_5m_measured, row.range_15m_measured),
        (false, true)
    );
}

/// A measured flat range keeps its real zero, unlike a never-computed signed delta.
#[test]
fn flat_measured_market_keeps_zero() {
    let mut row = ScreenerRow::default();
    row.apply_range_deltas(Some(DerivedDeltaSnapshot::default()), full_evidence());
    assert!(row.range_5m_measured);
    assert_eq!(row.d_5m, 0.0);
}

/// A baseline just installed (average set, delta still the placeholder zero) is not measured;
/// a computed nonzero delta over it is.
#[test]
fn installed_baseline_without_price_update_is_unmeasured() {
    assert_eq!(measured_signed_delta(2.0, 0.0), None);
    assert_eq!(measured_signed_delta(2.0, -0.4), Some(-0.4));
    assert_eq!(measured_signed_delta(0.0, -0.4), None);
    assert_eq!(measured_signed_delta(2.0, f64::NAN), None);
}

/// A missing hour baseline blanks only the hour delta; the day delta stands on its own.
#[test]
fn partial_baseline_leaves_only_that_delta_none() {
    let mut row = ScreenerRow::default();
    row.apply_signed_deltas(Some(moonproto::state::MarketDeltaState {
        coin_1h_avg: 0.0,
        coin_24h_avg: 3.0,
        coin_1h_delta: 0.0,
        coin_24h_delta: -4.0,
        ..Default::default()
    }));
    assert_eq!((row.coin_delta_1h, row.coin_delta_24h), (None, Some(-4.0)));
}

/// A Compact core keeps only its own markets from the provider's list, and every kept row is
/// stated for the consuming core, not the provider.
#[test]
fn narrow_to_catalog_keeps_own_markets_and_binds_consumer_core() {
    const PROVIDER: u64 = 1;
    const CORE_A: u64 = 2;
    let row = |market: &str| ScreenerRow {
        core: PROVIDER,
        market: market.into(),
        ..ScreenerRow::default()
    };
    let rows = vec![row("XALPHA"), row("XBETA"), row("XGAMMA")];
    let own = |m: &str| m == "XALPHA" || m == "XGAMMA";
    let kept = narrow_to_catalog(rows.clone(), Some(own), CORE_A);
    let names: Vec<_> = kept.iter().map(|r| r.market.to_string()).collect();
    assert_eq!(names, ["XALPHA", "XGAMMA"]);
    assert!(kept.iter().all(|r| r.core == CORE_A));

    let full = narrow_to_catalog(rows, None::<fn(&str) -> bool>, CORE_A);
    assert_eq!(full.len(), 3);
    assert!(full.iter().all(|r| r.core == CORE_A));
}
