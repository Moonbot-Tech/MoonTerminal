//! Placement and reservations for copies submitted before the destination echoes.

use super::*;
use crate::ops::create::create_batch;
use crate::path::join_path;
use crate::recording::{
    RecordingCore, WireCall,
    golden::{core, row, spec},
};
use crate::view::StrategyState;

/// Extract the ID accepted by the recording wire from a copy result.
fn copied_id(outcome: &CopyOutcome) -> u64 {
    let CopyResult::Create(CreateItem::Queued(id)) = outcome.items[0].result else {
        panic!("expected a queued copy");
    };
    assert_ne!(id, 0);
    id
}

/// Extract the ID accepted by the recording wire from a create result.
fn created_id(outcome: &crate::ops::create::CreateOutcome) -> u64 {
    let [CreateItem::Queued(id)] = outcome.items.as_slice() else {
        panic!("expected one queued create");
    };
    assert_ne!(*id, 0);
    *id
}

/// A same-core copy lands immediately after its source and keeps the checks on the original.
#[test]
fn copy_on_the_same_core_uses_the_source_anchor() {
    let mut source = row(10, "XALPHA", "dir/a");
    source.checked = true;
    let wire = core(vec![source, row(20, "UNIT_01", "")]);
    let outcome = copy_between(
        (1, &wire),
        (1, &wire),
        &[10],
        &["dir".into()],
        100,
        &mut PlacementGuard::new(),
    );
    let id = copied_id(&outcome);
    assert!(![10, 20].contains(&id));
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one full-list submission");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [10, id, 20]
    );
    assert!(rows[0].checked);
    assert!(!rows[1].checked);
    assert_eq!(rows[1].strategy_name(), Some("(2) XALPHA"));
    assert_eq!(rows[1].path.as_ref(), "dir");
}

/// Foreign anchors append, and a second copy holds the first one's name and ID even before echo.
#[test]
fn cross_core_copies_reserve_names_and_ids_until_published() {
    let mut source = row(10, "XALPHA", "dir/a");
    source.checked = true;
    source.strategy_ver = 12;
    let src = core(vec![source]);
    let mut collision = row(10, "XALPHA", "");
    collision.strategy_ver = 15;
    let dst = core(vec![collision, row(20, "UNIT_01", "")]);
    let mut pending = PlacementGuard::new();
    let mut ids = Vec::new();
    for now in [100, 101] {
        let outcome = copy_between((1, &src), (2, &dst), &[10, 30], &[], now, &mut pending);
        let id = copied_id(&outcome);
        assert!(![10, 20].contains(&id) && !ids.contains(&id));
        ids.push(id);
        assert_eq!(outcome.items[1].source_id, 30);
        assert_eq!(outcome.items[1].result, CopyResult::Missing);
    }
    let calls = dst.into_calls();
    let [WireCall::Sync { .. }, WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected two full-list submissions");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [10, 20, ids[0], ids[1]]
    );
    for (row, name) in rows[2..].iter().zip(["(2) XALPHA", "(3) XALPHA"]) {
        assert_eq!(row.strategy_name(), Some(name));
        assert_eq!(row.strategy_ver, 15);
        assert!(!row.checked);
    }
}

/// A deleted copy frees its name but its reserved ID must never identify the next copy.
#[test]
fn confirmed_then_deleted_copy_is_not_replayed() {
    let src = core(vec![row(10, "XALPHA", "")]);
    let dst = core(vec![row(20, "UNIT_01", "")]);
    let mut placements = PlacementGuard::new();
    let first = copy_between((1, &src), (2, &dst), &[10], &[], 100, &mut placements);
    let first_id = copied_id(&first);
    dst.echo();
    // Let the guard observe confirmation before the row is deleted.
    assert!(
        !create_batch(&dst, 2, &mut placements, 100, &[])
            .sync
            .queued()
    );
    dst.delete(first_id, "").unwrap();
    dst.echo();
    let second = copy_between((1, &src), (2, &dst), &[10], &[], 101, &mut placements);
    let second_id = copied_id(&second);
    assert_ne!(first_id, second_id);
    let calls = dst.into_calls();
    let Some(WireCall::Sync { rows }) = calls.last() else {
        panic!("expected a new copy submission");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].strategy_id, second_id);
    assert_eq!(rows[1].strategy_name(), Some("XALPHA"));
}

/// Copy plans around a pending desktop create, which owns its caller-supplied name.
#[test]
fn copy_avoids_the_name_and_id_of_an_unconfirmed_create() {
    let src = core(vec![row(10, "XALPHA", "")]);
    let dst = core(vec![row(20, "UNIT_01", "")]);
    let mut placements = PlacementGuard::new();
    let created = create_batch(&dst, 2, &mut placements, 100, &[spec("XALPHA", None)]);
    let first_id = created_id(&created);
    let copied = copy_between((1, &src), (2, &dst), &[10], &[], 101, &mut placements);
    let second_id = copied_id(&copied);
    assert_ne!(first_id, second_id);
    let calls = dst.into_calls();
    let Some(WireCall::Sync { rows }) = calls.last() else {
        panic!("expected a copy submission");
    };
    assert_eq!(
        [rows[1].strategy_id, rows[2].strategy_id],
        [first_id, second_id]
    );
    assert_eq!(rows[1].strategy_name(), Some("XALPHA"));
    assert_eq!(rows[2].strategy_name(), Some("(2) XALPHA"));
}

/// An unrelated Full can advance the cursor before the runtime publishes the queued create.
#[test]
fn unrelated_full_does_not_release_the_create_reservation() {
    let mut placements = PlacementGuard::new();
    let before = core(vec![row(20, "UNIT_01", "")]);
    let created = create_batch(&before, 2, &mut placements, 100, &[spec("XALPHA", None)]);
    let first_id = created_id(&created);

    // Model the next published view on the same connection. No open edit or row is visible yet.
    let after = RecordingCore::new(StrategyState {
        confirmed: vec![row(20, "UNIT_02", "")],
        last_modified: 11,
        ..Default::default()
    });
    let next = create_batch(&after, 2, &mut placements, 101, &[spec("UNIT_03", None)]);
    let next_id = created_id(&next);
    assert_ne!(first_id, next_id);
    let calls = after.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected a full-list submission");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [20, first_id, next_id]
    );
}

/// Retiring the queued sequence leaves still-reserved creates in outgoing full lists.
#[test]
fn retired_order_does_not_drop_the_pending_create() {
    let dst = core(vec![row(20, "UNIT_01", "")]);
    let mut placements = PlacementGuard::new();
    let created = create_batch(&dst, 2, &mut placements, 100, &[spec("XALPHA", None)]);
    let first_id = created_id(&created);
    placements.retire_order();

    let next = create_batch(&dst, 2, &mut placements, 101, &[spec("UNIT_02", None)]);
    let next_id = created_id(&next);
    assert_ne!(first_id, next_id);
    let calls = dst.into_calls();
    let Some(WireCall::Sync { rows }) = calls.last() else {
        panic!("expected a full-list submission");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [20, first_id, next_id]
    );
}

/// Reject an encoded folder path that cannot fit in MoonProto's length byte.
#[test]
fn refuses_a_256_byte_copy_path() {
    let src = core(vec![row(10, "XALPHA", ""), row(11, "UNIT_01", "")]);
    let dst = core(Vec::new());
    let target = [String::from("a"), "é".repeat(127)];
    let outcome = copy_between(
        (1, &src),
        (2, &dst),
        &[10, 11],
        &target,
        100,
        &mut PlacementGuard::new(),
    );
    assert_eq!(join_path(&target).len(), 256);
    assert!(
        outcome
            .items
            .iter()
            .all(|item| item.result == CopyResult::FolderPathTooLong)
    );
    assert!(dst.into_calls().is_empty());
}

/// Refusing a hidden row explains why its visible sibling was also refused.
#[test]
fn distinguishes_hidden_rows_from_visible_siblings() {
    let hidden = StrategySnapshot::new(
        11,
        12,
        50,
        false,
        moonproto::StrategyKind::CHART_WALL,
        "",
        Default::default(),
    );
    let src = core(vec![row(10, "XALPHA", ""), hidden]);
    let dst = core(Vec::new());
    let outcome = copy_between(
        (1, &src),
        (2, &dst),
        &[10, 11],
        &[],
        100,
        &mut PlacementGuard::new(),
    );
    assert_eq!(outcome.items[0].result, CopyResult::SiblingHidden);
    assert_eq!(outcome.items[1].result, CopyResult::HiddenKind);
    assert!(dst.into_calls().is_empty());
}
