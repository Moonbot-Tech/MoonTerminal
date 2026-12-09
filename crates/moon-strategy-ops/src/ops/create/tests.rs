use super::{RestoreStrategy, restore};
use crate::{
    placement::PlacementGuard,
    recording::{RecordingCore, WireCall},
    view::StrategyState,
};
use moonproto::{StrategyKind, StrategySnapshot};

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
