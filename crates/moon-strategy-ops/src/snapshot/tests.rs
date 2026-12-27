//! Snapshot carry through a deterministic recording wire.

use super::*;
use crate::{
    recording::{
        RecordingCore,
        golden::{core, golden, row},
    },
    view::StrategyState,
};

/// Snapshot carry sends the folder tree, sets both checks, then deletes every extra after confirmation.
#[test]
fn carry_snapshot() {
    let mut alpha = row(10, "alpha", "dir/a");
    alpha.checked = true;
    let beta = row(20, "beta", "");
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![
            alpha.clone(),
            row(30, "gamma", ""),
            beta.clone(),
            row(40, "delta", ""),
        ],
        folders: vec!["dir".into(), "dir/a".into()],
        folders_last_modified: 11,
        last_modified: 10,
        ..StrategyState::default()
    })
    .with_snapshot_echo();
    let set = StrategySet {
        strategies: vec![alpha, beta],
        folders: vec!["dir".into(), "dir/a".into(), "dir/empty".into()],
    };
    assert_eq!(
        write_on(&core, &set, Duration::ZERO, &|| false)
            .expect("installed rows and deleted extras confirmed synchronously"),
        Carried {
            written: 2,
            deleted: 2
        },
    );
    assert_eq!(
        core.with_view(|view| view.folders().map(str::to_owned).collect::<Vec<_>>()),
        Some(set.folders)
    );
    golden("carry_snapshot", core);
}

/// A checked row must be acknowledged, and an echo from the old path cannot confirm a move.
#[test]
fn rejects_stale_rows_or_unacknowledged_checks() {
    let mut desired = row(10, "alpha", "dir/a");
    desired.checked = true;
    let other = row(20, "beta", "");
    let unchecked = row(10, "alpha", "dir/a");
    let mut wrong_path = row(10, "alpha", "dir/b");
    wrong_path.checked = true;
    let set = StrategySet {
        strategies: vec![desired.clone(), other.clone()],
        folders: Vec::new(),
    };
    for rows in [vec![unchecked, other.clone()], vec![wrong_path, other]] {
        let wire = core(rows);
        assert!(write_on(&wire, &set, Duration::ZERO, &|| false).is_err());
        assert!(
            !wire
                .into_calls()
                .iter()
                .any(|call| matches!(call, crate::recording::WireCall::Delete { .. }))
        );
    }
}

/// A destination can publish the carried rows in a different order with defaults omitted.
#[test]
fn accepts_normalized_fields_and_destination_order() {
    let normalized = row(10, "XALPHA", "dir/a");
    let mut desired = normalized.clone();
    desired
        .fields
        .insert("OrderSize", moonproto::FieldValue::Int32(0));
    let other = row(20, "UNIT_01", "");
    let wire = core(vec![other.clone(), normalized]);
    let set = StrategySet {
        strategies: vec![desired, other],
        folders: Vec::new(),
    };
    assert_eq!(
        write_on(&wire, &set, Duration::ZERO, &|| false).unwrap(),
        Carried {
            written: 2,
            deleted: 0
        }
    );
}

/// Default strategies with matching IDs and paths cannot confirm a different strategy kind.
#[test]
fn rejects_matching_ids_and_paths_with_the_wrong_kind() {
    let wire = core(vec![row(10, "UNIT_01", "dir/a")]);
    let set = StrategySet {
        strategies: vec![StrategySnapshot::new(
            10,
            12,
            50,
            false,
            moonproto::StrategyKind::CHART_WALL,
            "dir/a",
            Default::default(),
        )],
        folders: Vec::new(),
    };
    assert!(write_on(&wire, &set, Duration::ZERO, &|| false).is_err());
    assert!(matches!(
        wire.into_calls().as_slice(),
        [crate::recording::WireCall::Sync { .. }]
    ));
}

/// Versioned folder confirmation follows MoonProto's Unicode case-insensitive keys.
#[test]
fn accepts_a_different_case_in_the_confirmed_folder_tree() {
    let desired = row(10, "UNIT_01", "dir/a");
    let wire = RecordingCore::new(StrategyState {
        confirmed: vec![desired.clone()],
        folders: vec!["DIR".into(), "DIR/A".into(), "DIR/É".into(), "EXTRA".into()],
        last_modified: 10,
        folders_last_modified: 11,
        ..Default::default()
    });
    let set = StrategySet {
        strategies: vec![desired],
        folders: vec!["dir".into(), "dir/a".into(), "dir/é".into()],
    };
    assert_eq!(
        write_on(&wire, &set, Duration::ZERO, &|| false).unwrap(),
        Carried {
            written: 1,
            deleted: 0
        }
    );
}

/// A versioned destination must publish a source-only empty folder before confirming.
#[test]
fn requires_confirmation_of_source_only_empty_folders() {
    let state = StrategyState {
        confirmed: vec![row(10, "XALPHA", "dir/a")],
        folders: vec!["dir".into(), "dir/a".into()],
        folders_last_modified: 11,
        last_modified: 10,
        ..Default::default()
    };
    let set = StrategySet {
        strategies: state.confirmed.clone(),
        folders: vec!["dir".into(), "dir/a".into(), "dir/empty".into()],
    };
    let stale = RecordingCore::new(state.clone());
    assert!(write_on(&stale, &set, Duration::ZERO, &|| false).is_err());
    let echoing = RecordingCore::new(state).with_snapshot_echo();
    assert_eq!(
        write_on(&echoing, &set, Duration::ZERO, &|| false).unwrap(),
        Carried {
            written: 1,
            deleted: 0
        }
    );
}
/// New checked rows need a row echo before the checked delta can be accepted.
#[test]
fn waits_for_new_rows_and_confirmed_checks_before_deleting_extras() {
    let wire = core(vec![row(30, "UNIT_01", "")]).with_snapshot_echo();
    let mut desired = row(10, "XALPHA", "dir/a");
    desired.checked = true;
    let set = StrategySet {
        strategies: vec![desired],
        folders: Vec::new(),
    };
    assert_eq!(
        write_on(&wire, &set, Duration::ZERO, &|| false).unwrap(),
        Carried {
            written: 1,
            deleted: 1
        }
    );
    wire.with_view(|view| {
        assert_eq!(view.confirmed_checked(10), Some(true));
        assert_eq!(view.confirmed().count(), 1);
    })
    .unwrap();
}

/// Queue failures list every refused ID, including those after the first rejection.
#[test]
fn aggregates_refusals_per_strategy() {
    let set = StrategySet {
        strategies: vec![row(10, "XALPHA", ""), row(20, "UNIT_01", "")],
        folders: Vec::new(),
    };
    let checks = core(Vec::new()).with_snapshot_echo().rejecting_checks();
    let error = write_on(&checks, &set, Duration::ZERO, &|| false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("10:") && error.contains("20:"), "{error}");

    let deletes = core(vec![row(30, "UNIT_02", ""), row(40, "UNIT_03", "")])
        .with_snapshot_echo()
        .rejecting_deletes();
    let error = write_on(&deletes, &set, Duration::ZERO, &|| false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("30:") && error.contains("40:"), "{error}");
}

#[test]
fn cancellation_after_the_checks_preserves_destination_only_strategies() {
    let wire = core(vec![row(30, "extra", "")]).with_snapshot_echo();
    let mut wanted = row(10, "moved", "");
    wanted.checked = true;
    let set = StrategySet {
        strategies: vec![wanted],
        folders: Vec::new(),
    };
    assert!(write_on(&wire, &set, Duration::ZERO, &|| true).is_err());
    let after_checks = || {
        wire.with_view(|v| v.confirmed_checked(10) == Some(true))
            .unwrap()
    };
    assert!(write_on(&wire, &set, Duration::ZERO, &after_checks).is_err());
    use crate::recording::WireCall::*;
    assert!(matches!(
        wire.into_calls().as_slice(),
        [Sync { .. }, SetChecked { .. }, SendCheckedDelta]
    ));
}
