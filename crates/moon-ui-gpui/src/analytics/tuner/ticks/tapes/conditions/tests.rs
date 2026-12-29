use moon_core::market::cut::{
    Bounds, Conditions, Range, RangeWindow, Shot, Turnover, TurnoverWindow,
};

use super::draft::{Cause, Draft, Field, Row, Wrong};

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
