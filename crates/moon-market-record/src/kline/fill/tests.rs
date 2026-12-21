use std::time::{Duration, Instant};

use std::sync::mpsc::{Receiver, channel};

use super::{
    FillMemo, FillState, FillWindow, Job, KlineFill, MAX_ATTEMPTS, MAX_QUEUED, RECENT_5M_DAYS,
    Settle, clamp_to_depth, holes_in, plan_fill,
};
use crate::candles::ChartCandle;
use crate::fetch::venue_caps::KlineRoute;
use crate::kline::cache::KlineCache;
use crate::venue::{Venue, venue};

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
    assert!(RECENT_5M_DAYS < crate::kline::cache::retention_days(5));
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

/// The service with its worker replaced by the test, which receives the jobs and settles them.
struct Bench {
    service: KlineFill,
    jobs: Receiver<Job>,
    cache: KlineCache,
    window: FillWindow,
}

const BTC: &str = "BTCUSDT";

impl Bench {
    fn new() -> Self {
        let (tx, jobs) = channel();
        let service = KlineFill {
            state: Default::default(),
            landed_any: Default::default(),
            tx: Default::default(),
        };
        assert!(service.tx.set(Some(tx)).is_ok());
        let hour = 60 * MIN;
        let now = crate::clock::now_unix_ms_i64().div_euclid(hour) * hour;
        Self {
            service,
            jobs,
            cache: KlineCache::stalled_for_tests().0,
            window: FillWindow {
                kind_min: 60,
                from_ms: now - 240 * hour,
                to_ms: now,
                min_ms: 2 * hour,
            },
        }
    }

    fn venue() -> Venue {
        venue(4).expect("Binance Futures")
    }

    /// Hand the window of `market` over, as a cell does on every read until it is settled: how many
    /// requests that queued, and whether it is settled.
    fn ask(&self, market: &str) -> (usize, bool) {
        let (key, venue) = ("4:00000000", Self::venue());
        let queued = self
            .service
            .request(&self.cache, key, venue, market, self.window);
        (
            queued,
            self.service.settled(key, venue, market, self.window),
        )
    }

    /// Let the worker settle the next job.
    fn settle(&self, settle: Settle) {
        let job = self.jobs.try_recv().expect("a job");
        self.service.settle(&job, settle);
    }

    /// The time the service waits after giving up runs out.
    fn wait_out_the_retry(&self) {
        let mut state = self.service.state.lock().expect("state");
        for tried in state.memo.values_mut().flat_map(|memo| &mut memo.tried) {
            tried.2 = tried.2.map(|_| Instant::now());
        }
    }
}

/// One request however often the window is handed over, open until the venue answers — and closed
/// then for good, bars or none.
#[test]
fn a_window_is_settled_by_the_answer_and_asked_once() {
    let bench = Bench::new();
    assert_eq!(bench.ask(BTC), (1, false));
    assert_eq!(bench.ask(BTC), (0, false), "still on its way");
    bench.settle(Settle::Answered);
    for _ in 0..10 {
        assert_eq!(bench.ask(BTC), (0, true));
    }
    // A market the venue does not list has nothing more to say either.
    assert_eq!(bench.ask("GONEUSDT"), (1, false));
    bench.settle(Settle::Unlisted);
    assert_eq!(bench.ask("GONEUSDT"), (0, true));
}

/// A window the full queue turned away is not settled, and the next hand-over queues it.
///
/// Breakage: a caller that takes "nothing queued" for "nothing to ask" keeps its bars without
/// bodies until the terminal is restarted.
#[test]
fn a_refused_window_is_queued_when_there_is_room() {
    let bench = Bench::new();
    for n in 0..MAX_QUEUED {
        assert_eq!(bench.ask(&format!("C{n}USDT")).0, 1);
    }
    assert_eq!(bench.ask(BTC), (0, false));
    assert_eq!(bench.ask(BTC), (0, false));
    bench.settle(Settle::Answered);
    assert_eq!(bench.ask(BTC), (1, false));
}

/// A window the worker gave up on is not settled: it is queued again once the service's own wait has
/// run out, not before, and only its unanswered part.
#[test]
fn a_given_up_window_is_asked_again_after_the_wait() {
    let bench = Bench::new();
    assert_eq!(bench.ask(BTC), (1, false));
    let left_to = bench.window.from_ms + 100 * 60 * MIN;
    bench.settle(Settle::GaveUp { left_to });
    assert_eq!(bench.ask(BTC), (0, false), "the service is waiting");
    bench.wait_out_the_retry();
    assert_eq!(bench.ask(BTC), (1, false));
    let job = bench.jobs.try_recv().expect("the rest");
    assert_eq!(job.asked, (bench.window.from_ms, left_to));
    bench.service.settle(&job, Settle::Answered);
    assert_eq!(bench.ask(BTC), (0, true));
    // The attempts are the worker's: a hand-over never adds one.
    assert_eq!((job.attempt, MAX_ATTEMPTS), (0, 3));
}

/// A venue without a public route, or a window it keeps nothing of, leaves nothing to wait for.
#[test]
fn what_nobody_serves_is_settled() {
    let bench = Bench::new();
    let old = FillWindow {
        from_ms: 0,
        to_ms: 100 * DAY,
        ..bench.window
    };
    let gate = venue(8).expect("Gate");
    assert!(bench.service.settled("8:00000000", gate, BTC, old));
}
