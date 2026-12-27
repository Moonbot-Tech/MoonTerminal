use super::DeleteTarget;
use crate::{
    placement::PlacementGuard,
    recording::{RecordingCore, WireCall, golden::row},
    view::{OpenEdit, StrategyState},
};

/// Only the target row matters. A move of that row can still be awaiting its echo.
#[test]
fn deletion_checks_the_specific_row_and_carries_its_requested_root() {
    let original = row(10, "alpha", "dir/a");
    let target = DeleteTarget {
        id: 10,
        name: "alpha".into(),
        folder_path: "dir/a".into(),
        last_edit_ms: original.last_edit_time().unix_millis(),
    };
    let make = |id| {
        RecordingCore::new(StrategyState {
            confirmed: vec![original.clone(), row(20, "beta", "")],
            open_edits: [(
                id,
                OpenEdit {
                    submitted_at: original.last_edit_time(),
                    desired: row(id, "moved", "dir/b"),
                },
            )]
            .into(),
            active_strategy_ids: Some(vec![].into()),
            ..StrategyState::default()
        })
    };
    let guard = PlacementGuard::new();
    let core = make(10);
    assert!(target.submit(&core, &guard, "dir").is_err());
    assert!(core.into_calls().is_empty());

    let core = make(20);
    let mut changed = target.clone();
    changed.last_edit_ms += 1;
    assert!(changed.submit(&core, &guard, "dir").is_err());
    target.submit(&core, &guard, "dir").unwrap();
    target.submit(&core, &guard, "a//b").unwrap();
    assert!(matches!(core.into_calls().as_slice(), [
        WireCall::Delete{strategy_id:10, folder_path:root},
        WireCall::Delete{strategy_id:10, folder_path:invalid},
    ] if root == "dir" && invalid.is_empty()));
}

/// Unsorted authoritative membership still prevents a running strategy from being deleted.
#[test]
fn finds_an_active_strategy_in_unsorted_membership() {
    use super::{ActivitySource, strategy_is_active};

    assert_eq!(
        strategy_is_active(Some(&[30, 20, 10]), Some(true), 10),
        (Some(true), ActivitySource::Members)
    );
}

/// A staged uncheck alone does not permit deletion, even when the row is stopped.
#[test]
fn requires_an_acknowledged_uncheck_before_deleting() {
    let mut state = StrategyState {
        confirmed: vec![crate::recording::golden::row(10, "XALPHA", "")],
        acknowledged_checks: [(10, true)].into(),
        active_strategy_ids: Some(vec![].into()),
        ..Default::default()
    };
    let wire = RecordingCore::new(state.clone());
    assert!(super::delete_stopped(&wire, 10).unwrap_err().stop_first);
    assert!(wire.into_calls().is_empty());

    state.acknowledged_checks.insert(10, false);
    let acknowledged = RecordingCore::new(state);
    super::delete_stopped(&acknowledged, 10).unwrap();
    assert!(matches!(
        acknowledged.into_calls().as_slice(),
        [WireCall::Delete {
            strategy_id: 10,
            ..
        }]
    ));
}

/// RecordingCore leaves the SDK snapshot unchanged until echo(), including its open edits.
#[test]
fn a_queued_move_blocks_delete_on_the_old_placement() {
    use crate::ops::{edit::edit_fields, folders::move_strategies};
    let state = StrategyState {
        confirmed: vec![row(10, "A", "old"), row(20, "B", ""), row(30, "C", "")],
        active_strategy_ids: Some(vec![].into()),
        ..StrategyState::default()
    };
    let target = |id, name: &str, path: &str, last_edit_ms| DeleteTarget {
        id,
        name: name.into(),
        folder_path: path.into(),
        last_edit_ms,
    };
    let mut guard = PlacementGuard::new();
    let core = RecordingCore::new(state.clone());
    assert!(
        move_strategies(&core, &mut guard, 100, &[(10, "new".into())], None)
            .sync
            .queued()
    );
    let edits = [(20, vec![("Comment".into(), "updated".into())])];
    assert!(
        edit_fields(&core, &mut guard, 101, &edits, false)
            .sync
            .queued()
    );
    assert!(
        target(10, "A", "old", 50)
            .submit(&core, &guard, "")
            .is_err()
    );
    assert!(target(20, "B", "", 50).submit(&core, &guard, "").is_err());
    target(30, "C", "", 50).submit(&core, &guard, "").unwrap();
    core.echo();
    target(20, "B", "", 101).submit(&core, &guard, "").unwrap();
    let rejected = RecordingCore::new(state).rejecting_sync();
    let mut guard = PlacementGuard::new();
    assert!(
        !edit_fields(&rejected, &mut guard, 101, &edits, false)
            .sync
            .queued()
    );
    target(20, "B", "", 50)
        .submit(&rejected, &guard, "")
        .unwrap();
}
