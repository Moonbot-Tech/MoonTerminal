use super::{CreateItem, RestoreStrategy, create_batch, restore};
use crate::{
    placement::PlacementGuard,
    recording::{
        RecordingCore, WireCall,
        golden::{core, fields, row, spec},
    },
    view::StrategyState,
};
use moonproto::{StrategyKind, StrategySnapshot};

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
    assert_eq!(result.items, [CreateItem::Queued(11)]);
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected a full-list submission");
    };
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

/// Reject the overlong item and send the valid sibling with the first free ID.
#[test]
fn create_refuses_an_overlong_path_without_dropping_valid_siblings() {
    let wire = core(Vec::new());
    let mut invalid = spec("UNIT_01", None);
    invalid.folder_path = "é".repeat(128);
    let mut valid = spec("UNIT_02", None);
    valid.folder_path = format!("{}a", "é".repeat(127));
    let result = create_batch(&wire, 1, &mut PlacementGuard::new(), 100, &[invalid, valid]);
    assert_eq!(
        result.items,
        [CreateItem::FolderPathTooLong, CreateItem::Queued(1)]
    );
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one submission for the valid row");
    };
    assert_eq!(rows.len(), 1);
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
