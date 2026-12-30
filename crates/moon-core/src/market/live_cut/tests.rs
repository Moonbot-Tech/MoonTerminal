use std::path::Path;

use super::super::kline_cache::KlineCache;
use super::super::share::{self, Answer, Hints, Save, Stores, Stretch, To};
use super::super::trade_replay::venue_caps::TickValue;
use super::*;

const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "SYNUSDT";
/// 2026-11-15 12:00 UTC.
const NOON: i64 = 1_794_744_000_000;

/// A print every `step_ms`, the ends included.
fn tape((from, to): (i64, i64), step_ms: i64) -> Vec<Tick> {
    (from..=to)
        .step_by(step_ms as usize)
        .map(|at| Tick {
            time_ms: at as f64,
            price: 100.0 + ((at / step_ms) % 7) as f32 * 0.25,
            qty: 1.0 + ((at / step_ms) % 5) as f32,
            side: if (at / step_ms) % 2 == 0 {
                Side::Buy
            } else {
                Side::Sell
            },
        })
        .collect()
}

fn cut(
    span: (i64, i64),
    ring: Option<(Vec<Tick>, (i64, i64))>,
    stored: &[StoredSpan],
    traded: &[(i64, i64)],
) -> LiveCut {
    LiveCut::of(EXCHANGE, MARKET, span, ring, stored, traded)
}

fn spans(cut: &LiveCut) -> Vec<(i64, i64)> {
    (cut.pieces.iter())
        .map(|piece| (piece.from_ms, piece.to_ms))
        .collect()
}

fn stores(folder: &Path) -> Stores {
    Stores {
        trades: TradeCache::open(folder.join("trades.sqlite")).unwrap(),
        klines: KlineCache::open(folder.join("klines.sqlite")),
        prices: None,
    }
}

fn bits(ticks: &[Tick]) -> Vec<(i64, u32, u32, Side)> {
    (ticks.iter())
        .map(|tick| {
            (
                tick.time_ms as i64,
                tick.price.to_bits(),
                tick.qty.to_bits(),
                tick.side,
            )
        })
        .collect()
}

/// Marked further left than the prints reach: cut to them, and the count is of the marked part
/// alone though the run-up came along. Counting the ring whole would promise trades no file has.
#[test]
fn a_stretch_is_cut_to_what_memory_holds() {
    let held = (NOON - MINUTE_MS, NOON + 5 * MINUTE_MS);
    let ring = (tape(held, 1_000), held);
    let within = cut((NOON, NOON + MINUTE_MS), Some(ring.clone()), &[], &[]);
    assert_eq!(spans(&within), [(NOON, NOON + MINUTE_MS)]);
    assert_eq!(within.prints(), 61);
    let beyond = cut((NOON - 9 * MINUTE_MS, NOON), Some(ring), &[], &[]);
    assert_eq!(spans(&beyond), [(held.0, NOON)]);
    let nothing = cut((NOON, NOON + MINUTE_MS), None, &[], &[]);
    assert!(nothing.pieces.is_empty());
}

/// Three minutes without a trade are a quiet market, unless the exchange's candle was traded through
/// there: then the feed was away, and the time is not passed off as recorded. A candle whose only
/// trade stands at the break's own edge is no proof.
#[test]
fn a_break_the_candles_traded_through_is_a_hole() {
    let covered = (NOON, NOON + 10 * MINUTE_MS);
    let broken = (NOON + 4 * MINUTE_MS, NOON + 7 * MINUTE_MS);
    let mut ticks = tape((covered.0, broken.0), 1_000);
    ticks.extend(tape((broken.1, covered.1), 1_000));
    let ring = || Some((ticks.clone(), covered));
    let bar = |open: i64| (open, open + MINUTE_MS - 1);
    assert_eq!(spans(&cut(covered, ring(), &[], &[])), [covered]);
    assert_eq!(
        spans(&cut(covered, ring(), &[], &[bar(broken.0)])),
        [covered]
    );
    let holed = cut(covered, ring(), &[], &[bar(broken.0 + MINUTE_MS)]);
    assert_eq!(
        spans(&holed),
        [(covered.0, broken.0), (broken.1, covered.1)]
    );
    // Without candles only a break no market makes is one.
    let far = (NOON, NOON + QUIET_MS + 2 * MINUTE_MS);
    let mut ticks = tape((far.0, far.0 + MINUTE_MS), 1_000);
    ticks.extend(tape((far.1, far.1), 1_000));
    assert_eq!(cut(far, Some((ticks, far)), &[], &[]).pieces.len(), 2);
}

/// What the store holds already joins with what memory holds, and nothing is counted twice.
#[test]
fn the_store_and_memory_make_one_piece() {
    let (early, late) = (
        (NOON, NOON + 2 * MINUTE_MS),
        (NOON + MINUTE_MS, NOON + 3 * MINUTE_MS),
    );
    let stored = StoredSpan {
        from_ms: early.0,
        to_ms: early.1,
        ticks: tape(early, 1_000),
        source: TileSource::Core,
    };
    let ring = (tape(late, 1_000), late);
    let whole = cut((early.0, late.1), Some(ring), &[stored], &[]);
    assert_eq!(spans(&whole), [(early.0, late.1)]);
    assert_eq!(whole.prints(), 181);
}

/// Nine trades make no file, ten do.
#[test]
fn moonbot_plays_ten_trades_and_no_fewer() {
    let of = |n: i64| {
        let span = (NOON, NOON + (n - 1) * 1_000);
        cut(span, Some((tape(span, 1_000), span)), &[], &[])
    };
    assert_eq!(of(9).playable().count(), 0);
    assert_eq!(of(10).playable().count(), 1);
}

/// The whole way of a cut: out of memory into the store, a file off the store, and the file read
/// back into the store of another terminal holds the same prints and no others.
#[test]
fn a_saved_cut_reads_back_as_the_same_prints() {
    let home = tempfile::tempdir().unwrap();
    let ours = stores(home.path());
    let held = (NOON - 5 * MINUTE_MS, NOON + 5 * MINUTE_MS);
    let marked = (NOON + 500, NOON + 2 * MINUTE_MS + 500);
    let taken = cut(marked, Some((tape(held, 250), held)), &[], &[]);
    let hold = taken.file(&ours.trades).unwrap();
    let stretches: Vec<Stretch> = (taken.playable())
        .map(|piece| Stretch {
            exchange: taken.exchange.clone(),
            market: taken.market.clone(),
            from_ms: piece.from_ms,
            to_ms: piece.to_ms,
        })
        .collect();
    let save = Save {
        name: "",
        stretches: &stretches,
        worth: &|_| TickValue::Unknown,
        btc: &|_| None,
    };
    let path = home.path().join("cut.bin");
    let saved = share::save(&save, To::File(&path), &ours, &|_| true).unwrap();
    drop(hold);
    assert_eq!((saved.written, saved.left_out.len()), (1, 0));

    let away = tempfile::tempdir().unwrap();
    let theirs = stores(away.path());
    let hints = Hints {
        exchanges: &[EXCHANGE.to_string()],
        zone: &|_| 0,
    };
    let look = share::look(&[path], &hints, &theirs, &|_| true).unwrap();
    let found = look.items[0].found.as_ref().unwrap();
    let answers = [Answer {
        item: 0,
        exchange: found.exchange.guess().cloned(),
        clock: found.clock.guess().copied(),
    }];
    let put = share::put(&look, &answers, &hints, &theirs, &|_| true).unwrap();
    drop(put);
    let read = (theirs.trades)
        .read_waiting(EXCHANGE, MARKET, 0, i64::MAX)
        .unwrap();
    let read: Vec<Tick> = read.into_iter().flat_map(|span| span.ticks).collect();
    let expected: Vec<Tick> = (tape(held, 250).into_iter())
        .filter(|tick| (marked.0..=marked.1).contains(&(tick.time_ms as i64)))
        .collect();
    assert_eq!(expected.len(), taken.prints());
    assert_eq!(bits(&read), bits(&expected));
}
