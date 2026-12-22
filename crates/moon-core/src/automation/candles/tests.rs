use super::{
    MAX_MARKETS, MAX_ROWS_PER_MARKET, MAX_ROWS_TOTAL, Plan, decimal, fill_window, keep_from,
    kind_min, plan, venue_of_key,
};
use crate::market::candles::ChartCandle;
use crate::market::kline_cache::retention_days;
use crate::market::trade_replay::page_spans;
use crate::market::trade_replay::venue_caps::{KlineRoute, kline_route};

const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
/// 2026-12-01 00:00 UTC.
const DAY0: i64 = 1_796_083_200_000;

/// A bar opening at `t`; only its time matters here.
fn bar(t: i64) -> ChartCandle {
    ChartCandle {
        t_open_ms: t as f64,
        ..ChartCandle::default()
    }
}

/// The forming bar is never planned: a window reaching into it would be remembered as asked while
/// the bar is never stored, and stay a hole for the rest of the process.
#[test]
fn plan_stops_at_the_last_closed_bar() {
    let now = DAY0 + 12 * HOUR + 34 * MIN;
    let p = plan(60, None, None, 3, 1, now).unwrap();
    assert_eq!(p.to_ms, DAY0 + 12 * HOUR, "the 12:00 bar is still forming");
    assert_eq!(p.from_ms, DAY0 + 9 * HOUR);
    // A `to_ms` in the future is the same thing.
    let ahead = plan(60, None, Some(now + 5 * HOUR), 3, 1, now).unwrap();
    assert_eq!(ahead, p);
}

/// Bars are chosen by open time, `from_ms <= open < to_ms`, whatever the caller's alignment.
#[test]
fn plan_selects_bars_by_open_time() {
    let now = DAY0 + 20 * HOUR;
    let p = plan(
        60,
        Some(DAY0 + 9 * HOUR + 15 * MIN),
        Some(DAY0 + 10 * HOUR + 30 * MIN),
        100,
        1,
        now,
    )
    .unwrap();
    assert_eq!(p.from_ms, DAY0 + 10 * HOUR, "09:00 opened before from_ms");
    assert_eq!(p.to_ms, DAY0 + 11 * HOUR, "10:00 opened before to_ms");
    assert_eq!(p.bars(), 1);
    assert_eq!(p.next_from_ms, None);
}

/// The batch shares one row budget: more markets, fewer bars each, never more than the total.
#[test]
fn plan_caps_rows_per_market_and_per_batch() {
    let now = DAY0 + 20 * HOUR;
    let one = plan(1, None, None, 50_000, 1, now).unwrap();
    assert_eq!(one.limit, MAX_ROWS_PER_MARKET);
    for markets in 1..=MAX_MARKETS {
        let p = plan(1, None, None, MAX_ROWS_PER_MARKET, markets, now).unwrap();
        assert!(p.limit * markets <= MAX_ROWS_TOTAL, "{markets} markets");
        assert_eq!(p.bars(), p.limit);
    }
    assert!(plan(1, None, None, 10, 0, now).is_err());
    assert!(plan(1, None, None, 10, MAX_MARKETS + 1, now).is_err());
    assert!(plan(1, None, None, 0, 1, now).unwrap().limit >= 1);
}

/// A range longer than the limit comes in pages: each starts where the last one said, and the
/// last says nothing.
#[test]
fn plan_pages_forward_through_a_long_range() {
    let now = DAY0 + 20 * HOUR;
    let to = DAY0 + 5 * HOUR;
    let mut from = DAY0 - 5 * HOUR;
    let mut bars = 0;
    let mut pages = 0;
    loop {
        let p = plan(60, Some(from), Some(to), 4, 1, now).unwrap();
        bars += p.bars();
        pages += 1;
        match p.next_from_ms {
            Some(next) => from = next,
            None => {
                assert_eq!(p.to_ms, to);
                break;
            }
        }
    }
    assert_eq!((bars, pages), (10, 3));
}

/// A range with no closed bar in it is refused, not answered with an empty or inverted window.
#[test]
fn plan_refuses_a_range_without_closed_bars() {
    let now = DAY0 + 12 * HOUR + 34 * MIN;
    assert!(plan(60, Some(DAY0 + 12 * HOUR), None, 10, 1, now).is_err());
    assert!(plan(60, Some(DAY0 + 5 * HOUR), Some(DAY0 + 5 * HOUR), 10, 1, now).is_err());
    // Nothing before the epoch: a tiny `to_ms` plans the bars after it, or none.
    assert!(plan(60, None, Some(0), 10, 1, now).is_err());
    let early = plan(60, None, Some(2 * HOUR), 10, 1, now).unwrap();
    assert_eq!((early.from_ms, early.to_ms, early.bars()), (0, 2 * HOUR, 2));
    // A bound at the far edge of the type saturates instead of wrapping into the past.
    let far = plan(60, None, Some(i64::MAX), 3, 1, now).unwrap();
    assert_eq!(far.to_ms, DAY0 + 12 * HOUR);
}

/// The station never fetches a fine bar the cache would delete at its next start: the floor sits
/// inside every kind's retention, and only the fine kinds have one that matters.
#[test]
fn keep_from_sits_inside_the_cache_retention() {
    let now = DAY0;
    for (_, kind) in super::INTERVALS {
        let floor = keep_from(kind, now);
        assert!(
            floor > now - retention_days(kind) * 24 * HOUR,
            "kind {kind}"
        );
    }
    assert!(keep_from(1, now) < now - 28 * 24 * HOUR);
    assert!(keep_from(5, now) < now - 13 * 24 * HOUR);
}

/// The largest call the tool accepts costs a bounded number of venue requests: every route's page
/// size divides the batch's row budget into a handful of pages, even on the smallest page. Bitget
/// futures takes no more than 90 days in one request, which is a third of the bars of a daily page.
#[test]
fn the_largest_call_is_a_handful_of_pages_on_every_route() {
    let now = DAY0 + 20 * HOUR;
    for code in 0..=u8::MAX {
        let Some(route) = crate::venue::venue(code).and_then(kline_route) else {
            continue;
        };
        for (_, kind) in super::INTERVALS {
            let mut pages = 0;
            for markets in [1, MAX_MARKETS] {
                let p = plan(kind, None, None, MAX_ROWS_PER_MARKET, markets, now).unwrap();
                let one =
                    page_spans(p.from_ms, p.to_ms - 1, p.kind_ms(), route.page_bars(kind)).len();
                pages = pages.max(one * markets);
            }
            let most = match (route, kind) {
                (KlineRoute::BitgetFutures, 1_440) => 30,
                _ => 10,
            };
            assert!(pages <= most, "{route:?} kind {kind}: {pages} pages");
        }
    }
}

/// Nothing is asked when the station holds every bar; otherwise one window spans the holes.
#[test]
fn fill_window_spans_the_holes_only() {
    let p = Plan {
        kind_min: 1,
        from_ms: DAY0,
        to_ms: DAY0 + 10 * MIN,
        limit: 10,
        next_from_ms: None,
    };
    let full: Vec<_> = (0..10).map(|i| bar(DAY0 + i * MIN)).collect();
    assert_eq!(fill_window(&full, &p), None);
    let mut gappy = full.clone();
    gappy.retain(|b| ![2, 3, 7].contains(&((b.t_open_ms as i64 - DAY0) / MIN)));
    let w = fill_window(&gappy, &p).unwrap();
    assert_eq!((w.from_ms, w.to_ms), (DAY0 + 2 * MIN, DAY0 + 8 * MIN));
    assert_eq!((w.kind_min, w.min_ms), (1, MIN));
    let w = fill_window(&[], &p).unwrap();
    assert_eq!((w.from_ms, w.to_ms), (p.from_ms, p.to_ms));
}

/// Prices leave the f32 cache as the decimal that was stored, not its widened binary expansion.
#[test]
fn decimal_keeps_the_stored_digits() {
    assert_eq!(serde_json::json!(decimal(61_296.7)).to_string(), "61296.7");
    assert_eq!(decimal(0.000_012_345), 0.000_012_345);
    assert_eq!(decimal(f32::NAN), 0.0);
}

/// The key's venue is the one `replay_address` resolved from the same code, DEX or not.
#[test]
fn venue_of_key_reads_the_code() {
    assert_eq!(venue_of_key("4:00000000"), crate::venue::venue(4));
    assert_eq!(venue_of_key("2:1a2b3c4d"), crate::venue::venue(2));
    assert_eq!(venue_of_key("nonsense"), None);
    assert_eq!(venue_of_key("999:00000000"), None);
}

#[test]
fn interval_names_resolve_and_unknown_ones_fail() {
    assert_eq!(kind_min("4h").unwrap(), 240);
    assert!(kind_min("15m").is_err());
}
