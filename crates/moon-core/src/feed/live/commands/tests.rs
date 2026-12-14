//! Placement of newly created strategies plus snapshot guards for destructive strategy commands.

use super::ChartTextWanted;
use crate::feed::{EngineActionKind, FeedMsg};

/// The feed handler consumes one missing-ID refusal and queues no edit.
#[test]
fn missing_edit_id_is_handled_without_sending() {
    use moon_strategy_ops::recording::golden::{core, fields, row};

    let wire = core(vec![row(10, "UNIT_01", "")]);
    let handled = super::handle_edit_fields(
        &wire,
        1,
        &mut super::PlacementGuard::new(),
        100,
        &[(20, fields(&[("StrategyName", "UNIT_02")]))],
        false,
        &mut super::LocalStratEdits::new(),
    );
    assert_eq!(handled, 1);
    assert!(wire.into_calls().is_empty());
}

/// `live::run` resetting the wanted market on each client would clear a still-requested overlay,
/// and the UI would not re-issue an unchanged ChartText command.
#[test]
fn replacing_the_client_keeps_the_wanted_chart_text_market() {
    let mut wanted = ChartTextWanted {
        market: "ROSEUSDT".into(),
        need_filters: true,
        applied: true,
        last_sent: Some(std::time::Instant::now()),
    };
    wanted.begin_client();
    assert_eq!(wanted.market, "ROSEUSDT");
    assert!(wanted.need_filters);
    assert!(!wanted.applied);
}

/// A reply queued before deselection or a market switch must not restore the old overlay.
#[test]
fn chart_text_replies_match_only_the_current_selection() {
    let mut wanted = ChartTextWanted::default();
    wanted.wants("ROSEUSDT".into(), true, std::time::Instant::now());
    assert!(wanted.accepts("ROSEUSDT"));
    wanted.wants("BTCUSDT".into(), true, std::time::Instant::now());
    assert!(!wanted.accepts("ROSEUSDT"));
    assert!(wanted.accepts("BTCUSDT"));
    wanted.wants(String::new(), false, std::time::Instant::now());
    assert!(!wanted.accepts("BTCUSDT"));
}

/// The source file, read at COMPILE time so the guard below cannot drift from it.
const SRC: &str = include_str!("../commands.rs");

/// Removing the flag from the session/handler route queues plain settings and silently misses
/// the user's BUY refresh. Each match arm must submit once; folders remain on their own path.
#[test]
fn edit_refresh_flag_reaches_the_single_flagged_sync() {
    let session = include_str!("../../../session/commands.rs");
    assert!(session.contains("self.edit_strategies_with_order_refresh(core, edits, false)"));
    let dispatch = command_arm(
        session,
        "pub fn edit_strategies_with_order_refresh(",
        "pub fn delete_strategy(",
    );
    let dispatch: String = dispatch.split_whitespace().collect();
    assert!(
        dispatch
            .replace(",}", "}")
            .contains("CoreCmd::EditStrategyFields{edits,apply_to_orders}")
    );
    let edit = command_arm(
        SRC,
        "Ok(CoreCmd::EditStrategyFields",
        "Ok(CoreCmd::DeleteStrategy",
    );
    let dispatch: String = edit.split_whitespace().collect();
    assert!(dispatch.contains("handle_edit_fields("));
    assert!(dispatch.contains("&edits,apply_to_orders,local_strat_edits,"));
    let wrapper = command_arm(SRC, "fn handle_edit_fields(", "fn handle_delete(");
    let code: String = wrapper.split_whitespace().collect();
    assert!(
        code.replace(",)", ")")
            .contains("ops::edit::edit_fields(wire,strategy_placements,now,edits,apply_to_orders)")
    );
}

/// Extract one command arm from comment-free source so guard assertions cannot match a neighboring
/// handler or a disabled line.
fn command_arm<'a>(code: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
    let start = code.find(start_marker).expect("the guarded arm must exist");
    let end = code[start..]
        .find(end_marker)
        .map(|offset| start + offset)
        .expect("the following command arm must exist");
    &code[start..end]
}

/// A delete that did not leave reaches the toast queue as the failure it is, with the guard's
/// refusal told apart from a failed send.
///
/// Mutation: build the kind with `stop_first: true` regardless, or report a success — the toast
/// then tells a user whose send failed to stop a strategy, or says nothing at all. Oracle: the
/// literal values handed in.
#[test]
fn a_delete_not_sent_reports_one_failed_engine_action() {
    let (data, rx) = std::sync::mpsc::channel();
    let tx = crate::feed::FeedTx::new(data, None);
    super::DeleteNotSent(super::DeleteRefused {
        name: "UNIT_07".into(),
        stop_first: true,
        error: "guard text".into(),
    })
    .report(&tx);
    let Ok(crate::feed::FeedMsg::EngineActions(results)) = rx.try_recv() else {
        panic!("the failure must be queued as Engine-action results");
    };
    assert_eq!(
        results,
        vec![crate::feed::EngineActionResult {
            kind: crate::feed::EngineActionKind::DeleteStrategy {
                name: "UNIT_07".into(),
                stop_first: true,
            },
            success: false,
            error_code: 0,
            error_msg: "guard text".into(),
        }]
    );
    assert!(rx.try_recv().is_err(), "exactly one message per failure");
}

/// The user's own delete hands its failure to the toast; the Analytics purge's conditional
/// delete does not, because the purge reports a failed Delete step itself.
///
/// Mutation: drop `error.report(tx)` from the `DeleteStrategy` arm — the refused delete is a log
/// line again and the strategy silently stays in the tree — or add it to the
/// `DeleteStrategyIfUnchanged` arm — one refusal reaches the user twice, once as a sticky toast.
#[test]
fn only_the_users_delete_arm_reports_a_delete_not_sent() {
    for (start, end, reports) in [
        (
            "Ok(CoreCmd::DeleteStrategy { id })",
            "Ok(CoreCmd::DeleteStrategyIfUnchanged",
            1,
        ),
        (
            "Ok(CoreCmd::DeleteStrategyIfUnchanged",
            "Ok(CoreCmd::DeleteFolder",
            0,
        ),
    ] {
        let arm = command_arm(SRC, start, end);
        assert_eq!(
            arm.matches("error.report(tx)").count(),
            reports,
            "{start} must report its failed delete {reports} time(s)"
        );
    }
}

/// The empty-folder adapter must forward the captured placements to the guarded operation.
#[test]
fn conditional_folder_handler_requires_a_snapshot_and_unchanged_placements() {
    let arm = command_arm(
        SRC,
        "Ok(CoreCmd::DeleteEmptyFolder",
        "Ok(CoreCmd::CreateStrategies",
    );
    let body: String = arm.split_whitespace().collect();
    assert!(body.replace(",)", ")").contains(
        "handle_delete_empty_folder(client,strategy_placements,&path,expected_placements)"
    ));
}

/// Automation create stamps the core format instead of MoonProto's editor format.
#[test]
fn automation_creation_sends_the_revision_stamp() {
    let automation = include_str!("../../../automation/strategies.rs");
    let creation = command_arm(automation, "StrategyEditor::new(", "Action::StrategyDelete");
    assert!(creation.contains("revision_stamp(full)"));
}

/// Unchanged requests stay suppressed until 30 seconds; client replacement, new demand and failed
/// sends bypass the heartbeat deadline so the visible overlay is restored immediately.
#[test]
fn chart_text_repeats_wait_for_the_repair_deadline() {
    let mut wanted = super::ChartTextWanted::default();
    let now = std::time::Instant::now();
    assert!(wanted.wants("AAA-BBB".into(), true, now));
    wanted.applied = true; // the send succeeded
    wanted.last_sent = Some(now);
    assert!(!wanted.wants("AAA-BBB".into(), true, now));
    let before = now + std::time::Duration::from_millis(29_999);
    assert!(!wanted.wants("AAA-BBB".into(), true, before));
    assert!(!wanted.due(before));
    assert_eq!(
        wanted.repair_wait(before),
        Some(std::time::Duration::from_millis(1))
    );
    let heartbeat = now + std::time::Duration::from_secs(30);
    assert!(wanted.wants("AAA-BBB".into(), true, heartbeat));
    assert!(wanted.due(heartbeat));
    wanted.last_sent = Some(heartbeat); // repair send succeeded
    assert!(!wanted.wants("AAA-BBB".into(), true, heartbeat));

    wanted.begin_client();
    assert!(wanted.wants("AAA-BBB".into(), true, heartbeat));
    wanted.applied = true;

    assert!(wanted.wants("CCC-BBB".into(), true, heartbeat));
    assert_eq!(wanted.market, "CCC-BBB");
    wanted.applied = true;
    assert!(wanted.wants("CCC-BBB".into(), false, heartbeat));
    wanted.applied = false; // that send failed
    assert!(wanted.wants("CCC-BBB".into(), false, heartbeat));
    assert_eq!(wanted.repair_wait(heartbeat), None);
}

/// Five rejected batches must yield a single Report toast or one purge outcome. A foreign
/// rejection must reach neither surface, even when it arrives between local batches.
#[test]
fn report_row_rejections_have_one_owner_per_request() {
    let mut tickets = super::ReportRowTickets::default();
    tickets.sent(1, 5, false, 10..15);
    tickets.sent(2, 5, true, 20..25);
    let mut messages = [12, 21, 99, 11, 10, 13, 14, 20, 22, 23, 24, 21]
        .into_iter()
        .filter_map(|uid| tickets.rejected(uid));
    let Some(FeedMsg::EngineActions(actions)) = messages.next() else {
        panic!("Report must show a rejection toast");
    };
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].kind, EngineActionKind::ReportRowsRejected);
    assert!(!actions[0].success);
    assert!(matches!(
        messages.next(),
        Some(FeedMsg::ReportRowsOutcome {
            ticket: 2,
            confirmed: false
        })
    ));
    assert!(messages.next().is_none());
}

/// One more request at capacity must not strand every more recent waiter.
#[test]
fn report_row_tickets_evict_only_the_oldest_request() {
    let mut tickets = super::ReportRowTickets::default();
    let limit = super::REPORT_ROW_BATCHES_MAX as u64;
    tickets.sent(1, 5, true, [1, 2]);
    tickets.sent(2, 5, true, 3..=limit);
    tickets.sent(3, 5, true, [limit + 1]);
    assert_eq!(tickets.confirmed(limit + 1, 5), Some(3));
    assert!(matches!(
        tickets.rejected(3),
        Some(FeedMsg::ReportRowsOutcome {
            ticket: 2,
            confirmed: false
        })
    ));
    assert!(tickets.rejected(1).is_none());
    assert!(tickets.rejected(2).is_none());
}

/// A hide/restore ticket settles only on its own batches: a rejection of another ticket's batch
/// leaves it untouched, it is confirmed once every batch echoed back, and its first rejected batch
/// settles it as rejected exactly once.
#[test]
fn report_row_tickets_settle_only_on_their_own_batches() {
    let mut tickets = super::ReportRowTickets::default();
    tickets.sent(1, 5, true, [100, 101]);
    tickets.sent(2, 5, true, [200]);
    assert!(matches!(
        tickets.rejected(200),
        Some(FeedMsg::ReportRowsOutcome {
            ticket: 2,
            confirmed: false
        })
    ));
    assert_eq!(
        tickets.confirmed(100, 5),
        None,
        "ticket X waits for its second batch"
    );
    assert_eq!(
        tickets.confirmed(101, 0),
        None,
        "an untagged echo confirms nothing"
    );
    assert_eq!(
        tickets.confirmed(101, 6),
        None,
        "a foreign-database echo confirms nothing"
    );
    assert_eq!(tickets.confirmed(101, 5), Some(1), "ticket X confirmed");
    tickets.sent(3, 5, true, [300, 301]);
    assert!(matches!(
        tickets.rejected(300),
        Some(FeedMsg::ReportRowsOutcome {
            ticket: 3,
            confirmed: false
        })
    ));
    assert!(tickets.rejected(301).is_none(), "settled once");
    assert_eq!(tickets.confirmed(999, 5), None, "a foreign echo");
    tickets.sent(4, 5, true, [400]);
    tickets.connection_changed();
    assert_eq!(
        tickets.confirmed(400, 5),
        None,
        "a lost connection answers nothing"
    );
}
