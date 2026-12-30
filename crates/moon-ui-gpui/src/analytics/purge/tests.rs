//! Purge confirmation wording and ownership across waits. Explicit imports: the parent
//! re-exports `gpui::*`, whose own `test` would shadow the built-in attribute.

use moon_core::feed::{StrategyDisable, StrategyRow};

use super::{DisableWait, PurgeFail, PurgeMode, purge_core_visible, purge_summary_lines};

/// Extract one method from the `PurgeRun` implementation up to the next documented method.
///
/// Args:
///     src: Full purge module source.
///     anchor: Unique method signature fragment.
///
/// Returns:
///     The method source including its signature and body.
fn purge_run_method<'a>(src: &'a str, anchor: &str) -> &'a str {
    src.split(anchor)
        .nth(1)
        .and_then(|tail| tail.split("\n    ///").next())
        .expect("PurgeRun method must exist")
}

/// Removing the guard before `Ready -> Running` would let a dialog opened on core A dispatch its
/// destructive sequence after Auto ownership switches to core B.
#[test]
fn workspace_switch_before_confirm_refuses_purge_without_dispatch() {
    assert!(purge_core_visible(None, 11));
    assert!(purge_core_visible(Some(&[11]), 11));
    assert!(!purge_core_visible(Some(&[22]), 11));

    let src = include_str!("../purge.rs");
    let confirm = src
        .split("fn confirm_purge(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("purge confirmation must exist");
    let guard = confirm
        .find("if !purge_core_visible(workspace, core_uid)")
        .expect("confirmation must revalidate its captured core");
    let running = confirm
        .find("op.state = PurgeState::Running(mode.steps()[0])")
        .expect("confirmation must still start the sequence");
    assert!(guard < running, "scope refusal must precede Running");
    assert!(confirm[guard..running].contains("PurgeState::CountFailed"));
    assert!(!confirm[..running].contains("cx.spawn(async move"));
}

/// Every continuation must revalidate its owner, including after an await.
#[test]
fn every_continuation_checks_the_original_authority() {
    assert!(!purge_core_visible(Some(&[22]), 11));

    let src = include_str!("../purge.rs");
    let guarded = [
        "fn open_step(",
        "async fn rec_ids(",
        "fn send<",
        "async fn await_rows_gone(",
        "async fn await_strategy(",
    ];
    for anchor in guarded {
        assert!(
            purge_run_method(src, anchor).contains("self.guard_current(cx, step)?;"),
            "{anchor} must revalidate the live workspace before it advances"
        );
    }

    let guard = purge_run_method(src, "fn guard_current(");
    assert!(guard.contains("backend.strategy_group_allows(group, self.core_uid)"));
    assert!(guard.contains("purge_core_visible(view.action_core_ids(), self.core_uid)"));
    assert!(guard.contains("PurgeFail::TargetChanged"));
    assert!(guard.contains("op.seq != self.seq"));
}

#[test]
fn a_confirmed_purge_stays_with_one_revision_and_process() {
    use super::{ConfirmedStrategy, PurgeStep};
    use moon_core::feed::FeedMsg;
    let mut core = moon_core::session::store::CoreData::new();
    core.apply(FeedMsg::Strategies(vec![strategy(7, "root")]));
    core.strategies[0].checked = true;
    let target = ConfirmedStrategy {
        group: Some("desk".into()),
        connection: (core.operation_incarnation(), core.conn_epoch),
        row: core.strategies[0].delete_target(),
    };
    core.apply(FeedMsg::StrategiesRetained(vec![strategy(7, "root")]));
    assert_eq!(
        target.check(&core, PurgeStep::Disable),
        Err(PurgeFail::CoreLost)
    );
    core.apply(FeedMsg::Strategies(vec![strategy(7, "root")]));
    assert_eq!(target.check(&core, PurgeStep::Disable), Ok(()));
    core.strategies[0].last_edit_ms += 1;
    assert_eq!(
        target.check(&core, PurgeStep::Delete),
        Err(PurgeFail::TargetChanged)
    );
    core.strategies[0].last_edit_ms -= 1;
    assert_eq!(
        target.check(&core, PurgeStep::Rows),
        Err(PurgeFail::TargetChanged)
    );
    core.strategies.clear();
    assert_eq!(target.check(&core, PurgeStep::Rows), Ok(()));
    core.apply(FeedMsg::CoreProcessRestarted);
    assert_eq!(
        target.check(&core, PurgeStep::Rows),
        Err(PurgeFail::CoreLost)
    );
}

/// Treating every open edit as pending would block a purge even after the edit timed out.
#[test]
fn only_a_pending_edit_of_the_confirmed_strategy_blocks_purge() {
    use super::{ConfirmedStrategy, PurgeStep};
    use moon_core::feed::{FeedMsg, StrategyEditPhase, StrategyEditRow, StrategyEditSnapshot};

    for (id, phase, expected) in [
        (7, StrategyEditPhase::Pending, Err(PurgeFail::TargetChanged)),
        (7, StrategyEditPhase::TimedOut, Ok(())),
        (8, StrategyEditPhase::Pending, Ok(())),
        (8, StrategyEditPhase::TimedOut, Ok(())),
    ] {
        let mut core = moon_core::session::store::CoreData::new();
        core.apply(FeedMsg::Strategies(vec![strategy(7, ""), strategy(8, "")]));
        let target = ConfirmedStrategy {
            group: None,
            connection: (core.operation_incarnation(), core.conn_epoch),
            row: core.strategies[0].delete_target(),
        };
        core.apply(FeedMsg::StrategyEdits(StrategyEditSnapshot {
            open: vec![StrategyEditRow {
                id,
                phase,
                submitted_at_ms: 1,
                fields: vec![("Comment".into(), "draft".into())],
            }],
            resolved: vec![],
        }));

        let disable = target.check(&core, PurgeStep::Disable);
        let delete = target.check(&core, PurgeStep::Delete);
        core.apply(FeedMsg::Strategies(vec![strategy(8, "")]));
        let rows = target.check(&core, PurgeStep::Rows);
        assert_eq!([disable, delete, rows], [expected; 3], "{id} {phase:?}");
    }
}

/// A stopped row for purge confirmation.
fn strategy(id: u64, folder_path: &str) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("strategy-{id}"),
        kind: "Demo".to_string(),
        kind_ordinal: 1,
        folder_path: folder_path.to_string(),
        last_edit_ms: 0,
        active: Some(false),
        checked: false,
        is_short: false,
        fields: Vec::new(),
    }
}

/// An optimistic checkbox, an unrelated echo, or missing runtime data cannot release Delete.
#[test]
fn disable_waits_for_both_checkbox_and_execution() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut wait = DisableWait {
        submission: Some(rx),
        ack_before: 5,
        needs_ack: true,
    };
    let mut row = strategy(10, "");
    assert_eq!(wait.confirmed(Some(&row), 6), Ok(false));
    tx.send(StrategyDisable::Submitted { unchecked: true })
        .unwrap();
    row.active = Some(true);
    assert_eq!(wait.confirmed(Some(&row), 6), Ok(false));
    row.active = None;
    assert_eq!(wait.confirmed(Some(&row), 6), Ok(false));
    row.active = Some(false);
    assert_eq!(wait.confirmed(Some(&row), 5), Ok(false));
    row.checked = true;
    assert_eq!(wait.confirmed(Some(&row), 6), Ok(false));
    row.checked = false;
    assert_eq!(wait.confirmed(Some(&row), 6), Ok(true));
}

/// A strategy can keep running after an earlier uncheck. The core sends no new
/// checkbox acknowledgement when the delta is empty.
#[test]
fn unchecked_running_strategy_needs_only_the_runtime_echo() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut wait = DisableWait {
        submission: Some(rx),
        ack_before: 5,
        needs_ack: false,
    };
    tx.send(StrategyDisable::Submitted { unchecked: false })
        .unwrap();
    let mut row = strategy(10, "");
    row.active = Some(true);
    assert_eq!(wait.confirmed(Some(&row), 5), Ok(false));
    row.active = Some(false);
    assert_eq!(wait.confirmed(Some(&row), 5), Ok(true));
}

/// A refused or dropped submission wins even if a concurrent edit removed the target.
#[test]
fn disable_refusal_prevents_report_cleanup() {
    for (reply, fail) in [
        (
            Some(StrategyDisable::Submitted { unchecked: true }),
            PurgeFail::Confirm,
        ),
        (Some(StrategyDisable::LastActive), PurgeFail::LastActive),
        (Some(StrategyDisable::Conflict), PurgeFail::Conflict),
        (None, PurgeFail::Send),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut wait = DisableWait {
            submission: Some(rx),
            ack_before: 5,
            needs_ack: true,
        };
        if let Some(reply) = reply {
            tx.send(reply).unwrap();
        }
        drop(tx);
        assert_eq!(wait.confirmed(None, 6), Err(fail));
    }
}

/// The caveat is the whole reason legacy rows are counted at all: they cannot be deleted, so a
/// confirmation that omits them promises a clean sweep the operation will not deliver.
#[test]
fn the_legacy_caveat_appears_whenever_there_are_legacy_rows() {
    let _locale = crate::test_locale::force("en");
    let lines = purge_summary_lines(PurgeMode::Whole, 12, 4, 3);

    assert_eq!(lines.len(), 2, "count line plus the caveat: {lines:?}");
    assert!(
        lines[1].contains('3'),
        "the caveat must state how many rows remain: {lines:?}"
    );
}

/// Adding an unconditional warning would falsely claim that addressable rows must survive.
#[test]
fn no_legacy_rows_means_no_caveat() {
    let _locale = crate::test_locale::force("en");
    let lines = purge_summary_lines(PurgeMode::Whole, 12, 4, 0);

    assert_eq!(lines.len(), 1, "nothing to warn about: {lines:?}");
}

/// Printing "0 trades" alongside a period count reads as a broken query rather than as a strategy
/// whose trades are already gone.
#[test]
fn zero_trades_is_stated_not_counted() {
    let _locale = crate::test_locale::force("en");
    let zero = purge_summary_lines(PurgeMode::Whole, 0, 0, 0);
    let some = purge_summary_lines(PurgeMode::Whole, 5, 2, 0);

    assert_ne!(
        zero[0], some[0],
        "an empty purge gets its own sentence, not the count sentence with a zero"
    );
}

/// Both numbers are shown because the all-time total normally EXCEEDS the row's period count; a
/// summary carrying only one of them would read as the wrong number rather than as a wider scope.
#[test]
fn the_count_line_states_both_scopes() {
    let _locale = crate::test_locale::force("en");
    let lines = purge_summary_lines(PurgeMode::Whole, 120, 37, 0);

    assert!(
        lines[0].contains("120") && lines[0].contains("37"),
        "{lines:?}"
    );
}

/// Report-only progress must never imply that the strategy is being disabled or deleted.
#[test]
fn report_rows_only_has_one_progress_step_and_distinct_empty_copy() {
    let _locale = crate::test_locale::force("en");
    assert_eq!(PurgeMode::RowsOnly.steps(), &[super::PurgeStep::Rows]);
    assert_ne!(
        purge_summary_lines(PurgeMode::RowsOnly, 0, 0, 0),
        purge_summary_lines(PurgeMode::Whole, 0, 0, 0)
    );
}

/// A one-step report cleanup must not claim that nonexistent earlier steps remain in force.
#[test]
fn report_rows_only_has_scope_specific_failure_copy() {
    assert_eq!(
        PurgeMode::RowsOnly.failure_key(super::PurgeFail::Send),
        "analytics.purge.rows.send_failed"
    );
    assert_eq!(
        PurgeMode::RowsOnly.failure_key(super::PurgeFail::Confirm),
        "analytics.purge.rows.timeout"
    );
    assert_eq!(
        PurgeMode::Whole.failure_key(super::PurgeFail::Confirm),
        "analytics.purge.timeout"
    );
}

/// Empty and legacy-only purges have no hide to send. Requiring a checkpoint here would
/// block both the confirmation and the final pass on a replica still catching up.
#[test]
fn an_empty_purge_needs_no_report_checkpoint() {
    assert_eq!(super::purge_row_count(&[], 0), Ok(0));
    assert_eq!(super::purge_row_count(&[], 7), Ok(0));
}

/// A late addressable row turns a no-op into a hide that must be bound to a checkpoint.
#[test]
fn a_nonempty_purge_requires_a_report_checkpoint() {
    assert_eq!(
        super::purge_row_count(&[10], 0),
        Err(PurgeFail::ReportSyncing)
    );
    assert_eq!(super::purge_row_count(&[10], -7), Ok(1));
}

/// Treating a missing checkpoint as a failed transport or rejected hide gives the wrong remedy.
#[test]
fn a_missing_report_checkpoint_tells_both_purges_to_retry() {
    let fail = PurgeFail::from_send(&moon_core::session::ReportEpochMissing.into());
    for mode in [PurgeMode::RowsOnly, PurgeMode::Whole] {
        assert_eq!(mode.failure_key(fail), "report.selection.syncing");
        assert_eq!(
            mode.failure_key(PurgeFail::ReportChanged),
            "report.selection.changed"
        );
    }
    assert_eq!(
        PurgeFail::from_send(&anyhow::anyhow!("offline")),
        PurgeFail::Send
    );
}

/// The report-only path sends the confirmation snapshot once and returns before any strategy or
/// folder command; reusing the full multi-pass sweep would chase trades closed after confirmation.
#[test]
fn report_rows_only_uses_the_exact_confirmation_snapshot() {
    let src = include_str!("../purge.rs");
    let exact = purge_run_method(src, "async fn purge_exact_rows(");
    let run = purge_run_method(src, "async fn run(");

    assert!(exact.contains("std::mem::take(&mut self.exact_rec_ids)"));
    assert!(exact.contains("hide_report_rows_for_purge(self.core_uid, epoch, ids)"));
    assert!(!exact.contains("PURGE_PASSES"));
    let branch = run
        .split("let Some(confirmed) = &self.confirmed else")
        .nth(1)
        .and_then(|tail| tail.split("self.open_step(cx, PurgeStep::Disable)").next())
        .expect("rows-only branch must return before the whole purge");
    assert!(branch.contains("return self.purge_exact_rows(cx).await"));
    for forbidden in [
        "apply_strategies",
        "disable_running_strategy",
        "delete_strategy",
        "send_empty_folder",
    ] {
        assert!(!branch.contains(forbidden));
    }
}

/// A refused core deletion must leave every report row visible.
#[test]
fn whole_purge_waits_for_strategy_removal_before_hiding_reports() {
    let run = purge_run_method(include_str!("../purge.rs"), "async fn run(");
    let activity = run.find("Some((ack, checked, Some(false)))").unwrap();
    let delete = run.find("session.delete_strategy(").unwrap();
    let confirmed = run
        .find("self.await_strategy(cx, PurgeStep::Delete")
        .unwrap();
    let rows = run.find("self.purge_rows(cx, PurgeStep::Rows)").unwrap();
    assert!(activity < delete && delete < confirmed && confirmed < rows);
}

/// A purge hide ends Done only on the core's confirmation of ITS ticket, or on its ids leaving a
/// replica still on the epoch they were read under; a rejection or a replica rebuilt from another
/// report database never reads as success (MoonBot 7.74 F6+).
#[test]
fn a_rejected_or_reset_hide_never_reads_as_done() {
    use super::{HideVerdict, hide_verdict};
    let sent: std::collections::HashSet<i64> = [10, 11].into_iter().collect();
    // Ticket X rejected: failed, even though the ids are gone from the replica.
    assert_eq!(
        hide_verdict(Some(false), 5, Some((&[], 5)), &sent),
        HideVerdict::Rejected
    );
    // A rejection for another ticket leaves this one undecided: nothing read yet, keep waiting.
    assert_eq!(hide_verdict(None, 5, None, &sent), HideVerdict::Wait);
    assert_eq!(
        hide_verdict(None, 5, Some((&[10], 5)), &sent),
        HideVerdict::Wait
    );
    // Ticket X confirmed: done once its echo is committed locally, as today.
    assert_eq!(hide_verdict(Some(true), 5, None, &sent), HideVerdict::Wait);
    assert_eq!(
        hide_verdict(Some(true), 5, Some((&[], 5)), &sent),
        HideVerdict::Done
    );
    // An older core (no outcome): the ids leaving the same-epoch replica confirm it.
    assert_eq!(
        hide_verdict(None, 5, Some((&[12], 5)), &sent),
        HideVerdict::Done
    );
    // The replica was rebuilt from another report database: the ids vanished unconfirmed.
    assert_eq!(
        hide_verdict(None, 5, Some((&[], 6)), &sent),
        HideVerdict::Rejected
    );
    assert_eq!(
        PurgeMode::RowsOnly.failure_key(PurgeFail::ReportChanged),
        "report.selection.changed"
    );
}
