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
