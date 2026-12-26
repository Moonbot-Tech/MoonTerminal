use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Side;

use super::*;
use crate::cut::{Bounds, Range, RangeWindow, Shot, Turnover, TurnoverWindow};
use crate::kline::cache::KIND_5M_MS;
use crate::store::tiles::TileSource;
use crate::store::trade::TradeCache;

const SECOND: i64 = 1_000;
const MINUTE: i64 = MINUTE_MS;
const HOUR: i64 = 60 * MINUTE;
/// 2026-11-15 12:00 UTC.
const NOON: i64 = 1_794_744_000_000;

fn print(time_ms: i64, price: f32, qty: f32) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price,
        qty,
        side: Side::Buy,
    }
}

/// A coin a trade a second, at 100.
fn calm(from_ms: i64, to_ms: i64) -> Vec<Tick> {
    ((from_ms..to_ms).step_by(1_000))
        .map(|ms| print(ms, 100.0, 1.0))
        .collect()
}

/// Trades of a price, one every ten milliseconds from a moment on.
fn at(from_ms: i64, prices: &[f32]) -> Vec<Tick> {
    (from_ms..)
        .step_by(10)
        .zip(prices)
        .map(|(ms, price)| print(ms, *price, 1.0))
        .collect()
}

fn ordered(mut prints: Vec<Tick>) -> Vec<Tick> {
    prints.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    prints
}

fn drops(down: Bounds) -> Conditions {
    let shot = Shot {
        down,
        ..Shot::default()
    };
    Conditions {
        shot,
        before_min: 1,
        after_min: 2,
        ..Conditions::default()
    }
}

/// Where the pieces lie, those of one stretch joined.
fn stretches(pieces: &[Piece]) -> Vec<(i64, i64)> {
    let spans = pieces.iter().map(|piece| (piece.from_ms, piece.to_ms));
    Coverage::from_spans(spans).spans().to_vec()
}

fn cut(conditions: &Conditions, prints: &[Tick]) -> (Vec<Piece>, Summary) {
    let mut cutter = Cutter::new(conditions);
    cutter.push(prints).unwrap();
    cutter.end_run();
    (cutter.take_pieces(), cutter.summary())
}

/// The moments a market is kept around, each told by its stretch.
fn moments(conditions: &Conditions, prints: &[Tick]) -> Vec<i64> {
    let near = Conditions {
        before_min: 0,
        after_min: 0,
        ..*conditions
    };
    (stretches(&cut(&near, prints).0).iter())
        .map(|span| span.0)
        .collect()
}

/// A walk with shots in it, prints that share a stamp and hours of silence: three days.
fn walk() -> Vec<Tick> {
    let mut seed = 7u64;
    let mut next = move |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    let (mut ms, mut price) = (NOON, 100.0f64);
    let mut out = Vec::new();
    while ms < NOON + 72 * HOUR {
        ms += match next(4_000) {
            0 => next(5 * HOUR as u64) as i64,
            1..1_200 => 0,
            _ => next(3_000) as i64,
        };
        let step = if next(2_500) == 0 { 0.02 } else { 0.0004 };
        price *= 1.0 + step * (next(2_001) as f64 / 1_000.0 - 1.0);
        price += (100.0 - price) * 0.0005;
        out.push(print(ms, price as f32, (1 + next(500)) as f32 / 7.0));
    }
    out
}

/// Every condition at once, and each of them alone.
fn all_conditions() -> Vec<Conditions> {
    let plain = Conditions::default();
    let both = Shot {
        down: Bounds::at_least(1.0),
        up: Bounds {
            from: Some(1.0),
            to: Some(1.6),
        },
        within_s: 3,
    };
    let range = Range {
        moved: Bounds::at_least(2.5),
        over: RangeWindow::Min15,
    };
    let turnover = Turnover {
        traded: Bounds {
            from: Some(100_000.0),
            to: Some(290_000_000.0),
        },
        over: TurnoverWindow::Day1,
    };
    vec![
        Conditions {
            shot: both,
            ..plain
        },
        Conditions { range, ..plain },
        Conditions {
            turnover,
            before_min: 2,
            after_min: 1,
            ..plain
        },
        Conditions {
            burst: Some(4.0),
            before_min: 1,
            after_min: 1,
            ..plain
        },
        Conditions {
            shot: both,
            range,
            turnover,
            burst: Some(1.2),
            shortest_min: 41,
            ..plain
        },
        plain,
    ]
}

/// The point of one cutter for both: a period cut on its way in, whatever the chunks, and the same
/// period stored whole and cut out of the store give the same stretches with the same prints.
///
/// Mutation: keep any state per chunk, let a price in `f64` into a window, or part prints of one
/// stamp between two pieces.
#[test]
fn a_stream_and_a_stored_period_are_cut_alike() {
    let prints = walk();
    let folder = tempfile::tempdir().unwrap();
    let store =
        TradeCache::open_with_ceiling(folder.path().join("trades.sqlite"), || None).unwrap();
    for piece in cut(&Conditions::default(), &prints).0 {
        let covered = Coverage::one((piece.from_ms, piece.to_ms));
        (store.add(
            "4:00000000",
            "ACE",
            covered,
            piece.prints,
            TileSource::Venue,
        ))
        .unwrap();
    }
    let spans = store
        .read_waiting("4:00000000", "ACE", 0, i64::MAX)
        .unwrap();
    for conditions in all_conditions() {
        let (whole, sum) = cut(&conditions, &prints);
        assert!(!whole.is_empty(), "{conditions:?}");
        let mut stream = Cutter::new(&conditions);
        let mut pieces = Vec::new();
        for chunk in prints.chunks(997) {
            stream.push(chunk).unwrap();
            pieces.extend(stream.take_pieces());
        }
        stream.end_run();
        pieces.extend(stream.take_pieces());
        let mut stored = Cutter::new(&conditions);
        spans
            .iter()
            .for_each(|span| stored.push(&span.ticks).unwrap());
        stored.end_run();
        for (other, other_sum) in [
            (pieces, stream.summary()),
            (stored.take_pieces(), stored.summary()),
        ] {
            assert_eq!(other_sum, sum);
            assert_eq!(other.len(), whole.len());
            for (a, b) in other.iter().zip(&whole) {
                assert_eq!(
                    (a.from_ms, a.to_ms, a.prints.len()),
                    (b.from_ms, b.to_ms, b.prints.len())
                );
            }
        }
        // Every print of a piece's time is in it, and none besides.
        for piece in &whole {
            let inside =
                |tick: &&Tick| (piece.from_ms..=piece.to_ms).contains(&(tick.time_ms as i64));
            assert_eq!(prints.iter().filter(inside).count(), piece.prints.len());
            assert!(piece.to_ms - piece.from_ms < PIECE_MS);
        }
        assert_eq!(
            sum.kept,
            whole
                .iter()
                .map(|piece| piece.prints.len() as u64)
                .sum::<u64>()
        );
    }
}

/// With nothing asked for, all is kept, the silences with it, up to the last print and not further.
#[test]
fn nothing_asked_for_keeps_everything() {
    let prints = [print(NOON, 1.0, 1.0), print(NOON + 5 * HOUR + 7, 1.0, 1.0)];
    let mut cutter = Cutter::new(&Conditions {
        shortest_min: 600,
        ..Conditions::default()
    });
    cutter.begin(NOON - 3, &[]);
    cutter.push(&prints).unwrap();
    cutter.end_run();
    let pieces = cutter.take_pieces();
    assert_eq!(stretches(&pieces), [(NOON - 3, NOON + 5 * HOUR + 7)]);
    assert_eq!((pieces.len(), cutter.summary().stretches), (6, 1));
}

/// 1 to 0.985 is a fall of 1.5 %, though in `f32` it comes out below.
#[test]
fn a_shot_of_just_so_much_is_one() {
    let is_one = |high: f32, low: f32| {
        let prints = [print(NOON, high, 1.0), print(NOON + 2 * SECOND, low, 1.0)];
        moments(&drops(Bounds::at_least(1.5)), &prints) == [NOON + 2 * SECOND]
    };
    assert!((1.0 - f64::from(0.985f32)) * 100.0 < 1.5, "the case is one");
    assert!(is_one(1.0, 0.985) && is_one(0.0002, 0.000197));
    assert!(!is_one(1.0, 0.98502));
}

/// The stretch around a shot: its run-up and its run-out, cut by where the run begins and by its
/// last print; two that overlap are one, and one print more than a run-up apart are two.
#[test]
fn stretches_reach_around_their_moments() {
    let shot = |ms: i64| at(ms, &[97.0]);
    let of = |shots: &[i64]| {
        let mut prints = calm(NOON, NOON + 20 * MINUTE);
        shots.iter().for_each(|ms| prints.extend(shot(*ms)));
        stretches(&cut(&drops(Bounds::at_least(2.0)), &ordered(prints)).0)
    };
    let far = NOON + 10 * MINUTE + 5;
    assert_eq!(of(&[far]), [(far - MINUTE, far + 2 * MINUTE)]);
    let apart = 3 * MINUTE;
    assert_eq!(
        of(&[far, far + apart]),
        [(far - MINUTE, far + apart + 2 * MINUTE)]
    );
    assert_eq!(of(&[far, far + apart + 10]).len(), 2);
    assert_eq!(of(&[NOON + 5]), [(NOON, NOON + 5 + 2 * MINUTE)]);
    let last = NOON + 20 * MINUTE - 100;
    assert_eq!(of(&[last]), [(last - MINUTE, last)]);
}

/// A silence after a moment is a part of its stretch once a later print has told of it; before that
/// nobody knows.
///
/// Mutation: end a stretch at the print before the one that closes it, and how much is kept after a
/// shot hangs on whether anybody traded.
#[test]
fn a_silence_that_was_read_belongs_to_the_stretch() {
    let mut prints = calm(NOON, NOON + 5 * MINUTE);
    let shot = NOON + 5 * MINUTE;
    prints.extend(at(shot, &[97.0]));
    let conditions = drops(Bounds::at_least(2.0));
    let from = shot - MINUTE;
    assert_eq!(stretches(&cut(&conditions, &prints).0), [(from, shot)]);
    prints.extend(at(shot + HOUR, &[97.0]));
    let whole = [(from, shot + 2 * MINUTE)];
    assert_eq!(stretches(&cut(&conditions, &prints).0), whole);
    // However long it is, it is handed over by the hour.
    prints.push(print(shot + 9 * HOUR, 97.0, 1.0));
    let long = Conditions {
        after_min: 200,
        ..conditions
    };
    let (pieces, sum) = cut(&long, &prints);
    assert_eq!(stretches(&pieces), [(from, shot + 200 * MINUTE)]);
    assert!((pieces.iter()).all(|piece| piece.to_ms - piece.from_ms < PIECE_MS));
    assert_eq!((pieces.len(), sum.stretches), (4, 1));
}

/// The upper bound is on the depth reached so far: on its way deeper a shot is a moment, for nobody
/// knows then how deep it goes; on its way back it is none, and what jumped over the band never is.
///
/// Mutation: hold the bound against the trade's own distance, and the way back from 5 % is kept as
/// a shot of 2; or judge a shot by where it ended, and the set knows the future.
#[test]
fn an_upper_bound_is_on_the_depth_reached_so_far() {
    let band = Bounds {
        from: Some(1.5),
        to: Some(3.0),
    };
    let start = NOON + MINUTE + 5;
    let of = |prices: &[f32]| {
        let mut prints = calm(NOON, NOON + MINUTE + 1);
        prints.extend(at(start, prices));
        moments(&drops(band), &prints)
    };
    assert_eq!(of(&[98.0, 95.0, 98.0, 97.5]), [start]);
    assert!(of(&[95.0, 98.0, 97.5]).is_empty());
    assert_eq!(of(&[99.0, 97.5]), [start + 10]);
}

/// Directions are apart, and any of the movements is enough.
#[test]
fn any_movement_is_enough() {
    let start = NOON + 30 * MINUTE + 5;
    let mut prints = calm(NOON, start - 5);
    prints.extend(at(start, &[103.0]));
    assert!(moments(&drops(Bounds::at_least(2.0)), &prints).is_empty());
    let mut conditions = drops(Bounds::at_least(2.0));
    conditions.shot.up = Bounds::at_least(2.0);
    assert_eq!(moments(&conditions, &prints), [start]);
    conditions.shot.up = Bounds::default();
    conditions.range.moved = Bounds::at_least(2.0);
    assert_eq!(moments(&conditions, &prints), [start]);
}

/// A volume condition holds together with the movement, at the same trade.
#[test]
fn volume_has_to_hold_at_the_moment_of_the_movement() {
    let start = NOON + 30 * MINUTE + 5;
    let mut prints = calm(NOON, start - 5);
    prints.extend(at(start, &[97.0]));
    let mut conditions = drops(Bounds::at_least(2.0));
    let mut with = |from, to| {
        conditions.turnover.traded = Bounds { from, to };
        moments(&conditions, &prints).len()
    };
    // 59 whole seconds of 100 and the one of the shot.
    assert_eq!(with(Some(5_997.0), None), 1);
    assert_eq!(with(Some(5_998.0), None), 0);
    assert_eq!(with(None, Some(5_997.0)), 1);
    assert_eq!(with(None, Some(5_996.0)), 0);
}

/// While a window is not full, what is seen of it can only prove that there was enough.
///
/// Mutation: take what is not known for zero, and a run begins with hours of "a quiet market".
#[test]
fn a_window_that_is_not_full_proves_no_upper_bound() {
    let first =
        |conditions: Conditions| moments(&conditions, &calm(NOON, NOON + 2 * HOUR))[0] - NOON;
    let hour = |from, to| Conditions {
        turnover: Turnover {
            traded: Bounds { from, to },
            over: TurnoverWindow::Hour1,
        },
        ..Conditions::default()
    };
    assert_eq!(first(hour(Some(1_000.0), None)), 9 * SECOND);
    assert_eq!(first(hour(None, Some(1e9))), HOUR - SECOND);
    let quiet = Range {
        moved: Bounds {
            from: None,
            to: Some(1.0),
        },
        over: RangeWindow::Min5,
    };
    assert_eq!(
        first(Conditions {
            range: quiet,
            ..Conditions::default()
        }),
        5 * MINUTE
    );
    let steady = Conditions {
        burst: Some(1.0),
        ..Conditions::default()
    };
    assert_eq!(first(steady), HOUR + MINUTE - SECOND);
}

/// Candles before a run fill its windows, as far back as they follow each other; the one the run
/// begins in gives its part before that.
///
/// Mutation: read past a missing candle, or count the shared one whole.
#[test]
fn candles_fill_the_windows_of_a_run() {
    let begin = NOON + MINUTE;
    // Five hundred a second.
    let candle = |back: i64| ChartCandle {
        t_open_ms: (NOON - back * KIND_5M_MS) as f64,
        volume: 1.0,
        quote_volume: 150_000.0,
        ..ChartCandle::default()
    };
    let holds = |before: &[ChartCandle], from: Option<f64>, to: Option<f64>| {
        let mut cutter = Cutter::new(&Conditions {
            turnover: Turnover {
                traded: Bounds { from, to },
                over: TurnoverWindow::Hour1,
            },
            ..Conditions::default()
        });
        cutter.begin(begin, before);
        cutter.push(&[print(begin, 100.0, 1.0)]).unwrap();
        cutter.end_run();
        !cutter.take_pieces().is_empty()
    };
    let hour: Vec<ChartCandle> = (0..=12).rev().map(candle).collect();
    // An hour less the second the run has of its own.
    let there = 3_599.0 * 500.0 + 100.0;
    assert!(holds(&hour, Some(there - 0.01), Some(there + 0.01)));
    let mut broken = hour.clone();
    broken.remove(6);
    assert!(!holds(&broken, None, Some(1e9)));
    assert!(!holds(&broken, Some(there / 2.0), None));
    let mut untold = hour.clone();
    untold[6].quote_volume = 0.0;
    assert!(
        !holds(&untold, None, Some(1e9)),
        "coins without their money"
    );
    untold[6].volume = 0.0;
    assert!(holds(&untold, None, Some(1e9)), "nobody traded");
}

/// A break ends the stretch at its last print, and the prices before it say nothing of those after.
///
/// Mutation: keep the windows over the hole, and the first print after it is a shot of whatever the
/// price did meanwhile.
#[test]
fn a_break_ends_the_run() {
    let mut before = calm(NOON, NOON + 5 * MINUTE);
    let shot = NOON + 5 * MINUTE;
    before.extend(at(shot, &[97.0]));
    let mut cutter = Cutter::new(&drops(Bounds::at_least(2.0)));
    cutter.push(&before).unwrap();
    cutter.end_run();
    cutter.push(&at(shot + 500, &[90.0; 100])).unwrap();
    cutter.end_run();
    assert_eq!(stretches(&cutter.take_pieces()), [(shot - MINUTE, shot)]);
    assert_eq!(cutter.summary().stretches, 1);
}

/// A stretch is as long as it turned out to be, and nothing of a short one is handed over.
#[test]
fn short_stretches_are_dropped_whole() {
    let conditions = |shortest_min| Conditions {
        after_min: 80,
        shortest_min,
        ..drops(Bounds::at_least(2.0))
    };
    let mut prints = calm(NOON, NOON + 3 * HOUR);
    prints.extend(at(NOON + HOUR + 5, &[97.0]));
    let prints = ordered(prints);
    let (long, sum) = cut(&conditions(81), &prints);
    assert_eq!((long.len(), sum.stretches), (2, 1));
    let (none, sum) = cut(&conditions(82), &prints);
    assert_eq!((none.len(), sum.stretches, sum.kept), (0, 0, 0));
}

/// A small step back is held level, a large one is other data; what is no trade is left out.
#[test]
fn stamps_do_not_go_back() {
    let mut cutter = Cutter::new(&Conditions::default());
    let prints = [
        print(NOON, 1.0, 1.0),
        print(NOON - 5, 2.0, 1.0),
        print(NOON + 1, 0.0, 1.0),
        print(NOON + 1, f32::NAN, 1.0),
        print(NOON + 1, 1.0, 0.0),
    ];
    cutter.push(&prints).unwrap();
    let back = cutter.push(&[print(NOON - HOUR, 1.0, 1.0)]);
    assert_eq!(
        back,
        Err(WentBack {
            from_ms: NOON,
            to_ms: NOON - HOUR
        })
    );
    cutter.end_run();
    let pieces = cutter.take_pieces();
    assert_eq!(
        (pieces[0].from_ms, pieces[0].to_ms, pieces[0].prints.len()),
        (NOON, NOON, 2)
    );
    assert_eq!(pieces[0].prints[1].time_ms, NOON as f64);
}

/// Conditions as they are stored: a later build must go on reading them, and one that does not know
/// a condition must not cut without it.
#[test]
fn stored_conditions_are_read_whole_or_not_at_all() {
    let text = r#"{"shot":{"down":{"from":1.5,"to":null},"up":{"from":1.5,"to":3.0},"within_s":2},
        "range":{"moved":{"from":3.0,"to":null},"over":"Min5"},
        "turnover":{"traded":{"from":null,"to":1000000.0},"over":"Day1"},
        "burst":5.0,"before_min":10,"after_min":30,"shortest_min":0}"#;
    let read: Conditions = serde_json::from_str(text).unwrap();
    assert_eq!((read.shot.up.to, read.burst), (Some(3.0), Some(5.0)));
    assert_eq!(read.looks_back_ms(), 24 * HOUR);
    assert!(!read.keeps_all());
    assert_eq!(
        serde_json::from_str::<Conditions>("{}").unwrap(),
        Conditions::default()
    );
    assert!(serde_json::from_str::<Conditions>(r#"{"burst":5.0,"weekdays":[1]}"#).is_err());
    assert!(serde_json::from_str::<Conditions>(r#"{"range":{"moved":{"more":1}}}"#).is_err());
}

/// An exchange that trades contracts: what is kept has the quantities it filed, and the turnover is
/// told in coins.
#[test]
fn contracts_are_kept_as_filed_and_judged_in_coins() {
    use crate::fetch::venue_caps::TickValue;
    use crate::units::to_coins;
    let filed = walk();
    let mut in_coins = filed.clone();
    let worth = TickValue::LinearContracts {
        coins_per_contract: 0.01,
        step: 0.0,
    };
    assert!(to_coins(&mut in_coins, TileSource::Venue, worth));
    // A bound the contracts would reach a hundred times as often.
    let conditions = Conditions {
        turnover: Turnover {
            traded: Bounds::at_least(3_000.0),
            over: TurnoverWindow::Min1,
        },
        before_min: 1,
        after_min: 2,
        ..Conditions::default()
    };
    let mut cutter = Cutter::new(&conditions);
    for (filed, in_coins) in filed.chunks(1_000).zip(in_coins.chunks(1_000)) {
        cutter.push_counted(filed, in_coins).unwrap();
    }
    cutter.end_run();
    let kept = cutter.take_pieces();
    let judged = cut(&conditions, &in_coins).0;
    let as_contracts = cut(&conditions, &filed).0;
    assert!(!judged.is_empty());
    assert_eq!(stretches(&kept), stretches(&judged));
    assert_ne!(stretches(&kept), stretches(&as_contracts));
    let bits = |print: &Tick| {
        (
            print.time_ms as i64,
            print.price.to_bits(),
            print.qty.to_bits(),
        )
    };
    for piece in &kept {
        let inside =
            |print: &&Tick| (piece.from_ms..=piece.to_ms).contains(&(print.time_ms as i64));
        let own: Vec<_> = filed.iter().filter(inside).map(bits).collect();
        assert_eq!(piece.prints.iter().map(bits).collect::<Vec<_>>(), own);
    }
}

/// Coins of other prints are a mistake of the caller's, and no part of either is taken.
#[test]
fn uneven_slices_are_refused_whole() {
    let mut cutter = Cutter::new(&Conditions::default());
    let prints = calm(NOON, NOON + 10 * SECOND);
    let refused = cutter.push_counted(&prints, &prints[..9]);
    assert_eq!(
        refused,
        Err(Refused::Uneven {
            prints: 10,
            in_coins: 9
        })
    );
    assert_eq!(cutter.summary().read, 0);
}
