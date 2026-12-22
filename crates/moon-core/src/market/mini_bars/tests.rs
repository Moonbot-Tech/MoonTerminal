//! Which source a bar comes from, what counts as missing, and the numbers read beside the bars.

use super::*;

/// 2026-12-20 00:00 UTC: an hour, four-hour and day boundary.
const T0: i64 = 20_807 * 86_400_000;
const M5: i64 = KIND_5M_MS;
const H1: i64 = 3_600_000;

/// The 5-minute candle opening `n` buckets after [`T0`], around `price`.
fn candle(n: i64, price: f32) -> ChartCandle {
    bar(T0 + n * M5, price, price + 1.0, price - 1.0, price + 0.5)
}

fn bar(t_open_ms: i64, open: f32, high: f32, low: f32, close: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: t_open_ms as f64,
        open,
        high,
        low,
        close,
        volume: 1.0,
        quote_volume: 100.0,
    }
}

fn rows(real: Vec<ChartCandle>, ring: Vec<ChartCandle>) -> MarketRows {
    MarketRows {
        real,
        ring,
        native: Vec::new(),
    }
}

/// The bars and the missing stretches of `read`, over its own base.
fn bars_of(read: &MarketRows, tf_ms: i64, from_ms: i64, now_ms: i64) -> MiniBars {
    read.bars(&read.base(), tf_ms, from_ms, now_ms)
}

fn missing_of(read: &MarketRows, tf_ms: i64, from_ms: i64, now_ms: i64) -> Vec<FillWindow> {
    read.missing(&read.base(), tf_ms, from_ms, now_ms, Need::Candles)
}

fn hourly(rows: Vec<ChartCandle>) -> Vec<NativeRows> {
    vec![NativeRows { kind_min: 60, rows }]
}

/// An hour of which the first half was recorded and the second is only in the core's ring keeps the
/// range of both halves, the recorded open, and an unknown close.
///
/// Breakage: merging the two sources per HOUR, as the chart's base does — the recorded half would
/// then stand for the whole hour, and its high would be a level the market passed through.
#[test]
fn a_half_recorded_hour_keeps_the_range_of_both_halves() {
    let real = (0..6).map(|n| candle(n, 100.0)).collect();
    let ring = (4..12).map(|n| candle(n, 120.0)).collect();
    let bars = bars_of(&rows(real, ring), H1, T0, T0 + H1);
    let [hour] = bars.bars[..] else {
        panic!("one hour, got {}", bars.bars.len());
    };
    assert_eq!((hour.open, hour.high, hour.low), (100.0, 121.0, 99.0));
    assert!(hour.close.is_nan(), "the ring knows no close");
}

/// The exchange's own candle stands for a closed bucket; not for the one still forming, whose
/// stored copy is of the moment it was written, and not where the recorded candles of its bucket
/// traded outside it — that one was stored half way through.
#[test]
fn the_exchange_candle_wins_a_closed_bucket_it_covers_whole() {
    let recorded = |hour: i64, price| (0..12).map(move |n| candle(hour * 12 + n, price));
    let mut read = rows(
        recorded(0, 100.0)
            .chain(recorded(1, 100.0))
            .chain(recorded(2, 100.0).take(3))
            .collect(),
        Vec::new(),
    );
    read.native = hourly(vec![
        bar(T0, 99.5, 102.0, 98.0, 101.5),
        bar(T0 + H1, 100.0, 100.5, 99.8, 100.2),
        bar(T0 + 2 * H1, 100.0, 100.1, 99.9, 100.0),
    ]);
    let bars = bars_of(&read, H1, T0, T0 + 2 * H1 + 3 * M5).bars;
    let seen: Vec<_> = bars.iter().map(|b| (b.high, b.low, b.close)).collect();
    assert_eq!(
        seen,
        [
            (102.0, 98.0, 101.5),
            (101.0, 99.0, 100.5),
            (101.0, 99.0, 100.5),
        ]
    );
}

/// An exchange candle stored in the middle of its hour, whose rest only the ring saw: the bar reaches
/// everywhere the hour traded. Breakage: the half-hour candle as it is — the hour's real low, and
/// the level it made, are not on the chart.
#[test]
fn a_candle_stored_early_is_widened_to_what_the_ring_saw() {
    let real = (0..3).map(|n| candle(n, 100.0));
    let ring = (3..12).map(|n| candle(n, 90.0));
    let mut read = rows(real.collect(), ring.collect());
    read.native = hourly(vec![bar(T0, 100.0, 101.5, 99.5, 100.5)]);
    let [hour] = bars_of(&read, H1, T0, T0 + H1).bars[..] else {
        panic!("one hour");
    };
    assert_eq!((hour.open, hour.high, hour.low), (100.0, 101.5, 89.0));
}

/// What the exchange has and nothing else does is in the series too, in its place.
#[test]
fn bars_older_than_the_recording_come_from_the_exchange() {
    let mut read = rows((0..12).map(|n| candle(n, 100.0)).collect(), Vec::new());
    read.native = hourly(vec![bar(T0 - 2 * H1, 90.0, 91.0, 89.0, 90.5)]);
    let opens = |from| -> Vec<i64> {
        let bars = bars_of(&read, H1, from, T0 + H1).bars;
        bars.iter()
            .map(|b| (b.t_open_ms as i64 - T0) / H1)
            .collect()
    };
    assert_eq!(opens(T0 - 3 * H1), [-2, 0]);
    // The window's own edge, not the series': an older bar is not handed out.
    assert_eq!(opens(T0 - H1), [0]);
}

/// Bars that only the ring stands for are missing, the newest hours included — a terminal started a
/// minute ago has nothing else — in ONE request, whatever recorded candles lie between them.
#[test]
fn bars_without_an_open_and_close_are_asked_for_in_one_request() {
    let now = T0 + 100 * M5 + 60_000;
    let ring: Vec<_> = (0..100).map(|n| candle(n, 100.0)).collect();
    let real: Vec<_> = (40..50).map(|n| candle(n, 100.0)).collect();
    let windows = missing_of(&rows(real, ring), M5, T0, now);
    let [w] = windows[..] else {
        panic!("one window, got {windows:?}");
    };
    assert_eq!((w.kind_min, w.from_ms, w.to_ms), (5, T0, T0 + 100 * M5));
}

/// A quiet market is not a hole: neither minutes nobody traded in, nor the stretch since its last
/// trade. Breakage: asking for either turns every pulse of an illiquid coin into a request.
#[test]
fn a_quiet_market_is_not_asked_about() {
    let now = T0 + 100 * M5;
    // Trades every 50 minutes, the last of them five hours ago.
    let real: Vec<_> = (0..40).step_by(10).map(|n| candle(n, 100.0)).collect();
    assert_eq!(missing_of(&rows(real, Vec::new()), M5, T0, now), []);
}

/// More than an hour of nothing between two bars is a stretch neither the core nor the terminal
/// saw.
#[test]
fn hours_of_nothing_are_missing() {
    let real = vec![candle(0, 100.0), candle(30, 100.0)];
    let windows = missing_of(&rows(real, Vec::new()), M5, T0, T0 + 31 * M5);
    let [w] = windows[..] else {
        panic!("one window, got {windows:?}");
    };
    assert_eq!((w.from_ms, w.to_ms), (T0 + M5, T0 + 30 * M5));
}

/// A market nothing is known of is missing whole, up to the last closed bar.
#[test]
fn an_unknown_market_is_missing_whole() {
    let windows = missing_of(&MarketRows::default(), 4 * H1, T0 - 40 * H1, T0 + H1);
    let [w] = windows[..] else {
        panic!("one window, got {windows:?}");
    };
    assert_eq!((w.kind_min, w.from_ms, w.to_ms), (240, T0 - 40 * H1, T0));
}

/// An hourly chart asks for hours, and has nothing left to ask once they are there — even where the
/// 5-minute rows under them still have no open and close.
#[test]
fn hours_are_asked_as_hours_and_asked_once() {
    let ring: Vec<_> = (0..120).map(|n| candle(n, 100.0)).collect();
    let mut read = rows(Vec::new(), ring);
    let now = T0 + 10 * H1;
    let windows = missing_of(&read, H1, T0, now);
    let [w] = windows[..] else {
        panic!("one window, got {windows:?}");
    };
    assert_eq!((w.kind_min, w.from_ms, w.to_ms), (60, T0, now));
    let hours = (0..10).map(|h| bar(T0 + h * H1, 100.0, 101.0, 99.0, 100.5));
    read.native = hourly(hours.collect());
    assert_eq!(missing_of(&read, H1, T0, now), []);
}

/// An hour the terminal recorded the ends of and slept through the middle of is not a bar, though
/// its open and close are real.
#[test]
fn a_bar_with_hours_missing_inside_it_is_missing() {
    let real = |n: i64| !(2..40).contains(&n);
    let read = rows(
        (0..144)
            .filter(|n| real(*n))
            .map(|n| candle(n, 100.0))
            .collect(),
        Vec::new(),
    );
    let whole = rows((0..144).map(|n| candle(n, 100.0)).collect(), Vec::new());
    let now = T0 + 12 * H1;
    assert_eq!(missing_of(&whole, H1, T0, now), []);
    let windows = missing_of(&read, H1, T0, now);
    let [w] = windows[..] else {
        panic!("one window, got {windows:?}");
    };
    // Hours 1 and 2 are gone and hour 3 begins at its fourth bar, twenty minutes in.
    assert_eq!((w.from_ms, w.to_ms), (T0 + H1, T0 + 3 * H1));
}

/// The price a day ago is the close that stood then, or the middle of a bar without one: its
/// placeholder open is its high, and the change measured from it was 0.1 % off on the median coin.
#[test]
fn a_past_price_is_a_close_or_the_middle_of_a_range() {
    let mut base = Vec::new();
    with_ring_rows(&[candle(0, 100.0)], &[candle(1, 110.0)], &mut base);
    assert_eq!(price_at(&base, T0 + M5), Some(100.5));
    assert_eq!(price_at(&base, T0 + 2 * M5), Some(110.0));
    // The bar still open at that moment says nothing yet.
    assert_eq!(price_at(&base, T0 + 2 * M5 - 1), Some(100.5));
    assert_eq!(price_at(&base, T0 + M5 - 1), None);
    // An hour on, the last price is one of another time.
    assert_eq!(price_at(&base, T0 + 2 * M5 + H1), Some(110.0));
    assert_eq!(price_at(&base, T0 + 2 * M5 + H1 + 1), None);
}

/// The live price moves the forming bar only, opens the next one when its time has come, and
/// changes the revision exactly when a bar changed.
#[test]
fn a_live_price_moves_only_the_last_bar() {
    let read = rows((0..3).map(|n| candle(n, 100.0)).collect(), Vec::new());
    let now = T0 + 2 * M5 + 1_000;
    let bars = bars_of(&read, M5, T0, now);
    let same = bars.with_price(100.5, M5, now);
    assert_eq!(same.revision, bars.revision, "the bar already closes there");
    let up = bars.with_price(105.0, M5, now);
    assert_ne!(up.revision, bars.revision);
    assert_eq!(up.bars[..2], bars.bars[..2]);
    assert_eq!((up.bars[2].high, up.bars[2].close), (105.0, 105.0));
    let next = bars.with_price(105.0, M5, now + M5);
    assert_eq!(next.bars.len(), 4);
    assert_eq!(next.bars[3].open, 105.0);
    assert_eq!(bars.with_price(f32::NAN, M5, now).revision, bars.revision);
}

/// The rings fill in behind the cache: a stored candle keeps its bucket, the newest ones are added.
#[test]
fn live_rows_never_replace_stored_ones() {
    let mut read = rows(vec![candle(0, 100.0), candle(1, 100.0)], Vec::new());
    read.add_live(LiveRows {
        ring: vec![candle(1, 300.0), candle(2, 300.0)],
        trades: vec![candle(1, 200.0), candle(2, 200.0)],
    });
    let opens: Vec<f32> = read.base().iter().map(|b| b.open).collect();
    assert_eq!(opens, [100.0, 100.0, 200.0]);
}

/// Through a real cache: the ring's bars are missing, the exchange's answer is stored where the
/// service stores it, and the same read then draws bodies and has nothing left to ask.
#[test]
fn an_answer_in_the_cache_turns_ranges_into_candles() {
    let dir = std::env::temp_dir().join(format!("moon-mini-bars-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let cache = KlineCache::open(dir.join("klines.sqlite")).expect("a cache");
    let now = crate::util::time::now_unix_ms_i64().div_euclid(H1) * H1;
    let first = now - 24 * M5;
    let item = |kind_min| super::super::kline_cache::MergeItem {
        exchange: "4:00000000".into(),
        market: "BTCUSDT".into(),
        kind_min,
        rows: (0..24)
            .map(|n| bar(first + n * M5, 100.0, 101.0, 99.0, 100.5))
            .collect(),
    };
    let read =
        || MarketRows::read(&cache, "4:00000000", "BTCUSDT", &[], first, now).expect("a read");
    cache.merge_batch_blocking(vec![item(RING_5M_KIND)]);
    let before = read();
    assert_eq!(missing_of(&before, M5, first, now).len(), 1);
    assert!(bars_of(&before, M5, first, now).bars[0].open.is_nan());
    assert_eq!(cache.fill_missing_confirmed(vec![item(5)]), [true]);
    let after = read();
    assert_eq!(missing_of(&after, M5, first, now), []);
    let bars = bars_of(&after, M5, first, now).bars;
    assert_eq!(bars.len(), 24);
    assert!(bars.iter().all(|b| b.open == 100.0 && b.close == 100.5));
    drop(cache);
    let _ = std::fs::remove_dir_all(&dir);
}

const M1: i64 = MINUTE_MS;

/// The rows of a market whose minutes `have` says are there, over a 5-minute base that `traded`.
fn minutes(have: impl Fn(i64) -> bool, traded: std::ops::Range<i64>) -> MarketRows {
    let minute = |n: i64| bar(T0 + n * M1, 100.0, 101.0, 99.0, 100.5);
    MarketRows {
        ring: traded.map(|n| candle(n, 100.0)).collect(),
        native: vec![NativeRows {
            kind_min: 1,
            rows: (0..1_000).filter(|n| have(*n)).map(minute).collect(),
        }],
        ..MarketRows::default()
    }
}

/// Minutes are what was read as minutes: five-minute rows make none, and the forming one is there.
#[test]
fn five_minute_rows_make_no_minutes() {
    let read = minutes(|n| n < 3, 0..200);
    let bars = bars_of(&read, M1, T0, T0 + 2 * M1 + 1_000).bars;
    let opens: Vec<i64> = bars
        .iter()
        .map(|b| (b.t_open_ms as i64 - T0) / M1)
        .collect();
    assert_eq!(opens, [0, 1, 2]);
    assert!(
        bars_of(&minutes(|_| false, 0..200), M1, T0, T0 + H1)
            .bars
            .is_empty()
    );
}

/// The terminal was started half an hour ago: every minute before it is missing, in one request that
/// ends one minute into what it has seen, and nothing is once they are there.
///
/// Breakage: the hour that passes for a quiet market on five minutes taken for one here — half an
/// hour the core's ring says was traded in would stay empty for good; or an empty memory over
/// yesterday's stored minutes, whose newest bar would then end the search yesterday.
#[test]
fn minutes_before_the_start_are_asked_for_once() {
    let now = T0 + 1_000 * M1;
    let asked = |read: &MarketRows| -> Vec<(u32, i64, i64)> {
        read.missing(&read.base(), M1, T0, now, Need::Ranges)
            .iter()
            .map(|w| (w.kind_min, (w.from_ms - T0) / M1, (w.to_ms - T0) / M1))
            .collect()
    };
    assert_eq!(asked(&minutes(|n| n >= 970, 0..200)), [(1, -1, 971)]);
    assert_eq!(asked(&minutes(|_| true, 0..200)), []);
    assert_eq!(asked(&minutes(|n| n < 500, 0..200)), [(1, 499, 1_000)]);
    // Thirty minutes lost in the middle, and thirty in which nobody traded.
    let lost = |n: i64| !(400..430).contains(&n);
    assert_eq!(asked(&minutes(lost, 0..200)), [(1, 399, 431)]);
    let mut quiet = minutes(lost, 0..200);
    quiet
        .ring
        .retain(|b| !(80..86).contains(&((b.t_open_ms as i64 - T0) / M5)));
    assert_eq!(asked(&quiet), []);
}

/// Levels are looked for in highs and lows, so a bar without a body lacks nothing there, and is
/// asked for where it is drawn.
#[test]
fn a_range_is_enough_for_levels() {
    let ring: Vec<_> = (0..100).map(|n| candle(n, 100.0)).collect();
    let read = rows(Vec::new(), ring);
    let now = T0 + 100 * M5;
    assert_eq!(missing_of(&read, M5, T0, now).len(), 1);
    let ranges = read.missing(&read.base(), M5, T0, now, Need::Ranges);
    assert_eq!(ranges, []);
}

/// A minute keeps the body it was drawn with after its trades have left the ring, and one that knows
/// its own is not overruled by an older copy.
#[test]
fn a_minute_does_not_lose_its_body() {
    let mut read = minutes(|n| n < 3, 0..1);
    let before = read.native[0].rows.clone();
    for (at, row) in read.native[0].rows.iter_mut().enumerate() {
        row.high += 1.0;
        if at < 2 {
            (row.open, row.close) = (f32::NAN, f32::NAN);
        }
    }
    let now = read.native[0].rows.clone();
    read.keep_minutes(&before);
    assert_eq!(read.native[0].rows, [before[0], before[1], now[2]]);
}

/// Background work asks a host for less than half of what it may take in a minute: a page of
/// Hyperliquid's weighs 29 of the 900 the gate plans with, and hosts that count requests get a
/// breath between two.
#[test]
fn background_requests_leave_the_budget_to_the_charts() {
    let window = |bars: i64| FillWindow {
        kind_min: 5,
        from_ms: T0,
        to_ms: T0 + bars * M5,
        min_ms: M5,
    };
    let weighed = |code: u8, bars| pause_after(&format!("{code}:00000000"), window(bars));
    let code_of = |wanted: &str| {
        (0..=u8::MAX)
            .find(|code| {
                crate::venue::venue(*code)
                    .and_then(kline_route)
                    .is_some_and(|route| route.host() == wanted)
            })
            .expect("a venue on that host")
    };
    let hyperliquid = weighed(code_of("api.hyperliquid.xyz"), 1_000);
    let pages_a_minute = 2.0 * 60_000.0 / hyperliquid as f64;
    assert!(pages_a_minute * 29.0 < 450.0, "{pages_a_minute}");
    assert_eq!(weighed(code_of("api.bybit.com"), 3_000), 600);
    // A day of Binance futures weighs 2 of the 400 a minute, a full page 10.
    assert_eq!(weighed(4, 288), 300);
    assert_eq!(weighed(4, 1_500 + 288), 1_500 + 300);
    // A page every 267 ms: half of them stay the charts'.
    assert_eq!(weighed(code_of("api.bitget.com"), 200), 534);
}
