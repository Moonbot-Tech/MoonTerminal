//! Selection regressions for a single and a merged arrow.

use super::{Row::*, visible_rows};

/// A cluster wider than the cap must keep all its members in chronological order.
#[test]
fn first_last_and_hot_always_shown() {
    assert_eq!(
        visible_rows(9, &[6, 3, 4, 3], 3),
        [
            Fill(0),
            More(2),
            Fill(3),
            Fill(4),
            More(1),
            Fill(6),
            More(1),
            Fill(8)
        ]
    );
}

/// Folding a middle hover into one counter would hide its actual position.
#[test]
fn hidden_runs_fold_both_sides() {
    assert_eq!(
        visible_rows(25, &[9], 3),
        [Fill(0), More(8), Fill(9), More(14), Fill(24)]
    );
}

/// Endpoint selection must not duplicate the hovered exit on a two-fill card.
#[test]
fn two_fills_show_all() {
    assert_eq!(visible_rows(2, &[1], 3), [Fill(0), Fill(1)]);
    assert!(visible_rows(0, &[], 0).is_empty());
}
