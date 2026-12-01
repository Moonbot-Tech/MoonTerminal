use std::time::{Duration, Instant};

use super::{FillMemo, FillState, FillWindow, RECENT_5M_DAYS, clamp_to_depth, holes_in, plan_fill};
use crate::market::candles::ChartCandle;
use crate::market::trade_replay::venue_caps::KlineRoute;

const MIN: i64 = 60_000;
const DAY: i64 = 86_400_000;

/// A candle opening at `t` with a fixed price; only its time matters here.
fn bar(t: i64) -> ChartCandle {
    ChartCandle {
        t_open_ms: t as f64,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 0.0,
        quote_volume: 0.0,
    }
}

/// A filler's own width covers its stretch: only what no entry covers is a hole, including the
/// stretch before the first entry and after the last.
#[test]
fn holes_skip_what_any_layer_covers() {
    let composed = vec![
        (bar(10 * MIN), 0.0),              // series candle, chart width 1 min
        (bar(20 * MIN), (5 * MIN) as f32), // 5-minute filler covers 20..25
        (bar(25 * MIN), 0.0),              // series candle 25..26
    ];
    let holes = holes_in(&composed, MIN, 0, 40 * MIN);
    assert_eq!(
        holes,
        vec![(0, 10 * MIN), (11 * MIN, 20 * MIN), (26 * MIN, 40 * MIN)]
    );
}

/// A 1-minute chart splits a hole at the 5-minute retention cut: 5-minute bars on the young side,
/// daily bars on the old side, each aligned to its kind and ending at the last closed bar.
#[test]
fn fine_chart_splits_hole_at_the_retention_cut() {
    let now = 100 * DAY + 7 * MIN + 30_000;
    let cut = now - RECENT_5M_DAYS * DAY;
    let hole = (cut - 3 * DAY - 3 * MIN, now);
    let plan = plan_fill(&[hole], 1, MIN, now);
    let five = plan
        .iter()
        .find(|w| w.kind_min == 5)
        .expect("5-minute part");
    let day = plan
        .iter()
        .find(|w| w.kind_min == 1440)
        .expect("daily part");
    assert_eq!(five.from_ms, cut.div_euclid(5 * MIN) * 5 * MIN);
    // The bar forming at `now` (opened at 100d+5min) is excluded.
    assert_eq!(five.to_ms, 100 * DAY + 5 * MIN);
    assert_eq!(day.from_ms, (hole.0).div_euclid(DAY) * DAY);
    assert_eq!(day.to_ms, (cut + DAY - 1).div_euclid(DAY) * DAY);
}

/// A daily part narrower than one day is dropped: the chart's daily layer would not take it.
#[test]
fn fine_chart_skips_old_hole_narrower_than_a_day() {
    let now = 100 * DAY;
    let old = now - 30 * DAY;
    assert!(plan_fill(&[(old, old + 6 * 3_600_000)], 1, MIN, now).is_empty());
}

/// A coarse chart fetches its own kind, and a hole under two of its candles is a quiet market.
#[test]
fn coarse_chart_fetches_native_kind_and_ignores_slivers() {
    let hour = 60 * MIN;
    let now = 500 * DAY;
    assert!(plan_fill(&[(10 * DAY, 10 * DAY + hour)], 60, hour, now).is_empty());
    let plan = plan_fill(
        &[
            (10 * DAY + 30 * MIN, 10 * DAY + 5 * hour),
            (20 * DAY, 21 * DAY),
        ],
        60,
        hour,
        now,
    );
    assert_eq!(
        plan,
        vec![FillWindow {
            kind_min: 60,
            from_ms: 10 * DAY,
            to_ms: 21 * DAY,
            min_ms: 2 * hour,
        }]
    );
}

/// A tried window is never asked again: only the untried parts are, each on its own, so the
/// tried window between two of them is not re-asked inside an envelope.
#[test]
fn memo_returns_only_the_untried_parts() {
    let now = Instant::now();
    let mut memo = FillMemo::default();
    memo.mark(100, 200, None);
    assert!(memo.untried(100, 200, 1, now).is_empty());
    assert_eq!(memo.untried(50, 250, 1, now), vec![(50, 100), (200, 250)]);
    assert_eq!(memo.untried(150, 260, 1, now), vec![(200, 260)]);
    // A sliver narrower than the minimum is not worth a request.
    assert!(memo.untried(150, 205, 10, now).is_empty());
}

/// A window still cooling down after a failure is not re-asked inside a wider request.
#[test]
fn memo_keeps_a_cooling_window_out_of_a_wider_request() {
    let now = Instant::now();
    let mut memo = FillMemo::default();
    memo.mark(100, 200, Some(now + Duration::from_secs(60)));
    assert_eq!(memo.untried(0, 300, 1, now), vec![(0, 100), (200, 300)]);
}

/// A passing failure is forgotten once its retry time comes, so the hole is asked again.
#[test]
fn memo_forgets_an_expired_retry() {
    let now = Instant::now();
    let mut memo = FillMemo::default();
    memo.mark(0, 100, Some(now + Duration::from_secs(60)));
    assert!(memo.untried(0, 100, 1, now).is_empty());
    assert_eq!(
        memo.untried(0, 100, 1, now + Duration::from_secs(61)),
        vec![(0, 100)]
    );
}

/// Five-minute bars written by a top-up must outlive the next start's retention pass, or the hole
/// reopens and is fetched again every session.
#[test]
fn recent_5m_window_stays_inside_kind_5_retention() {
    assert!(RECENT_5M_DAYS < crate::market::kline_cache::retention_days(5));
}

/// A Gate window reaching past the venue's depth is cut to what it serves, and one wholly past
/// it asks nothing: a page past the depth is refused and would cost the part it could have had.
#[test]
fn gate_window_is_clamped_to_its_depth() {
    let hour = 60 * MIN;
    let now = 1_000 * DAY;
    let window = |from_ms: i64, to_ms: i64| FillWindow {
        kind_min: 60,
        from_ms,
        to_ms,
        min_ms: 2 * hour,
    };
    let deep = window(now - 20_000 * hour, now - 100 * hour);
    let clamped = clamp_to_depth(KlineRoute::GateSpot, deep, now).expect("part left");
    assert!(clamped.from_ms >= now - 10_000 * hour);
    assert_eq!(clamped.to_ms, deep.to_ms);
    assert_eq!(
        clamp_to_depth(
            KlineRoute::GateSpot,
            window(now - 20_000 * hour, now - 15_000 * hour),
            now
        ),
        None
    );
    // A venue with no depth cap keeps the window whole.
    assert_eq!(
        clamp_to_depth(KlineRoute::BinanceSpot, deep, now),
        Some(deep)
    );
}

/// A key stays in flight until its LAST window settles, and a neighbour's windows never hold it:
/// the station's candle tool waits on exactly its own.
#[test]
fn in_flight_follows_each_key_to_its_last_settle() {
    let mut state = FillState::default();
    let mine = ("4:00000000".to_string(), "BTCUSDT".to_string(), 60);
    let other = ("4:00000000".to_string(), "ETHUSDT".to_string(), 60);
    state.enqueue(&mine);
    state.enqueue(&mine);
    state.enqueue(&other);
    state.release(&mine);
    assert!(state.in_flight.contains_key(&mine), "one window still out");
    state.release(&mine);
    assert!(!state.in_flight.contains_key(&mine));
    assert!(state.in_flight.contains_key(&other));
    assert_eq!(state.queued, 1);
}
