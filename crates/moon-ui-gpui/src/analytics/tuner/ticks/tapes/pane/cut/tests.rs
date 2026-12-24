use moon_core::market::trade_replay::Coverage;

use super::{Axis, Cut, held_of};

/// A hundred seconds over a thousand pixels.
const AXIS: Axis = Axis {
    period: (0, 100_000),
    width: 1_000.0,
};

/// A drag marks from where it began to where it is, whichever way it goes.
#[test]
fn a_drag_marks_a_piece_either_way() {
    let mut cut = Cut::default();
    cut.press(&AXIS, 600.0);
    assert!(cut.drag(&AXIS, 200.0));
    cut.release();
    assert_eq!(cut.span, Some((20_000, 60_000)));
}

/// An edge is moved by itself, past the other one too, and the other stays.
///
/// Mutation: begin a new piece at every press, and an edge cannot be corrected.
#[test]
fn an_edge_is_moved_and_the_other_stays() {
    let mut cut = Cut {
        span: Some((20_000, 60_000)),
        ..Cut::default()
    };
    cut.press(&AXIS, 603.0);
    cut.drag(&AXIS, 700.0);
    assert_eq!(cut.span, Some((20_000, 70_000)));
    cut.drag(&AXIS, 100.0);
    assert_eq!(cut.span, Some((10_000, 20_000)));
}

/// A click marks nothing and takes nothing away.
#[test]
fn a_click_leaves_the_piece() {
    let mut cut = Cut {
        span: Some((20_000, 60_000)),
        ..Cut::default()
    };
    cut.press(&AXIS, 900.0);
    assert!(!cut.drag(&AXIS, 901.0));
    cut.release();
    assert_eq!(cut.span, Some((20_000, 60_000)));
}

/// Only what is held goes anywhere: a piece over a gap is the parts beside it.
///
/// Mutation: keep the piece as it was marked, and the set holds a stretch nobody can play.
#[test]
fn a_piece_over_a_gap_is_its_held_parts() {
    let held = Coverage::from_spans([(0, 29_999), (50_000, 90_000)]);
    let (parts, held_ms) = held_of(&held, (20_000, 60_000));
    assert_eq!(parts, [(20_000, 29_999), (50_000, 60_000)]);
    assert_eq!(held_ms, 20_001);
}
