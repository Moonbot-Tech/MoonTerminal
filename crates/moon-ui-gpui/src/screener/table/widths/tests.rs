//! The least widths of the columns, and the rows they keep whole.

use gpui::{TestAppContext, px};

use super::super::tests::layout_fixture::{self, bounds, draw, inside};
use super::super::{COLS, DAY_MOVE_KEY, DEFAULT_COLS};
use super::{CELL_FONT, CELL_PAD_X, CELL_WEIGHT, column_floor, least_widths};
use crate::design;

/// A narrow window, far under what the default columns need together.
const NARROW: f32 = 400.0;

/// The drawn cell of `key` among the default columns.
fn cell(row: usize, key: &str) -> String {
    let col = DEFAULT_COLS.iter().position(|&col| col == key).unwrap();
    format!("moon-table-cell-{row}-{col}")
}

/// With room for the floors the columns are held at them alone. A table that scrolls draws a column as
/// wide as it was dragged and leaves the others where they are; widths set in a far wider window give it
/// no more than its half again.
///
/// Mutation: hold a scrolling table at its floors alone, and dragging a divider in it does nothing; share
/// its room among the widths, and the column stays behind the pointer.
#[test]
fn a_scrolling_table_still_answers_a_divider() {
    let floors = [50.0, 60.0];
    let dragged = [Some(80.0), Some(60.0)];
    assert_eq!(least_widths(&floors, &dragged, 110.0), floors);
    assert_eq!(least_widths(&floors, &dragged, 0.0), floors);
    assert_eq!(least_widths(&floors, &[None, None], 100.0), floors);
    assert_eq!(least_widths(&floors, &dragged, 100.0), [80.0, 60.0]);
    assert_eq!(
        least_widths(&floors, &[Some(80.0), None], 100.0),
        [80.0, 60.0]
    );
    let wide = [Some(320.0), Some(320.0)];
    assert_eq!(least_widths(&floors, &wide, 100.0), [80.0, 80.0]);
}

/// The narrowest window that shows the table draws every column at its floor or wider and scrolls to the
/// rest; the arrows and the number of the day's move are whole.
///
/// Mutation: leave out the minimum of a column, and MoonUI squeezes it to 40 pixels.
#[gpui::test]
fn a_narrow_window_scrolls_instead_of_squeezing(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let mut visual = layout_fixture::open(cx, DEFAULT_COLS, None);
    visual.simulate_resize(gpui::size(px(NARROW), px(400.0)));
    draw(&mut visual);
    let mut right = px(0.0);
    for key in DEFAULT_COLS {
        let floor = cx.update(|cx| column_floor(key, cx));
        let drawn = bounds(&mut visual, cell(0, key));
        assert!(
            drawn.size.width + px(0.5) >= px(floor),
            "{key}: {drawn:?} under {floor}"
        );
        right = right.max(drawn.right());
    }
    assert!(right > px(NARROW), "nothing to scroll to: {right:?}");
    let moved = cx.update(|cx| {
        design::ui_text_width(cx, "↑↓ +12.3%", CELL_FONT, CELL_WEIGHT, true) + CELL_PAD_X
    });
    let drawn = bounds(&mut visual, cell(0, DAY_MOVE_KEY));
    assert!(drawn.size.width >= px(moved), "{drawn:?} under {moved}");
}

/// A width stored by a version that let a column go narrower is drawn at the floor, in a window with
/// room to spare too.
///
/// Mutation: hand the stored width on as it is, and MoonUI draws it: it fits only what overflows.
#[gpui::test]
fn a_stored_width_under_the_floor_is_raised(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    for key in ["vol24", DAY_MOVE_KEY] {
        let mut visual = layout_fixture::open(cx, DEFAULT_COLS, Some((key, 40.0)));
        visual.simulate_resize(gpui::size(px(1600.0), px(400.0)));
        draw(&mut visual);
        let floor = cx.update(|cx| column_floor(key, cx));
        assert!(floor > 40.0);
        assert_eq!(
            bounds(&mut visual, cell(0, key)).size.width,
            px(floor),
            "{key}"
        );
    }
}

/// In the narrowest Market column a coin's name gives way to the bell after it, and a coin without an
/// alert has none.
///
/// Mutation: let the bell shrink with the name, or put it outside the row of the name, and a long name
/// pushes it out of the cell.
#[gpui::test]
fn the_bell_stays_beside_a_long_name(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let mut visual = layout_fixture::open(cx, &["market", "vol24"], Some(("market", 40.0)));
    draw(&mut visual);
    // The second row's coin has no alert: the one bell there is stands in the first.
    let bell = bounds(&mut visual, "screener-alert-bell".into());
    let name = bounds(&mut visual, "moon-table-cell-0-0-content".into());
    assert!(inside(bell, name), "{bell:?} outside {name:?}");
    assert!(bell.size.width >= px(8.0), "{bell:?}");
}

/// No volume from one up is longer than the one its column is measured by.
///
/// Mutation: measure by a round number of hundreds, and every `16.7 k` ends in an ellipsis.
#[test]
fn a_volume_fits_its_column() {
    use moon_core::util::fmt::{Form, short};

    let sample = super::sample("vol24")[0].chars().count();
    for volume in [
        0.0,
        7.0,
        999.0,
        1_234.0,
        98_765.0,
        123_456.0,
        9_876_543.0,
        1.234e10,
    ] {
        let text = short(volume, Form::Label);
        assert!(text.chars().count() <= sample, "{text}");
    }
}

/// Every column has values to be measured by.
///
/// Mutation: add a column to [`COLS`] without a sample, and it is squeezed to 40 pixels again.
#[test]
fn every_column_has_a_sample() {
    let _locale = crate::test_locale::force("en");
    for def in COLS {
        assert!(!super::sample(def.0).is_empty(), "{}", def.0);
    }
}
