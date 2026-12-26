use super::{BARE, GIVEN_UP, SORT_COIN, SORT_HELD, SORT_NOW, SORT_V1, Tells, kept, whole_badges};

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
    let columns: Vec<_> = kept(&GIVEN_UP[..BARE])
        .map(|col| (col.key, col.fill))
        .collect();
    assert_eq!(
        columns,
        [(SORT_COIN, true), (SORT_NOW, false), (SORT_V1, false)]
    );
}

/// Whatever a list gives up, one of its columns takes the free width; and the list under the unfolded
/// sets, which is there for what the tapes are, has no results at any width and keeps how much is held.
///
/// Mutation: give it the page's own order, and a narrow one keeps the two results of strategies that are
/// not on the page.
#[test]
fn a_list_gives_up_what_it_is_not_there_for() {
    for tells in [Tells::All, Tells::Results, Tells::Tapes] {
        let (up, from) = tells.given_up();
        for given in from..=up.len() {
            let left: Vec<_> = kept(&up[..given]).collect();
            assert_eq!(left.iter().filter(|col| col.fill).count(), 1);
            let has = |key| left.iter().any(|col| col.key == key);
            assert!(has(SORT_COIN));
            if tells == Tells::Tapes {
                assert!(has(SORT_HELD) && !has(SORT_NOW) && !has(SORT_V1));
            }
        }
    }
}
