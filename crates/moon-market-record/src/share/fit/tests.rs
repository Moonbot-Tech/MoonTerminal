use super::super::tests::{Bench, EXCHANGE, HOUR, MARKET, MINUTE, NOON, market};
use super::*;

const SPAN: (i64, i64) = (NOON, NOON + 12 * MINUTE);

/// A file's prices on a clock `minutes` east of UTC.
fn file(level: f64, minutes: i64) -> Prices {
    let mut ticks = market(SPAN.0, SPAN.1, level);
    let shift = minutes * MINUTE;
    ticks
        .iter_mut()
        .for_each(|tick| tick.time_ms += shift as f64);
    Prices::of(&ticks, &Coverage::one((SPAN.0 + shift, SPAN.1 + shift)))
}

/// Stores with a day of candles around the span.
fn known(kinds: &[u32], level: f64) -> Known {
    let bench = Bench::new();
    let day = market(NOON - 15 * HOUR, NOON + 15 * HOUR, level);
    for &kind in kinds {
        bench.candles(EXCHANGE, MARKET, kind, &day);
    }
    Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap()
}

fn judge(file: &Prices, known: &Known, minutes: i32) -> Check {
    check(file, known, minutes, [])
}

#[test]
fn a_wrong_clock_is_seen_and_the_right_one_offered() {
    for kinds in [&[1][..], &[5], &[1, 5]] {
        let known = known(kinds, 100.0);
        assert_eq!(
            judge(&file(100.0, 0), &known, 0),
            Check::Agrees,
            "{kinds:?}"
        );
        for minutes in [60, 120, -300, 330, 840] {
            let file = file(100.0, i64::from(minutes));
            assert_eq!(
                judge(&file, &known, minutes),
                Check::Agrees,
                "{kinds:?} {minutes}"
            );
            let better = Check::Differs(Some(Better::Clock(minutes)));
            assert_eq!(judge(&file, &known, 0), better, "{kinds:?} {minutes}");
            assert_eq!(guess(&file, [("a", &known)]), Some(("a", minutes)));
        }
    }
}

/// An hour in which nothing moves by the tolerance: every clock is inside, and one is right.
#[test]
fn a_flat_market_still_tells_the_clock() {
    let flat = |ticks: &mut Vec<Tick>| {
        for tick in ticks {
            tick.price = (100.0 + (f64::from(tick.price) - 100.0) * 0.03) as f32;
        }
    };
    let bench = Bench::new();
    let mut day = market(NOON - 15 * HOUR, NOON + 15 * HOUR, 100.0);
    flat(&mut day);
    bench.candles(EXCHANGE, MARKET, 1, &day);
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    let mut ticks = market(SPAN.0, SPAN.1, 100.0);
    flat(&mut ticks);
    ticks
        .iter_mut()
        .for_each(|tick| tick.time_ms += HOUR as f64);
    let file = Prices::of(&ticks, &Coverage::one((SPAN.0 + HOUR, SPAN.1 + HOUR)));
    assert!(known.hold(&file, 0).fits());
    // Which clock it is several may tell; that it is not this one is told.
    assert!(matches!(judge(&file, &known, 0), Check::Differs(_)));
    assert_eq!(judge(&file, &known, 60), Check::Agrees);
}

#[test]
fn stored_prints_are_enough() {
    let bench = Bench::new();
    let own = super::super::tests::stretch(NOON - 3 * MINUTE, NOON + 6 * MINUTE);
    bench.tape(&own, &market(own.from_ms, own.to_ms, 100.0));
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    assert_eq!(judge(&file(100.0, 0), &known, 0), Check::Agrees);
    assert_eq!(judge(&file(103.0, 0), &known, 0), Check::Differs(None));
    assert_eq!(judge(&file(100.0, 120), &known, 120), Check::Agrees);
}

/// The core's ring alone: its rows are of other five minutes than they say, by up to five.
#[test]
fn the_cores_ring_is_held_against_loosely() {
    let bench = Bench::new();
    let mut day = market(NOON - 15 * HOUR, NOON + 15 * HOUR, 100.0);
    day.iter_mut()
        .for_each(|tick| tick.time_ms -= (3 * MINUTE) as f64);
    bench.candles(EXCHANGE, MARKET, RING_5M_KIND, &day);
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    // Not against it, and that is all it can say.
    assert_eq!(judge(&file(100.0, 0), &known, 0), Check::NotChecked);
    assert!(matches!(
        judge(&file(104.0, 0), &known, 0),
        Check::Differs(_)
    ));
}

/// The first candle after a start holds half of its prints: alone it refuses nobody.
#[test]
fn one_candle_cut_short_is_no_proof() {
    let bench = Bench::new();
    let late = market(NOON + 4 * MINUTE + 30_000, NOON + 10 * MINUTE - 1, 100.0);
    bench.candles(EXCHANGE, MARKET, 5, &late);
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    let mut held = file(100.0, 0);
    held.ranges[1].get_mut(&NOON).unwrap().high *= 1.01;
    assert_eq!(judge(&held, &known, 0), Check::NotChecked);
    assert_eq!(judge(&file(105.0, 0), &known, 0), Check::Differs(None));
}

/// The only prices known are the very ones, two hours from where the file is said to be.
#[test]
fn a_match_at_another_time_is_a_wrong_clock() {
    let bench = Bench::new();
    let own = super::super::tests::stretch(SPAN.0, SPAN.1);
    bench.tape(&own, &market(SPAN.0, SPAN.1, 100.0));
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    let better = Check::Differs(Some(Better::Clock(120)));
    assert_eq!(judge(&file(100.0, 120), &known, 0), better);
    assert_eq!(judge(&file(100.0, 120), &known, 120), Check::Agrees);
}

/// A price that stands still is the same at any time, and tells nothing.
#[test]
fn a_still_price_accuses_no_clock() {
    let bench = Bench::new();
    let still = |from: i64, to: i64| {
        let mut ticks = market(from, to, 1.0);
        ticks.iter_mut().for_each(|tick| tick.price = 1.0);
        ticks
    };
    let own = super::super::tests::stretch(SPAN.0, SPAN.1);
    bench.tape(&own, &still(SPAN.0, SPAN.1));
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    let (from, to) = (SPAN.0 + 2 * HOUR, SPAN.1 + 2 * HOUR);
    let file = Prices::of(&still(from, to), &Coverage::one((from, to)));
    assert_eq!(judge(&file, &known, 0), Check::NotChecked);
}

/// What came out of a file, right or wrong, vouches for no other.
#[test]
fn prints_out_of_files_are_no_witness() {
    let bench = Bench::new();
    let own = super::super::tests::stretch(SPAN.0, SPAN.1);
    let tape = market(SPAN.0, SPAN.1, 100.0);
    bench.tape_from(&own, &tape, TileSource::File);
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    assert_eq!(judge(&file(100.0, 0), &known, 0), Check::NotChecked);
}

#[test]
fn nothing_known_is_said_so() {
    let bench = Bench::new();
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    assert_eq!(judge(&file(100.0, 0), &known, 0), Check::NotChecked);
}

/// A coin costs nearly the same everywhere, and its minutes are nowhere the same.
#[test]
fn another_exchange_of_the_coin_is_told_apart() {
    let (futures, spot) = (known(&[1], 100.0), known(&[1], 100.08));
    let others = || [("spot".to_string(), spot.clone())];
    assert!(spot.hold(&file(100.0, 0), 0).fits());
    assert_eq!(check(&file(100.0, 0), &futures, 0, others()), Check::Agrees);
    let said_futures = check(&file(100.08, 0), &futures, 0, others());
    assert_eq!(
        said_futures,
        Check::Differs(Some(Better::Exchange("spot".into())))
    );
    let both = [("futures", &futures), ("spot", &spot)];
    assert_eq!(guess(&file(100.08, 60), both), Some(("spot", 60)));
}

/// The terminal's own candles miss a print now and then; the file is not to blame.
#[test]
fn candles_of_less_than_all_prints_do_not_refuse_a_tape() {
    let bench = Bench::new();
    let mut day = market(NOON - 2 * HOUR, NOON + 2 * HOUR, 100.0);
    let mut at = 0;
    day.retain(|_| {
        at += 1;
        at % 3 != 0
    });
    bench.candles(EXCHANGE, MARKET, 1, &day);
    let known = Known::read(&bench.stores, EXCHANGE, MARKET, SPAN, 0).unwrap();
    assert_eq!(judge(&file(100.0, 0), &known, 0), Check::Agrees);
}

mod real;
