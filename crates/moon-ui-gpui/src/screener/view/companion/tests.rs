//! Where a step takes the chosen coin, and how the window is shared.

use super::{PREVIEW_MIN_W, PREVIEW_SHARE, TABLE_MIN_W, line_from, preview_width, table_floor};
use crate::screener::table::COLS;

/// A step goes to the neighbour of the coin's own line and stops at the ends of the list. When the coin
/// has left the list, the one that took its line is the next one, and the one above it the previous.
///
/// Mutation: count a coin that is gone from the line it was on, and a step down skips a coin.
#[test]
fn a_step_goes_on_from_where_the_coin_was() {
    assert_eq!(line_from(Some(3), 9, 1, 5), Some(4));
    assert_eq!(line_from(Some(4), 9, 1, 5), None);
    assert_eq!(line_from(Some(0), 9, -1, 5), None);

    assert_eq!(line_from(None, 3, 1, 5), Some(3));
    assert_eq!(line_from(None, 3, -1, 5), Some(2));
    assert_eq!(line_from(None, 0, -1, 5), None);
    // The list got shorter than the line it was on: only the way back is left.
    assert_eq!(line_from(None, 9, 1, 5), None);
    assert_eq!(line_from(None, 9, -1, 5), Some(4));
    assert_eq!(line_from(None, 0, 1, 0), None);
}

/// The table never gives up its least width, whatever width is stored or how the interface is scaled,
/// and with no room for both there is no preview.
///
/// Mutation: clamp the preview before the scale is applied, and at a large interface the splitter opens
/// over the table.
#[test]
fn the_preview_leaves_the_table_its_room() {
    for (scale, columns) in [(1.0, 3), (1.5, 3), (1.0, COLS.len())] {
        let table = table_floor(columns, scale);
        let least = table + PREVIEW_MIN_W * scale;
        assert_eq!(preview_width(None, least - 1.0, table, 0.0, scale), None);
        for stored in [None, Some(10.0), Some(500.0), Some(5000.0), Some(f32::NAN)] {
            for room in [least, 1000.0 * scale, 2500.0 * scale] {
                let width = preview_width(stored, room, table, 1200.0, scale)
                    .unwrap_or_else(|| panic!("{stored:?} in {room}: no preview"));
                assert!(width >= PREVIEW_MIN_W * scale, "{stored:?} in {room}");
                assert!(room - width >= table, "{stored:?} in {room}: {width}");
            }
        }
        let wide = 2500.0 * scale;
        assert_eq!(
            preview_width(Some(500.0), wide, table, wide, scale),
            Some(500.0 * scale)
        );
    }
}

/// The table asks for more room the more columns it has, up to a point: a trader who added all of
/// them still gets the preview in a window of the ordinary size.
///
/// Mutation: ask for every column added, and the preview is gone from a 1300 px window.
#[test]
fn the_columns_added_do_not_push_the_preview_out() {
    assert_eq!(table_floor(2, 1.0), TABLE_MIN_W);
    let all = table_floor(COLS.len(), 1.0);
    assert!(all > TABLE_MIN_W);
    assert!(all + PREVIEW_MIN_W <= 1300.0);
}

/// Until the trader drags the splitter, the preview takes no more than the columns leave at their own
/// widths, as long as that is a preview at all: squeezed numbers read `4…`. Past that it stops at its
/// share, and a width he set is his.
///
/// Mutation: take the share alone, and the shipped columns are cut in a window of the shipped width.
#[test]
fn the_columns_keep_their_widths_until_the_splitter_is_dragged() {
    let (table, columns) = (table_floor(COLS.len(), 1.0), 1200.0);
    let open = |stored, room| preview_width(stored, room, table, columns, 1.0);
    assert_eq!(open(None, 1600.0), Some(400.0));
    assert_eq!(open(None, 1300.0), Some(PREVIEW_MIN_W));
    assert_eq!(open(None, 3000.0), Some(3000.0 * PREVIEW_SHARE));
    assert_eq!(open(Some(700.0), 1600.0), Some(700.0));
}
