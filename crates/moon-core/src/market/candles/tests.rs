use super::*;
use crate::feed::Side;
use std::collections::BTreeMap;
use std::time::Instant;

fn tick(time_ms: f64, price: f32, qty: f32) -> Tick {
    Tick {
        time_ms,
        price,
        qty,
        side: Side::Buy,
    }
}

fn candle(t: f64, o: f32, h: f32, l: f32, c: f32, v: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: t,
        open: o,
        high: h,
        low: l,
        close: c,
        volume: v,
        quote_volume: 0.0,
    }
}

/// `market/candles.rs:estimate_quote_volume` replacing OHLC4 with close makes range-only history
/// report an extreme rather than its midpoint, so the quote-money band misstates turnover.
#[test]
fn quote_turnover_estimate_is_bounded_midpoint_based_and_orientation_invariant() {
    let volume = 7.0;
    let estimate = estimate_quote_volume(volume, 12.0, 20.0, 10.0, 18.0);
    assert!((volume * 10.0..=volume * 20.0).contains(&estimate));

    let range_only = estimate_quote_volume(volume, 20.0, 20.0, 10.0, 10.0);
    assert_eq!(range_only, volume * (20.0 + 10.0) * 0.5);
    assert_eq!(
        range_only,
        estimate_quote_volume(volume, 10.0, 20.0, 10.0, 20.0),
        "orienting a range-only row must not change its OHLC4 turnover estimate"
    );
    for invalid in [0.0, -1.0, f32::NAN] {
        assert_eq!(estimate_quote_volume(invalid, 12.0, 20.0, 10.0, 18.0), 0.0);
    }
    assert_eq!(
        estimate_quote_volume(volume, f32::NAN, 20.0, 10.0, 18.0),
        0.0
    );
}

/// `market/candles.rs:aggregate_trades` and `resample` estimating instead of summing price times
/// quantity makes a live chart disagree with the exact trades that formed a candle.
#[test]
fn tick_turnover_stays_exact_through_late_resend_and_resample() {
    let trades = [
        tick(1.0 * M, 10.0, 2.0),
        tick(6.0 * M, 20.0, 3.0),
        tick(2.0 * M, 30.0, 1.0),
    ];
    let mut buckets = Vec::new();
    aggregate_trades(&trades, TF5, &mut buckets);
    assert_eq!(
        buckets[0].quote_volume, 50.0,
        "late resend adds its own price times quantity"
    );
    assert_eq!(buckets[1].quote_volume, 60.0);

    let mut coarse = Vec::new();
    resample(&buckets, 15 * 60_000, &mut coarse);
    assert_eq!(
        coarse[0].quote_volume, 110.0,
        "a coarse bucket sums exact child turnover"
    );
}

/// `market/candles.rs:compose_with_coarse` dropping the copied turnover field makes history-tail
/// buckets render as zero quote money even though their cached data is present.
#[test]
fn coarse_composition_preserves_the_cached_quote_turnover() {
    let minute = 60_000.0;
    let mut cached = candle(5.0 * minute, 10.0, 12.0, 9.0, 11.0, 3.0);
    cached.quote_volume = 33.0;
    let mut out = Vec::new();
    compose_with_coarse(
        &[
            candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
            candle(10.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
        ],
        minute,
        &[CoarseLayer {
            rows: &[cached],
            tf_ms: 5.0 * minute,
        }],
        &mut out,
    );
    assert_eq!(
        out.iter()
            .find(|(c, _)| c.t_open_ms == cached.t_open_ms)
            .map(|(c, _)| c.quote_volume),
        Some(33.0)
    );
}

const M: f64 = 60_000.0;
const TF5: i64 = 5 * 60_000;

#[test]
fn aggregate_basic_buckets() {
    let trades = [
        tick(0.0, 10.0, 1.0),
        tick(1.0 * M, 12.0, 2.0),
        tick(4.0 * M, 11.0, 1.0),
        tick(5.0 * M, 9.0, 3.0),
    ];
    let mut out = Vec::new();
    aggregate_trades(&trades, TF5, &mut out);
    let mut first = candle(0.0, 10.0, 12.0, 10.0, 11.0, 4.0);
    first.quote_volume = 45.0;
    let mut second = candle(5.0 * M, 9.0, 9.0, 9.0, 9.0, 3.0);
    second.quote_volume = 27.0;
    assert_eq!(out, vec![first, second]);
}

#[test]
fn aggregate_late_resend_updates_old_bucket() {
    let trades = [
        tick(1.0 * M, 10.0, 1.0),
        tick(6.0 * M, 20.0, 1.0),
        tick(2.0 * M, 30.0, 1.0), // Late resend into the first bucket.
    ];
    let mut out = Vec::new();
    aggregate_trades(&trades, TF5, &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].high, 30.0);
    assert_eq!(out[0].volume, 2.0);
    // The first bucket's close remains 10.0 because ordering is not reconstructed.
    assert_eq!(out[0].close, 10.0);
}

/// MoonProto's trade ring returns rows in append order, so a late resend can be the ONLY trade of
/// a bucket lying between two buckets the series already holds. That bucket is not empty and not
/// older than the series: it must get its own candle, in time order. Expected by hand: bucket
/// 0..5m holds the 10.0 trade, 5m..10m only the late 11.0 trade, 10m..15m the 12.0 trade.
#[test]
fn aggregate_late_resend_into_a_missing_middle_bucket_keeps_its_candle() {
    let trades = [
        tick(1.0 * M, 10.0, 1.0),
        tick(11.0 * M, 12.0, 1.0),
        tick(6.0 * M, 11.0, 2.0), // Late resend; nothing else traded in 5m..10m.
    ];
    let mut out = Vec::new();
    aggregate_trades(&trades, TF5, &mut out);
    let mut middle = candle(5.0 * M, 11.0, 11.0, 11.0, 11.0, 2.0);
    middle.quote_volume = 22.0;
    assert_eq!(out.len(), 3);
    assert_eq!(out[1], middle);
    assert_eq!(out[0].t_open_ms, 0.0);
    assert_eq!(out[2].t_open_ms, 10.0 * M);
}

#[test]
fn resample_5m_to_15m() {
    let rows = [
        candle(0.0, 1.0, 3.0, 0.5, 2.0, 1.0),
        candle(5.0 * M, 2.0, 4.0, 1.5, 3.0, 1.0),
        candle(10.0 * M, 3.0, 5.0, 2.5, 4.0, 1.0),
        candle(15.0 * M, 4.0, 6.0, 3.5, 5.0, 1.0),
    ];
    let mut out = Vec::new();
    resample(&rows, 15 * 60_000, &mut out);
    assert_eq!(
        out,
        vec![
            candle(0.0, 1.0, 5.0, 0.5, 4.0, 3.0),
            candle(15.0 * M, 4.0, 6.0, 3.5, 5.0, 1.0),
        ]
    );
}

#[test]
fn rebuild_prefers_server_before_first_full_trade_bucket() {
    // The base has the 0- and 5-minute buckets, while trades produce local buckets at
    // 5 and 10 minutes. Base coverage at the first local timestamp moves the overlay to 10.
    let server = [
        candle(0.0, 1.0, 2.0, 0.5, 1.5, 10.0),
        candle(5.0 * M, 1.5, 3.0, 1.0, 2.0, 10.0),
    ];
    let trades = [
        tick(7.0 * M, 100.0, 1.0), // This row creates the covered 5-minute local bucket.
        tick(10.0 * M, 2.0, 1.0),
        tick(12.0 * M, 2.5, 1.0),
    ];
    let mut s = CandleSeries::default();
    s.rebuild(TF5, &server, TF5, &trades);
    let c = s.candles();
    assert_eq!(c.len(), 3);
    // The base row is retained at the covered first local timestamp.
    assert_eq!(c[1], server[1]);
    // The 10-minute bucket is local.
    assert_eq!(c[2].t_open_ms, 10.0 * M);
    assert_eq!(c[2].open, 2.0);
    assert_eq!(c[2].close, 2.5);
}

/// A thin market must not punch holes in a base that covers those buckets.
///
/// Trades are the better source for a bucket they actually cover, but only for that bucket. On a
/// coin that trades a few times an hour the overlay used to start at the FIRST trade in the window
/// and discard every base candle after it, so a full exchange history collapsed to the handful of
/// buckets that happened to contain a trade — measured live on CETUSUSDC as 15 candles across a
/// span holding 57, with 672 cached rows available and unused.
#[test]
fn rebuild_keeps_base_in_buckets_the_trades_do_not_cover() {
    let base: Vec<ChartCandle> = (0..5)
        .map(|i| {
            let t = i as f64 * TF5 as f64;
            candle(t, 10.0, 11.0, 9.0, 10.5, 1.0)
        })
        .collect();
    // Two trades in a five-bucket base: the first bucket and the last, four apart.
    let trades = [
        tick(1.0 * M, 20.0, 1.0),
        tick(4.0 * TF5 as f64 + M, 30.0, 1.0),
    ];

    let mut s = CandleSeries::default();
    s.rebuild(TF5, &base, TF5, &trades);
    let out = s.candles();

    assert_eq!(
        out.len(),
        5,
        "every base bucket must survive; trades only replace the ones they cover, got {:?}",
        out.iter()
            .map(|c| c.t_open_ms / TF5 as f64)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        out[1].close, 10.5,
        "an untraded bucket keeps its base candle"
    );
    assert_eq!(out[2].close, 10.5);
    assert_eq!(out[3].close, 10.5);
    assert_eq!(
        out[4].close, 30.0,
        "a traded bucket is still won by the trade that covers it"
    );
}

/// A live trade must take over a base bucket, not add itself on top of it.
///
/// The per-bucket merge lets the series END with a base candle — the base runs to now while a
/// thin market's last trade is older. That bucket's volume is already complete from the source,
/// so the live drain adding trade quantity to it would double count. Before the merge the series
/// always ended in a trade-derived candle and this could not happen.
#[test]
fn push_trades_takes_over_a_base_bucket_instead_of_adding_to_it() {
    let base: Vec<ChartCandle> = (0..6)
        .map(|i| candle(i as f64 * TF5 as f64, 10.0, 11.0, 9.0, 10.5, 100.0))
        .collect();
    // One trade, early. Buckets 2..5 stay base, so the series ends on a base candle.
    let trades = [tick(1.0 * TF5 as f64 + M, 20.0, 1.0)];
    let mut s = CandleSeries::default();
    s.rebuild(TF5, &base, TF5, &trades);
    assert_eq!(s.candles().len(), 6);
    assert_eq!(
        s.candles()[5].volume,
        100.0,
        "the last bucket is still the base candle"
    );

    // A live trade lands in that last, base-derived bucket.
    assert!(s.push_trades(&[tick(5.0 * TF5 as f64 + M, 42.0, 3.0)]));
    let last = s.candles()[5];
    assert_eq!(
        last.volume, 3.0,
        "the bucket is taken over by the trade, not added to the source's complete volume"
    );
    assert_eq!(last.close, 42.0);
    assert_eq!(s.candles().len(), 6, "taking over must not add a bucket");

    // A second live trade in the same bucket now accumulates normally.
    assert!(s.push_trades(&[tick(5.0 * TF5 as f64 + 2.0 * M, 44.0, 2.0)]));
    assert_eq!(s.candles()[5].volume, 5.0);
    assert_eq!(s.candles()[5].close, 44.0);
}

/// The base bucket the series ends on is taken over even when the window holds a full
/// trade-built bucket earlier on.
///
/// Same thin market as above, but the window's trades reach two buckets: bucket 1 (the partial
/// first one, which the base keeps) and bucket 2, which the trades build. Buckets 3..5 stay base,
/// so the series still ends on a base candle whose volume (100) the source reported in full. By
/// the contract of the test above, the first live trade in bucket 5 (qty 3) takes that bucket
/// over: volume 3, not 100 + 3 = 103.
#[test]
fn push_trades_takes_over_a_trailing_base_bucket_after_a_trade_built_one() {
    let base: Vec<ChartCandle> = (0..6)
        .map(|i| candle(i as f64 * TF5 as f64, 10.0, 11.0, 9.0, 10.5, 100.0))
        .collect();
    let trades = [
        tick(1.0 * TF5 as f64 + M, 20.0, 1.0),
        tick(2.0 * TF5 as f64 + M, 21.0, 1.0),
    ];
    let mut s = CandleSeries::default();
    s.rebuild(TF5, &base, TF5, &trades);
    assert_eq!(s.trade_built_opens(), &[2 * TF5]);
    assert_eq!(
        s.candles()[5].volume,
        100.0,
        "the last bucket is still the base candle"
    );

    assert!(s.push_trades(&[tick(5.0 * TF5 as f64 + M, 42.0, 3.0)]));
    let last = s.candles()[5];
    assert_eq!(
        last.volume, 3.0,
        "the base bucket is taken over by the trade, not added to the source's complete volume"
    );
    assert_eq!(last.close, 42.0);
    assert_eq!(s.candles().len(), 6, "taking over must not add a bucket");
}

/// A late resend into an older base bucket must not add to its volume either.
///
/// The window's trades reach bucket 1 (the partial first one, which the base keeps) and bucket 5,
/// which the trades build. Bucket 4 stays a base candle whose volume (100) the source reported in
/// full. A late resend then lands in bucket 4 with qty 3: by the contract of
/// `push_trades_takes_over_a_base_bucket_instead_of_adding_to_it`, its volume stays 100, not
/// 100 + 3 = 103, and its turnover stays the base's. Its high still widens to the resent price.
#[test]
fn late_resend_into_a_base_bucket_does_not_add_to_its_volume() {
    let base: Vec<ChartCandle> = (0..6)
        .map(|i| candle(i as f64 * TF5 as f64, 10.0, 11.0, 9.0, 10.5, 100.0))
        .collect();
    let trades = [
        tick(1.0 * TF5 as f64 + M, 20.0, 1.0),
        tick(5.0 * TF5 as f64 + M, 21.0, 1.0),
    ];
    let mut s = CandleSeries::default();
    s.rebuild(TF5, &base, TF5, &trades);
    assert_eq!(s.trade_built_opens(), &[5 * TF5]);
    assert_eq!(s.candles()[4].volume, 100.0);
    let quote_before = s.candles()[4].quote_volume;

    assert!(s.push_trades(&[tick(4.0 * TF5 as f64 + M, 12.0, 3.0)]));
    let c = s.candles()[4];
    assert_eq!(c.volume, 100.0, "base bucket 4 volume");
    assert_eq!(c.quote_volume, quote_before, "base bucket 4 turnover");
    assert_eq!(c.high, 12.0, "the resent price still widens the high");
}

/// Taking over a base bucket must not erase the prices that already traded in it.
///
/// A daily chart whose trade ring holds only the last hours: the one local bucket (today) is
/// partial, the base covers it, so `rebuild` keeps the base candle as the complete one — today
/// opened at 10, reached 11 and 9. The first live trade at 10.3 then takes the bucket over. By
/// hand: the bucket's high is at least max(11, 10.3) = 11, its low at most min(9, 10.3) = 9, and
/// its open is still the day's first price, 10 — a candle cannot exclude a price that traded in it.
#[test]
fn push_trades_takeover_keeps_the_base_buckets_traded_range() {
    const DAY: i64 = 86_400_000;
    let day = 20_000.0 * DAY as f64;
    let base = [candle(day, 10.0, 11.0, 9.0, 10.2, 500.0)];
    let mut s = CandleSeries::default();
    s.rebuild(DAY, &base, DAY, &[tick(day + 20.0 * 60.0 * M, 10.2, 1.0)]);
    assert_eq!(s.candles().len(), 1);
    assert_eq!(
        s.candles()[0].high,
        11.0,
        "rebuild keeps the complete base candle"
    );

    assert!(s.push_trades(&[tick(day + 21.0 * 60.0 * M, 10.3, 2.0)]));
    let c = s.candles()[0];
    assert_eq!(c.open, 10.0, "the day's open is not the first live trade");
    assert_eq!(c.high, 11.0, "the base's high traded in this bucket");
    assert_eq!(c.low, 9.0, "the base's low traded in this bucket");
    assert_eq!(c.close, 10.3);
}

#[test]
fn rebuild_without_server_takes_partial_first() {
    let trades = [tick(7.0 * M, 5.0, 1.0), tick(12.0 * M, 6.0, 1.0)];
    let mut s = CandleSeries::default();
    s.rebuild(60_000, &[], TF5, &trades); // A 1-minute target cannot use a 5-minute base.
    assert_eq!(s.candles().len(), 2);
    assert_eq!(s.candles()[0].t_open_ms, 7.0 * M);
}

#[test]
fn rebuild_resamples_native_base_tf() {
    // Resample pairs from a 30-minute base into a 60-minute series.
    let base = [
        candle(0.0, 1.0, 3.0, 0.5, 2.0, 1.0),
        candle(30.0 * M, 2.0, 4.0, 1.5, 3.0, 1.0),
    ];
    let mut s = CandleSeries::default();
    s.rebuild(60 * 60_000, &base, 30 * 60_000, &[]);
    assert_eq!(s.candles(), &[candle(0.0, 1.0, 4.0, 0.5, 3.0, 2.0)]);
    // Ignore a non-divisible base: a 5-minute series cannot use a 30-minute base.
    let mut s2 = CandleSeries::default();
    s2.rebuild(TF5, &base, 30 * 60_000, &[]);
    assert!(s2.candles().is_empty());
}

#[test]
fn push_trades_updates_live_and_seals() {
    let mut s = CandleSeries::default();
    s.rebuild(TF5, &[], TF5, &[tick(1.0 * M, 10.0, 1.0)]);
    let rev = s.revision();
    assert!(s.push_trades(&[tick(2.0 * M, 12.0, 1.0)]));
    assert_eq!(s.candles().len(), 1);
    assert_eq!(s.candles()[0].high, 12.0);
    assert!(s.push_trades(&[tick(6.0 * M, 8.0, 1.0)])); // A bucket crossing opens a candle.
    assert_eq!(s.candles().len(), 2);
    assert_eq!(s.candles()[1].open, 8.0);
    assert_ne!(s.revision(), rev);
}

#[test]
fn price_range_covers_window_only() {
    let mut s = CandleSeries::default();
    s.rebuild(
        TF5,
        &[
            candle(0.0, 1.0, 100.0, 0.5, 2.0, 1.0),
            candle(5.0 * M, 2.0, 3.0, 1.5, 2.5, 1.0),
        ],
        TF5,
        &[],
    );
    // A window covering only the second bucket excludes the first bucket's extremes.
    let r = s.price_range(5.0 * M, 9.0 * M).unwrap();
    assert_eq!(r, (1.5, 3.0));
    assert_eq!(s.price_range(0.0, 20.0 * M).unwrap(), (0.5, 100.0));
}

#[test]
fn normalize_ohlc_unswaps_server_wire_order() {
    // Preserve an already valid candle.
    assert_eq!(
        normalize_ohlc(10.0, 12.0, 9.0, 11.0),
        (10.0, 12.0, 9.0, 11.0)
    );
    // With swapped (o,c,h,l) = (high, low, open, close), a real candle with
    // o=10, h=12, l=9, c=11 arrives as o=12, c=9, h=10, l=11.
    let (o, h, l, c) = normalize_ohlc(12.0, 10.0, 11.0, 9.0);
    assert_eq!((o, h, l, c), (10.0, 12.0, 9.0, 11.0));
    // A wickless bearish candle (o==h, c==l) is indistinguishable from valid data and stays intact.
    assert_eq!(normalize_ohlc(12.0, 12.0, 9.0, 9.0), (12.0, 12.0, 9.0, 9.0));
    // Preserve a flat candle.
    assert_eq!(normalize_ohlc(5.0, 5.0, 5.0, 5.0), (5.0, 5.0, 5.0, 5.0));
    // For garbage input, expand the range while preserving o/c.
    let (o, h, l, c) = normalize_ohlc(10.0, 11.0, 12.0, 9.5);
    assert_eq!((o, c), (10.0, 9.5));
    assert_eq!((h, l), (12.0, 9.5));
}

#[test]
fn orient_range_rows_by_direction() {
    // Snapshot rows contain only the range: open==high and close==low.
    let mut rows = vec![
        candle(0.0, 12.0, 12.0, 10.0, 10.0, 1.0), // Keep the first row as received (down).
        candle(5.0 * M, 14.0, 14.0, 12.0, 12.0, 1.0), // Midpoint 13 > 11: orient up.
        candle(10.0 * M, 12.0, 12.0, 9.0, 9.0, 1.0), // Midpoint 10.5 < 13: orient down.
    ];
    orient_range_rows(&mut rows);
    assert_eq!((rows[0].open, rows[0].close), (12.0, 10.0));
    assert_eq!((rows[1].open, rows[1].close), (12.0, 14.0)); // Reoriented upward.
    assert_eq!((rows[2].open, rows[2].close), (12.0, 9.0));
    // Leave a real candle with wicks unchanged.
    let honest = candle(0.0, 10.0, 12.0, 9.0, 11.0, 1.0);
    let mut rows2 = vec![honest];
    orient_range_rows(&mut rows2);
    assert_eq!(rows2[0], honest);
}

#[test]
fn deep_kind_mapping() {
    assert_eq!(deep_kind_min_for_tf(1), 1);
    assert_eq!(deep_kind_min_for_tf(5), 5);
    assert_eq!(deep_kind_min_for_tf(30), 30);
    assert_eq!(deep_kind_min_for_tf(60), 60);
    assert_eq!(deep_kind_min_for_tf(240), 240);
    assert_eq!(deep_kind_min_for_tf(1440), 1440);
}

/// A new chart displays one-minute filled candles with both trade zones at Max.
#[test]
fn cfg_defaults_sane() {
    let cfg = CandleViewCfg::default();
    assert_eq!(cfg.tf_min, 1);
    assert_eq!(cfg.mode, CANDLE_MODE_FILLED);
    assert_eq!((cfg.trade_candles, cfg.hide_candles), (65535, 65535));
    assert!(
        cfg.carried_lines.is_none(),
        "a fresh value carries nothing to migrate"
    );
    // Clamp an unknown or removed timeframe to 5 minutes, including legacy 15-minute configs.
    let bad = CandleViewCfg { tf_min: 15, ..cfg };
    assert_eq!(bad.tf_ms(), TF5);
    // Map legacy 30-second code 0 to 1 minute, and verify the one-day timeframe.
    assert_eq!(CandleViewCfg { tf_min: 0, ..cfg }.tf_ms(), 60_000);
    assert_eq!(
        CandleViewCfg {
            tf_min: 1440,
            ..cfg
        }
        .tf_ms(),
        86_400_000
    );
}

/// A `layout.toml` or `charts.json` written before the price-line split carries only
/// `price_lines`. It is still read — into the carrier the startup pass moves to
/// `ChartGraphicsCfg` — because losing it would turn BOTH lines back on for every user who had
/// them off, which is exactly the setting they went into the popup to change.
#[test]
fn legacy_price_lines_flag_is_carried_for_both_split_lines() {
    let off: CandleViewCfg = toml::from_str("tf_min = 5\nprice_lines = false\n")
        .expect("a pre-split layout.toml must still load");
    let carried = off.carried_lines.expect("carried");
    assert_eq!(carried.last_price_line, Some(false));
    assert_eq!(carried.mark_price_line, Some(false));
    assert_eq!(
        carried.moonshot_zone, None,
        "a key the file never had is not invented"
    );

    let on: CandleViewCfg =
        serde_json::from_str(r#"{"tf_min":5,"price_lines":true}"#).expect("a pre-split spec loads");
    let carried = on.carried_lines.expect("carried");
    assert_eq!(carried.last_price_line, Some(true));
    assert_eq!(carried.mark_price_line, Some(true));
}

/// A file carrying BOTH the legacy flag and a split one keeps the split value: the legacy flag is
/// a fallback, not an override, or a stale key would outrank what the user last clicked.
#[test]
fn split_price_line_flags_outrank_the_legacy_one() {
    let cfg: CandleViewCfg =
        serde_json::from_str(r#"{"price_lines":false,"mark_price_line":true}"#)
            .expect("a mixed spec loads");
    let carried = cfg.carried_lines.expect("carried");
    assert_eq!(
        carried.last_price_line,
        Some(false),
        "the legacy flag still covers last"
    );
    assert_eq!(
        carried.mark_price_line,
        Some(true),
        "the split flag wins for mark"
    );
}

/// The carrier survives a save for as long as it is carried — under the old keys, never as a
/// key of its own — and a value carrying nothing writes none of them. That is what lets a save
/// that lands before the carry-over is committed leave the next launch's pass something to read.
#[test]
fn the_carrier_is_written_back_under_the_old_keys_until_consumed() {
    let cfg: CandleViewCfg =
        serde_json::from_str(r#"{"tf_min":5,"moonshot_zone":false}"#).expect("loads");
    assert!(cfg.carried_lines.is_some());
    let text = serde_json::to_string(&cfg).expect("serializes");
    assert!(
        text.contains(r#""moonshot_zone":false"#),
        "still carried: written back"
    );
    assert!(
        !text.contains("last_price_line"),
        "a key the file never had is not invented"
    );
    assert!(!text.contains("carried_lines"));
    let back: CandleViewCfg = serde_json::from_str(&text).expect("reloads");
    assert_eq!(back, cfg);

    let consumed = CandleViewCfg {
        carried_lines: None,
        ..cfg
    };
    let text = serde_json::to_string(&consumed).expect("serializes");
    assert!(
        !text.contains("moonshot_zone"),
        "consumed: the old key is gone"
    );
}

/// Missing keys use the shipped settings while explicit older chart choices survive decoding.
#[test]
fn missing_keys_fall_back_to_defaults() {
    let empty: CandleViewCfg = serde_json::from_str("{}").expect("an empty spec loads");
    assert_eq!(empty, CandleViewCfg::default());
    let old: CandleViewCfg =
        toml::from_str("tf_min = 5\nmode = 2\ntrade_candles = 50\nhide_candles = 50\n")
            .expect("an older table loads");
    assert_eq!((old.tf_min, old.mode), (5, CANDLE_MODE_OUTLINE_IN_ZONE));
    assert_eq!((old.trade_candles, old.hide_candles), (50, 50));
    let trade_only: CandleViewCfg = toml::from_str("trade_candles = 7\n").unwrap();
    assert_eq!(
        (trade_only.trade_candles, trade_only.hide_candles),
        (7, 65535)
    );
    let hide_only: CandleViewCfg = serde_json::from_str(r#"{"hide_candles":2}"#).unwrap();
    assert_eq!(
        (hide_only.trade_candles, hide_only.hide_candles),
        (65535, 2)
    );
}

/// A hand-written `nan` must not reach the config. It compares unequal to itself, so the engine's
/// "did the candle view change?" check would fire on EVERY frame, marking the view dirty and
/// rebuilding order geometry forever.
#[test]
fn a_non_finite_outline_width_falls_back_to_the_default() {
    let cfg: CandleViewCfg = toml::from_str("outline_px = nan\n").expect("loads");
    assert_eq!(cfg.outline_px, CandleViewCfg::default().outline_px);
    assert_eq!(cfg, cfg, "the loaded config must compare equal to itself");
}

/// Only what the history read consumes may buy a pane reset. A style checkbox or a leftover
/// carrier must leave the reduced value untouched, while the timeframe must move it.
#[test]
fn history_inputs_ignores_style_and_overlay_fields() {
    let base = CandleViewCfg::default();
    let styled = CandleViewCfg {
        outline_px: 3.0,
        wicks_in_zone: !base.wicks_in_zone,
        neutral_in_zone: !base.neutral_in_zone,
        hide_candles: 5,
        trades_limit: 7,
        carried_lines: Some(CarriedLines {
            last_price_line: Some(false),
            mark_price_line: None,
            moonshot_zone: None,
        }),
        ..base
    };
    assert_eq!(
        styled.history_inputs(),
        base.history_inputs(),
        "a style or overlay change must not reset the pane's history"
    );

    for changed in [
        CandleViewCfg { tf_min: 30, ..base },
        CandleViewCfg {
            mode: CANDLE_MODE_OFF,
            ..base
        },
        CandleViewCfg {
            trade_candles: 50,
            ..base
        },
    ] {
        assert_ne!(
            changed.history_inputs(),
            base.history_inputs(),
            "a read input must still reset: {changed:?}"
        );
    }
}

/// The `[candle_view]` block copied VERBATIM out of a real `layout.toml` this machine had written
/// before the split, with the price lines deliberately turned off. A synthetic fixture would only
/// prove the migration against the keys the migration itself knows about.
#[test]
fn a_real_pre_split_layout_block_still_loads() {
    let cfg: CandleViewCfg = toml::from_str(
        "tf_min = 1\n\
         mode = 0\n\
         trade_candles = 0\n\
         hide_candles = 0\n\
         trades_limit = 50000\n\
         outline_px = 1.0\n\
         wicks_in_zone = true\n\
         neutral_in_zone = false\n\
         price_lines = false\n",
    )
    .expect("a layout.toml written before the split must still load");

    assert_eq!(cfg.tf_min, 1);
    assert_eq!(cfg.mode, CANDLE_MODE_FILLED);
    assert_eq!(cfg.trade_candles, 0);
    assert!(cfg.wicks_in_zone);
    assert!(!cfg.neutral_in_zone);
    let carried = cfg
        .carried_lines
        .expect("the user had the price lines off: carried");
    assert_eq!(carried.last_price_line, Some(false));
    assert_eq!(carried.mark_price_line, Some(false));
    assert_eq!(
        carried.moonshot_zone, None,
        "a key that did not exist is not invented"
    );
}

/// Saving and reloading must be lossless, or a setting would drift every time the app writes its
/// config. The wire shim only affects reading, so this is the guard that it stays symmetric.
#[test]
fn candle_view_survives_a_save_and_reload_round_trip() {
    // EVERY field differs from the default on purpose: a field the wire shim forgets is filled
    // from the default on load, so a fixture sharing any default value would let that loss pass.
    // Spelled out in full rather than through `..default()` for the same reason — a field added
    // later fails to compile here until someone gives it a non-default value.
    let cfg = CandleViewCfg {
        tf_min: 30,
        mode: CANDLE_MODE_FILLED,
        trade_candles: 10,
        hide_candles: 2,
        trades_limit: 1_234,
        outline_px: 3.0,
        wicks_in_zone: false,
        neutral_in_zone: true,
        // `None` is what every value the popup writes holds; the carried case has a test of its
        // own above.
        carried_lines: None,
    };
    let toml_back: CandleViewCfg =
        toml::from_str(&toml::to_string(&cfg).expect("serializes")).expect("reloads");
    assert_eq!(toml_back, cfg);
    let json_back: CandleViewCfg =
        serde_json::from_str(&serde_json::to_string(&cfg).expect("serializes")).expect("reloads");
    assert_eq!(json_back, cfg);
}

/// `candles::first_full_bucket_ms` must refuse only a leading partial bucket; replacing its
/// ceil-and-boundary body with the former plain floor would overwrite a complete cached candle
/// with the tail of a restarted trade ring.
#[test]
fn first_full_bucket_refuses_a_partial_leading_bucket_without_losing_aligned_ones() {
    let tf = 5 * 60_000;

    assert_eq!(
        first_full_bucket_ms(300_001.0, tf),
        600_000,
        "a source starting inside a bucket cannot seal that bucket"
    );
    assert_eq!(
        first_full_bucket_ms(600_000.0, tf),
        600_000,
        "a source starting on a boundary already covers a whole bucket"
    );
    assert_eq!(
        first_full_bucket_ms(-600_000.0, tf),
        -600_000,
        "a negative boundary must not move toward zero"
    );
    assert_eq!(
        first_full_bucket_ms(0.0, tf),
        0,
        "the epoch boundary must remain the epoch"
    );
}

/// `candles::compose_with_coarse` must fill an interior cache hole; deleting interior-hole
/// discovery makes a fragmented chart leave its cached minutes undrawn after a restart.
#[test]
fn compose_with_coarse_fills_interior_holes_in_ascending_gpu_order() {
    let minute = 60_000.0;
    let series = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(10.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
    ];
    let five_minute_rows = [candle(5.0 * minute, 20.0, 21.0, 19.0, 20.5, 1.0)];
    let mut out = Vec::new();

    compose_with_coarse(
        &series,
        minute,
        &[CoarseLayer {
            rows: &five_minute_rows,
            tf_ms: 5.0 * minute,
        }],
        &mut out,
    );

    assert!(
        out.iter()
            .any(|(c, tf)| c.t_open_ms == 5.0 * minute && *tf == 5.0 * minute as f32),
        "the five-minute cache row must appear inside the missing one-minute stretch"
    );
    assert!(
        out.windows(2)
            .all(|pair| pair[0].0.t_open_ms <= pair[1].0.t_open_ms),
        "GPU consumers require candles in ascending opening-time order"
    );
    assert!(
        out.iter().all(|(_, tf)| *tf > 0.0),
        "each candle needs a positive drawing width"
    );
}

/// `candles::compose_with_coarse` must use only layers that fit and must pass each residual hole
/// to the next layer; changing the inclusive width check to `>` drops an exactly-fitting cache
/// bucket and leaves a visible chart gap.
#[test]
fn compose_with_coarse_uses_inclusive_width_and_only_the_remaining_holes() {
    let minute = 60_000.0;
    let series = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(6.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
    ];
    let exact_fit = [candle(0.0, 20.0, 21.0, 19.0, 20.5, 1.0)];
    let mut out = Vec::new();
    compose_with_coarse(
        &series,
        minute,
        &[CoarseLayer {
            rows: &exact_fit,
            tf_ms: 5.0 * minute,
        }],
        &mut out,
    );
    assert!(
        out.iter()
            .any(|(c, tf)| c.t_open_ms == 0.0 && *tf == 5.0 * minute as f32),
        "a hole exactly one coarse period wide accepts its aligned coarse bucket"
    );

    let wide_series = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(332.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
    ];
    let daily_rows = [candle(0.0, 30.0, 31.0, 29.0, 30.5, 1.0)];
    compose_with_coarse(
        &wide_series,
        minute,
        &[CoarseLayer {
            rows: &daily_rows,
            tf_ms: 1_440.0 * minute,
        }],
        &mut out,
    );
    assert_eq!(
        out.len(),
        wide_series.len(),
        "a daily bucket cannot represent the measured 331-minute hole"
    );

    let five_minute_rows = [candle(5.0 * minute, 20.0, 21.0, 19.0, 20.5, 1.0)];
    let twenty_minute_rows = [
        candle(0.0, 30.0, 31.0, 29.0, 30.5, 1.0),
        candle(20.0 * minute, 31.0, 32.0, 30.0, 31.5, 1.0),
        candle(40.0 * minute, 32.0, 33.0, 31.0, 32.5, 1.0),
    ];
    let series = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(60.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
    ];
    compose_with_coarse(
        &series,
        minute,
        &[
            CoarseLayer {
                rows: &five_minute_rows,
                tf_ms: 5.0 * minute,
            },
            CoarseLayer {
                rows: &twenty_minute_rows,
                tf_ms: 20.0 * minute,
            },
        ],
        &mut out,
    );
    assert_eq!(
        out.iter()
            .filter(|(c, tf)| c.t_open_ms == 5.0 * minute && *tf == 5.0 * minute as f32)
            .count(),
        1,
        "the finer row is emitted once while the coarser layer reaches its uncovered neighbours"
    );
    assert!(
        out.iter()
            .any(|(c, tf)| c.t_open_ms == 20.0 * minute && *tf == 20.0 * minute as f32),
        "the coarser layer reaches the five-minute layer's long internal residual"
    );
}

/// `candles::compose_with_coarse` must preserve its degenerate input contract; dropping those
/// branches can blank a newly opened chart or duplicate an already continuous one.
#[test]
fn compose_with_coarse_preserves_empty_single_and_contiguous_series_inputs() {
    let minute = 60_000.0;
    let rows = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(5.0 * minute, 11.0, 12.0, 10.0, 11.5, 1.0),
    ];
    let layer = [CoarseLayer {
        rows: &rows,
        tf_ms: 5.0 * minute,
    }];
    let mut out = Vec::new();
    compose_with_coarse(&[], minute, &layer, &mut out);
    assert_eq!(
        out.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
        rows,
        "an empty fine series falls back to every available coarse row"
    );

    let single = [candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0)];
    compose_with_coarse(&single, minute, &[], &mut out);
    assert_eq!(out, vec![(single[0], minute as f32)]);

    let contiguous = [
        candle(0.0, 10.0, 11.0, 9.0, 10.5, 1.0),
        candle(minute, 11.0, 12.0, 10.0, 11.5, 1.0),
        candle(2.0 * minute, 12.0, 13.0, 11.0, 12.5, 1.0),
    ];
    compose_with_coarse(&contiguous, minute, &[], &mut out);
    assert_eq!(
        out,
        contiguous
            .iter()
            .copied()
            .map(|c| (c, minute as f32))
            .collect::<Vec<_>>(),
        "empty layers leave an already complete fine series untouched"
    );
}

/// `market/candles.rs:thin_ticks` synthesising bucket-mid points or dropping its role ordering
/// lies about when a market traded and can draw points out of chronological order.
#[test]
fn thin_ticks_keeps_only_real_ascending_points_and_copies_non_positive_buckets() {
    let input = vec![
        tick(0.0, 10.0, 1.0),
        tick(100.0, 14.0, 2.0),
        tick(200.0, 8.0, 3.0),
        tick(300.0, 12.0, 4.0),
        tick(1_000.0, 20.0, 5.0),
        tick(1_100.0, 18.0, 6.0),
        tick(1_200.0, 22.0, 7.0),
        tick(1_300.0, 19.0, 8.0),
        tick(1_400.0, 21.0, 9.0),
    ];
    let mut thinned = Vec::new();
    thin_ticks(&input, 1_000, &mut thinned);

    assert!(
        thinned.iter().all(|point| input.iter().any(|source| {
            source.time_ms == point.time_ms
                && source.price == point.price
                && source.qty == point.qty
        })),
        "every emitted point must be an exact time, price, and quantity observed in the input"
    );
    assert!(
        thinned
            .windows(2)
            .all(|pair| pair[0].time_ms <= pair[1].time_ms),
        "thinned points must stay ascending for the chart consumer"
    );
    for bucket in [0_i64, 1_i64] {
        assert!(
            thinned
                .iter()
                .filter(|point| (point.time_ms as i64).div_euclid(1_000) == bucket)
                .count()
                <= 4,
            "a bucket may keep at most first, high, low, and last real points"
        );
    }

    let mut copied = Vec::new();
    thin_ticks(&input, 0, &mut copied);
    assert_eq!(
        copied
            .iter()
            .map(|point| (point.time_ms, point.price, point.qty))
            .collect::<Vec<_>>(),
        input
            .iter()
            .map(|point| (point.time_ms, point.price, point.qty))
            .collect::<Vec<_>>(),
        "bucket_ms == 0 must preserve raw ticks unchanged"
    );
    thin_ticks(&input, -1, &mut copied);
    assert_eq!(
        copied
            .iter()
            .map(|point| (point.time_ms, point.price, point.qty))
            .collect::<Vec<_>>(),
        input
            .iter()
            .map(|point| (point.time_ms, point.price, point.qty))
            .collect::<Vec<_>>(),
        "negative bucket widths also copy input unchanged"
    );
}

/// `market/candles.rs:merge_bases` — a holey native kind is filled from the finer cached kinds
/// before the range-only snapshot gets to draw the bucket (#634: half the 5-minute candles of
/// LSKUSDT drew as wickless bodies from the snapshot while kind-1 rows for the same hours sat in
/// the cache unread). Priority is the part order: snapshot < kind 1 < kind 5 < native < deep.
#[test]
fn merge_bases_fills_native_holes_from_finer_kinds_over_the_snapshot() {
    // Range-only snapshot rows for buckets 0 and 5: open == high, close == low, no wick.
    let snap = [
        candle(0.0, 12.0, 12.0, 8.0, 8.0, 100.0),
        candle(5.0 * M, 13.0, 13.0, 9.0, 9.0, 100.0),
    ];
    // Native kind 5 covers only bucket 0.
    let native = [candle(0.0, 10.0, 11.0, 9.5, 10.5, 50.0)];
    // Kind-1 rows cover bucket 5 in full and bucket 10 for two minutes of five.
    let fine = [
        candle(5.0 * M, 10.0, 10.5, 9.9, 10.2, 1.0),
        candle(6.0 * M, 10.2, 10.8, 10.1, 10.6, 1.0),
        candle(7.0 * M, 10.6, 10.7, 10.0, 10.1, 1.0),
        candle(8.0 * M, 10.1, 10.4, 9.8, 10.3, 1.0),
        candle(9.0 * M, 10.3, 10.9, 10.2, 10.7, 1.0),
        candle(10.0 * M, 10.7, 11.2, 10.6, 11.0, 1.0),
        candle(11.0 * M, 11.0, 11.1, 10.4, 10.5, 1.0),
    ];
    let mut out = Vec::new();
    merge_bases(
        TF5,
        &[
            BasePart {
                rows: &snap,
                tf_ms: TF5,
            },
            BasePart {
                rows: &fine,
                tf_ms: 60_000,
            },
            BasePart {
                rows: &native,
                tf_ms: TF5,
            },
        ],
        &mut out,
    );
    assert_eq!(out.len(), 3, "buckets 0, 5 and 10, got {out:?}");
    assert_eq!(
        out[0], native[0],
        "the native row wins the bucket it covers"
    );
    assert_eq!(
        out[1],
        candle(5.0 * M, 10.0, 10.9, 9.8, 10.7, 5.0),
        "a native hole is filled from the finer kind, not from the snapshot"
    );
    assert_eq!(
        out[2],
        candle(10.0 * M, 10.7, 11.2, 10.4, 10.5, 2.0),
        "a partial period of finer rows still yields a bucket"
    );

    // Without the finer part the snapshot's wickless row is all bucket 5 has.
    merge_bases(
        TF5,
        &[
            BasePart {
                rows: &snap,
                tf_ms: TF5,
            },
            BasePart {
                rows: &native,
                tf_ms: TF5,
            },
        ],
        &mut out,
    );
    assert_eq!(out[1], snap[1]);
    // A part coarser than the target, or one that does not divide it, contributes nothing.
    merge_bases(
        60_000,
        &[BasePart {
            rows: &snap,
            tf_ms: TF5,
        }],
        &mut out,
    );
    assert!(out.is_empty());
}

/// `market/candles.rs:has_holes` gates the finer-kind cache reads: a dense native set costs no
/// extra read, a missing bucket anywhere in the window — prefix, gap or tail — does.
#[test]
fn has_holes_sees_the_prefix_the_gaps_and_the_tail() {
    let row = |i: f64| candle(i * TF5 as f64, 1.0, 2.0, 0.5, 1.5, 1.0);
    assert!(has_holes(&[], TF5, 0, 3 * TF5), "an empty set is one hole");
    // Dense across the window: no hole.
    let dense = [row(0.0), row(1.0), row(2.0)];
    assert!(!has_holes(&dense, TF5, 0, 3 * TF5));
    // The partial bucket at either edge is not a hole.
    assert!(!has_holes(&dense, TF5, -(TF5 - 1), 3 * TF5));
    assert!(!has_holes(&dense, TF5, 0, 4 * TF5));
    // A gap between rows, or more than one bucket missing at either edge, is.
    assert!(has_holes(&[row(0.0), row(2.0)], TF5, 0, 3 * TF5));
    assert!(has_holes(&dense, TF5, -2 * TF5, 3 * TF5));
    assert!(
        has_holes(&dense, TF5, 0, 4 * TF5 + 1),
        "a tail older than a bucket is a hole"
    );
}

/// Max is a sentinel count, not a wider number. Replacing the equality with `>=` would treat a
/// hand-written `1000` as Max and stretch that chart to the ring.
#[test]
fn candle_zone_max_is_only_the_sentinel() {
    assert!(is_candle_zone_max(CANDLE_ZONE_MAX));
    assert!(!is_candle_zone_max(0));
    assert!(!is_candle_zone_max(50));
    assert!(!is_candle_zone_max(CANDLE_ZONE_MAX - 1));
}

/// A saved Max step must come back as Max, and a saved numeric step must not. Losing the
/// sentinel on the wire shim would drop the user's choice to the default of 3 on every launch.
#[test]
fn max_zone_survives_a_save_and_reload_and_numeric_steps_stay_numeric() {
    let cfg = CandleViewCfg {
        tf_min: 1,
        mode: CANDLE_MODE_FILLED,
        trade_candles: CANDLE_ZONE_MAX,
        hide_candles: CANDLE_ZONE_MAX,
        trades_limit: 50_000,
        outline_px: 2.0,
        wicks_in_zone: false,
        neutral_in_zone: true,
        carried_lines: None,
    };
    let toml_back: CandleViewCfg =
        toml::from_str(&toml::to_string(&cfg).expect("serializes")).expect("reloads");
    assert_eq!(toml_back.trade_candles, CANDLE_ZONE_MAX);
    assert_eq!(toml_back.hide_candles, CANDLE_ZONE_MAX);
    assert_eq!(toml_back, cfg);
    let json_back: CandleViewCfg =
        serde_json::from_str(&serde_json::to_string(&cfg).expect("serializes")).expect("reloads");
    assert_eq!(json_back, cfg);

    let numeric: CandleViewCfg =
        toml::from_str("trade_candles = 50\nhide_candles = 3\n").expect("a numeric file loads");
    assert_eq!(numeric.trade_candles, 50);
    assert_eq!(numeric.hide_candles, 3);
    assert!(!is_candle_zone_max(numeric.trade_candles));
}

/// `max_trade_zone_edge_rel` must sit on the open of the bucket that holds the oldest trade.
/// Returning the trade's own timestamp leaves that bucket drawn as an ordinary candle over
/// its crosses, which is a one-candle gap in front of the zone.
#[test]
fn max_zone_edge_is_the_open_of_the_oldest_trades_bucket() {
    let tf_ms = 300_000_i64;
    let epoch_ms = 1_700_000_000_000.0;
    // 23s into a bucket, so a raw timestamp and the bucket open differ.
    let oldest_rel = 90_000.0 + 23_000.0;
    let abs = epoch_ms + oldest_rel as f64;
    let expected_open = (abs / tf_ms as f64).floor() * tf_ms as f64;
    let expected_rel = (expected_open - epoch_ms) as f32;

    let edge = max_trade_zone_edge_rel(oldest_rel, tf_ms, epoch_ms);
    assert_eq!(edge, expected_rel);
    assert!(
        edge <= oldest_rel,
        "the edge cannot sit to the right of its trade"
    );
    assert!(
        oldest_rel < edge + tf_ms as f32,
        "the trade must fall inside the bucket the edge opens"
    );
    // The previous bucket's open is one timeframe left, so it stays an ordinary candle.
    let previous_open = (expected_open - tf_ms as f64 - epoch_ms) as f32;
    assert!(previous_open < edge);
}

/// No retained trade must not punch an empty Max zone. A finite edge with nothing to draw
/// there hides candles (or starts a trade zone) over empty space.
#[test]
fn max_zone_is_off_when_no_trade_is_retained() {
    let tf_ms = 300_000_i64;
    let epoch_ms = 1_700_000_000_000.0;
    let now_ms = epoch_ms + 637_474.0;
    assert!(
        !max_trade_zone_edge_rel(f32::NAN, tf_ms, epoch_ms).is_finite(),
        "a trade zone with no trade is not a zone"
    );
    assert_eq!(
        hide_zone_start_rel(CANDLE_ZONE_MAX, now_ms, tf_ms, epoch_ms, f32::NAN),
        f32::MAX,
        "hide Max with no trade leaves every candle drawn"
    );
    assert!(!trade_zone_start_rel(CANDLE_ZONE_MAX, now_ms, tf_ms, epoch_ms, f32::NAN).is_finite());
}

/// Hide Max and the Max trade zone are one boundary. Diverging them hides candles where no
/// crosses are drawn, or leaves candles on top of the trade stretch.
#[test]
fn hide_max_matches_the_max_trade_zone_edge() {
    let tf_ms = 300_000_i64;
    let epoch_ms = 1_700_000_000_000.0;
    let now_ms = epoch_ms + 637_474.0;
    let oldest_rel = 120_000.0;
    let trade = trade_zone_start_rel(CANDLE_ZONE_MAX, now_ms, tf_ms, epoch_ms, oldest_rel);
    let hide = hide_zone_start_rel(CANDLE_ZONE_MAX, now_ms, tf_ms, epoch_ms, oldest_rel);
    assert!(trade.is_finite());
    assert_eq!(hide, trade);
}

/// The Max read asks for the whole ring. Feeding it the drawn edge would stop the next copy
/// at last frame's oldest trade, so a backfill could never extend the zone.
#[test]
fn max_trade_read_is_unbounded_while_a_numeric_read_keeps_its_window() {
    let tf_ms = 300_000_i64;
    let epoch_ms = 1_700_000_000_000.0;
    let now_ms = epoch_ms + 637_474.0;
    let unbound = trades_read_from_rel(CANDLE_ZONE_MAX, now_ms, tf_ms, epoch_ms);
    assert_eq!(unbound, TRADES_FROM_UNBOUNDED);
    assert!(
        unbound.is_finite(),
        "a non-finite read bound hides trades entirely"
    );

    assert!(!trades_read_from_rel(0, now_ms, tf_ms, epoch_ms).is_finite());

    let three = trades_read_from_rel(3, now_ms, tf_ms, epoch_ms);
    let open = (now_ms / tf_ms as f64).floor() * tf_ms as f64;
    let expected = (open - 2.0 * tf_ms as f64 - epoch_ms) as f32;
    assert_eq!(three, expected);
    assert_ne!(three, TRADES_FROM_UNBOUNDED);
}

/// A Max recopy rebuilds the candle series, so a live print inside the same oldest bucket
/// must not ask for one. Dropping the bucket compare would reset on every eviction.
#[test]
fn max_zone_recopies_on_a_new_oldest_bucket_or_older_history_only() {
    let tf_ms = 300_000_i64;
    let bucket = 1_700_000_100_000_i64;
    assert!(
        !max_zone_recopy_due(None, None, tf_ms),
        "nothing retained and nothing drawn is already in agreement"
    );
    assert!(!max_zone_recopy_due(
        Some(bucket + 1_000),
        Some(bucket + 20_000),
        tf_ms
    ));
    assert!(
        max_zone_recopy_due(Some(bucket + 1_000), Some(bucket + tf_ms), tf_ms),
        "eviction into the next bucket moves the drawn edge"
    );
    assert!(
        max_zone_recopy_due(Some(bucket + 10_000), Some(bucket - tf_ms), tf_ms),
        "older history has to extend the zone"
    );
    assert!(max_zone_recopy_due(Some(bucket), None, tf_ms));
    assert!(max_zone_recopy_due(None, Some(bucket), tf_ms));
}

/// `market/candles.rs:CandleSeries::price_range` closing its end bound at `t_open < to` instead of
/// `<=` drops the candle that opens exactly on the window's right edge, so auto-Y misses it.
/// Compared with a full scan over every candle for random windows, edges landing on bucket opens.
#[test]
fn price_range_equals_a_full_scan_and_visits_only_the_window() {
    let tf = 60_000.0;
    let mut state = 0x1234_5678_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let base: Vec<ChartCandle> = (0..4096)
        .map(|i| {
            let lo = 1.0 + (next() % 10_000) as f32;
            let hi = lo + (next() % 500) as f32;
            candle(f64::from(i) * tf, lo, hi, lo, hi, 1.0)
        })
        .collect();
    let mut s = CandleSeries::default();
    s.rebuild(60_000, &base, 60_000, &[]);
    assert_eq!(s.candles().len(), 4096);
    for q in 0..2_000 {
        let offset = if q % 2 == 0 { 0.0 } else { 17.0 };
        let a = (next() % 4200) as f64 * tf - tf * 50.0 + offset;
        let span = (next() % 300) as f64 * tf;
        let b = a + span;
        let mut want: Option<(f32, f32)> = None;
        for c in &base {
            if c.t_open_ms + tf > a && c.t_open_ms <= b {
                want = Some(match want {
                    Some((l, h)) => (l.min(c.low), h.max(c.high)),
                    None => (c.low, c.high),
                });
            }
        }
        take_price_range_visited();
        assert_eq!(s.price_range(a, b), want, "window [{a}, {b}]");
        let visited = take_price_range_visited();
        assert!(
            visited as f64 <= span / tf + 2.0,
            "visited {visited} for a {span} ms window"
        );
        if q % 500 == 0 {
            println!("[price_range] before=4096 after={visited}");
        }
    }
}

/// Breakage: `candles.rs` `compose_with_coarse` pushes a coarse row once PER hole it overlaps
/// instead of once. Consequence: a candle between two disjoint blocks is drawn twice and the
/// volume band counts that bucket twice. Probes per row are at most 2 after a binary search,
/// against every hole before.
#[test]
fn coarse_row_straddling_two_wide_holes_is_composed_once() {
    let m = 60_000.0;
    let series = [
        candle(0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(7.0 * m, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(14.0 * m, 1.0, 1.0, 1.0, 1.0, 1.0),
    ];
    // Holes [1m, 7m) and [8m, 14m), each 6 minutes, both wide enough for a 5-minute row; the row
    // at 5m spans [5m, 10m) and overlaps both.
    let straddler = candle(5.0 * m, 2.0, 2.0, 2.0, 2.0, 9.0);
    let rows = [straddler];
    let mut out = Vec::new();
    compose_with_coarse(
        &series,
        m,
        &[CoarseLayer {
            rows: &rows,
            tf_ms: 5.0 * m,
        }],
        &mut out,
    );
    let taken = out.iter().filter(|(c, _)| *c == straddler).count();
    assert_eq!(taken, 1, "the straddling row is composed exactly once");
    assert_eq!(out.len(), 4);
}

/// A hole narrower than the layer's timeframe takes no row from it.
#[test]
fn coarse_row_is_not_offered_a_hole_narrower_than_its_timeframe() {
    let m = 60_000.0;
    let series = [
        candle(0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(3.0 * m, 1.0, 1.0, 1.0, 1.0, 1.0),
    ];
    let rows = [candle(0.0, 2.0, 2.0, 2.0, 2.0, 9.0)];
    let mut out = Vec::new();
    compose_with_coarse(
        &series,
        m,
        &[CoarseLayer {
            rows: &rows,
            tf_ms: 5.0 * m,
        }],
        &mut out,
    );
    assert_eq!(out.len(), 2, "only the series survives: {out:?}");
}

/// Base volume is turnover divided by OHLC4, not by one extreme and not by the product.
///
/// Hand oracle: prices 1, 8, 2 and 5 sum to 16, so OHLC4 is 4 and 20 / 4 is 5. Close alone
/// would give 4, and the high-low midpoint would give 4 as well.
#[test]
fn base_volume_is_turnover_divided_by_ohlc4() {
    assert_eq!(estimate_base_volume(20.0, 1.0, 8.0, 2.0, 5.0), 5.0);
}

/// A quote-money wire figure stays the turnover, and the base field is the OHLC4 estimate.
///
/// Same prices as [`base_volume_is_turnover_divided_by_ohlc4`]: swapping the two fields, or
/// estimating the turnover from the wire figure, yields (20, 80) rather than (5, 20).
#[test]
fn quote_wire_keeps_turnover_and_derives_base() {
    assert_eq!(
        split_wire_volume(20.0, 1.0, 8.0, 2.0, 5.0, true),
        (5.0, 20.0)
    );
}

/// An unusable quote-money wire figure must not reach the volume band as itself.
///
/// The true branch returns the wire figure verbatim. Dropping the finite guard, or returning
/// the raw figure beside a zeroed estimate, leaves a NaN or a negative turnover in the quote slot.
#[test]
fn non_finite_quote_turnover_zeros_base_and_quote() {
    assert_eq!(
        split_wire_volume(f32::NAN, 1.0, 8.0, 2.0, 5.0, true),
        (0.0, 0.0)
    );
    assert_eq!(
        split_wire_volume(f32::INFINITY, 10.0, 10.0, 10.0, 10.0, true),
        (0.0, 0.0)
    );
    assert_eq!(
        split_wire_volume(-5.0, 10.0, 10.0, 10.0, 10.0, true),
        (0.0, 0.0)
    );
}

/// A base-money wire figure stays the base, including a negative one the quote estimate rejects.
///
/// Flat prices of 10 make the quote estimate exactly `8 * 10`. Folding the quote-wire guard onto
/// this branch would turn the negative print into `(0, 0)` and hide that the source reported it.
#[test]
fn base_wire_keeps_the_reported_base_beside_its_quote_estimate() {
    assert_eq!(
        split_wire_volume(8.0, 10.0, 10.0, 10.0, 10.0, false),
        (8.0, 80.0)
    );
    assert_eq!(
        split_wire_volume(-3.0, 10.0, 10.0, 10.0, 10.0, false),
        (-3.0, 0.0)
    );
}

/// A dirty series suffix replaces only its own composed entries and leaves the coarse prefix.
///
/// The replaced closes are 20 and 30; the untouched series candle stays at 1 and the coarse
/// candle stays at 9. Rewriting from the start, or refusing a clean tail, moves one of those.
#[test]
fn composed_tail_patch_rewrites_only_the_dirty_series_suffix() {
    let tf = 60_000.0;
    let coarse = candle(-5.0 * tf, 9.0, 9.0, 9.0, 9.0, 1.0);
    let mut series = [
        candle(0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(tf, 2.0, 2.0, 2.0, 2.0, 1.0),
        candle(2.0 * tf, 3.0, 3.0, 3.0, 3.0, 1.0),
    ];
    let mut fill = vec![
        (coarse, (5.0 * tf) as f32),
        (series[0], tf as f32),
        (series[1], tf as f32),
        (series[2], tf as f32),
    ];
    series[1].close = 20.0;
    series[2].close = 30.0;

    let at = patch_composed_tail(&series, tf, 1, &mut fill);

    assert_eq!(at, Some(2));
    assert_eq!(fill.len(), 4);
    assert_eq!(fill[0], (coarse, (5.0 * tf) as f32));
    assert_eq!(fill[1].0.close, 1.0);
    assert_eq!(fill[2].0.close, 20.0);
    assert_eq!(fill[3].0.close, 30.0);
    assert_eq!(fill[2].1, tf as f32);
    assert_eq!(fill[3].1, tf as f32);
}

/// A filler inside the replaced suffix means the tail is not pure series, so the buffer stays.
///
/// Treating that filler as a series entry truncates through it and appends the dirty candles.
#[test]
fn composed_tail_patch_refuses_a_filler_inside_the_suffix() {
    let tf = 60_000.0;
    let series = [
        candle(0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(tf, 2.0, 2.0, 2.0, 2.0, 1.0),
        candle(2.0 * tf, 3.0, 3.0, 3.0, 3.0, 1.0),
    ];
    let coarse = candle(tf, 9.0, 9.0, 9.0, 9.0, 4.0);
    let fill = vec![
        (series[0], tf as f32),
        (coarse, (5.0 * tf) as f32),
        (series[2], tf as f32),
    ];
    let mut patched = fill.clone();

    let at = patch_composed_tail(&series, tf, 1, &mut patched);

    assert_eq!(at, None);
    assert_eq!(patched, fill);
}

/// A candle whose turnover is `q`, not the zero the shared helper writes.
fn quoted(t: f64, o: f32, h: f32, l: f32, c: f32, v: f32, q: f32) -> ChartCandle {
    let mut row = candle(t, o, h, l, c, v);
    row.quote_volume = q;
    row
}

/// `market/candles.rs:merge_bases` dropping `*earlier = *later` keeps the earlier source.
/// The chart then draws that source's stale OHLC and turnover. Oracle: these input rows.
#[test]
fn merge_bases_later_part_replaces_the_whole_shared_bucket() {
    let low = quoted(0.0, 1.0, 2.0, 0.5, 1.5, 3.0, 10.0);
    let only_low = quoted(TF5 as f64, 3.0, 4.0, 2.0, 3.5, 1.0, 6.0);
    let mid = quoted(0.0, 4.0, 5.0, 3.5, 4.5, 2.0, 20.0);
    let high = quoted(0.0, 8.0, 9.0, 7.0, 8.5, 4.0, 44.0);
    let mut out = Vec::new();
    merge_bases(
        TF5,
        &[
            part(&[low, only_low], TF5),
            part(&[mid], TF5),
            part(&[high], TF5),
        ],
        &mut out,
    );
    let mut expect = BTreeMap::new();
    expect.insert(low.t_open_ms as i64, low);
    expect.insert(only_low.t_open_ms as i64, only_low);
    expect.insert(mid.t_open_ms as i64, mid);
    expect.insert(high.t_open_ms as i64, high);
    assert_eq!(
        out,
        expect.into_values().collect::<Vec<_>>(),
        "the later part must replace open, high, low, close, volume, and turnover"
    );
}

/// `market/candles.rs:subtract_covered` inserting `covered_i += 1` before the
/// `cursor >= end` break consumes a cover the next hole still needs. A lower-priority
/// filler is then drawn across minutes the longer cover already spanned.
#[test]
fn subtract_covered_retains_a_cover_that_reaches_the_next_hole() {
    let minute = 60_000.0;
    let series = [
        candle(0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(10.0 * minute, 1.0, 1.0, 1.0, 1.0, 1.0),
        candle(660_000.0 + 86_400_000.0, 1.0, 1.0, 1.0, 1.0, 1.0),
    ];
    let five = candle(9.0 * minute, 2.0, 3.0, 1.0, 2.5, 5.0);
    let daily = candle(11.0 * minute, 8.0, 9.0, 7.0, 8.5, 6.0);
    let mut out = Vec::new();
    compose_with_coarse(
        &series,
        minute,
        &[
            CoarseLayer {
                rows: &[five],
                tf_ms: 5.0 * minute,
            },
            CoarseLayer {
                rows: &[daily],
                tf_ms: 86_400_000.0,
            },
        ],
        &mut out,
    );
    assert!(
        out.iter()
            .any(|(c, tf)| *c == five && *tf == 5.0 * minute as f32)
    );
    assert!(
        !out.iter()
            .any(|(c, tf)| *c == daily && *tf == 86_400_000.0f64 as f32),
        "a 5-minute cover that reaches the next hole must keep the daily filler out"
    );
}

const EPOCH_MS: i64 = 1_699_920_000_000;
const MIN_MS: i64 = 60_000;
const M5_MS: i64 = 300_000;
const DAY_MS: i64 = 86_400_000;
const TIMING_REPS: usize = 7;

/// One full candle. Turnover is planted from the tag, not taken from production.
fn priced(open_ms: i64, tag: i32, vol: f32) -> ChartCandle {
    let price = 100.0 + tag as f32;
    let mut row = candle(
        open_ms as f64,
        price,
        price + 2.0,
        price - 1.0,
        price + 0.5,
        vol,
    );
    row.quote_volume = vol * (price + 0.25);
    row
}

/// Range-only snapshot row: open equals high, close equals low.
fn range_only(open_ms: i64, i: i64) -> ChartCandle {
    let high = 40.0 + (i % 11) as f32;
    let low = high - 6.0;
    let mut row = candle(open_ms as f64, high, high, low, low, 2.0);
    row.quote_volume = 2.0 * (high + low) * 0.5;
    row
}

/// `n` bars of width `tf` starting at `start`.
fn contiguous(start: i64, tf: i64, n: i64, tag: i32, vol: f32) -> Vec<ChartCandle> {
    (0..n)
        .map(|i| priced(start + i * tf, tag.wrapping_add(i as i32), vol))
        .collect()
}

/// Same as [`contiguous`], with `gap` bars removed at index `gap_at`.
fn contiguous_gap(
    start: i64,
    tf: i64,
    n: i64,
    gap_at: i64,
    gap: i64,
    tag: i32,
    vol: f32,
) -> Vec<ChartCandle> {
    (0..n)
        .filter(|i| !(*i >= gap_at && *i < gap_at + gap))
        .map(|i| priced(start + i * tf, tag.wrapping_add(i as i32), vol))
        .collect()
}

/// Borrows `rows` as one merge source aggregated at `tf_ms`.
fn part<'a>(rows: &'a [ChartCandle], tf_ms: i64) -> BasePart<'a> {
    BasePart { rows, tf_ms }
}

/// Adds a coarse layer when `rows` is non-empty.
fn push_layer<'a>(layers: &mut Vec<CoarseLayer<'a>>, rows: &'a [ChartCandle], tf_ms: f64) {
    if !rows.is_empty() {
        layers.push(CoarseLayer { rows, tf_ms });
    }
}

/// `merge_bases` as of `38429ba7`: last `BTreeMap` insert replaces the whole bucket.
fn baseline_merge_bases(tf_ms: i64, parts: &[BasePart<'_>], out: &mut Vec<ChartCandle>) {
    out.clear();
    let mut merged: BTreeMap<i64, ChartCandle> = BTreeMap::new();
    let mut scratch = Vec::new();
    for part in parts {
        if part.rows.is_empty() || part.tf_ms <= 0 || tf_ms < part.tf_ms || tf_ms % part.tf_ms != 0
        {
            continue;
        }
        resample(part.rows, tf_ms, &mut scratch);
        for candle in scratch.drain(..) {
            merged.insert(candle.t_open_ms as i64, candle);
        }
    }
    out.extend(merged.into_values());
}

/// `subtract_covered` as of `38429ba7`: each hole restarts at the first cover.
fn baseline_subtract_covered(holes: &[(f64, f64)], covered: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::with_capacity(holes.len());
    for &(start, end) in holes {
        let mut cursor = start;
        for &(cs, ce) in covered {
            if ce <= cursor {
                continue;
            }
            if cs >= end {
                break;
            }
            if cs > cursor {
                out.push((cursor, cs.min(end)));
            }
            cursor = cursor.max(ce);
            if cursor >= end {
                break;
            }
        }
        if cursor < end {
            out.push((cursor, end));
        }
    }
    out
}

/// `compose_with_coarse` as of `38429ba7`, calling [`baseline_subtract_covered`].
fn baseline_compose(
    series: &[ChartCandle],
    series_tf_ms: f64,
    layers: &[CoarseLayer<'_>],
    out: &mut Vec<(ChartCandle, f32)>,
) {
    out.clear();
    let mut holes = Vec::new();
    match series.first() {
        None => holes.push((f64::NEG_INFINITY, f64::INFINITY)),
        Some(first) => {
            holes.push((f64::NEG_INFINITY, first.t_open_ms));
            for pair in series.windows(2) {
                let start = pair[0].t_open_ms + series_tf_ms;
                let end = pair[1].t_open_ms;
                if end > start {
                    holes.push((start, end));
                }
            }
        }
    }
    let mut fillers = Vec::new();
    let mut covered = Vec::new();
    let mut wide = Vec::new();
    for layer in layers {
        if holes.is_empty() || layer.rows.is_empty() || !(layer.tf_ms > 0.0) {
            continue;
        }
        covered.clear();
        wide.clear();
        wide.extend(
            holes
                .iter()
                .copied()
                .filter(|&(start, end)| end - start >= layer.tf_ms),
        );
        for candle in layer.rows {
            let i = wide.partition_point(|hole| hole.1 <= candle.t_open_ms);
            let fills =
                [wide.get(i), wide.get(i + 1)]
                    .into_iter()
                    .flatten()
                    .any(|&(start, end)| {
                        candle.t_open_ms + layer.tf_ms > start && candle.t_open_ms < end
                    });
            if fills {
                fillers.push((*candle, layer.tf_ms as f32));
                covered.push((candle.t_open_ms, candle.t_open_ms + layer.tf_ms));
            }
        }
        if covered.is_empty() {
            continue;
        }
        covered.sort_by(|a, b| a.0.total_cmp(&b.0));
        holes = baseline_subtract_covered(&holes, &covered);
    }
    out.reserve(series.len() + fillers.len());
    fillers.sort_by(|a, b| a.0.t_open_ms.total_cmp(&b.0.t_open_ms));
    let series_tf = series_tf_ms as f32;
    let mut si = 0usize;
    for (filler, tf) in fillers.drain(..) {
        while si < series.len() && series[si].t_open_ms < filler.t_open_ms {
            out.push((series[si], series_tf));
            si += 1;
        }
        out.push((filler, tf));
    }
    for candle in &series[si..] {
        out.push((*candle, series_tf));
    }
}

/// One labelled cache/compose preparation. Empty vectors mean that source is absent.
struct PrepCase {
    label: &'static str,
    series_tf: i64,
    native_tf: i64,
    finer: Vec<Vec<ChartCandle>>,
    snap: Vec<ChartCandle>,
    native: Vec<ChartCandle>,
    deep: Vec<ChartCandle>,
    cache_5m: Vec<ChartCandle>,
    ring_5m: Vec<ChartCandle>,
    daily: Vec<ChartCandle>,
}

/// Merged base rows, the rebuilt series, and the composed drawable list.
struct Prepared {
    merged: Vec<ChartCandle>,
    series: Vec<ChartCandle>,
    composed: Vec<(ChartCandle, f32)>,
}

impl PrepCase {
    /// No cache and no coarse layers. Callers fill only the sources the case uses.
    fn bare(label: &'static str, series_tf: i64) -> Self {
        Self {
            label,
            series_tf,
            native_tf: series_tf,
            finer: Vec::new(),
            snap: Vec::new(),
            native: Vec::new(),
            deep: Vec::new(),
            cache_5m: Vec::new(),
            ring_5m: Vec::new(),
            daily: Vec::new(),
        }
    }
}

/// Five hundred range-only 5-minute bars ending at the fixture epoch.
fn snapshot_500() -> Vec<ChartCandle> {
    let start = EPOCH_MS - 500 * M5_MS;
    (0..500).map(|i| range_only(start + i * M5_MS, i)).collect()
}

/// Thirty daily bars ending on the fixture epoch.
fn daily_30() -> Vec<ChartCandle> {
    (0..30)
        .map(|d| priced(EPOCH_MS - (29 - d) * DAY_MS, 5_000 + d as i32, 8.0))
        .collect()
}

/// Nine 6-hour sessions, every third day, back to 30 days before the epoch.
fn older_sessions() -> Vec<ChartCandle> {
    let mut out = Vec::new();
    for day in [30_i64, 27, 24, 21, 18, 15, 12, 9, 6] {
        out.extend(contiguous(
            EPOCH_MS - day * DAY_MS,
            M5_MS,
            72,
            4_000 + day as i32,
            5.0,
        ));
    }
    out
}

/// Seed merge, or the frozen `38429ba7` map merge, chosen by `baseline`.
fn apply_merge(baseline: bool, tf_ms: i64, parts: &[BasePart<'_>], out: &mut Vec<ChartCandle>) {
    if baseline {
        baseline_merge_bases(tf_ms, parts, out);
    } else {
        merge_bases(tf_ms, parts, out);
    }
}

/// Finer merge, four-part merge, rebuild with no trades, then coarse compose.
fn prepare(case: &PrepCase, baseline: bool) -> Prepared {
    let mut finer_rows = Vec::new();
    if case.finer.iter().any(|rows| !rows.is_empty()) {
        let parts: Vec<BasePart<'_>> = case.finer.iter().map(|rows| part(rows, MIN_MS)).collect();
        apply_merge(baseline, case.native_tf, &parts, &mut finer_rows);
    }
    let mut merged = Vec::new();
    apply_merge(
        baseline,
        case.series_tf,
        &[
            part(&case.snap, M5_MS),
            part(&finer_rows, case.native_tf),
            part(&case.native, case.native_tf),
            part(&case.deep, case.native_tf),
        ],
        &mut merged,
    );
    let mut series = CandleSeries::default();
    series.rebuild(case.series_tf, &merged, case.series_tf, &[] as &[Tick]);
    let mut layers = Vec::new();
    let series_tf = case.series_tf as f64;
    if series_tf < M5_MS as f64 {
        push_layer(&mut layers, &case.cache_5m, M5_MS as f64);
        push_layer(&mut layers, &case.ring_5m, M5_MS as f64);
    }
    if series_tf < DAY_MS as f64 {
        push_layer(&mut layers, &case.daily, DAY_MS as f64);
    }
    let mut composed = Vec::new();
    if baseline {
        baseline_compose(series.candles(), series_tf, &layers, &mut composed);
    } else {
        compose_with_coarse(series.candles(), series_tf, &layers, &mut composed);
    }
    Prepared {
        merged,
        series: series.candles().to_vec(),
        composed,
    }
}

/// Median of `samples`, in the caller's unit.
fn median_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.total_cmp(b));
    samples[samples.len() / 2]
}

/// Milliseconds for one call. The caller owns warmup and which arm runs first.
fn elapsed_ms(body: impl FnOnce()) -> f64 {
    let started = Instant::now();
    body();
    started.elapsed().as_secs_f64() * 1_000.0
}

/// One warmup of each arm, then [`TIMING_REPS`] paired samples.
///
/// Even repetitions measure the seed first and the frozen baseline second.
/// Odd repetitions reverse that order. Returns one median per arm, in
/// milliseconds. There is no speed threshold and no winner flag.
fn paired_arm_medians(case: &PrepCase) -> (f64, f64) {
    prepare(case, false);
    prepare(case, true);
    let mut seed_ms = Vec::with_capacity(TIMING_REPS);
    let mut base_ms = Vec::with_capacity(TIMING_REPS);
    for rep in 0..TIMING_REPS {
        let seed_sample = || {
            elapsed_ms(|| {
                std::hint::black_box(prepare(case, false));
            })
        };
        let base_sample = || {
            elapsed_ms(|| {
                std::hint::black_box(prepare(case, true));
            })
        };
        if rep % 2 == 0 {
            seed_ms.push(seed_sample());
            base_ms.push(base_sample());
        } else {
            base_ms.push(base_sample());
            seed_ms.push(seed_sample());
        }
    }
    (median_ms(&mut seed_ms), median_ms(&mut base_ms))
}

/// Seed merge, rebuild, and compose against the frozen `38429ba7` algorithms.
///
/// Returns the seed prepare. `frozen` is the map merge and the full-scan
/// subtract, not a value read back from the seed. A nonempty composed list is
/// the drawable chart.
fn assert_prepare_matches_frozen(case: &PrepCase) -> Prepared {
    let seed = prepare(case, false);
    let frozen = prepare(case, true);
    assert_eq!(seed.merged, frozen.merged, "{}", case.label);
    assert_eq!(seed.series, frozen.series, "{}", case.label);
    assert_eq!(seed.composed, frozen.composed, "{}", case.label);
    assert!(!seed.composed.is_empty(), "{}", case.label);
    seed
}

/// Six [`PrepCase`] values, one per labelled cache/compose fixture.
///
/// This does not return a shared snapshot. A backfill miss adds no older
/// cached prefix; rows the case already holds stay. Timing, when run, is CPU
/// only and excludes sqlite cache I/O, network, the trade tail, and GPUI.
fn six_cases() -> Vec<PrepCase> {
    let snap = snapshot_500();
    let daily = daily_30();
    let start = EPOCH_MS - 1_500 * M5_MS;
    let native = contiguous_gap(start, M5_MS, 1_500, 1_200, 12, 1_000, 3.0);
    let finer = contiguous(start + 1_199 * M5_MS, MIN_MS, 70, 3_000, 1.25);
    let deep = contiguous(start + 1_492 * M5_MS, M5_MS, 8, 7_000, 9.0);
    let mut backfill = older_sessions();
    backfill.extend(native.iter().copied());
    let one_start = EPOCH_MS - 1_500 * MIN_MS;
    let mut open_hit = PrepCase::bare("coin-open-hit", M5_MS);
    open_hit.finer = vec![finer.clone()];
    open_hit.snap = snap.clone();
    open_hit.native = native.clone();
    open_hit.deep = deep.clone();
    open_hit.daily = daily.clone();
    let mut open_miss = PrepCase::bare("coin-open-miss", M5_MS);
    open_miss.snap = snap.clone();
    let mut switch_hit = PrepCase::bare("timeframe-switch-hit", MIN_MS);
    switch_hit.snap = snap.clone();
    switch_hit.native = contiguous_gap(one_start, MIN_MS, 1_500, 600, 30, 2_000, 1.5);
    switch_hit.cache_5m = contiguous(one_start, M5_MS, 300, 3_500, 4.0);
    switch_hit.daily = daily.clone();
    let mut switch_miss = PrepCase::bare("timeframe-switch-miss", MIN_MS);
    switch_miss.snap = snap.clone();
    switch_miss.ring_5m = snap.clone();
    let mut back_hit = PrepCase::bare("left-backfill-hit", M5_MS);
    back_hit.finer = vec![finer];
    back_hit.snap = snap.clone();
    back_hit.native = backfill;
    back_hit.deep = deep.clone();
    back_hit.daily = daily.clone();
    let mut back_miss = PrepCase::bare("left-backfill-miss", M5_MS);
    back_miss.snap = snap;
    back_miss.native = native;
    back_miss.deep = deep;
    back_miss.daily = daily;
    vec![
        open_hit,
        open_miss,
        switch_hit,
        switch_miss,
        back_hit,
        back_miss,
    ]
}

/// Default-run equality of merge, rebuild, and compose against `38429ba7`.
///
/// `market/candles.rs:merge_bases` dropping `*earlier = *later` keeps the earlier
/// source's OHLC and turnover. `subtract_covered` inserting `covered_i += 1`
/// before the `cursor >= end` break lets a coarse filler through a cover that
/// still reaches the next hole. The chart then draws the wrong candle. Oracle:
/// the frozen baseline rows. The produced series is also ascending and
/// non-overlapping at `series_tf`, which is what keeps its holes ordered.
#[test]
fn preparation_matches_frozen_baseline_by_default() {
    for case in six_cases() {
        let seed = assert_prepare_matches_frozen(&case);
        let width = case.series_tf as f64;
        for pair in seed.series.windows(2) {
            assert!(
                pair[1].t_open_ms >= pair[0].t_open_ms + width,
                "{}: series must be ascending and non-overlapping",
                case.label
            );
        }
    }
}

/// `market/candles.rs:subtract_covered` inserting `covered_i += 1` before the
/// `cursor >= end` break consumes a cover the next hole still needs. A later
/// filler is then drawn in a span that cover already reached.
///
/// Oracle: the literal residuals, from half-open arithmetic on these inputs,
/// and the same literals from the frozen `38429ba7` rescan. Holes are
/// ascending and disjoint, covers are start-sorted, and residuals stay
/// ascending and disjoint for the next coarse layer.
#[test]
fn subtraction_matches_baseline_for_ordered_interval_shapes() {
    let check =
        |name: &str, holes: &[(f64, f64)], covered: &[(f64, f64)], expect: &[(f64, f64)]| {
            for &(start, end) in holes {
                assert!(start < end, "{name}");
            }
            for pair in holes.windows(2) {
                assert!(
                    pair[0].1 <= pair[1].0,
                    "{name}: holes must be ascending and disjoint"
                );
            }
            for pair in covered.windows(2) {
                assert!(
                    pair[0].0 <= pair[1].0,
                    "{name}: covered must be start-sorted"
                );
            }
            let frozen = baseline_subtract_covered(holes, covered);
            let seed = subtract_covered(holes, covered);
            assert_eq!(frozen, expect, "{name}");
            assert_eq!(
                seed, expect,
                "{name}: a cover that still reaches the next hole must not be consumed"
            );
            for &(start, end) in &seed {
                assert!(start < end, "{name}");
            }
            for pair in seed.windows(2) {
                assert!(
                    pair[0].1 <= pair[1].0,
                    "{name}: residuals must be ascending and disjoint"
                );
            }
        };
    // [0, 30) covers the first hole and still clips the second.
    check(
        "spanning",
        &[(0.0, 10.0), (20.0, 40.0)],
        &[(0.0, 30.0)],
        &[(30.0, 40.0)],
    );
    // [10, 90) contains the shorter [30, 50); the inner cover adds no residual.
    check(
        "nested",
        &[(0.0, 100.0)],
        &[(10.0, 90.0), (30.0, 50.0)],
        &[(0.0, 10.0), (90.0, 100.0)],
    );
    // [0, 10) ends on the hole cursor. Half-open, so the hole still starts at 10.
    check(
        "touching-half-open",
        &[(10.0, 40.0)],
        &[(0.0, 10.0), (10.0, 25.0)],
        &[(25.0, 40.0)],
    );
    // The unbounded prefix is covered through 15, which still clips the next hole.
    check(
        "leading-infinity",
        &[(f64::NEG_INFINITY, 0.0), (10.0, 20.0)],
        &[(f64::NEG_INFINITY, 15.0)],
        &[(15.0, 20.0)],
    );
    // The cover's width equals the first hole and ends where the next hole starts.
    check(
        "exact-width",
        &[(0.0, 20.0), (20.0, 40.0)],
        &[(0.0, 20.0)],
        &[(20.0, 40.0)],
    );
}

/// Ignored CPU timing of the chart cache/compose path. No wall-time limit.
///
/// ```text
/// CARGO_TARGET_DIR=<worktree>/target cargo test -p moon-core --release --lib market::candles::tests::cache_compose_preparation_timing -- --ignored --exact --nocapture
/// ```
///
/// Each repetition alternates which arm runs first (seed, then baseline, repeating)
/// after one warmup of each arm. Cases: coin-open hit/miss, timeframe-switch hit/miss,
/// left-backfill hit/miss. Fixtures: 500 range-only 5-minute snapshot rows, about 1500
/// native bars, nine 6-hour sessions back to 30 days, 1-minute overlap, and 30 daily rows.
/// A backfill miss adds no older cached prefix; already-held rows remain. The cargo
/// finished line is the profile.
/// Included: finer merge, four-part merge, `CandleSeries::rebuild` with no trades, coarse
/// compose. Baseline is `38429ba7`. Excluded: sqlite I/O, network, the trade tail, GPUI.
#[test]
#[ignore]
fn cache_compose_preparation_timing() {
    let cases = six_cases();
    let mut empty = Vec::new();
    compose_with_coarse(&[], MIN_MS as f64, &[], &mut empty);
    assert!(
        empty.is_empty(),
        "a completely empty prepare is distinct from a cache miss"
    );
    println!(
        "[OK] cache/compose timing reps={TIMING_REPS} order=alternating epoch_ms={EPOCH_MS} debug_assertions={}",
        cfg!(debug_assertions)
    );
    for case in &cases {
        let seed = assert_prepare_matches_frozen(case);
        if case.label == "timeframe-switch-miss" {
            assert!(seed.series.is_empty() && seed.composed.len() == 500);
        }
        let (seed_ms, baseline_ms) = paired_arm_medians(case);
        println!(
            "[OK] {} merged={} composed={} seed_ms={:.3} baseline_ms={:.3} equal=yes",
            case.label,
            seed.merged.len(),
            seed.composed.len(),
            seed_ms,
            baseline_ms
        );
    }
}

/// Frozen backward-scan aggregation used as the parity oracle for late trade resends.
fn former_aggregate_trades(trades: &[Tick], tf_ms: i64, out: &mut Vec<ChartCandle>) {
    out.clear();
    for trade in trades {
        if !(trade.price.is_finite() && trade.price > 0.0) {
            continue;
        }
        let open_ms = bucket_open_ms(trade.time_ms, tf_ms);
        match out.last_mut() {
            Some(last) if last.t_open_ms == open_ms => {
                last.high = last.high.max(trade.price);
                last.low = last.low.min(trade.price);
                last.close = trade.price;
                last.volume += trade.qty.max(0.0);
                last.quote_volume += trade.price * trade.qty.max(0.0);
            }
            Some(last) if open_ms > last.t_open_ms => out.push(candle_from_tick(open_ms, trade)),
            None => out.push(candle_from_tick(open_ms, trade)),
            _ => {
                if let Some(candle) = out.iter_mut().rev().find(|c| c.t_open_ms == open_ms) {
                    candle.high = candle.high.max(trade.price);
                    candle.low = candle.low.min(trade.price);
                    candle.volume += trade.qty.max(0.0);
                    candle.quote_volume += trade.price * trade.qty.max(0.0);
                } else if open_ms > out[0].t_open_ms {
                    let at = out.partition_point(|c| c.t_open_ms < open_ms);
                    out.insert(at, candle_from_tick(open_ms, trade));
                }
            }
        }
    }
}

/// Binary bucket lookup must preserve every late-resend OHLC and turnover update.
#[test]
fn aggregate_late_resends_match_frozen_backward_scan() {
    let mut trades: Vec<_> = (0..4_096)
        .map(|index| tick(index as f64 * M, 10.0 + (index % 31) as f32, 1.0))
        .collect();
    for index in (1..4_096).step_by(3) {
        trades.push(tick(index as f64 * M, 50.0 + (index % 17) as f32, 2.0));
    }
    trades.push(tick(1_000.0 * M, 75.0, 3.0));
    trades.push(tick(-M, 90.0, 4.0));
    trades.push(tick(f64::NAN, 95.0, 5.0));
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    former_aggregate_trades(&trades, TF5, &mut expected);
    aggregate_trades(&trades, TF5, &mut actual);
    assert_eq!(actual, expected);
}

/// Measure distant late resends over thousands of retained buckets.
#[test]
#[ignore = "synthetic late-trade aggregation timing probe"]
fn aggregate_late_resend_scale_probe() {
    let mut trades: Vec<_> = (0..2_000)
        .map(|index| tick(index as f64 * M, 10.0, 1.0))
        .collect();
    for index in 0..2_000 {
        trades.push(tick(index as f64 * M, 20.0 + (index % 13) as f32, 2.0));
    }
    let mut before = Vec::new();
    let mut after = Vec::new();
    for repetition in 0..7 {
        for old in if repetition % 2 == 0 {
            [true, false]
        } else {
            [false, true]
        } {
            let start = Instant::now();
            let mut out = Vec::new();
            if old {
                former_aggregate_trades(&trades, TF5, &mut out);
            } else {
                aggregate_trades(&trades, TF5, &mut out);
            }
            std::hint::black_box(&out);
            let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
            if old {
                before.push(elapsed);
            } else {
                after.push(elapsed);
            }
        }
    }
    before.sort_by(f64::total_cmp);
    after.sort_by(f64::total_cmp);
    println!(
        "[bench] aggregate_late_resend buckets=2000 late=2000 before_ms={:.6} after_ms={:.6}",
        before[3], after[3]
    );
}

/// A rebuild remembers exactly the buckets the trades filled — per bucket, so a base bucket after
/// the first trade-built one that no trade reached is not among them.
///
/// Breakage: everything from the first trade-built bucket on reported as trade-built (a thin
/// market's untraded ring buckets losing their range-only mark).
#[test]
fn a_rebuild_reports_the_buckets_the_trades_filled() {
    let base: Vec<ChartCandle> = (0..4)
        .map(|i| ChartCandle {
            t_open_ms: (i * 60_000) as f64,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 0.0,
            quote_volume: 0.0,
        })
        .collect();
    // Trades in the minutes opening at 1 and 3, none at 2. The first trade bucket is partial and
    // the base covers it, so the base keeps it; minute 2 has no trade and keeps its base candle.
    let trades = [
        tick(60_000.0, 1.2, 1.0),
        tick(60_500.0, 1.3, 1.0),
        tick(180_000.0, 1.1, 1.0),
    ];
    let mut series = CandleSeries::default();
    series.rebuild(60_000, &base, 60_000, &trades);
    assert_eq!(series.trade_built_opens(), &[180_000][..]);
}

/// The buckets a merge takes from its first part alone: the ring's buckets no later part has, in
/// the series timeframe. A cached or deep row overriding a bucket removes it; a part `merge_bases`
/// would skip (a 5-minute part under a 1-minute series) contributes no key.
///
/// Breakage: a bucket another source overrides still reported as range-only (its real close
/// erased by the reader), or a ring bucket no source overrides left out (its display close read
/// as a price — AKEUSDT 21.11.2026).
#[test]
fn first_part_only_keys_are_the_ring_buckets_nothing_else_fills() {
    let at = |m: i64| ChartCandle {
        t_open_ms: (m * 60_000) as f64,
        open: 1.0,
        high: 2.0,
        low: 0.5,
        close: 1.5,
        volume: 0.0,
        quote_volume: 0.0,
    };
    let ring: Vec<_> = (0..6).map(|i| at(i * 5)).collect(); // 00:00 .. 00:25
    let cached = [at(10)];
    let deep: Vec<_> = (4..6).map(|i| at(i * 5)).collect(); // 00:20, 00:25
    let parts = [
        BasePart {
            rows: &ring,
            tf_ms: 300_000,
        },
        BasePart {
            rows: &cached,
            tf_ms: 300_000,
        },
        BasePart {
            rows: &deep,
            tf_ms: 300_000,
        },
    ];
    let mut keys = Vec::new();
    first_part_only_keys(300_000, &parts, &mut keys);
    assert_eq!(keys, vec![0, 5 * 60_000, 15 * 60_000]);

    // At 15 minutes a later part wins a WHOLE bucket, as in the merge: 00:00 holds the cached
    // 00:10 row, 00:15 the deep rows — neither is the ring's alone.
    first_part_only_keys(900_000, &parts, &mut keys);
    assert!(keys.is_empty(), "{keys:?}");

    // Under a 1-minute series a 5-minute part is skipped, as the merge skips it.
    first_part_only_keys(60_000, &parts, &mut keys);
    assert!(keys.is_empty());
}
