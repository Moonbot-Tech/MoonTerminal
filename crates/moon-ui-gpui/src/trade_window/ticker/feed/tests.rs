use super::*;

const HOUR: i64 = 60 * MINUTE_MS;

/// Flat candles of a timeframe from one instant to another.
fn rows(tf_ms: i64, from: i64, to: i64) -> Vec<ChartCandle> {
    let mut at = from;
    let mut out = Vec::new();
    while at < to {
        out.push(ChartCandle {
            t_open_ms: at as f64,
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 1.0,
            quote_volume: 1.0,
        });
        at += tf_ms;
    }
    out
}

/// Five-minute candles of ten days, minutes of the last one.
fn period() -> PeriodCandles {
    let day = 24 * HOUR;
    PeriodCandles {
        kinds: vec![
            (KIND_5M_MS, rows(KIND_5M_MS, 0, 10 * day)),
            (MINUTE_MS, rows(MINUTE_MS, 9 * day, 10 * day)),
        ],
        ..PeriodCandles::default()
    }
}

/// The minutes of a tape, at a price of their own.
fn tape(from: i64, to: i64, price: f32) -> Vec<ChartCandle> {
    let mut rows = rows(MINUTE_MS, from, to);
    for row in &mut rows {
        (row.open, row.high, row.low, row.close) = (price, price, price, price);
    }
    rows
}

/// An hour is drawn by minutes where they are held and by five-minute candles where they are not,
/// a month never by either.
#[test]
fn the_timeframe_follows_the_span_and_what_is_held() {
    let candles = period();
    let day = 24 * HOUR;
    assert_eq!(candles.tf_for((9 * day, 9 * day + HOUR)), MINUTE_MS);
    assert_eq!(candles.tf_for((3 * day, 3 * day + HOUR)), KIND_5M_MS);
    assert_eq!(candles.tf_for((0, 30 * day)), 4 * HOUR);
}

/// A tape is drawn by its prints while it takes its share of the plot, wherever the plot is moved
/// to; a narrow one stands beside it as candles, and hours of prints at once are never read.
///
/// Mutation: judge the tape by the part of it that is on screen, and it changes its look at the edge
/// of the plot.
#[test]
fn prints_are_drawn_where_a_tape_is_wide_enough() {
    let candles = period();
    let hour = (10 * HOUR, 11 * HOUR);
    let short = (13 * HOUR, 13 * HOUR + 10 * MINUTE_MS);
    let held = Coverage::from_spans([hour, short]);
    let prints = |shown| Want::of(shown, &held, &candles).prints;
    let share = PRINTS_SPAN_MS;
    assert_eq!(
        prints((9 * HOUR, 12 * HOUR)),
        held,
        "around what is on screen too"
    );
    assert_eq!(prints((5 * HOUR, 5 * HOUR + share)), Coverage::one(hour));
    assert_eq!(
        prints((11 * HOUR - 1, 11 * HOUR + share - 1)),
        Coverage::one(hour)
    );
    let day = prints((0, share + HOUR));
    assert!(day.is_empty(), "a day is told by its candles");
    let long = Coverage::one((0, 40 * HOUR));
    let prints = |to| Want::of((HOUR, to), &long, &candles).prints;
    assert_eq!(
        prints(HOUR + PRINTS_MOST_MS - 1).width_ms(),
        2 * PRINTS_MOST_MS - 1 - 30 * MINUTE_MS
    );
    assert!(prints(2 * HOUR + PRINTS_MOST_MS).is_empty());
}

/// What is on the chart serves while the prints on screen, the timeframe and the fineness are those
/// that are wanted.
#[test]
fn a_read_serves_until_the_view_leaves_it() {
    let held = Coverage::from_spans([(HOUR, 2 * HOUR), (6 * HOUR, 7 * HOUR)]);
    let want = |prints: Coverage| Want {
        tf_ms: MINUTE_MS,
        wide: (0, 4 * HOUR),
        prints,
    };
    let read = held.clip(&Coverage::one((0, 4 * HOUR)));
    let fed = |thinned| Fed {
        of: want(read.clone()),
        thinned,
    };
    let all = want(held.clone());
    assert!(fed(false).suits(&all, (HOUR, 3 * HOUR)));
    assert!(
        fed(false).suits(&all, (3 * HOUR, 5 * HOUR)),
        "nothing is held there"
    );
    assert!(!fed(false).suits(&all, (5 * HOUR, 7 * HOUR)));
    assert!(fed(false).suits(&all, (HOUR, HOUR + MINUTE_MS)));
    assert!(!fed(true).suits(&all, (HOUR, HOUR + MINUTE_MS)));
    let coarser = Want {
        tf_ms: KIND_5M_MS,
        ..all
    };
    assert!(!fed(false).suits(&coarser, (HOUR, 3 * HOUR)));
    assert!(!fed(false).suits(&want(Coverage::none()), (HOUR, 3 * HOUR)));
}

/// Ten minutes that begin and end inside candles are drawn by minutes all the same: a five-minute
/// candle covers no more of them than lies in them.
#[test]
fn a_short_look_keeps_its_minutes() {
    let day = 24 * HOUR;
    let from = 9 * day + 2 * MINUTE_MS;
    assert_eq!(period().tf_for((from, from + 11 * MINUTE_MS)), MINUTE_MS);
}

/// Where neither minutes nor five-minute candles are kept any more, an hour candle is drawn if it
/// fits what is on screen; a day's never fills a screen of an hour.
#[test]
fn old_times_fall_back_to_coarser_candles() {
    let day = 24 * HOUR;
    let candles = PeriodCandles {
        kinds: vec![
            (HOUR, rows(HOUR, 0, 2 * day)),
            (day, rows(day, 0, 10 * day)),
        ],
        ..PeriodCandles::default()
    };
    assert_eq!(candles.tf_for((day, day + 6 * HOUR)), HOUR);
    assert_eq!(candles.tf_for((5 * day, 5 * day + HOUR)), MINUTE_MS);
}

/// Every candle with a part outside the prints stays, up to the very print; one under them whole goes.
///
/// Mutation: drop the candles beside the prints too, and an empty strip as wide stands there.
#[test]
fn candles_stand_up_to_the_prints() {
    let prints = Coverage::from_spans([(12 * MINUTE_MS, 28 * MINUTE_MS), (HOUR, 2 * HOUR - 1)]);
    let clear = clear_of(rows(KIND_5M_MS, 0, 3 * HOUR), KIND_5M_MS, &prints);
    let opens: Vec<i64> = (clear.iter())
        .map(|row| row.t_open_ms as i64 / MINUTE_MS)
        .collect();
    assert_eq!(opens[..5], [0, 5, 10, 25, 30]);
    assert_eq!(opens[9..11], [55, 120]);
}

/// A tape the exchange has no candle of is on the chart at every timeframe, also in an hour and a
/// day whose five-minute candles ended before it. Where the exchange has a candle, that one stands.
///
/// Mutation: merge every part straight into the timeframe asked for, and the candles before the tape
/// tell the whole hour without it.
#[test]
fn a_tape_is_told_at_every_timeframe() {
    let mut candles = PeriodCandles {
        kinds: vec![
            (KIND_5M_MS, rows(KIND_5M_MS, 0, 100 * MINUTE_MS)),
            (24 * HOUR, rows(24 * HOUR, 48 * HOUR, 72 * HOUR)),
        ],
        ..PeriodCandles::default()
    };
    let tapes = Coverage::from_spans([
        (95 * MINUTE_MS, 110 * MINUTE_MS - 1),
        (50 * HOUR, 51 * HOUR - 1),
    ]);
    let mut minutes = tape(95 * MINUTE_MS, 110 * MINUTE_MS, 7.0);
    minutes.extend(tape(50 * HOUR, 51 * HOUR, 9.0));
    candles.take_folded(minutes, &tapes, &tapes);
    let high = |tf_ms: i64, at: i64| {
        let rows = candles.at(tf_ms);
        let on = |row: &&ChartCandle| (row.t_open_ms as i64..).contains(&at);
        rows.iter().rfind(on).map(|row| row.high)
    };
    let inside = 105 * MINUTE_MS;
    for tf_min in CANDLE_TF_CHOICES_MIN {
        let tf_ms = i64::from(tf_min) * MINUTE_MS;
        assert_eq!(high(tf_ms, inside), Some(7.0), "{tf_min} min");
    }
    assert_eq!(
        high(KIND_5M_MS, 95 * MINUTE_MS),
        Some(1.0),
        "the exchange's own"
    );
    assert_eq!(high(24 * HOUR, 50 * HOUR), Some(1.0), "a day of its own");
    assert_eq!(high(4 * HOUR, 50 * HOUR), Some(9.0));
}

/// Nothing folded of the prints that are drawn stands beside them, and what is folded once is not
/// asked for again; the minutes of prints that went go with them.
#[test]
fn folded_minutes_follow_their_prints() {
    let (one, two) = ((0, HOUR - 1), (2 * HOUR, 3 * HOUR - 1));
    let held = Coverage::from_spans([one, two]);
    let mut candles = PeriodCandles::default();
    assert_eq!(candles.unfolded(&held), held);
    candles.take_folded(tape(2 * HOUR, 3 * HOUR, 9.0), &Coverage::one(two), &held);
    candles.take_folded(tape(0, HOUR, 7.0), &Coverage::one(one), &held);
    assert!(candles.unfolded(&held).is_empty());
    let opens = |of: &PeriodCandles, prints: &Coverage| -> Vec<i64> {
        let rows = of.beside(30 * MINUTE_MS, prints);
        rows.iter()
            .map(|row| row.t_open_ms as i64 / MINUTE_MS)
            .collect()
    };
    assert_eq!(opens(&candles, &Coverage::none()), [0, 30, 120, 150]);
    assert_eq!(opens(&candles, &Coverage::one(one)), [120, 150]);
    let mut read = PeriodCandles::default();
    read.keep_folded(&candles, &Coverage::one(two));
    assert_eq!(opens(&read, &Coverage::none()), [120, 150]);
    assert_eq!(read.unfolded(&held), Coverage::one(one));
    // Gone while it was being folded.
    let of = Coverage::one(one);
    read.take_folded(tape(0, HOUR, 7.0), &of, &Coverage::one(two));
    assert_eq!(opens(&read, &Coverage::none()), [120, 150]);
}

/// Five minutes the core's ring has are its own, though a tape has a part of them.
#[test]
fn a_part_of_a_candle_does_not_stand_for_the_ring() {
    let mut candles = PeriodCandles {
        ring: rows(KIND_5M_MS, 0, KIND_5M_MS),
        ..PeriodCandles::default()
    };
    let of = (4 * MINUTE_MS, 7 * MINUTE_MS - 1);
    let of = Coverage::one(of);
    candles.take_folded(tape(4 * MINUTE_MS, 7 * MINUTE_MS, 7.0), &of, &of);
    let closes: Vec<f32> = candles.at(KIND_5M_MS).iter().map(|row| row.close).collect();
    assert_eq!(closes, [1.0, 7.0]);
    assert_eq!(candles.at(MINUTE_MS).len(), 3);
}

/// A long tape is folded by pieces that miss nothing, and a minute cut between two of them is one
/// candle; quantities nobody told the worth of are no volume.
#[test]
fn pieces_fold_into_whole_minutes() {
    let of = Coverage::from_spans([(30_000, HOUR + 90_000), (3 * HOUR, 3 * HOUR)]);
    let pieces: Vec<Span> = pieces(&of).collect();
    assert_eq!(Coverage::from_spans(pieces.iter().copied()), of);
    assert_eq!(pieces.len(), 3);
    let tick = |time_ms: i64, price: f32| Tick {
        time_ms: time_ms as f64,
        price,
        qty: 2.0,
        side: moon_core::feed::Side::Buy,
    };
    // The second piece begins half a minute into a minute.
    let cut = pieces[1].0;
    let mut rows = fold(&[tick(cut - 1_000, 5.0)], true);
    rows.extend(fold(&[tick(cut, 6.0)], true));
    let mut candles = PeriodCandles::default();
    candles.take_folded(rows, &of, &of);
    let minutes = candles.at(MINUTE_MS);
    assert_eq!(minutes.len(), 1);
    assert_eq!((minutes[0].open, minutes[0].close), (5.0, 6.0));
    assert_eq!(minutes[0].volume, 4.0);
    assert_eq!(fold(&[tick(cut, 6.0)], false)[0].volume, 0.0);
}
