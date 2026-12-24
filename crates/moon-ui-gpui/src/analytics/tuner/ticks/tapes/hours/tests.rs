use super::super::state::{Column, Counted, Listed, Seen, tests};
use super::{
    Axis, Bucket, COLUMN_W, GAP_W, HOUR_MS, Sum, buckets, ceiling, period_of, step_ms, whole,
};

const DAY_MS: i64 = 24 * HOUR_MS;

/// Another period with the same tapes in it leaves the figures as they are, so the strip has to
/// follow it by itself; figures of other tapes stay over the period they were counted in.
///
/// Mutation: draw over the period of the count, and a week turned into a month stays a week, with
/// nothing on the page to count it over.
#[test]
fn the_strip_follows_the_period_while_the_tapes_are_the_same() {
    let mut state = tests::page();
    let over = |state: &mut super::TapesState, period: (i64, i64)| {
        let listed = Listed::clone(state.data().unwrap());
        (state.listed).apply(Ok(listed.over((Some(period.0), period.1))));
        state.touch();
    };
    over(&mut state, (0, 400_000));
    let counted = Counted {
        settings: 0,
        asked: state.shown().sig,
        period: (0, 400_000),
        seen: Seen::default(),
        now: Column::default(),
        v1: None,
        remarks: Vec::new(),
    };
    over(&mut state, (-DAY_MS, 400_000));
    assert_eq!(period_of(&state, &counted), (-DAY_MS, 400_000));
    // Candles that came to a counted tape make the figures old, and the strip pale with the card.
    let settings = state.settings(&[]);
    state.counted = Some(Counted {
        settings,
        ..counted.clone()
    });
    tests::answer(&mut state, 0, 0, &Vec::new(), tests::made(1.0));
    assert!(!state.is_pale(&[]));
    state.outdate(|_| true);
    assert!(state.is_pale(&[]));
    state.set_filter(|filter| filter.coin = "eth".into());
    assert_eq!(period_of(&state, &counted), (0, 400_000));
}

fn month(width: f32) -> Axis {
    // The first of November 2025, UTC.
    let from = 1_761_955_200_000;
    Axis {
        period: (from, from + 30 * DAY_MS),
        width,
    }
}

fn bucket(now: f64, v1: f64) -> Bucket {
    let sum = |made| Sum { trades: 1, made };
    Bucket {
        span: (0, 1),
        sides: [sum(now), sum(v1)],
    }
}

/// The period is cut as finely as two columns can still be read: a day by the hour, a month by
/// several hours, a year by the week.
///
/// Mutation: count the room of one column instead of two, and the pairs run into one another.
#[test]
fn a_period_is_cut_as_finely_as_a_pair_is_readable() {
    let over = |days: i64, width: f32| {
        let axis = Axis {
            period: (0, days * DAY_MS),
            width,
        };
        step_ms(axis) / HOUR_MS
    };
    assert_eq!(over(1, 455.0), 1);
    assert_eq!(over(7, 455.0), 3);
    assert_eq!(over(30, 855.0), 6);
    assert_eq!(over(30, 455.0), 12);
    assert_eq!(over(365, 455.0), 168);
    for (days, width) in [(1, 60.0), (30, 90.0), (30, 1500.0), (4000, 300.0)] {
        let axis = Axis {
            period: (0, days * DAY_MS),
            width,
        };
        assert!(axis.x(step_ms(axis)) >= 2.0 * COLUMN_W + GAP_W);
    }
}

/// Every trade is in one bucket, the one it closed in, whatever the width: the columns come to what
/// the trades come to.
///
/// Mutation: drop the trades of the last moment, or of a tape that runs over an end of the period, and
/// the strip and the card tell different sums.
#[test]
fn the_buckets_hold_every_trade_once() {
    let (from, to) = month(1.0).period;
    let mut now: Vec<(i64, f64)> = (0..997)
        .map(|n| (from + n * 2_600_000, (n % 13) as f64 - 5.5))
        .collect();
    // Two tapes reach over the ends of the period, and one trade closes at its very end.
    now.extend([(from - HOUR_MS, 40.0), (to, 3.0), (to + HOUR_MS, -70.0)]);
    let v1 = [(from + DAY_MS, 1.25)];
    let sides: [&[(i64, f64)]; 2] = [&now, &v1];
    for width in [30.0, 455.0, 855.0, 1500.0] {
        let axis = Axis {
            period: whole((from, to), sides),
            width,
        };
        let cut = buckets(axis, sides);
        assert_eq!(cut[0].span.0, from - HOUR_MS);
        assert_eq!(cut[cut.len() - 1].span.1, to + HOUR_MS);
        for (at, bucket) in cut.iter().enumerate() {
            assert!(at == 0 || cut[at - 1].span.1 == bucket.span.0);
            assert!(cut.len() == 1 || axis.x(bucket.span.1) - axis.x(bucket.span.0) >= 5.9);
        }
        for (side, closes) in sides.into_iter().enumerate() {
            let trades: usize = cut.iter().map(|bucket| bucket.sides[side].trades).sum();
            let made: f64 = cut.iter().map(|bucket| bucket.sides[side].made).sum();
            let all: f64 = closes.iter().map(|&(_, made)| made).sum();
            assert_eq!(trades, closes.len());
            assert!((made - all).abs() < 1e-6, "{made} against {all}");
        }
    }
}

/// One huge trade, which both variants made, is cut rather than leave the rest flat; figures of one
/// order are not.
///
/// Mutation: take the tallest column as it is, and the others are a pixel high.
#[test]
fn a_huge_bucket_leaves_the_rest_readable() {
    let even = [bucket(5.0, -4.0), bucket(12.0, 3.0), bucket(-6.0, 1.0)];
    assert_eq!(ceiling(&even), 12.0);
    let huge = [bucket(5.0, -4.0), bucket(300.0, 310.0), bucket(-6.0, 1.0)];
    assert_eq!(ceiling(&huge), 9.0);
    // A few of many may stand out, half of them may not.
    let mut many = vec![bucket(2.0, 2.0); 28];
    many.extend([bucket(90.0, 0.0), bucket(0.0, -80.0)]);
    assert_eq!(ceiling(&many), 3.0);
    let split = [bucket(90.0, 0.0), bucket(80.0, 0.0), bucket(2.0, 0.0)];
    assert_eq!(ceiling(&split), 90.0);
    assert_eq!(ceiling(&[]), 0.0);
}
