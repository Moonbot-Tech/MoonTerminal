use moon_market_record::kline::cache::MergeItem;

use super::*;

/// A five-minute boundary the cache's retention still keeps.
fn now_boundary() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    boundary_ms(now.expect("a clock").as_millis() as i64) - CANDLE_MS
}

/// A candle whose close tells which store it came from.
fn candle(t_open_ms: i64, close: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: t_open_ms as f64,
        open: 50.0,
        high: 100.0,
        low: 40.0,
        close,
        volume: 1.0,
        quote_volume: 50.0,
    }
}

/// The exchange's own candle over the minutes, the minutes over the core's ring, and a broken row
/// nowhere.
#[test]
fn a_bucket_is_told_by_the_best_store_that_holds_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let cache = KlineCache::open(dir.path().join("klines.sqlite")).expect("a cache");
    let at = now_boundary();
    let bucket = |back: i64| at - back * CANDLE_MS;
    let item = |market: &str, kind_min, rows| MergeItem {
        exchange: "4:00000000".into(),
        market: market.into(),
        kind_min,
        rows,
    };
    let ring = |back| ChartCandle {
        open: 100.0,
        ..candle(bucket(back), 40.0)
    };
    let broken = ChartCandle {
        low: 0.0,
        ..candle(bucket(1), 77.0)
    };
    cache.merge_batch_blocking(vec![
        item("ACE", RING_5M_KIND, vec![ring(4), ring(3), ring(2)]),
        item(
            "ACE",
            1,
            vec![candle(bucket(3), 61.0), candle(bucket(2), 62.0)],
        ),
        item("ACE", 5, vec![candle(bucket(2), 72.0), broken]),
        item("BTC", 1, vec![candle(bucket(1), 63.0), candle(at, 64.0)]),
    ]);
    let read = |btc| {
        History::read(&cache, "4:00000000", "ACE", btc, (at + 1_000, at + 90_000)).expect("read")
    };
    let told = |rows: &[ChartCandle]| -> Vec<(i64, f32)> {
        (rows.iter())
            .map(|row| ((at - row.t_open_ms as i64) / CANDLE_MS, row.close))
            .collect()
    };
    let history = read(Some("BTC"));
    assert_eq!(told(&history.coin), [(4, 40.0), (3, 61.0), (2, 72.0)]);
    let btc = history.btc.expect("BTC's candles");
    assert_eq!(
        (told(&btc.fives), told(&btc.minutes)),
        (vec![(1, 63.0), (0, 64.0)], vec![(0, 64.0)])
    );
    assert_eq!(read(Some("ACE")).btc, None, "the deal's own market");
}

/// A tape has its whole look-back when the candles that fill the longest window are there before it,
/// whichever store they come from; the candle that closes inside the tape is none of them. BTC is
/// asked for along the tape as well.
///
/// Mutation: count the rows up to the tape's own start, and a look-back one candle short is whole.
#[test]
fn a_look_back_is_whole_with_every_closed_candle_of_the_longest_window() {
    let dir = tempfile::tempdir().expect("a directory");
    let cache = KlineCache::open(dir.path().join("klines.sqlite")).expect("a cache");
    let at = now_boundary() - 400 * CANDLE_MS;
    let rows = |backs: std::ops::RangeInclusive<i64>| {
        backs
            .rev()
            .map(|back| candle(at - back * CANDLE_MS, 50.0))
            .collect()
    };
    let item = |market: &str, kind_min, rows| MergeItem {
        exchange: "4:00000000".into(),
        market: market.into(),
        kind_min,
        rows,
    };
    cache.merge_batch_blocking(vec![
        item("ACE", 5, rows(1..=200)),
        item("ACE", RING_5M_KIND, rows(150..=300)),
        // The one that opens with the boundary closes inside the tape.
        item("ETH", 5, rows(0..=299)),
        item("BTC", 5, rows(-1..=300)),
    ]);
    let tape = |after: i64, candles: i64| {
        let from = at + after * CANDLE_MS + 1_000;
        (from, from + candles * CANDLE_MS)
    };
    let lacking =
        |market, tapes: &[_], along| lacking_candles(&cache, "4:00000000", market, tapes, along);
    let whole = |market, tapes: &[_], along| -> Vec<Option<bool>> {
        let of = lacking(market, tapes, along).into_iter();
        of.map(|holes| holes.map(|holes| holes.is_empty()))
            .collect()
    };
    let ace = whole("ACE", &[tape(0, 5), tape(3, 5)], false);
    assert_eq!(ace, [Some(true), Some(false)]);
    assert_eq!(whole("ETH", &[tape(0, 5)], false), [Some(false)]);
    // Two candles of the tape are told; the one it ends in need not be.
    let btc = whole("BTC", &[tape(0, 1), tape(0, 2), tape(0, 3)], true);
    assert_eq!(btc, [Some(true), Some(true), Some(false)]);
    // What is asked for: the stretches without a candle and nothing else.
    let of = |from: i64, to: i64| (at + from * CANDLE_MS, at + to * CANDLE_MS);
    let look_back = -(FULL_HISTORY as i64);
    let found = |market, of_tape, along| lacking(market, &[of_tape], along)[0].clone();
    assert_eq!(
        found("XRP", tape(0, 5), false),
        Some(vec![of(look_back, 0)])
    );
    assert_eq!(found("ACE", tape(3, 5), false), Some(vec![of(0, 3)]));
    assert_eq!(found("BTC", tape(0, 3), true), Some(vec![of(2, 3)]));
}
