use moon_market_record::cut::{Bounds, Range, RangeWindow};

use super::super::run::tests::{DAY, Fake, START, venue};
use super::*;

fn task_of(fake: &Fake, held: &[(i64, i64)], days: i64) -> Task {
    let wanted = Coverage::one((START, START + days * DAY - 1));
    let held = Coverage::from_spans(held.iter().copied());
    let stop = AtomicBool::new(false);
    task(fake, (venue(), "SYN"), &wanted, &held, 0, &stop).unwrap()
}

fn shape(task: &Task) -> Vec<(char, i64, i64)> {
    let day = |ms: i64| (ms - START).div_euclid(DAY);
    let of = |segment: &Segment| match segment {
        Segment::Held((from, to)) => ('h', day(*from), day(*to)),
        Segment::Fetch(plan) => {
            let (first, last) = (&plan.pieces[0], &plan.pieces[plan.pieces.len() - 1]);
            ('f', day(first.from_ms), day(last.to_ms))
        }
    };
    task.wanted[0].iter().map(of).collect()
}

/// A tape around a trade does not break a day's file in two, and days that are held are not
/// fetched.
#[test]
fn only_what_is_long_enough_is_left_out() {
    let fake = Fake::default();
    let around_a_trade = (START + DAY / 2, START + DAY / 2 + 600_000);
    let days = (START + 2 * DAY + DAY / 2, START + 5 * DAY - 1);
    let task = task_of(&fake, &[around_a_trade, days], 8);
    assert_eq!(shape(&task), [('f', 0, 2), ('h', 2, 4), ('f', 5, 7)]);
    assert_eq!(task.files(), 6);
    let whole = task_of(&fake, &[(START, START + 9 * DAY)], 8);
    assert_eq!(shape(&whole), [('h', 0, 7)]);
}

/// An exchange that has whole months alone: two holes of one file are one reading.
#[test]
fn a_file_is_not_fetched_twice() {
    let mut fake = Fake::default();
    fake.file_days = 30;
    let held = (START + 10 * DAY, START + 20 * DAY - 1);
    let task = task_of(&fake, &[held], 30);
    assert_eq!(shape(&task), [('f', 0, 29)]);
    assert_eq!(task.files(), 1);
}

/// Without conditions only what is missing is read; with them as much around it as a moment there
/// or just outside of it reaches.
#[test]
fn a_hole_is_gone_over_with_what_its_edges_need() {
    let minute = 60_000;
    let period = (0, 100 * DAY);
    let read = Coverage::from_spans([(0, 10 * DAY), (20 * DAY + 1, 100 * DAY)]);
    let plain = wanted(period, &read, &Conditions::default());
    assert_eq!(plain.spans(), [(10 * DAY + 1, 20 * DAY)]);
    let conditions = Conditions {
        range: Range {
            moved: Bounds::at_least(3.0),
            over: RangeWindow::Hour1,
        },
        before_min: 10,
        after_min: 30,
        ..Conditions::default()
    };
    let wide = wanted(period, &read, &conditions);
    let around = (10 * DAY + 1 - 90 * minute, 20 * DAY + 100 * minute);
    assert_eq!(wide.spans(), [around]);
    let at_the_end = wanted(period, &Coverage::one((0, 99 * DAY)), &conditions);
    assert_eq!(at_the_end.hull().unwrap().1, 100 * DAY);
}
