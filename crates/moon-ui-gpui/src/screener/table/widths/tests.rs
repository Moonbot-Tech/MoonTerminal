//! The least widths of the columns, and the rows they keep whole.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use moon_core::config::UiThemeMode;
use moon_ui::MoonTheme;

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
        let drawn = layout_fixture::column_bounds(&mut visual, key, cell(0, key));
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
    let drawn = layout_fixture::column_bounds(&mut visual, DAY_MOVE_KEY, cell(0, DAY_MOVE_KEY));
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

/// The widths the layout holds: whatever the table's state has at each of its notifications, as
/// `table_persist::persist` writes them.
fn layout_of(visual: &mut VisualTestContext) -> Rc<RefCell<HashMap<String, f32>>> {
    let state = layout_fixture::state(visual);
    let layout = Rc::new(RefCell::new(
        visual.read(|cx| state.read(cx).column_widths.clone()),
    ));
    let written = layout.clone();
    visual.update(|_, cx| {
        cx.observe(&state, move |state, cx| {
            *written.borrow_mut() = state.read(cx).column_widths.clone();
        })
        .detach();
    });
    layout
}

/// A width stored under the floor stays as the trader left it: a draw does not write the floor over it,
/// and neither does a sort after the draw, nor a font made larger and put back.
///
/// Mutation: leave the floor in the table's state after the draw, and the sort stores it.
#[gpui::test]
fn drawing_does_not_rewrite_a_stored_width(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let mut visual = layout_fixture::open(cx, DEFAULT_COLS, Some(("vol24", 41.0)));
    visual.simulate_resize(gpui::size(px(1600.0), px(400.0)));
    let layout = layout_of(&mut visual);
    let state = layout_fixture::state(&mut visual);
    let mut drawn = Vec::new();
    let own = design::DESIGN_FONT_DELTA;
    for delta in [own, own + 6.0, own] {
        visual.update(|_, cx| {
            let theme = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0);
            MoonTheme::install_config(theme.with_font_delta(delta), cx);
        });
        draw(&mut visual);
        visual.update(|_, cx| {
            state.update(cx, |state, cx| {
                state.set_sort("vol24", delta > own);
                cx.notify();
            })
        });
        draw(&mut visual);
        assert_eq!(*layout.borrow(), HashMap::from([("vol24".into(), 41.0)]));
        let floor = visual.update(|_, cx| column_floor("vol24", cx));
        let width = bounds(&mut visual, cell(0, "vol24")).size.width;
        assert_eq!(width, px(floor), "font +{delta}");
        drawn.push(width);
    }
    assert!(drawn[1] > drawn[0], "{drawn:?}");
    assert_eq!(drawn[2], drawn[0]);
}

/// A divider of a column stored under its floor goes on from where it is drawn. Pulled in past the floor
/// the column waits there, and pulled out again it is as wide under the same pointer as before.
///
/// Mutation: hand MoonUI the stored width as it is, and in the wide window the column goes under its
/// floor; hold a scrolling table at its floors, and in the narrow one the divider moves nothing.
#[gpui::test]
fn a_divider_moves_from_the_width_drawn(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    // Wide enough to spare room, and so narrow that the table scrolls.
    for room in [1600.0, NARROW] {
        let mut visual = layout_fixture::open(cx, DEFAULT_COLS, Some(("market", 41.0)));
        visual.simulate_resize(gpui::size(px(room), px(400.0)));
        draw(&mut visual);
        let layout = layout_of(&mut visual);
        let floor = px(cx.update(|cx| column_floor("market", cx)));
        let start = bounds(&mut visual, "screener-layout:resize:market".into()).center();
        visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        let mut at = |by: f32| {
            let to = point(start.x + px(by), start.y);
            visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            draw(&mut visual);
            bounds(&mut visual, cell(0, "market")).size.width
        };
        at(5.0);
        let (near, far) = (at(30.0), at(60.0));
        assert!(near > floor, "{room}: {near:?} of {floor:?}");
        assert_eq!(far - near, px(30.0), "{room}");
        assert_eq!(at(-50.0), floor, "{room}");
        assert_eq!(at(30.0), near, "{room}");
        assert_eq!(layout.borrow()["market"], near.as_f32(), "{room}");
        let end = point(start.x + px(30.0), start.y);
        visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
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

/// The name of a coin is as wide as its text: the rest of a wide Market cell belongs to the row, where a
/// click chooses the coin and does not open it.
///
/// Mutation: stretch the name over the cell again, and a click right of it opens the coin.
#[gpui::test]
fn the_room_right_of_a_name_is_not_the_name(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let mut visual = layout_fixture::open(cx, &["market", "vol24"], Some(("market", 600.0)));
    draw(&mut visual);
    let name = bounds(
        &mut visual,
        format!("screener-name:{}", layout_fixture::LONG_COIN),
    );
    let content = bounds(&mut visual, "moon-table-cell-0-0-content".into());
    assert!(inside(name, content), "{name:?} outside {content:?}");
    assert!(
        name.right() + px(50.0) < content.right(),
        "{name:?} {content:?}"
    );
    assert_eq!(name.size.height, content.size.height);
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
