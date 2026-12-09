use super::delete_if_unchanged;
use crate::{
    ops::folders::move_strategies,
    placement::PlacementGuard,
    recording::{RecordingCore, WireCall},
    view::StrategyState,
};
use moonproto::{StrategyKind, StrategySnapshot};

/// Dropping the shadow update after a successful sync would let a stale conditional delete through
/// before the core confirms the row's new folder.
#[test]
fn a_queued_move_blocks_delete_on_the_old_placement() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![StrategySnapshot::new(
            10,
            12,
            50,
            false,
            StrategyKind::from_ordinal(0),
            "dir/a",
            Default::default(),
        )],
        active_strategy_ids: Some(vec![].into()),
        last_modified: 10,
        ..StrategyState::default()
    });
    let mut placements = PlacementGuard::new();
    assert!(
        move_strategies(&core, &mut placements, 100, &[(10, "dir/b".into())], None)
            .sync
            .queued()
    );
    assert!(delete_if_unchanged(&core, &mut placements, 10, vec![(10, "dir/a".into())]).is_none());
    assert!(matches!(
        core.into_calls().as_slice(),
        [WireCall::Sync { .. }]
    ));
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
