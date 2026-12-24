use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    FillMemo, FillState, FillWindow, Job, KlineFill, Lane, LaneWork, MAX_ATTEMPTS, MAX_QUEUED,
    Priority, RECENT_5M_DAYS, RETRY_AFTER, Settle, clamp_to_depth, holes_in, plan_fill, retry_wait,
    spends_attempt,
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
    let host = KlineRoute::BinanceUsdM.host();
    let mine = ("4:00000000".to_string(), "BTCUSDT".to_string(), 60);
    let other = ("4:00000000".to_string(), "ETHUSDT".to_string(), 60);
    state.enqueue(host, &mine, (0, 1));
    state.enqueue(host, &mine, (1, 2));
    state.enqueue(host, &other, (0, 1));
    state.release(host, &mine, (1, 2));
    assert!(state.in_flight.contains_key(&mine), "one window still out");
    state.release(host, &mine, (0, 1));
    assert!(!state.in_flight.contains_key(&mine));
    assert!(state.in_flight.contains_key(&other));
    assert_eq!(state.queued[host], 1);
}

/// Of the coins stepped through, the one looked at last loads first, its kinds in the order it asked
/// for them, and one come back to is the last again.
///
/// Breakage: first come, first served, where the coin on screen waits for every coin left behind.
#[test]
fn the_coin_looked_at_last_loads_first() {
    let bench = Bench::new();
    let daily = FillWindow {
        kind_min: 1440,
        min_ms: 1440 * MIN,
        ..bench.window
    };
    for market in ["AUSDT", "BUSDT", "CUSDT"] {
        assert_eq!(bench.open(market, bench.window), 1);
        assert!(bench.open(market, daily) > 0);
    }
    assert_eq!(bench.open("BUSDT", bench.window), 0);
    assert_eq!(bench.open("BUSDT", daily), 0);
    let order: Vec<_> = std::iter::from_fn(|| bench.job())
        .map(|job| (job.market, job.kind_min))
        .collect();
    let of = |market: &str| [(market.to_string(), 60), (market.to_string(), 1440)];
    assert_eq!(order, [of("BUSDT"), of("CUSDT"), of("AUSDT")].concat());
}

/// The service with its workers replaced by the test, which takes the jobs and settles them.
struct Bench {
    service: KlineFill,
    /// The lane of [`Self::venue`]'s host, and that of a neighbour, Gate.
    lane: Arc<Lane>,
    gate_lane: Arc<Lane>,
    cache: KlineCache,
    window: FillWindow,
}

const BTC: &str = "BTCUSDT";
const BACKGROUND: Priority = Priority::Background;
/// What an ordinary worker serves.
const ALL: &[Priority] = &[Priority::Now, Priority::Background];

impl Bench {
    fn new() -> Self {
        // Lanes without threads: what is queued stays there for the test.
        let (lane, gate_lane) = (Arc::new(Lane::default()), Arc::new(Lane::default()));
        let service = KlineFill {
            state: Default::default(),
            landed_any: Default::default(),
            lanes: std::sync::Mutex::new(
                [
                    (KlineRoute::BinanceUsdM.host(), lane.clone()),
                    (KlineRoute::GateFutures.host(), gate_lane.clone()),
                ]
                .into(),
            ),
        };
        let hour = 60 * MIN;
        let now = crate::clock::now_unix_ms_i64().div_euclid(hour) * hour;
        Self {
            service,
            lane,
            gate_lane,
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
            .request(&self.cache, key, venue, market, self.window, BACKGROUND);
        (
            queued,
            self.service.settled(key, venue, market, self.window),
        )
    }

    /// Hand `window` of `market` over as a chart the user opened does: how many requests that queued.
    fn open(&self, market: &str, window: FillWindow) -> usize {
        let (key, venue) = ("4:00000000", Self::venue());
        self.service
            .request(&self.cache, key, venue, market, window, Priority::Now)
    }

    /// The next job a worker of the venue's host would take.
    fn job(&self) -> Option<Job> {
        self.lane.lock().next(Instant::now(), ALL).ok()
    }

    /// Let the worker settle the next job.
    fn settle(&self, settle: Settle) {
        let job = self.job().expect("a job");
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
    let job = bench.job().expect("the rest");
    assert_eq!(job.asked, (bench.window.from_ms, left_to));
    bench.service.settle(&job, Settle::Answered);
    assert_eq!(bench.ask(BTC), (0, true));
    // The attempts are the worker's: a hand-over never adds one.
    assert_eq!((job.attempt, MAX_ATTEMPTS), (0, 3));
}

/// What background work takes back before a worker is on it, queued or waiting for another attempt,
/// can be asked for again at once, but for the part that was answered; a chart's own request and
/// another market's stay.
///
/// Breakage: a download that was stopped goes on asking for minutes, or leaves holes nobody can ask
/// for until the terminal is restarted.
#[test]
fn a_request_taken_back_is_not_sent_and_may_be_asked_again() {
    let bench = Bench::new();
    let take_back = |market: &str| {
        let pieces = [(bench.window.from_ms, bench.window.to_ms)];
        (bench.service).withdraw("4:00000000", Bench::venue(), market, 60, &pieces)
    };
    let left_to = bench.window.from_ms + 100 * 60 * MIN;
    for market in [BTC, "ETHUSDT", "ACEUSDT"] {
        assert_eq!(bench.ask(market), (1, false));
    }
    let retry = Job {
        left_to,
        ..bench.job().expect("BTC's")
    };
    let later = Instant::now() + RETRY_AFTER;
    bench.lane.lock().waiting.push((later, retry));
    assert_eq!(bench.open("ACEUSDT", bench.window), 0, "moved up");
    assert!(take_back(BTC));
    assert!(!take_back("ACEUSDT"));
    assert!(bench.lane.lock().waiting.is_empty());
    let left: Vec<_> = std::iter::from_fn(|| bench.job()).collect();
    let left: Vec<&str> = left.iter().map(|job| &*job.market).collect();
    assert_eq!(left, ["ACEUSDT", "ETHUSDT"]);
    assert!(!bench.service.in_flight("4:00000000", BTC, 60));
    assert_eq!(bench.ask(BTC), (1, false));
    let asked = bench.job().expect("the rest").asked;
    assert_eq!(asked, (bench.window.from_ms, left_to));
}

/// A caller takes back its own jobs and no others: what somebody else had queued inside its window
/// stays, and is still on its way.
///
/// Breakage: a download that is stopped takes the Screener's top-up with it, which gives the coin up
/// for the session.
#[test]
fn what_another_asker_queued_is_not_taken_back() {
    let bench = Bench::new();
    let (key, venue) = ("4:00000000", Bench::venue());
    let hour = 60 * MIN;
    let (from, to) = (bench.window.from_ms, bench.window.to_ms);
    let inner = FillWindow {
        from_ms: from + 50 * hour,
        to_ms: from + 100 * hour,
        ..bench.window
    };
    let of =
        |window| (bench.service).request_pieces(&bench.cache, key, venue, BTC, window, BACKGROUND);
    let theirs = of(inner);
    let mine = of(bench.window);
    assert_eq!(mine, [(inner.to_ms, to), (from, inner.from_ms)]);
    // One of mine is answered and the other waits: with that one back nothing of mine is out.
    let answered = (bench.lane).take_back(|job| job.asked == mine[0]);
    bench.service.settle(&answered[0], Settle::Answered);
    assert!((bench.service).withdraw(key, venue, BTC, 60, &mine));
    let left: Vec<_> = std::iter::from_fn(|| bench.job())
        .map(|job| job.asked)
        .collect();
    assert_eq!(left, theirs);
    assert!(bench.service.in_flight(key, BTC, 60));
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

/// A market's jobs wait behind its own exchange only.
///
/// Breakage: one queue for all, where a Gate answer that hung for 16 seconds held up the bars of
/// every Binance chart.
#[test]
fn a_host_does_not_wait_for_another() {
    let bench = Bench::new();
    let gate = venue(9).expect("Gate Futures");
    // As many as Gate may have waiting: the neighbour's room is its own too.
    let ask = |market: &str| {
        let (cache, window) = (&bench.cache, bench.window);
        bench
            .service
            .request(cache, "9:00000000", gate, market, window, BACKGROUND)
    };
    assert_eq!(ask("BTC_USDT"), 1);
    for n in 1..MAX_QUEUED {
        assert_eq!(ask(&format!("C{n}_USDT")), 1);
    }
    assert_eq!(ask("LATE_USDT"), 0);
    assert!(bench.job().is_none(), "not in the neighbour's queue");
    assert_eq!(bench.ask(BTC).0, 1);
    assert_eq!(bench.job().expect("its own").market, BTC);
    let job = bench.gate_lane.lock().next(Instant::now(), ALL).ok();
    assert_eq!(job.expect("the Gate job").market, "BTC_USDT");
}

/// An attempt that was put off comes back on time, ahead of what was queued meanwhile, and holds
/// nothing up until then.
#[test]
fn a_put_off_attempt_waits_beside_the_queue() {
    let bench = Bench::new();
    for market in ["AUSDT", "BUSDT", "CUSDT"] {
        assert_eq!(bench.ask(market).0, 1);
    }
    let mut work = std::mem::take(&mut *bench.lane.lock());
    let now = Instant::now();
    let due = now + Duration::from_secs(30);
    let market = |work: &mut LaneWork, at| work.next(at, ALL).map(|job| job.market);
    let first = work.next(now, ALL).expect("the first");
    work.waiting.push((due, first));
    assert_eq!(market(&mut work, now), Ok("BUSDT".into()));
    assert_eq!(market(&mut work, due), Ok("AUSDT".into()));
    let last = work.next(now, ALL).expect("the last");
    work.waiting.push((due, last));
    assert_eq!(market(&mut work, now), Err(Some(due)), "when to look again");
    assert_eq!(market(&mut work, due), Ok("CUSDT".into()));
    assert_eq!(market(&mut work, due), Err(None));
}

/// The next attempt goes out when the host opens, not two minutes later, and a ban of hours is not
/// waited out in the queue.
#[test]
fn a_retry_waits_for_the_host_to_open() {
    assert_eq!(retry_wait(Some(30)), Duration::from_secs(30));
    assert_eq!(retry_wait(Some(7_200)), RETRY_AFTER);
    assert_eq!(retry_wait(None), RETRY_AFTER, "the attempt's own failure");
    // Nothing was sent to a host closed for a minute, so nothing is used up; one closed for long
    // gives the window back in the end.
    assert!(spends_attempt(None));
    assert!(!spends_attempt(Some(60)));
    assert!(spends_attempt(Some(7_200)));
}

/// A chart the user opened does not stand behind the background's queue: its jobs are taken first,
/// and by a worker the background cannot occupy. What the background had queued of the same candles
/// moves up with it.
///
/// Breakage: one order for all, where a chart opened while 60 cells load waits for all of them.
#[test]
fn an_opened_chart_goes_ahead_of_the_background() {
    let bench = Bench::new();
    for market in ["AUSDT", "BUSDT", "CUSDT"] {
        assert_eq!(bench.ask(market).0, 1);
    }
    assert_eq!(bench.open(BTC, bench.window), 1);
    assert_eq!(bench.open("CUSDT", bench.window), 0, "asked already");
    let next = |priorities: &[Priority]| {
        let job = bench.lane.lock().next(Instant::now(), priorities);
        job.map(|job| job.market).ok()
    };
    assert_eq!(next(&[Priority::Now]).as_deref(), Some("CUSDT"));
    assert_eq!(next(ALL).as_deref(), Some(BTC));
    assert_eq!(next(&[Priority::Now]), None, "the rest is the background's");
    assert_eq!(next(ALL).as_deref(), Some("AUSDT"));
}
