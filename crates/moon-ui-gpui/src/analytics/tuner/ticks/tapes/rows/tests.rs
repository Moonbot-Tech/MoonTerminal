use super::{BARE, SORT_COIN, SORT_NOW, SORT_V1, kept, whole_badges};

/// A badge stands whole or is counted in the number, and the number has its own room.
///
/// Mutation: leave the number's width out, and a second badge that takes the last pixel pushes it
/// off the column; or drop the first badge's right to stand, and a narrow column names nothing.
#[test]
fn a_badge_stands_whole_or_is_told_as_a_number() {
    let whole = |widths: &[f32], room| whole_badges(widths, 12.0, 4.0, room);
    assert_eq!(whole(&[], 60.0), 0);
    assert_eq!(whole(&[30.0, 30.0], 64.0), 2);
    // Two fit, but not beside the number of the third.
    assert_eq!(whole(&[30.0, 30.0, 30.0], 72.0), 1);
    assert_eq!(whole(&[30.0, 30.0, 30.0], 80.0), 2);
    assert_eq!(whole(&[70.0, 30.0], 60.0), 1);
}

/// Beside the large chart the list keeps the coin and the two results, and with no badges to take the
/// free width the coin takes it: the results stand at the list's edge at any width.
///
/// Mutation: leave the coin its own width, and the results stand in the middle of the list.
#[test]
fn the_list_beside_the_large_chart_keeps_the_two_results() {
    let columns: Vec<_> = kept(BARE).map(|col| (col.key, col.fill)).collect();
    assert_eq!(
        columns,
        [(SORT_COIN, true), (SORT_NOW, false), (SORT_V1, false)]
    );
    for given in 0..=super::GIVEN_UP.len() {
        assert_eq!(kept(given).filter(|col| col.fill).count(), 1);
    }
}
