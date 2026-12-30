//! Verify strategy wire calls and local origin tracking through the moon-core adapters.

use moon_strategy_ops::{
    recording::{
        RecordingCore,
        golden::{core, edit_time, fields, golden, row},
    },
    view::StrategyState,
};
use moonproto::{FieldValue, StrategyKind, StrategySnapshot};

use super::super::*;

const NOW: u64 = 100;
const CORE: u64 = 1;

/// Two running strategies and a stopped sibling are enough to expose unintended starts and stops.
fn running_pair() -> StrategyState {
    let mut target = row(10, "alpha", "");
    let mut other = row(20, "beta", "");
    target.checked = true;
    other.checked = true;
    StrategyState {
        confirmed: vec![target, other, row(30, "gamma", "")],
        active_strategy_ids: Some(vec![10, 20].into()),
        strategies_running: Some(true),
        ..Default::default()
    }
}

/// Start with a current catalogue and no outstanding commands.
fn ready_selection() -> SelectionGuard {
    SelectionGuard {
        full: true,
        ..Default::default()
    }
}

/// An automatic reapply must neither answer a user's Start nor lose its pending receipt.
#[test]
fn automatic_disable_preserves_the_manual_start_receipt() {
    let wire = RecordingCore::new(running_pair());
    let mut guard = ready_selection();
    let manual = moon_strategy_ops::recording::START_REQUEST_UID + 1;
    guard.sent_start_stop(Some(manual), true);
    assert_eq!(
        disable_running_strategy(&wire, &mut guard, 10, &[10, 20]).unwrap(),
        StrategyDisable::Submitted { unchecked: true }
    );
    assert_eq!(
        guard.observe_start_stop_ack(
            moon_strategy_ops::recording::START_REQUEST_UID,
            Some(true),
            Some(&[20])
        ),
        None
    );
    assert!(
        guard.disabling.is_none(),
        "the auto receipt settled its own latch"
    );
    assert_eq!(
        guard.observe_start_stop_ack(manual, Some(true), Some(&[20])),
        Some(true)
    );
}

/// The wire deliberately keeps publishing the old snapshot after enqueue. A purge
/// must not undo an in-flight Stop or apply someone else's staged checkbox.
#[test]
fn purge_waits_for_current_selection_and_other_queued_actions() {
    let wire = RecordingCore::new(running_pair());
    let mut guard = SelectionGuard::default();
    let disable =
        |guard: &mut SelectionGuard| disable_running_strategy(&wire, guard, 10, &[10, 20]).unwrap();
    assert_eq!(disable(&mut guard), StrategyDisable::AwaitingSnapshot);
    guard.observe_checks(&wire, true);
    handle_strategies_action(&wire, &mut guard, CORE, &[], Some(false));
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);
    guard.observe_runtime(true, Some(&[10, 20]));
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);
    guard.observe_runtime(false, Some(&[]));
    handle_strategies_action(&wire, &mut guard, CORE, &[(20, false)], None);
    guard.observe_checks(&wire, false);
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);
    let mut updated = running_pair();
    updated.confirmed[1].checked = false;
    guard.observe_checks(&RecordingCore::new(updated), false);
    assert_eq!(
        disable(&mut guard),
        StrategyDisable::Submitted { unchecked: true }
    );
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);
    assert_eq!(
        wire.into_calls()
            .iter()
            .filter(|call| matches!(call, moon_strategy_ops::recording::WireCall::Start))
            .count(),
        1
    );
}

/// Resuming can retain stale checks. A full catalogue alone cannot qualify them,
/// and an unchanged manual Start may receive no new runtime packet.
#[test]
fn purge_after_resume_requires_fresh_checks_and_catalogue() {
    let wire = RecordingCore::new(running_pair());
    let mut guard = ready_selection();
    guard.connection_changed();
    guard.observe_checks(&wire, true);
    assert_eq!(
        disable_running_strategy(&wire, &mut guard, 10, &[10, 20]).unwrap(),
        StrategyDisable::AwaitingSnapshot
    );
    guard.checks_synced();
    handle_strategies_action(&wire, &mut guard, CORE, &[], Some(true));
    assert_eq!(
        disable_running_strategy(&wire, &mut guard, 10, &[10, 20]).unwrap(),
        StrategyDisable::Submitted { unchecked: true }
    );
}

/// A checked delta alone leaves the target running. Reapplying must also work after a
/// previous attempt already cleared its checkbox.
#[test]
fn purge_reapplies_the_selection_without_the_target() {
    use moon_strategy_ops::recording::WireCall;
    for checked in [true, false] {
        let mut state = running_pair();
        state.confirmed[0].checked = checked;
        let wire = RecordingCore::new(state);
        assert_eq!(
            disable_running_strategy(&wire, &mut ready_selection(), 10, &[10, 20]).unwrap(),
            StrategyDisable::Submitted { unchecked: checked }
        );
        let calls = wire.into_calls();
        if checked {
            assert!(matches!(
                calls.as_slice(),
                [
                    WireCall::SetChecked {
                        strategy_id: 10,
                        checked: false
                    },
                    WireCall::Start,
                ]
            ));
        } else {
            assert!(matches!(calls.as_slice(), [WireCall::Start]));
        }
    }
}

/// A global reapply must never pick up someone else's edit or stop the last strategy.
#[test]
fn purge_refuses_unsafe_reapply_without_staging_anything() {
    let refuse = |state, ids: &[u64]| {
        let wire = RecordingCore::new(state);
        assert_eq!(
            disable_running_strategy(&wire, &mut ready_selection(), 10, ids).unwrap(),
            StrategyDisable::Conflict
        );
        assert!(wire.into_calls().is_empty());
    };
    let ids = &[10, 20];
    let mut state = running_pair();
    state.confirmed[1].checked = false;
    refuse(state, ids);
    let mut state = running_pair();
    state.confirmed[2].checked = true;
    refuse(state, ids);
    let mut state = running_pair();
    state.acknowledged_checks.insert(20, false);
    refuse(state, ids);
    let mut state = running_pair();
    state.confirmed.remove(1);
    refuse(state, ids);
    let mut state = running_pair();
    state.active_strategy_ids = None;
    refuse(state, ids);
    refuse(running_pair(), &[10, 30]);
    let mut state = running_pair();
    state.active_strategy_ids = Some(vec![10].into());
    state.confirmed[1].checked = false;
    let wire = RecordingCore::new(state);
    assert_eq!(
        disable_running_strategy(&wire, &mut ready_selection(), 10, &[10]).unwrap(),
        StrategyDisable::LastActive
    );
    assert!(wire.into_calls().is_empty());
}

/// An uncheck that failed to queue must never be followed by Start.
#[test]
fn purge_aborts_when_the_runtime_rejects_the_uncheck() {
    let wire = RecordingCore::new(running_pair()).rejecting_checks();
    assert!(disable_running_strategy(&wire, &mut ready_selection(), 10, &[10, 20]).is_err());
    assert!(matches!(
        wire.into_calls().as_slice(),
        [moon_strategy_ops::recording::WireCall::SetChecked {
            strategy_id: 10,
            checked: false
        }]
    ));
}

/// Reallocating the ID would break historical joins, and restoring checked could start trading.
#[test]
fn restore() {
    let core = core(vec![row(10, "alpha", "")]);
    assert!(handle_restore(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        RestoreStrategy {
            id: 5,
            kind_ordinal: 0,
            folder_path: "dir/a",
            fields: &fields(&[("StrategyName", "beta")]),
        }
    ));
    golden("restore", core);
}

/// Automation starts the engine without staging or sending any checkbox changes.
#[test]
fn automation_trading_start() {
    let core = core(vec![row(10, "alpha", "")]);
    crate::automation::submit_trading(&core, true).expect("queue Trading start");
    golden("automation_trading_start", core);
}

/// A timeout on the row being removed must not strand it, or bypass a sibling's open edit.
#[test]
fn purge_disable_exempts_only_a_timed_out_edit_on_the_target() {
    use moon_strategy_ops::{recording::WireCall, view::OpenEdit};
    use moonproto::{MoonTime, StrategyEditStatus};

    let edit = |id, status| OpenEdit {
        status,
        submitted_at: MoonTime::from_unix_millis(100),
        desired: row(id, "changed", ""),
    };
    let disable = |state| {
        let wire = RecordingCore::new(state);
        let reply = disable_running_strategy(&wire, &mut ready_selection(), 10, &[10, 20]).unwrap();
        (reply, wire.into_calls())
    };
    let mut state = running_pair();
    state
        .open_edits
        .insert(10, edit(10, StrategyEditStatus::Pending));
    let (reply, calls) = disable(state.clone());
    assert_eq!(reply, StrategyDisable::Conflict);
    assert!(calls.is_empty());

    state
        .open_edits
        .insert(10, edit(10, StrategyEditStatus::TimedOut));
    let (reply, calls) = disable(state.clone());
    assert_eq!(reply, StrategyDisable::Submitted { unchecked: true });
    assert!(matches!(
        calls.as_slice(),
        [
            WireCall::SetChecked {
                strategy_id: 10,
                checked: false
            },
            WireCall::Start,
        ]
    ));

    state
        .open_edits
        .insert(20, edit(20, StrategyEditStatus::Pending));
    let (reply, calls) = disable(state);
    assert_eq!(reply, StrategyDisable::Conflict);
    assert!(calls.is_empty());
}

/// A timeout permits deleting the stopped sibling, but a global Start still needs a settled set.
#[test]
fn a_timed_out_edit_blocks_reapply_until_the_delete_echo() {
    use moon_strategy_ops::view::OpenEdit;
    use moonproto::{MoonTime, StrategyEditStatus};

    let mut state = running_pair();
    state.open_edits.insert(
        30,
        OpenEdit {
            status: StrategyEditStatus::TimedOut,
            submitted_at: MoonTime::from_unix_millis(100),
            desired: row(30, "changed", ""),
        },
    );
    let wire = RecordingCore::new(state);
    let target = DeleteTarget {
        id: 30,
        name: "gamma".into(),
        folder_path: String::new(),
        last_edit_ms: 50,
    };
    handle_delete(&wire, &target, &PlacementGuard::new(), "").unwrap();
    let mut guard = ready_selection();
    assert_eq!(
        disable_running_strategy(&wire, &mut guard, 10, &[10, 20]).unwrap(),
        StrategyDisable::Conflict
    );
    wire.echo();
    assert_eq!(
        disable_running_strategy(&wire, &mut guard, 10, &[10, 20]).unwrap(),
        StrategyDisable::Submitted { unchecked: true }
    );
}

/// Empty folders use the zero-ID deletion with no whole-tree replacement.
#[test]
fn empty_folder_delete() {
    let core = core(vec![row(10, "alpha", "dir/a")]);
    handle_delete_folder(&core, "dir/c").expect("empty folder delete");
    assert!(matches!(
        core.into_calls().as_slice(),
        [moon_strategy_ops::recording::WireCall::Delete { strategy_id: 0, folder_path }]
            if folder_path == "dir/c"
    ));
}

/// A simultaneous update to a previously held row must not inherit a paste's origin.
#[test]
fn marks_only_the_newly_queued_ids_as_local() {
    use moon_strategy_ops::recording::{WireCall, golden::spec};
    for accepted in [true, false] {
        let wire = core(vec![row(10, "alpha", "")]);
        let wire = if accepted {
            wire
        } else {
            wire.rejecting_sync()
        };
        let mut local = LocalStratEdits::new();
        let result = handle_create(
            &wire,
            CORE,
            &mut PlacementGuard::new(),
            NOW,
            &[spec("beta", None)],
            &mut local,
        );
        assert!(!local.is_local(10));
        let calls = wire.into_calls();
        let [WireCall::Sync { rows }] = calls.as_slice() else {
            panic!("one batch")
        };
        let id = rows[1].strategy_id;
        assert_eq!(local.is_local(id), accepted);
        assert_eq!(rows[1].last_date, result.last_date);
        let expected = if accepted {
            ops::create::CreateItem::Queued(id)
        } else {
            ops::create::CreateItem::Rejected(id)
        };
        assert_eq!(result.items, [expected]);
    }
}

/// Only rows with applied fields claim local origin, and only after a successful submission.
#[test]
fn marks_only_queued_edits_as_local() {
    let alpha = row(10, "alpha", "");
    let beta = row(20, "beta", "");
    let mut numeric_fields = beta.fields.clone();
    numeric_fields.insert("OrderSize", FieldValue::Int32(5));
    let beta = StrategySnapshot::new(
        20,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        "",
        numeric_fields,
    );
    let edits = [
        (10, fields(&[("StrategyName", "new alpha")])),
        (20, fields(&[("OrderSize", "invalid")])),
        (30, fields(&[("StrategyName", "missing")])),
    ];
    let mut local = LocalStratEdits::new();
    let mut guard = PlacementGuard::new();
    let rejected = core(vec![alpha.clone(), beta.clone()]).rejecting_sync();
    handle_edit_fields(
        &rejected,
        CORE,
        &mut guard,
        &edit_time(NOW),
        &edits,
        false,
        &mut local,
    );
    assert!(!local.is_local(10));

    let accepted = RecordingCore::new(StrategyState {
        confirmed: vec![alpha, beta],
        ..Default::default()
    });
    handle_edit_fields(
        &accepted,
        CORE,
        &mut guard,
        &edit_time(NOW),
        &edits,
        false,
        &mut local,
    );
    assert!(local.is_local(10));
    assert!(!local.is_local(20));
    assert!(!local.is_local(30));
}

/// Only the core's receipt for this connection's LATEST Start/Stop settles the stop latch (MoonBot
/// 7.74 F6+); a receipt for another request UID changes nothing, and a matching receipt still
/// keeps the latch while the published state says the engine runs.
#[test]
fn a_matching_start_stop_receipt_settles_the_latch_and_others_are_ignored() {
    use moon_strategy_ops::recording::STOP_REQUEST_UID;
    let wire = RecordingCore::new(running_pair());
    let mut guard = ready_selection();
    guard.checks_synced();
    handle_strategies_action(&wire, &mut guard, CORE, &[], Some(false));
    let disable =
        |guard: &mut SelectionGuard| disable_running_strategy(&wire, guard, 10, &[10, 20]).unwrap();
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);

    assert_eq!(
        guard.observe_start_stop_ack(STOP_REQUEST_UID + 1, Some(false), Some(&[])),
        None
    );
    assert_eq!(
        disable(&mut guard),
        StrategyDisable::Conflict,
        "foreign receipt"
    );

    // Matched, but the published state still runs: the latch stays, the UID is spent.
    assert_eq!(
        guard.observe_start_stop_ack(STOP_REQUEST_UID, Some(true), Some(&[10, 20])),
        Some(false)
    );
    assert_eq!(disable(&mut guard), StrategyDisable::Conflict);
    assert_eq!(
        guard.observe_start_stop_ack(STOP_REQUEST_UID, Some(false), Some(&[])),
        None
    );

    // A fresh Stop whose receipt arrives with the engine stopped releases the latch.
    handle_strategies_action(&wire, &mut guard, CORE, &[], Some(false));
    assert_eq!(
        guard.observe_start_stop_ack(STOP_REQUEST_UID, Some(false), Some(&[])),
        Some(false)
    );
    assert!(!guard.stopping);
}
