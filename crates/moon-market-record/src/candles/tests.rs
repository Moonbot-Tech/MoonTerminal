use super::*;
use moon_tape_model::tape::Side;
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

const M: f64 = 60_000.0;
const TF5: i64 = 5 * 60_000;

/// Borrows rows as one merge source grouped at its native timeframe.
fn part(rows: &[ChartCandle], tf_ms: i64) -> BasePart<'_> {
    BasePart { rows, tf_ms }
}

/// A candle whose turnover is `q`, not the zero the shared helper writes.
fn quoted(t: f64, o: f32, h: f32, l: f32, c: f32, v: f32, q: f32) -> ChartCandle {
    let mut row = candle(t, o, h, l, c, v);
    row.quote_volume = q;
    row
}

/// `candles.rs:estimate_quote_volume` replacing OHLC4 with close makes range-only history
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

/// `candles.rs:aggregate_trades` and `resample` estimating instead of summing price times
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

/// `candles.rs:thin_ticks` synthesising bucket-mid points or dropping its role ordering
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

/// `candles.rs:merge_bases` — a holey native kind is filled from the finer cached kinds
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

/// `candles.rs:has_holes` gates the finer-kind cache reads: a dense native set costs no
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

/// `candles.rs:merge_bases` dropping `*earlier = *later` keeps the earlier source.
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
