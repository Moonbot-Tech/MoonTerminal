use std::cell::Cell;
use std::path::PathBuf;

use super::super::bin::tests::Raw;
use super::super::tests::{
    Bench, EXCHANGE, HOUR, MARKET, MINUTE, NOON, bits, hints, market, on, stretch,
};
use super::super::{Better, Save, To, look, save};
use super::*;
use crate::fetch::venue_caps::TickValue;
use crate::kline::cache::RING_5M_KIND;

fn known() -> Vec<String> {
    vec![EXCHANGE.to_owned()]
}

/// Look inside files and put in what is in them, answering for each what the test says.
fn put_in(bench: &Bench, paths: &[PathBuf], clock: i32, watch: Watch<'_>) -> Result<Put, PutError> {
    let exchanges = known();
    let hints = hints(&exchanges, &|_| 0);
    let look = look(paths, &hints, &bench.stores, &on).unwrap();
    let answers: Vec<Answer> = (0..look.items.len())
        .map(|item| Answer {
            item,
            exchange: Some(EXCHANGE.into()),
            clock: Some(clock),
        })
        .collect();
    put(&look, &answers, &hints, &bench.stores, watch)
}

/// A file of a stretch, made by the terminal of somebody else.
fn file_of(stretches: &[Stretch], tape: &[Tick]) -> (Bench, PathBuf) {
    let other = Bench::new();
    for stretch in stretches {
        other.tape(stretch, tape);
    }
    let path = saved(&other, stretches);
    (other, path)
}

fn saved(bench: &Bench, stretches: &[Stretch]) -> PathBuf {
    let job = Save {
        name: "Shots",
        stretches,
        worth: &|_| TickValue::Base,
        btc: &|_| Some("BTCUSDT".into()),
    };
    save(&job, To::Folder(bench.path()), &bench.stores, &on)
        .unwrap()
        .path
}

fn within(tape: &[Tick], from_ms: i64, to_ms: i64) -> Vec<Tick> {
    let inside = |tick: &&Tick| (from_ms..=to_ms).contains(&(tick.time_ms as i64));
    tape.iter().filter(inside).copied().collect()
}

/// The seams: what is held stays to the bit, the file fills up to the millisecond beside it, and the
/// joined tape is the market's own, no print twice and none missing.
#[test]
fn a_file_fills_what_is_missing_and_nothing_else() {
    // Every millisecond has its prints here, and some have two.
    let mut tape: Vec<Tick> = (0..4_000)
        .map(|at| Tick {
            time_ms: (NOON + at) as f64,
            ..market(NOON, NOON, 100.0)[0]
        })
        .collect();
    tape.extend(tape.clone().iter().step_by(3));
    tape.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    for (at, tick) in tape.iter_mut().enumerate() {
        tick.qty = (at + 1) as f32;
    }
    let whole = stretch(NOON, NOON + 3_999);
    let (_other, path) = file_of(std::slice::from_ref(&whole), &tape);

    let bench = Bench::new();
    for (from, to) in [(0, 99), (1_000, 1_999), (3_500, 3_500)] {
        bench.tape(&stretch(NOON + from, NOON + to), &tape);
    }
    let before = bench.held(EXCHANGE, MARKET).0;
    let put = put_in(&bench, std::slice::from_ref(&path), 0, &on).unwrap();
    assert_eq!(
        put.placed[0].outcome,
        Outcome::Completed {
            added_ms: 4_000 - 1_101
        }
    );
    assert_eq!(put.stretches(), [whole]);
    let (spans, ticks) = bench.held(EXCHANGE, MARKET);
    assert_eq!(bits(&ticks), bits(&tape));
    assert!(before.iter().all(|span| spans.contains(span)));
    assert!(spans.windows(2).all(|pair| pair[0].1 + 1 == pair[1].0));
    let count = put.placed[0].prints;

    // Again: the same stretch, and not a byte.
    let again = put_in(&bench, &[path], 0, &on).unwrap();
    assert_eq!(again.placed[0].outcome, Outcome::AlreadyThere);
    assert_eq!((again.adds_bytes, again.stretches()), (0, put.stretches()));
    assert_eq!(bench.held(EXCHANGE, MARKET).0, spans);
    let totals = again.totals();
    assert_eq!((totals.already_there, totals.prints), (1, 0));
    assert!(count > 0);
}

/// The worst case: the prints of a chart on a wrong clock would lie hours away, a tape like any.
#[test]
fn a_wrong_clock_is_refused_with_the_right_one() {
    let bench = Bench::new();
    let day = market(NOON - 15 * HOUR, NOON + 15 * HOUR, 100.0);
    bench.candles(EXCHANGE, MARKET, 5, &day);
    let tape = within(&day, NOON, NOON + 15 * MINUTE);
    let path = bench.path().join("Demo_BTC 15-11-2026 14-00.bin");
    std::fs::write(&path, Raw::of(&tape, 120).bytes()).unwrap();
    let paths = [path];
    for clock in [0, 60, -120, 135] {
        let put = put_in(&bench, &paths, clock, &on).unwrap();
        let refused = Outcome::Refused(Why::Differs(Some(Better::Clock(120))));
        assert_eq!(put.placed[0].outcome, refused, "{clock}");
        assert!(put.stretches().is_empty());
        assert!(bench.held(EXCHANGE, MARKET).0.is_empty(), "{clock}");
    }
    assert!(matches!(
        put_in(&bench, &paths, 7, &on).unwrap().placed[0].outcome,
        Outcome::Refused(Why::BadClock)
    ));
    let put = put_in(&bench, &paths, 120, &on).unwrap();
    assert_eq!(
        (&put.placed[0].outcome, put.placed[0].checked),
        (&Outcome::New, true)
    );
    let (_, ticks) = bench.held(EXCHANGE, MARKET);
    // The last print's millisecond is not the file's to claim.
    assert_eq!(bits(&ticks), bits(&tape[..tape.len() - 1]));
}

#[test]
fn what_nobody_can_check_is_said_so() {
    let tape = market(NOON, NOON + MINUTE, 100.0);
    let (_other, path) = file_of(&[stretch(NOON, NOON + MINUTE)], &tape);
    let bench = Bench::new();
    let put = put_in(&bench, &[path], 0, &on).unwrap();
    assert_eq!(
        (&put.placed[0].outcome, put.placed[0].checked),
        (&Outcome::New, false)
    );
}

/// A file of the terminal's own needs no answers, and takes none.
#[test]
fn a_question_is_answered_only_where_it_is_open() {
    let tape = market(NOON, NOON + MINUTE, 100.0);
    let (_other, own) = file_of(&[stretch(NOON, NOON + MINUTE)], &tape);
    let bench = Bench::new();
    let bare = bench.path().join("Demo_BTC 15-11-2026 12-00.bin");
    std::fs::write(&bare, Raw::of(&tape, 0).bytes()).unwrap();
    let exchanges = known();
    let hints = hints(&exchanges, &|_| 0);
    let look = look(&[own, bare], &hints, &bench.stores, &on).unwrap();
    let outcome = |answer: Answer| {
        let weighed = weigh(&look, &[answer], &hints, &bench.stores, &on).unwrap();
        weighed.placed[0].outcome.clone()
    };
    let wrong = Answer {
        item: 0,
        exchange: Some("9:00000000".into()),
        clock: Some(300),
    };
    assert_eq!(outcome(wrong.clone()), Outcome::New);
    let bare = |exchange: Option<&str>, clock| Answer {
        item: 1,
        exchange: exchange.map(str::to_owned),
        clock,
    };
    assert_eq!(
        outcome(bare(None, Some(0))),
        Outcome::Refused(Why::NoExchange)
    );
    assert_eq!(
        outcome(bare(Some(EXCHANGE), None)),
        Outcome::Refused(Why::NoClock)
    );
    let gate = bare(Some("9:00000000"), Some(0));
    assert_eq!(outcome(gate), Outcome::Refused(Why::OtherExchange));
    assert_eq!(
        outcome(Answer { item: 9, ..wrong }),
        Outcome::Refused(Why::File(BadFile::Changed))
    );
}

#[test]
fn a_tape_from_the_future_is_refused() {
    let now = crate::clock::now_unix_ms_i64();
    let tape = market(now - HOUR, now - MINUTE, 100.0);
    let bench = Bench::new();
    let path = bench.path().join("Demo_BTC x.bin");
    std::fs::write(&path, Raw::of(&tape, 0).bytes()).unwrap();
    let put = |clock| {
        put_in(&bench, std::slice::from_ref(&path), clock, &on)
            .unwrap()
            .placed[0]
            .outcome
            .clone()
    };
    assert_eq!(put(-120), Outcome::Refused(Why::Future));
    assert_eq!(put(0), Outcome::New);
}

/// The receiver ends up with the prints and the candles of the sender, and its own stay its own.
#[test]
fn candles_come_along_and_never_over_the_exchanges_own() {
    let sender = Bench::new();
    let day = market(NOON - 30 * HOUR, NOON + HOUR, 100.0);
    let eth = |from_ms, to_ms| Stretch {
        market: "ETHUSDT".into(),
        ..stretch(from_ms, to_ms)
    };
    let stretches = [
        eth(NOON, NOON + 5 * MINUTE),
        eth(NOON + 20 * MINUTE, NOON + 25 * MINUTE),
    ];
    stretches
        .iter()
        .for_each(|stretch| sender.tape(stretch, &day));
    sender.candles(EXCHANGE, "ETHUSDT", 5, &day);
    sender.candles(EXCHANGE, "BTCUSDT", 1, &day);
    let path = saved(&sender, &stretches);

    let bench = Bench::new();
    let own = crate::candles::ChartCandle {
        t_open_ms: (NOON - HOUR) as f64,
        open: 1.0,
        high: 2.0,
        low: 1.0,
        close: 2.0,
        volume: 3.0,
        quote_volume: 4.0,
    };
    bench.rows(EXCHANGE, "ETHUSDT", 5, vec![own]);
    let put = put_in(&bench, &[path], 0, &on).unwrap();
    assert_eq!((put.totals().new, put.stretches()), (2, stretches.to_vec()));
    let rows = |bench: &Bench, market: &str, kind| {
        let klines = bench.stores.klines.as_ref().unwrap();
        let read = || klines.read_range(EXCHANGE, market, kind, NOON - 26 * HOUR, NOON + HOUR);
        crate::share::patient(read).unwrap()
    };
    let got = rows(&bench, "ETHUSDT", 5);
    let mut expected = rows(&sender, "ETHUSDT", 5);
    // Those before the second tape came along, and the one it has whole is made of its prints.
    let there = |row: &crate::candles::ChartCandle| row.t_open_ms <= (NOON + 20 * MINUTE) as f64;
    expected.retain(|row| there(row) && row.t_open_ms as i64 >= NOON - 25 * HOUR - 5 * MINUTE);
    for row in &mut expected {
        if row.t_open_ms == own.t_open_ms {
            *row = own;
        }
    }
    assert_eq!(got, expected);
    let minutes = rows(&bench, "BTCUSDT", 1);
    assert_eq!(minutes.len(), 12);
    assert!(rows(&bench, "ETHUSDT", RING_5M_KIND).is_empty());
}

/// It does not fit: nothing at all is written, and no older tape makes room.
#[test]
fn files_that_do_not_fit_are_refused_whole() {
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    let stretches = [
        stretch(NOON, NOON + 10_000),
        stretch(NOON + MINUTE, NOON + 10 * MINUTE),
    ];
    let (_other, path) = file_of(&stretches, &tape);
    let bench = Bench::with_ceiling(|| Some(3_000));
    let old = Stretch {
        market: "OLDUSDT".into(),
        ..stretch(NOON, NOON + 10_000)
    };
    bench.tape(&old, &tape);
    let refused = put_in(&bench, &[path], 0, &on);
    let Err(PutError::NoRoom {
        adds_bytes,
        room_bytes,
    }) = refused
    else {
        panic!("{refused:?}");
    };
    assert!(adds_bytes > room_bytes && room_bytes > 0);
    assert!(bench.held(EXCHANGE, MARKET).0.is_empty());
    assert_eq!(bench.held(EXCHANGE, "OLDUSDT").0.len(), 1);
}

/// What the scale says is what the store grows by.
#[test]
fn the_weight_is_the_stores_own() {
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    let (_other, path) = file_of(&[stretch(NOON, NOON + 10 * MINUTE)], &tape);
    let bench = Bench::with_ceiling(|| Some(1_000_000));
    bench.tape(&stretch(NOON + MINUTE, NOON + 2 * MINUTE), &tape);
    let before = bench.stores.trades.room().unwrap();
    let put = put_in(&bench, &[path], 0, &on).unwrap();
    assert_eq!(before - bench.stores.trades.room().unwrap(), put.adds_bytes);
    assert!(put.adds_bytes > 0);
}

/// Stopped halfway: the first stretches are whole, the rest are not begun, and the answer is of the
/// first alone.
#[test]
fn a_stop_leaves_whole_stretches() {
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    let part = |at: i64| stretch(NOON + 2 * at * MINUTE, NOON + (2 * at + 1) * MINUTE);
    let stretches = [part(0), part(1), part(2)];
    let (_other, path) = file_of(&stretches, &tape);
    let paths = [path];
    let bench = Bench::new();
    let shown = Cell::new(0);
    let stopped = put_in(&bench, &paths, 0, &|step| {
        assert_eq!((step.done, step.total), (shown.replace(shown.get() + 1), 6));
        step.done < 5
    });
    let stopped = stopped.unwrap();
    assert!(stopped.stopped);
    assert_eq!(stopped.stretches(), stretches[..2]);
    assert_eq!(bench.held(EXCHANGE, MARKET).0.len(), 2);
    let early = put_in(&bench, &paths, 0, &|step| step.done < 2);
    assert!(matches!(early, Err(PutError::Stopped)));
    let whole = put_in(&bench, &paths, 0, &on).unwrap().totals();
    assert_eq!((whole.new, whole.already_there), (1, 2));
}

/// What a name tells and what an archive's day always is needs no answer; a guess does.
#[test]
fn what_is_known_needs_no_answer() {
    let bench = Bench::new();
    let tape = market(NOON, NOON + MINUTE, 100.0);
    let exchanges = known();
    let hints = hints(&exchanges, &|_| 120);
    let outcome = |name: &str, clock| {
        let path = bench.path().join(name);
        std::fs::write(&path, Raw::of(&tape, 0).bytes()).unwrap();
        let look = look(&[path], &hints, &bench.stores, &on).unwrap();
        let answer = Answer {
            clock,
            ..Answer::default()
        };
        let weighed = weigh(&look, &[answer], &hints, &bench.stores, &on).unwrap();
        weighed.placed[0].outcome.clone()
    };
    assert_eq!(
        outcome("Binance_BTC_futures 15-11-2026.bin", None),
        Outcome::New
    );
    let saved = "BinanceF_USDT-BTC_15-11-2026 12-01-00_0.bin";
    assert_eq!(outcome(saved, None), Outcome::Refused(Why::NoClock));
    assert_eq!(outcome(saved, Some(0)), Outcome::New);
}

/// Two files of one time are weighed as they will lie: once.
#[test]
fn what_two_files_share_is_counted_once() {
    let tape = market(NOON, NOON + 4 * MINUTE, 100.0);
    let whole = stretch(NOON, NOON + 4 * MINUTE);
    let half = stretch(NOON, NOON + 2 * MINUTE);
    let (_a, whole) = file_of(&[whole], &tape);
    let (_b, half) = file_of(&[half], &tape);
    let bench = Bench::new();
    let alone = put_in(&Bench::new(), std::slice::from_ref(&whole), 0, &on).unwrap();
    let both = put_in(&bench, &[half.clone(), whole, half], 0, &on).unwrap();
    let totals = both.totals();
    assert_eq!(
        (totals.new, totals.completed, totals.already_there),
        (1, 1, 1)
    );
    assert_eq!(totals.prints, alone.totals().prints);
    assert!(both.adds_bytes < alone.adds_bytes * 5 / 4);
    assert_eq!(both.stretches().len(), 2);
}

/// Until the collection is saved nobody else claims the tapes, and no cleaning takes them.
#[test]
fn the_answer_holds_the_cleaning_off() {
    let tape = market(NOON, NOON + MINUTE, 100.0);
    let (_other, path) = file_of(&[stretch(NOON, NOON + MINUTE)], &tape);
    let bench = Bench::new();
    let put = put_in(&bench, &[path], 0, &on).unwrap();
    let clean = || bench.stores.trades.trim(Default::default()).unwrap();
    assert!(clean().is_err());
    assert_eq!(bench.held(EXCHANGE, MARKET).0.len(), 1);
    drop(put);
    clean().unwrap();
    assert!(bench.held(EXCHANGE, MARKET).0.is_empty());
}

/// Candles that are not the market's own fill no hole of it.
#[test]
fn candles_of_another_price_are_left_out() {
    let sender = Bench::new();
    let day = market(NOON - 30 * HOUR, NOON + HOUR, 100.0);
    let one = [stretch(NOON, NOON + 5 * MINUTE)];
    sender.tape(&one[0], &day);
    sender.candles(
        EXCHANGE,
        MARKET,
        5,
        &market(NOON - 30 * HOUR, NOON + HOUR, 300.0),
    );
    let stretches = [one[0].clone(), stretch(NOON + MINUTE, NOON + 2 * MINUTE)];
    let path = saved(&sender, &stretches);
    let bench = Bench::new();
    let some = within(&day, NOON - 3 * HOUR, NOON - 2 * HOUR - 1);
    bench.candles(EXCHANGE, MARKET, 5, &some);
    let put = put_in(&bench, std::slice::from_ref(&path), 0, &on).unwrap();
    assert!(put.placed.iter().all(|placed| !placed.candles));
    let rows = |bench: &Bench| {
        let klines = bench.stores.klines.as_ref().unwrap();
        let read = || klines.read_range(EXCHANGE, MARKET, 5, NOON - 30 * HOUR, NOON + HOUR);
        crate::share::patient(read).unwrap()
    };
    // The hour it had, and the candle the tape has whole, at the tape's own price.
    let own = rows(&bench);
    assert_eq!((own.len(), own[12].t_open_ms), (13, NOON as f64));
    assert!(own[12].high < 150.0);
    // A terminal that has none has nothing to tell by.
    let bare = Bench::new();
    let put = put_in(&bare, &[path], 0, &on).unwrap();
    assert!(put.placed[0].candles && rows(&bare).len() > 13);
}

/// Between the look and the putting in a file may be another one under the same name.
#[test]
fn only_what_was_looked_at_is_put_in() {
    let tape = market(NOON, NOON + MINUTE, 100.0);
    let bench = Bench::new();
    let path = bench.path().join("Demo_BTC a.bin");
    std::fs::write(&path, Raw::of(&tape, 0).bytes()).unwrap();
    let exchanges = known();
    let hints = hints(&exchanges, &|_| 0);
    let looked = look(std::slice::from_ref(&path), &hints, &bench.stores, &on).unwrap();
    std::fs::write(&path, Raw::of(&tape[..200], 0).bytes()).unwrap();
    let answer = Answer {
        item: 0,
        exchange: Some(EXCHANGE.into()),
        clock: Some(0),
    };
    let put = put(&looked, &[answer], &hints, &bench.stores, &on).unwrap();
    assert_eq!(
        put.placed[0].outcome,
        Outcome::Refused(Why::File(BadFile::Changed))
    );
}

const DAY: i64 = 24 * HOUR;
/// 2026-11-15 00:00 UTC.
const MIDNIGHT: i64 = NOON - 12 * HOUR;

/// The market's five-minute candles in the store, over the two days before [`MIDNIGHT`] and three
/// after it.
fn fives(bench: &Bench) -> Vec<ChartCandle> {
    let klines = bench.stores.klines.as_ref().unwrap();
    let read = || klines.read_range(EXCHANGE, MARKET, 5, MIDNIGHT - 2 * DAY, MIDNIGHT + 3 * DAY);
    crate::share::patient(read).unwrap()
}

/// A day of an archive as Moonbot converts it.
fn archived(bench: &Bench, day: u8, prints: &[Tick]) -> PathBuf {
    let path = (bench.path()).join(format!("Binance_BTC_futures {day}-11-2026.bin"));
    let raw = Raw {
        name: "BTCUSDT",
        market: "",
        ..Raw::of(prints, 0)
    };
    std::fs::write(&path, raw.bytes()).unwrap();
    path
}

/// Issue 1840: whoever has all the prints of a day has its candles, and the day after it lacks none
/// of those a run looks back on. Moonbot closes a day's file with the first print of the next one,
/// whose own file goes without it.
#[test]
fn days_of_an_archive_bring_the_candles_of_their_prints() {
    let quiet = MIDNIGHT + 3 * HOUR..MIDNIGHT + 3 * HOUR + 20 * MINUTE;
    // Nobody trades around the midnight between the files either.
    let night = MIDNIGHT + DAY - 10 * MINUTE..MIDNIGHT + DAY + 12 * MINUTE;
    let two_days: Vec<Tick> = (market(MIDNIGHT, MIDNIGHT + 2 * DAY - 1, 100.0).into_iter())
        .step_by(40)
        .filter(|tick| {
            let at = tick.time_ms as i64;
            !quiet.contains(&at) && !night.contains(&at)
        })
        .collect();
    let next = two_days.partition_point(|tick| (tick.time_ms as i64) < MIDNIGHT + DAY);
    let bench = Bench::new();
    let paths = [
        archived(&bench, 15, &two_days[..=next]),
        archived(&bench, 16, &two_days[next + 1..]),
    ];
    let put = put_in(&bench, &paths, 0, &on).unwrap();
    assert_eq!(put.totals().new, 2);
    assert!(!bench.held(EXCHANGE, MARKET).0.is_empty());
    let rows = fives(&bench);
    let opens: Vec<i64> = rows.iter().map(|row| row.t_open_ms as i64).collect();
    let every: Vec<i64> = (MIDNIGHT..MIDNIGHT + 2 * DAY)
        .step_by(5 * MINUTE as usize)
        .collect();
    assert_eq!(opens, every);
    let mut folded = Vec::new();
    crate::candles::aggregate_trades(&two_days, 5 * MINUTE, &mut folded);
    for whole in &folded {
        let row = rows.iter().find(|row| row.t_open_ms == whole.t_open_ms);
        let row = row.unwrap();
        // The one print Moonbot loses between the files, and the last one of a file.
        let seam = [
            MIDNIGHT + DAY + 10 * MINUTE,
            MIDNIGHT + 2 * DAY - 5 * MINUTE,
        ];
        if seam.contains(&(whole.t_open_ms as i64)) {
            assert!(row.volume < whole.volume && row.volume > whole.volume * 0.5);
        } else {
            assert_eq!(row, whole);
        }
    }
    // Nobody traded: the exchange's own candle of such a time stands at the last price.
    let at = |ms: i64| rows[every.binary_search(&ms).unwrap()];
    let (before, silent) = (at(quiet.start - 5 * MINUTE), at(quiet.start + 5 * MINUTE));
    assert_eq!(
        [silent.open, silent.high, silent.low, silent.close],
        [before.close; 4]
    );
    assert_eq!((silent.volume, silent.quote_volume), (0.0, 0.0));
}

/// A terminal's piece has no candle it begins or ends in, and a candle that is there stays. A piece
/// cut out of a chart brings none: a silence in it may be the bot's own.
#[test]
fn a_piece_brings_only_the_candles_it_has_whole() {
    let day = market(NOON - HOUR, NOON + HOUR, 100.0);
    let piece = stretch(NOON - 2 * MINUTE, NOON + 17 * MINUTE);
    let (_other, path) = file_of(std::slice::from_ref(&piece), &day);
    let bench = Bench::new();
    let held = within(&day, NOON + 5 * MINUTE, NOON + 5 * MINUTE + 1_000);
    bench.candles(EXCHANGE, MARKET, 5, &held);
    let own = fives(&bench);
    let put = put_in(&bench, &[path], 0, &on).unwrap();
    assert_eq!(put.totals().new, 1);
    let rows = fives(&bench);
    let opens: Vec<i64> = rows.iter().map(|row| row.t_open_ms as i64).collect();
    assert_eq!(opens, [NOON, NOON + 5 * MINUTE, NOON + 10 * MINUTE]);
    assert_eq!(rows[1], own[0]);

    let bench = Bench::new();
    let path = bench.path().join("Demo_BTC 15-11-2026 11-58.bin");
    let tape = within(&day, piece.from_ms, piece.to_ms);
    std::fs::write(&path, Raw::of(&tape, 0).bytes()).unwrap();
    assert_eq!(put_in(&bench, &[path], 0, &on).unwrap().totals().new, 1);
    assert!(fives(&bench).is_empty());
}
