//! Unit tests for applying a desired sequence to a list that has moved on.

use super::*;

/// Runs one resequence over ids, ranking the ones the desired sequence names.
fn apply(items: &[u64], desired: &[u64]) -> (Vec<u64>, usize) {
    let mut items = items.to_vec();
    let moved = resequence(&mut items, |id| desired.iter().position(|want| want == id));
    (items, moved)
}

/// The ordinary case: every row is named, and the list comes out in exactly that sequence.
#[test]
fn a_fully_named_list_takes_the_desired_sequence() {
    assert_eq!(apply(&[1, 2, 3], &[3, 1, 2]), (vec![3, 1, 2], 3));
}

/// Nothing moved means nothing to send, and that zero is what a caller uses to stay off the wire.
#[test]
fn an_order_the_list_already_holds_moves_nothing() {
    assert_eq!(apply(&[1, 2, 3], &[1, 2, 3]), (vec![1, 2, 3], 0));
}

/// The point of the module. A strategy created after the sequence was chosen keeps the row it
/// follows instead of being flung to the end, where it would leave its folder split in two and be
/// sent back to the core as a deliberate arrangement by the next press.
#[test]
fn an_unnamed_row_keeps_the_row_it_follows() {
    assert_eq!(apply(&[1, 9, 2, 3], &[3, 1, 2]), (vec![3, 1, 9, 2], 4));
}

/// Several unnamed rows behind the same named one keep their own order behind it.
#[test]
fn unnamed_rows_behind_one_row_keep_their_relative_order() {
    assert_eq!(apply(&[1, 8, 9, 2], &[2, 1]), (vec![2, 1, 8, 9], 4));
}

/// A row that precedes every named one has nothing to follow, so it stays at the front — which is
/// also where it already is.
#[test]
fn a_row_before_every_named_one_stays_at_the_front() {
    assert_eq!(apply(&[7, 1, 2], &[2, 1]), (vec![7, 2, 1], 2));
}

/// Ids the sequence names but the list does not hold are simply absent; they must not create gaps,
/// duplicate anything, or drop a row.
#[test]
fn ids_the_list_no_longer_holds_are_ignored() {
    assert_eq!(apply(&[1, 3], &[3, 2, 1]).0, vec![3, 1]);
}

/// An empty desired sequence names nothing at all, so every row keeps its place.
#[test]
fn an_empty_sequence_leaves_the_list_alone() {
    assert_eq!(apply(&[1, 2, 3], &[]), (vec![1, 2, 3], 0));
}

/// Builds a snapshot carrying only what [`regroup_moved`] reads: its id and its folder path.
fn placed(id: u64, path: &str) -> StrategySnapshot {
    StrategySnapshot::new(
        id,
        1,
        0,
        false,
        moonproto::StrategyKind::from_ordinal(0),
        path,
        Default::default(),
    )
}

/// Names the folder of each row in order, which is what the contiguity rule is about.
fn paths(full: &[StrategySnapshot]) -> Vec<(u64, String)> {
    full.iter()
        .map(|sc| (sc.strategy_id, sc.path.to_string()))
        .collect()
}

/// A drag into a folder that already holds strategies joins that folder's run, so the destination
/// stays ONE group. Left split, the tree — which places a folder where its first strategy appears —
/// can hoist that whole folder somewhere nobody asked for.
#[test]
fn a_move_joins_the_run_its_destination_already_occupies() {
    let mut full = vec![
        placed(1, "X"),
        placed(2, "X"),
        placed(3, "Z"),
        placed(4, "X"),
    ];
    // 4 was relabelled to X by the caller and now has to reach it.
    regroup_moved(&mut full, &[(4, "X".to_string())]);
    assert_eq!(
        paths(&full),
        vec![
            (1, "X".into()),
            (2, "X".into()),
            (4, "X".into()),
            (3, "Z".into())
        ]
    );
}

/// Several rows moved at once queue up behind each other in the order they were given, instead of
/// all taking the same slot — which would reverse them — or anchoring on each other and splitting
/// the run they are trying to join.
#[test]
fn rows_moved_together_land_in_the_order_they_were_given() {
    let mut full = vec![
        placed(1, "X"),
        placed(2, "X"),
        placed(3, "Z"),
        placed(4, "X"),
    ];
    regroup_moved(&mut full, &[(2, "X".to_string()), (4, "X".to_string())]);
    assert_eq!(
        paths(&full),
        vec![
            (1, "X".into()),
            (2, "X".into()),
            (4, "X".into()),
            (3, "Z".into())
        ]
    );
}

/// A folder RENAME reaches this through the same command, and it must move nothing: every row
/// carrying the new name is one of the renamed ones, so there is no existing run to join. Relocating
/// on a rename would silently change the folder's place in the tree.
#[test]
fn a_rename_relocates_nothing() {
    let mut full = vec![placed(1, "B"), placed(2, "C"), placed(3, "B")];
    regroup_moved(&mut full, &[(1, "B".to_string()), (3, "B".to_string())]);
    assert_eq!(
        paths(&full),
        vec![(1, "B".into()), (2, "C".into()), (3, "B".into())]
    );
}

/// A move into a folder that does not exist yet has nothing to join either, so the row stays where
/// it is and the new folder is created around it. The alternative — appending to the end of the
/// whole list — is the placement this module exists to avoid.
#[test]
fn a_move_into_a_new_folder_leaves_the_row_in_place() {
    let mut full = vec![placed(1, "X"), placed(2, "NEW"), placed(3, "X")];
    regroup_moved(&mut full, &[(2, "NEW".to_string())]);
    assert_eq!(
        paths(&full),
        vec![(1, "X".into()), (2, "NEW".into()), (3, "X".into())]
    );
}

/// A row that sits BEFORE its destination run still joins it. The case is worth its own test
/// because a plan expressed in positions gets this one wrong in the opposite direction from the
/// backward move above.
#[test]
fn a_row_ahead_of_its_destination_still_joins_it() {
    let mut full = vec![placed(1, "X"), placed(2, "Z"), placed(3, "Z")];
    regroup_moved(&mut full, &[(1, "Z".to_string())]);
    assert_eq!(
        paths(&full),
        vec![(2, "Z".into()), (3, "Z".into()), (1, "X".into())]
    );
}

/// Two destinations interleaved in one move — what a folder move or rename produces whenever it
/// merges into folders that already exist. Each run comes out whole: a plan carried as absolute
/// positions goes stale as soon as the first relocation crosses another destination's slot, and
/// then both folders end up split.
#[test]
fn two_destinations_in_one_move_each_come_out_contiguous() {
    let mut full = vec![
        placed(101, "D2"),
        placed(1, "D1"),
        placed(11, "D1"),
        placed(21, "D2"),
        placed(22, "D2"),
        placed(12, "D1"),
    ];
    regroup_moved(
        &mut full,
        &[
            (11, "D1".to_string()),
            (21, "D2".to_string()),
            (22, "D2".to_string()),
            (12, "D1".to_string()),
        ],
    );
    let order = paths(&full);
    let at = |id: u64| order.iter().position(|(row, _)| *row == id).expect("row");
    // Every D1 row adjacent to the others, and likewise every D2 row.
    let mut d1 = [at(1), at(11), at(12)];
    let mut d2 = [at(101), at(21), at(22)];
    d1.sort_unstable();
    d2.sort_unstable();
    assert_eq!(d1[2] - d1[0], 2, "D1 must be one contiguous run: {order:?}");
    assert_eq!(d2[2] - d2[0], 2, "D2 must be one contiguous run: {order:?}");
    // ... and the rows joining each run keep the order they were given.
    assert!(at(11) < at(12), "D1 joiners keep their order: {order:?}");
    assert!(at(21) < at(22), "D2 joiners keep their order: {order:?}");
}
