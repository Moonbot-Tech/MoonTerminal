//! Pure insertion and queued-placement guard checks.

use super::*;

/// An anchor is honoured only on the core it names.
///
/// Plausible edit this catches: the core is dropped from the anchor "because the caller already
/// knows which core it sends to" — and a cross-core paste then anchors to whatever unrelated
/// strategy happens to hold that small id on the destination.
#[test]
fn an_anchor_from_another_core_is_dropped() {
    assert_eq!(anchor_on_core(Some((7, 42)), 7), Some(42), "its own core");
    assert_eq!(anchor_on_core(Some((7, 42)), 9), None, "a different core");
    assert_eq!(anchor_on_core(None, 7), None);
}

/// A copy lands directly after the strategy it was copied from.
#[test]
fn a_copy_is_inserted_directly_after_its_source() {
    assert_eq!(plan_insert_positions(&[10, 20, 30], &[Some(20)]), vec![2]);
    assert_eq!(plan_insert_positions(&[10, 20, 30], &[Some(10)]), vec![1]);
    assert_eq!(plan_insert_positions(&[10, 20, 30], &[Some(30)]), vec![3]);
}

/// No anchor, or one this core does not have, uses the append fallback.
#[test]
fn an_absent_or_unknown_anchor_appends() {
    assert_eq!(plan_insert_positions(&[10, 20], &[None]), vec![2]);
    assert_eq!(plan_insert_positions(&[10, 20], &[Some(99)]), vec![2]);
    assert_eq!(plan_insert_positions(&[], &[Some(5)]), vec![0]);
}

/// Several specs sharing one anchor keep the order they were given.
///
/// Placing each at `anchor + 1` from a fixed index would reverse them.
#[test]
fn a_batch_after_one_anchor_keeps_its_own_order() {
    assert_eq!(
        plan_insert_positions(&[10, 20], &[Some(10), Some(10), Some(10)]),
        vec![1, 2, 3],
        "10, first, second, third, 20"
    );
}

/// Mixed anchors stay correct even though earlier insertions shift later ones.
///
/// Planning from one static snapshot of `ids` puts the second spec at index 2 — which by then
/// is IN FRONT of 30, not after it.
#[test]
fn mixed_anchors_account_for_the_shift_each_insertion_causes() {
    assert_eq!(
        plan_insert_positions(&[10, 20, 30], &[Some(10), Some(30)]),
        vec![1, 4],
        "after inserting at 1 the list is 10,new,20,30 — so 30 now ends at index 3"
    );
}

/// `placement.rs:strategy_placements_unchanged`: comparing vectors without sorting would
/// reject a harmless snapshot reorder and leave the user's empty folder behind.
#[test]
fn conditional_folder_delete_ignores_snapshot_order() {
    let expected = vec![(1, "alpha".to_string()), (2, "beta".to_string())];
    let reordered = vec![(2, "beta".to_string()), (1, "alpha".to_string())];

    assert!(strategy_placements_unchanged(reordered, expected));
}

/// `placement.rs:strategy_placements_unchanged`: ignoring ids, paths, or length would let
/// a queued create, delete, or move pass and could delete a strategy the user did not purge.
#[test]
fn conditional_folder_delete_detects_every_placement_change() {
    let expected = vec![(1, "alpha".to_string()), (2, "beta".to_string())];

    assert!(!strategy_placements_unchanged(
        vec![(1, "alpha".to_string())],
        expected.clone()
    ));
    assert!(!strategy_placements_unchanged(
        vec![(1, "alpha".to_string()), (2, "beta/child".to_string())],
        expected.clone()
    ));
    assert!(!strategy_placements_unchanged(
        vec![
            (1, "alpha".to_string()),
            (2, "beta".to_string()),
            (3, "alpha".to_string())
        ],
        expected
    ));
}

/// `placement.rs:PlacementGuard::allows_snapshot`: ignoring the queued full-list
/// shadow would let a stale live snapshot authorize deletion after a same-terminal move/create.
#[test]
fn conditional_deletes_require_live_and_queued_placements_to_agree() {
    let original = vec![(1, "alpha".to_string())];
    let moved = vec![(1, "beta".to_string())];
    let mut guard = PlacementGuard::new();
    guard.note_queued_sync(moved.clone(), vec![1], 0);

    assert!(!guard.allows_snapshot(Some(original.clone()), original));
    assert!(guard.allows_snapshot(Some(moved.clone()), moved.clone()));
    assert!(!guard.allows_snapshot(
        Some(vec![(1, "beta".to_string()), (2, "beta".to_string())]),
        moved
    ));
    assert!(!guard.allows_snapshot(None, Vec::new()));
}

/// `PlacementGuard::pending_order`: a reorder is owed to the core until the core itself
/// publishes an order. Every other strategy command in that window rebuilds its outgoing list from
/// the CONFIRMED order, so without this the next checkbox or field edit would hand the core back
/// the arrangement the operator had just replaced.
#[test]
fn a_queued_order_is_owed_to_the_core_until_it_publishes_one() {
    let mut guard = PlacementGuard::new();
    assert_eq!(guard.pending_order(7), None);

    guard.note_queued_sync(vec![(1, String::new())], vec![3, 1, 2], 7);
    // The confirmed order has not moved, so this terminal's sequence is still the newest word.
    assert_eq!(guard.pending_order(7), Some([3, 1, 2].as_slice()));
    assert_eq!(guard.pending_order(7), Some([3, 1, 2].as_slice()));
}

/// The other half of the same rule, and the one that makes it terminate: once the core has
/// published an order — accepting ours or overruling it — the queued sequence is dropped. Kept, it
/// would be re-asserted on every later sync forever, against a core that had already answered.
#[test]
fn the_cores_own_published_order_retires_the_queued_one() {
    let mut guard = PlacementGuard::new();
    guard.note_queued_sync(vec![(1, String::new())], vec![3, 1, 2], 7);
    assert_eq!(guard.pending_order(9), None);
    // ... and it stays retired, including for a later call that repeats the old version.
    assert_eq!(guard.pending_order(7), None);
}

/// Adopting the core's whole list ends what is owed even though neither version moved: a core that
/// dropped a reorder or a folder edit in silence answers with the versions it already had, and a
/// kept shadow would send the dropped change again with the next edit.
#[test]
fn an_adopted_core_list_retires_the_order_and_folders_at_the_same_version() {
    let mut guard = PlacementGuard::new();
    guard.note_queued_sync(vec![(1, String::new())], vec![3, 1, 2], 7);
    guard.note_queued_folders(vec!["Sent".to_string()], 11);
    guard.core_list_adopted();
    assert_eq!(guard.pending_order(7), None);
    assert_eq!(
        guard.folder_base(vec!["Core".to_string()], 11),
        vec!["Core".to_string()]
    );
}
