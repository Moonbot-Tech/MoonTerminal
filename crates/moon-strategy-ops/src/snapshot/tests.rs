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
        write_on(&core, &set, Duration::ZERO)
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

/// Matching identities and paths alone are not proof of an accepted strategy set.
#[test]
fn rejects_stale_rows_or_unacknowledged_checks() {
    let mut desired = row(10, "alpha", "dir/a");
    desired.checked = true;
    let other = row(20, "beta", "");
    let unchecked = row(10, "alpha", "dir/a");
    let wrong_fields = row(10, "old alpha", "dir/a");
    let set = StrategySet {
        strategies: vec![desired.clone(), other.clone()],
        folders: Vec::new(),
    };
    for rows in [
        vec![unchecked, other.clone()],
        vec![wrong_fields, other.clone()],
        vec![other.clone(), desired],
    ] {
        let wire = core(rows);
        assert!(write_on(&wire, &set, Duration::ZERO).is_err());
        assert!(
            !wire
                .into_calls()
                .iter()
                .any(|call| matches!(call, crate::recording::WireCall::Delete { .. }))
        );
    }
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
        write_on(&wire, &set, Duration::ZERO).unwrap(),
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
    let error = write_on(&checks, &set, Duration::ZERO)
        .unwrap_err()
        .to_string();
    assert!(error.contains("10:") && error.contains("20:"), "{error}");

    let deletes = core(vec![row(30, "UNIT_02", ""), row(40, "UNIT_03", "")])
        .with_snapshot_echo()
        .rejecting_deletes();
    let error = write_on(&deletes, &set, Duration::ZERO)
        .unwrap_err()
        .to_string();
    assert!(error.contains("30:") && error.contains("40:"), "{error}");
}
