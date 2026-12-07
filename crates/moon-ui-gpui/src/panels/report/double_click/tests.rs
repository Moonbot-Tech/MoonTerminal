// Explicit imports, as in every Report test file: the panel's parent module re-exports `gpui::*`.
use super::RowDoubleClick;
use crate::panels::report::selection::ReportRowKey;
use gpui::{Modifiers, MouseButton};

/// A row key for tests.
fn key(db_id: i64) -> ReportRowKey {
    ReportRowKey::Legacy { core_uid: 1, db_id }
}

/// No modifier held.
fn plain() -> Modifiers {
    Modifiers::default()
}

/// The second press opens the row the first press clicked, and the table's own events for that
/// release are swallowed — they name the row that slid under the pointer.
#[test]
fn the_second_press_opens_the_first_press_row() {
    let mut tracker = RowDoubleClick::default();
    assert_eq!(tracker.press(MouseButton::Left, 1, plain()), None);
    assert!(tracker.row_clicked(Some(key(39))));
    assert_eq!(tracker.press(MouseButton::Left, 2, plain()), Some(key(39)));
    assert!(!tracker.row_clicked(Some(key(37))));
    assert!(tracker.resolved());
}

/// The review's counterexample: the first press on B is released off B, so no row click follows
/// it, and the second press on B must fall back to the table's own double-click on B rather than
/// reuse an EARLIER click on A.
#[test]
fn a_first_press_that_clicked_no_row_leaves_the_table_in_charge() {
    let mut tracker = RowDoubleClick::default();
    tracker.press(MouseButton::Left, 1, plain());
    tracker.row_clicked(Some(key(1)));
    tracker.press(MouseButton::Left, 1, plain());
    assert_eq!(tracker.press(MouseButton::Left, 2, plain()), None);
    assert!(tracker.row_clicked(Some(key(2))));
    assert!(!tracker.resolved());
}

/// A first press outside the panel pairs with a second press inside it as far as the platform is
/// concerned; the row clicked before that outside press is not the first press.
#[test]
fn a_press_outside_the_panel_breaks_the_pair() {
    let mut tracker = RowDoubleClick::default();
    tracker.press(MouseButton::Left, 1, plain());
    tracker.row_clicked(Some(key(1)));
    tracker.press_elsewhere();
    assert_eq!(tracker.press(MouseButton::Left, 2, plain()), None);
    assert!(!tracker.resolved());
}

/// Shift and Ctrl double-clicks are range and toggle gestures; the table's selection result stands.
#[test]
fn a_modified_double_click_is_not_resolved_here() {
    for modifiers in [
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        Modifiers::secondary_key(),
    ] {
        let mut tracker = RowDoubleClick::default();
        tracker.press(MouseButton::Left, 1, modifiers);
        tracker.row_clicked(Some(key(1)));
        assert_eq!(tracker.press(MouseButton::Left, 2, modifiers), None);
        assert!(tracker.row_clicked(Some(key(1))));
    }
}

/// The third press of a resolved series keeps the opened row selected; the next series starts
/// fresh and clicks rows as usual.
#[test]
fn a_triple_click_stays_inside_the_resolved_double_click() {
    let mut tracker = RowDoubleClick::default();
    tracker.press(MouseButton::Left, 1, plain());
    tracker.row_clicked(Some(key(5)));
    tracker.press(MouseButton::Left, 2, plain());
    assert_eq!(tracker.press(MouseButton::Left, 3, plain()), None);
    assert!(!tracker.row_clicked(Some(key(5))));
    tracker.press(MouseButton::Left, 1, plain());
    assert!(tracker.row_clicked(Some(key(6))));
    assert!(!tracker.resolved());
}

/// A right press between the two left presses ends the series: a context menu came in between.
#[test]
fn another_button_ends_the_series() {
    let mut tracker = RowDoubleClick::default();
    tracker.press(MouseButton::Left, 1, plain());
    tracker.row_clicked(Some(key(1)));
    tracker.press(MouseButton::Right, 1, plain());
    assert_eq!(tracker.press(MouseButton::Left, 2, plain()), None);
}
