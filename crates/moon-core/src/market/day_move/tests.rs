use super::*;

const NOW: i64 = 1_700_000_000_000;

/// A day of bars half a percent tall whose middles go through `path`, evenly spread.
fn day(path: &[f64]) -> Vec<(i64, f64, f64)> {
    bars(path, DAY_BARS as i64)
}

/// The same over the last `count` bars.
fn bars(path: &[f64], count: i64) -> Vec<(i64, f64, f64)> {
    let legs = (path.len() - 1) as f64;
    (0..count)
        .map(|i| {
            let along = i as f64 / (count - 1) as f64 * legs;
            let leg = (along as usize).min(path.len() - 2);
            let middle = path[leg] + (path[leg + 1] - path[leg]) * (along - leg as f64);
            // The newest one closed a minute ago.
            let closed = NOW - 60_000 - (count - 1 - i) * BAR_MS;
            (closed, middle * 0.9975, middle * 1.0025)
        })
        .collect()
}

fn moved(bars: &[(i64, f64, f64)], price: f64) -> Option<DayMove> {
    let mut scan = DayScan::new(NOW);
    for &(closed, low, high) in bars {
        scan.bar(closed, low, high);
    }
    scan.finish(price)
}

/// The same tape can rise over an hour and fall over a day. A range cannot tell the two apart.
#[test]
fn signed_windows_use_the_screener_price_and_the_full_requested_history() {
    use crate::config::LabelWindow::{H1, H3, H24};
    let changes = |window, bars: &[(i64, f64, f64)]| {
        let (mut scan, limit) = DayScan::for_window(NOW, window).unwrap();
        for &(closed, low, high) in bars.iter().skip(bars.len().saturating_sub(limit)) {
            scan.bar(closed, low, high);
        }
        scan.finish(99.).map(|value| value.change_pct)
    };
    let bars = day(&[120., 111., 88., 99.]);
    let screener = moved(&bars, 99.).unwrap();
    assert!(screener.change_pct < 0.);
    assert_eq!(
        changes(H24, &bars).unwrap().to_bits(),
        screener.change_pct.to_bits()
    );
    let hour = changes(H1, &bars).unwrap();
    let three = changes(H3, &bars).unwrap();
    assert!(three > hour && hour > 0.);
    assert_eq!(changes(H1, &bars[bars.len() - 11..]), None);
    assert_eq!(changes(H3, &bars[bars.len() - 35..]), None);
    assert_eq!(changes(H24, &bars[bars.len() - 240..]), None);

    let negative = day(&[112., 100.]);
    assert!(changes(H3, &negative).unwrap() < 0.);
    assert_eq!(
        changes(H24, &negative).unwrap().to_bits(),
        moved(&negative, 99.).unwrap().change_pct.to_bits()
    );
}

/// Use the price just before a missing opening bar, never a later bar from a shorter window.
#[test]
fn an_hourly_gap_accepts_at_most_one_bar_of_previous_history() {
    use crate::config::LabelWindow::{H1, H3};
    for window in [H1, H3] {
        let start = NOW - window.millis();
        let change = |age, covering| {
            let (mut scan, limit) = DayScan::for_window(NOW, window).unwrap();
            assert!(limit >= (window.millis() / BAR_MS) as usize + 2);
            scan.bar(start - age, 99., 101.);
            if covering {
                scan.bar(start + BAR_MS / 2, 79., 81.);
            }
            scan.bar(start + BAR_MS * 2, 100., 110.);
            scan.finish(120.).map(|value| value.change_pct)
        };
        assert_eq!(change(0, false), Some(20.));
        assert_eq!(change(BAR_MS, false), Some(20.));
        assert_eq!(change(BAR_MS + 1, false), None);
        assert_eq!(change(0, true), Some(50.));
    }
}

/// Swapping two arms, or measuring the trip from the start alone, puts a coin that came back under an
/// arrow that says it left.
#[test]
fn a_day_is_named_by_the_way_it_went() {
    for (path, price, shape, change) in [
        (&[100.0, 110.0][..], 110.0, DayShape::Up, 10.0),
        (&[100.0, 90.0], 90.0, DayShape::Down, -10.0),
        (&[100.0, 120.0, 102.0], 102.0, DayShape::UpAndBack, 2.0),
        (&[100.0, 80.0, 98.0], 98.0, DayShape::DownAndBack, -2.0),
        // Both ways by as much: a trip nowhere.
        (&[100.0, 110.0, 90.0, 100.0], 100.0, DayShape::Flat, 0.0),
        // Under one percent from end to end.
        (&[100.0, 100.3], 100.3, DayShape::Flat, 0.3),
    ] {
        let day = moved(&day(path), price).expect("a whole day");
        assert_eq!(day.shape, shape, "{path:?}");
        // The day starts inside a bar, and the steepest of these paths goes 0.14 % per bar.
        assert!((day.change_pct - change).abs() < 0.15, "{path:?}: {day:?}");
    }
}

/// The start is the middle of the bar a day ago falls into. Its high, which the ring hands over first,
/// would show a coin that stood still as falling by half its bar.
#[test]
fn the_price_a_day_ago_is_the_middle_of_its_bar() {
    let mut bars = day(&[100.0, 100.0]);
    (bars[0].1, bars[0].2) = (90.0, 110.0);
    let day = moved(&bars, 100.0).expect("a whole day");
    assert_eq!(day.change_pct, 0.0);
}

/// A listing of a few hours ago has no 24-hour change, and a table must not print one: 23 hours are
/// refused, a first half hour without trades is not.
#[test]
fn less_than_a_day_is_not_a_day() {
    assert_eq!(moved(&bars(&[100.0, 110.0], 12 * 23), 110.0), None);
    assert!(moved(&bars(&[100.0, 110.0], DAY_BARS as i64 - 6), 110.0).is_some());
    assert_eq!(moved(&[], 100.0), None);
    assert_eq!(moved(&day(&[100.0, 110.0]), 0.0), None);
}

/// Bars older than a day are not of this day: the ring holds up to three.
#[test]
fn older_bars_are_left_out() {
    let mut all = vec![(NOW - DAY_MS - 1, 1.0, 1_000.0)];
    all.extend(day(&[100.0, 110.0]));
    let day = moved(&all, 110.0).expect("a whole day");
    assert_eq!(day.shape, DayShape::Up);
}

/// One coin in place of eight is not a rally of seven hundred percent, nor is a split a crash; a crash
/// that trades all the way down is one.
#[test]
fn a_redenomination_is_not_a_move() {
    let step = |scale: f64| {
        let mut bars = day(&[100.0, 104.0]);
        for bar in &mut bars[150..] {
            (bar.1, bar.2) = (bar.1 * scale, bar.2 * scale);
        }
        moved(&bars, 104.0 * scale).expect("a whole day")
    };
    for scale in [8.0, 0.1] {
        let day = step(scale);
        assert!((day.change_pct - 4.0).abs() < 1.0, "{scale}: {day:?}");
        assert_eq!(day.shape, DayShape::Up);
    }
    let mut crash = day(&[100.0, 100.0]);
    crash[150] = (crash[150].0, 40.0, 100.0);
    for bar in &mut crash[151..] {
        (bar.1, bar.2) = (39.9, 40.1);
    }
    let day = moved(&crash, 40.0).expect("a whole day");
    assert_eq!(day.shape, DayShape::Down);
    assert!((day.change_pct + 60.0).abs() < 0.1);
}

/// The step may fall between the last bar and the price: the ring's next bar is five minutes away.
#[test]
fn the_price_itself_may_be_at_the_new_scale() {
    let day = moved(&day(&[100.0, 104.0]), 1_040.0).expect("a whole day");
    assert!(day.change_pct.abs() < 5.0, "{day:?}");
}
