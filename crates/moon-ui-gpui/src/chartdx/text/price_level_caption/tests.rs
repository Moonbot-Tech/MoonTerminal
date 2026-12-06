//! Where the current-price level's caption prints for each home the tab can choose.
//!
//! Explicit imports, never `use super::*`: the text module re-exports `gpui::*`, whose own `test`
//! would shadow the built-in attribute (CONTRIBUTING.md).

use super::{LevelCaptionFrame, caption_anchor};
use moon_core::config::PriceLevelLabel;

/// A 600×400 plot from x=60 to x=660, the book from x=660, the pane from x=0 to x=900; the dash
/// in the middle of the plot.
fn frame(axis: Option<bool>) -> LevelCaptionFrame {
    LevelCaptionFrame {
        row: 200.0,
        plot_left: 60.0,
        plot_top: 0.0,
        plot_bottom: 400.0,
        zone_left: 660.0,
        pane_left: 0.0,
        pane_right: 900.0,
        axis,
        gap: 4.0,
    }
}

/// Swapping the book and chart homes, or printing a home ON the dash, would put the price where
/// the trader did not ask for it — or cover the dash it names.
#[test]
fn chart_homes_sit_above_the_dash_on_their_side_of_the_book() {
    let f = frame(Some(false));
    let right = caption_anchor(PriceLevelLabel::Right, &f, 50.0).expect("right prints");
    assert!(
        right.x <= f.zone_left && right.ax == 1.0,
        "ends at the book's edge: {right:?}"
    );
    let book = caption_anchor(PriceLevelLabel::Book, &f, 50.0).expect("book prints");
    assert!(
        book.x >= f.zone_left && book.ax == 0.0,
        "starts inside the book: {book:?}"
    );
    let left = caption_anchor(PriceLevelLabel::Left, &f, 50.0).expect("left prints");
    assert!(
        left.x >= f.plot_left && left.x < f.plot_left + 20.0 && left.ax == 0.0,
        "starts at the plot's left edge: {left:?}"
    );
    for at in [right, book, left] {
        // Bottom-aligned at a Y above the dash: the whole plate clears the row.
        assert!(at.y < f.row && at.ay == 1.0, "above the dash: {at:?}");
    }
}

/// The axis plate is the crosshair's own price plate for the level: centred on its row, at the
/// same edge of whichever axis the tab shows.
#[test]
fn axis_home_centres_a_plate_on_the_row_of_the_shown_axis() {
    let on_right = caption_anchor(PriceLevelLabel::Axis, &frame(Some(true)), 50.0)
        .expect("a right axis prints the plate");
    assert!(on_right.x > 880.0 && on_right.ax == 1.0, "{on_right:?}");
    assert!(on_right.y == 200.0 && on_right.ay == 0.5, "{on_right:?}");
    let on_left = caption_anchor(PriceLevelLabel::Axis, &frame(Some(false)), 50.0)
        .expect("a left axis prints the plate");
    assert!(
        on_left.x <= 60.0 && on_left.ax == 1.0,
        "ends at the plot: {on_left:?}"
    );
    // A text wider than the gutter is pushed right rather than cut off at the pane's edge.
    let wide = caption_anchor(PriceLevelLabel::Axis, &frame(Some(false)), 120.0)
        .expect("a wide plate still prints");
    assert!(wide.x - 120.0 >= 0.0, "stays inside the pane: {wide:?}");
}

/// A caption must not claim a place the reader cannot see: no home chosen, an axis the tab hides,
/// or a level clamped off the plot.
#[test]
fn nothing_prints_without_a_home_an_axis_or_a_visible_dash() {
    assert!(caption_anchor(PriceLevelLabel::None, &frame(Some(true)), 50.0).is_none());
    assert!(caption_anchor(PriceLevelLabel::Axis, &frame(None), 50.0).is_none());
    // The other homes do not depend on the axis.
    assert!(caption_anchor(PriceLevelLabel::Right, &frame(None), 50.0).is_some());
    let mut off = frame(Some(true));
    off.row = 401.0;
    for spot in PriceLevelLabel::ALL {
        assert!(
            caption_anchor(spot, &off, 50.0).is_none(),
            "{spot:?} off the plot"
        );
    }
}
