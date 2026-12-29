use super::{CreateItem, RestoreStrategy, create_batch, create_batch_with_draw, restore};
use crate::{
    placement::PlacementGuard,
    recording::{
        RecordingCore, WireCall,
        golden::{core, fields, row, spec},
    },
    view::{OpenEdit, StrategyState},
};
use moonproto::{MoonTime, StrategyEditStatus, StrategyKind, StrategySnapshot};

/// Creating after a deletion must neither recycle the former top ID nor overflow on a full-width ID.
#[test]
fn create_after_top_id_deleted_and_with_full_width_ids() {
    for (live, deleted) in [(41, 42), (u64::MAX, 42)] {
        // The core's post-delete view no longer contains the deleted row.
        let wire = core(vec![row(live, "UNIT_01", "")]);
        let mut placements = PlacementGuard::new();
        placements.reserve_strategy_ids([deleted]);
        let result = create_batch(&wire, 1, &mut placements, 100, &[spec("UNIT_02", None)]);
        let [CreateItem::Queued(id)] = result.items.as_slice() else {
            panic!("expected a queued create");
        };
        assert!(![0, live, deleted].contains(id));
    }
}

/// Retry retired, live, zero, and repeated batch IDs without changing placement order.
#[test]
fn create_retries_reserved_ids_in_a_batch() {
    use crate::wire::StrategyWire;

    let wire = core(vec![row(41, "UNIT_01", ""), row(42, "UNIT_02", "")]);
    wire.delete(42, "").unwrap();
    wire.echo();
    let mut placements = PlacementGuard::new();
    placements.reserve_strategy_ids([42]);
    let mut draws = [42, 0, 41, u64::MAX, u64::MAX, 17].into_iter();
    let result = create_batch_with_draw(
        &wire,
        1,
        &mut placements,
        100,
        &[spec("UNIT_03", None), spec("UNIT_04", None)],
        || draws.next().unwrap(),
    );
    assert_eq!(
        result.items,
        [CreateItem::Queued(u64::MAX), CreateItem::Queued(17)]
    );
    let calls = wire.into_calls();
    let Some(WireCall::Sync { rows }) = calls.last() else {
        panic!("expected a full-list submission");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [41, u64::MAX, 17]
    );
}

/// Open edits from one submission retain their relative order after an unrelated full snapshot.
#[test]
fn pending_create_order_survives_a_full_with_equal_submission_times() {
    let before = core(vec![row(10, "UNIT_01", "")]);
    let mut placements = PlacementGuard::new();
    let mut draws = [u64::MAX, 21].into_iter();
    assert!(
        create_batch_with_draw(
            &before,
            1,
            &mut placements,
            100,
            &[spec("UNIT_02", None), spec("UNIT_03", None)],
            || draws.next().unwrap(),
        )
        .sync
        .queued()
    );
    let first = before.into_calls();
    let [WireCall::Sync { rows }] = first.as_slice() else {
        panic!("expected the first batch");
    };
    let after = RecordingCore::new(StrategyState {
        confirmed: vec![rows[0].clone()],
        open_edits: rows[1..]
            .iter()
            .map(|row| {
                (
                    row.strategy_id,
                    OpenEdit {
                        status: StrategyEditStatus::Pending,
                        submitted_at: MoonTime::from_unix_millis(100),
                        desired: row.clone(),
                    },
                )
            })
            .collect(),
        last_modified: 11,
        ..Default::default()
    });
    assert!(
        create_batch_with_draw(
            &after,
            1,
            &mut placements,
            101,
            &[spec("UNIT_04", None)],
            || 42
        )
        .sync
        .queued()
    );
    let second = after.into_calls();
    let [WireCall::Sync { rows }] = second.as_slice() else {
        panic!("expected the second batch");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [10, u64::MAX, 21, 42]
    );
}

/// Desktop create leaves a collision untouched so the caller can match its planned echo.
#[test]
fn create_keeps_the_caller_supplied_name() {
    let wire = core(vec![row(10, "UNIT_01", "")]);
    let result = create_batch(
        &wire,
        1,
        &mut PlacementGuard::new(),
        100,
        &[spec("UNIT_01", None)],
    );
    let [CreateItem::Queued(id)] = result.items.as_slice() else {
        panic!("expected a queued create");
    };
    assert!(![0, 10].contains(id));
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected a full-list submission");
    };
    assert_eq!(rows[1].strategy_id, *id);
    assert_eq!(rows[1].strategy_name(), Some("UNIT_01"));
}

/// Restore keeps the historical name even if a different strategy uses it.
#[test]
fn restore_keeps_the_historical_name() {
    let wire = core(vec![row(10, "UNIT_01", "")]);
    let result = restore(
        &wire,
        &mut PlacementGuard::new(),
        100,
        RestoreStrategy {
            id: 5,
            kind_ordinal: 0,
            folder_path: "",
            fields: &fields(&[("StrategyName", "UNIT_01")]),
        },
    );
    assert!(result.sync.queued());
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected a full-list submission");
    };
    assert_eq!(rows[1].strategy_id, 5);
    assert_eq!(rows[1].strategy_name(), Some("UNIT_01"));
}

/// Reject the overlong item and send the valid sibling with a nonzero ID.
#[test]
fn create_refuses_an_overlong_path_without_dropping_valid_siblings() {
    let wire = core(Vec::new());
    let mut invalid = spec("UNIT_01", None);
    invalid.folder_path = "é".repeat(128);
    let mut valid = spec("UNIT_02", None);
    valid.folder_path = format!("{}a", "é".repeat(127));
    let result = create_batch(&wire, 1, &mut PlacementGuard::new(), 100, &[invalid, valid]);
    let [CreateItem::FolderPathTooLong, CreateItem::Queued(id)] = result.items.as_slice() else {
        panic!("expected a folder refusal and a queued sibling");
    };
    assert_ne!(*id, 0);
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one submission for the valid row");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].strategy_id, *id);
    assert_eq!(rows[0].path.len(), 255);
    assert_eq!(rows[0].strategy_name(), Some("UNIT_02"));
}

/// A restore must inherit a populated core's format even when it differs from the empty-core default.
#[test]
fn restore_carries_the_confirmed_format_revision() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![StrategySnapshot::new(
            10,
            13,
            50,
            false,
            StrategyKind::from_ordinal(0),
            "",
            Default::default(),
        )],
        ..StrategyState::default()
    });
    let request = RestoreStrategy {
        id: 5,
        kind_ordinal: 0,
        folder_path: "",
        fields: &[],
    };
    assert!(
        restore(&core, &mut PlacementGuard::new(), 100, request)
            .sync
            .queued()
    );
    let calls = core.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one full-list submission")
    };
    assert_eq!(
        rows.iter()
            .find(|row| row.strategy_id == 5)
            .map(|row| row.strategy_ver),
        Some(13)
    );
}
