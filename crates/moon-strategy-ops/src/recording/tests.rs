use super::RecordingCore;
use crate::{view::StrategyState, wire::StrategyWire};
use moonproto::{StrategyKind, StrategySnapshot};

/// A submitted list must remain pending until an echo confirms its rows and bumps both cursors.
#[test]
fn echo_confirms_rows_and_folders_once() {
    let core = RecordingCore::new(StrategyState {
        last_modified: 10,
        folders_last_modified: 20,
        ..StrategyState::default()
    });
    let row = StrategySnapshot::new(
        7,
        12,
        100,
        false,
        StrategyKind::from_ordinal(0),
        "dir/a",
        Default::default(),
    );
    core.sync_local_strategies_with_folders(vec![row], vec!["dir/a".into()])
        .unwrap();
    assert_eq!(core.with_view(|view| view.confirmed().count()), Some(0));
    core.echo();
    core.echo();
    assert_eq!(
        core.with_view(|view| (
            view.confirmed()
                .map(|row| row.strategy_id)
                .collect::<Vec<_>>(),
            view.folders().map(str::to_owned).collect::<Vec<_>>(),
            view.last_modified(),
            view.folders_last_modified(),
        )),
        Some((vec![7], vec!["dir/a".into()], 11, 21)),
    );
}

/// A rejected attempt stays in the recorder and never changes the confirmed fixture state.
#[test]
fn echo_ignores_a_rejected_sync() {
    let core = RecordingCore::new(StrategyState::default()).rejecting_sync();
    assert!(core.sync_local_folders(vec!["dir/a".into()]).is_err());
    core.echo();
    assert_eq!(
        core.with_view(|view| (view.folders().count(), view.folders_last_modified())),
        Some((0, 0))
    );
    assert_eq!(core.into_calls().len(), 1);
}
