use moon_core::market::cut::{
    Bounds, Conditions, Range, RangeWindow, Shot, Turnover, TurnoverWindow,
};

use super::draft::{Cause, Draft, Field, Row, Wrong};
use super::is_within;

fn shots(from: f64) -> Conditions {
    Conditions {
        shot: Shot {
            down: Bounds::at_least(from),
            up: Bounds::at_least(from),
            within_s: 2,
        },
        ..Conditions::default()
    }
}

/// What is laid into the block is read out of it, windows and bounds of every row; the examples in
/// the rows that are not checked are no conditions.
///
/// Mutation: read a row whose box is not checked, and a set of shots is cut by the example turnover.
#[test]
fn conditions_come_back_as_they_were_laid_in() {
    let all = Conditions {
        shot: Shot {
            down: Bounds {
                from: Some(1.5),
                to: Some(4.25),
            },
            up: Bounds::default(),
            within_s: 7,
        },
        range: Range {
            moved: Bounds {
                from: None,
                to: Some(9.0),
            },
            over: RangeWindow::Hour1,
        },
        turnover: Turnover {
            traded: Bounds::at_least(200_000.0),
            over: TurnoverWindow::Day1,
        },
        burst: Some(5.5),
        before_min: 3,
        after_min: 0,
        shortest_min: 4,
    };
    for of in [all, shots(1.5)] {
        assert_eq!(Draft::of(&of).read(), Ok(of));
    }
}

/// A slip of the hand is told with its field, and never read as "no such condition".
///
/// Mutation: take a field that cannot be read for an empty one, and "1,5o" keeps every tape whole.
#[test]
fn what_cannot_be_read_is_told_and_not_left_out() {
    let mut draft = Draft::of(&shots(1.5));
    let mut read = |field: Field, text: &str| {
        let was = std::mem::replace(&mut draft.texts[field as usize], text.into());
        let read = draft.read();
        draft.texts[field as usize] = was;
        read
    };
    let number = |field| Err(Wrong(Cause::Number(field)));
    assert_eq!(read(Field::DownFrom, "1,5o"), number(Field::DownFrom));
    assert_eq!(read(Field::DownFrom, "0"), number(Field::DownFrom));
    assert_eq!(read(Field::Within, ""), number(Field::Within));
    assert_eq!(read(Field::After, "-1"), number(Field::After));
    let order = Err(Wrong(Cause::Order(Field::DownTo)));
    assert_eq!(read(Field::DownTo, "1"), order);
    // A comma is a decimal point, and an example nobody checked is not looked at.
    assert_eq!(read(Field::MovedFrom, "x"), Ok(shots(1.5)));
    let comma = read(Field::DownTo, "2,5").expect("a comma is typed for a point");
    assert_eq!(comma.shot.down.to, Some(2.5));

    draft.on[Row::Turnover as usize] = true;
    assert_eq!(draft.read(), Err(Wrong(Cause::Unbounded(Row::Turnover))));
    draft.on = [false; 4];
    assert_eq!(draft.read(), Err(Wrong(Cause::NothingAsked)));
}

/// A set that was cut already can only be cut closer: everything looser would leave out, without a
/// word, what the first cut has dropped.
///
/// Mutation: compare the bounds and not the windows, the pads or the other movements, and a set cut
/// by shots answers a question about ranges.
#[test]
fn only_closer_conditions_are_within_those_a_set_was_cut_by() {
    let old = shots(3.0);
    assert!(is_within(&shots(3.0), &old) && is_within(&shots(5.0), &old));
    assert!(!is_within(&shots(1.5), &old));
    let with = |change: fn(&mut Conditions)| {
        let mut new = shots(5.0);
        change(&mut new);
        is_within(&new, &old)
    };
    // What needs a narrower window, a further condition or less around is still there.
    assert!(with(|of| of.shot.within_s = 1));
    assert!(with(|of| of.shot.up = Bounds::default()));
    assert!(with(|of| of.turnover.traded = Bounds::at_least(1e6)));
    assert!(with(|of| of.shot.down.to = Some(8.0)));
    assert!(with(|of| of.after_min = 5));
    // What needs more than was kept is not.
    assert!(!with(|of| of.shot.within_s = 5));
    assert!(!with(|of| of.range.moved = Bounds::at_least(9.0)));
    assert!(!with(|of| of.before_min = 60));
    // A volume alone makes moments the shots did not.
    let volume = Conditions {
        burst: Some(9.0),
        ..Conditions::default()
    };
    assert!(!is_within(&volume, &old));
    // Cut by a volume, any movement of that volume is there, and none without it.
    let mut busy = shots(1.0);
    assert!(!is_within(&busy, &volume));
    busy.burst = Some(9.0);
    assert!(is_within(&busy, &volume));
    // An upper bound over one window says nothing of another.
    let mut quiet = shots(3.0);
    quiet.shot.down.to = Some(6.0);
    let mut quick = quiet;
    quick.shot.within_s = 1;
    assert!(is_within(&quiet, &quiet) && !is_within(&quick, &quiet));
    // Short stretches that were dropped do not come back.
    let long = Conditions {
        shortest_min: 45,
        ..old
    };
    assert!(!is_within(&old, &long));
}
