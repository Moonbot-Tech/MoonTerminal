//! Placement of newly created strategies plus snapshot guards for destructive strategy commands.

use super::ChartTextWanted;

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
    assert!(dispatch.contains("&edits,apply_to_orders,"));
    let edit = command_arm(SRC, "fn handle_edit_fields(", "fn handle_delete(");
    let call = edit.split_once("let queued = rebuild_sync(").unwrap().1;
    let call: String = call.split_whitespace().collect();
    assert!(call.contains("None,apply_to_orders,|full,schema|"));
    assert_eq!(edit.matches("rebuild_sync(").count(), 1);
    let rebuild = command_arm(SRC, "fn rebuild_sync(", "type StrategyFieldEdits");
    let flagged = command_arm(rebuild, "None if apply_to_orders =>", "None =>");
    assert!(flagged.contains(".sync_local_strategies_and_apply_to_orders(full)"));
    assert!(!flagged.contains(".sync_local_strategies(full)"));
    assert_eq!(
        rebuild
            .matches(".sync_local_strategies_and_apply_to_orders(full)")
            .count(),
        1
    );
    assert!(rebuild.contains(".sync_local_strategies_with_folders(full, paths)"));
}

/// The handler must actually USE the planner.
///
/// Plausible edit this catches: changing the `CreateStrategies` arm to `full.push(...)` leaves
/// every planner assertion above green while placing every copy at the bottom of the core.
#[test]
fn the_create_handler_places_rather_than_appends() {
    // Restore legitimately appends because a restored strategy has no source to sit beside.
    let start = SRC
        .find("fn handle_create(")
        .expect("the create arm must exist");
    let end = SRC[start..]
        .find("fn handle_restore(")
        .map(|i| start + i)
        .expect("the restore arm follows it");
    let arm = &SRC[start..end];
    assert!(
        arm.contains("plan_insert_positions("),
        "the CreateStrategies arm must plan positions"
    );
    assert!(
        !arm.contains("full.push("),
        "a created strategy must be placed with `full.insert`, never appended"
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

/// Assert that one arm checks the combined live/queued shadow before its sole delete call.
fn assert_shadow_guarded_delete(arm: &str, delete_call: &str) {
    let guard = arm
        .find("if strategy_placements.allows_snapshot(")
        .expect("the arm must use the live-plus-queued placement guard");
    let delete = arm
        .find(delete_call)
        .expect("the guarded branch must issue its destructive command");

    assert!(
        guard < delete,
        "the live-plus-queued placement guard must precede deletion"
    );
    assert_eq!(
        arm.matches(delete_call).count(),
        1,
        "the arm must contain no second unconditional delete"
    );
}

/// `feed/live/commands.rs:rebuild_sync`: omitting the centralized shadow update after queue
/// acceptance would make a queued move/create invisible to both conditional handlers.
#[test]
fn every_full_list_sync_updates_the_placement_shadow() {
    let body = command_arm(SRC, "fn rebuild_sync(", "type StrategyFieldEdits");
    let queued = body
        .find("wire.sync_local_strategies(full)")
        .expect("the rebuild path must queue its full list");
    let shadow = body
        .find("strategy_placements.note_queued_sync(placements,")
        .expect("accepted full-list syncs must update the synchronous shadow");

    assert!(
        queued < shadow,
        "queue acceptance must precede shadow adoption"
    );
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
    super::DeleteNotSent {
        name: "UNIT_07".into(),
        stop_first: true,
        error: "guard text".into(),
    }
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

/// `feed/live/commands.rs:DeleteStrategyIfUnchanged`: bypassing its exact snapshot comparison would
/// delete a moved target and make Analytics clean the folder captured before that move.
#[test]
fn conditional_strategy_handler_requires_an_unchanged_snapshot() {
    let code: String = SRC
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let arm = command_arm(
        &code,
        "fn handle_delete_if_unchanged(",
        "fn handle_delete_folder(",
    );

    assert_shadow_guarded_delete(arm, "delete_stopped_strategy(wire, id)");
}

/// `feed/live/commands.rs:DeleteEmptyFolder`: bypassing its exact snapshot comparison would send an
/// unconditional folder-wide delete after stale UI evidence and could remove a new strategy.
#[test]
fn conditional_folder_handler_requires_a_snapshot_and_unchanged_placements() {
    let code: String = SRC
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let arm = command_arm(&code, "fn handle_delete_empty_folder(", "fn handle_create(");

    assert_shadow_guarded_delete(arm, "wire.delete(0, path)");
}

/// A field the conversion refused must leave the strategy alone, and a strategy that kept every
/// one of its old values must not re-enter the batch.
///
/// Plausible edit this catches: restoring the old `sc.fields.insert(name, fv_from_str(..))` shape
/// with any fallback value — the whole point of `fv_from_str` returning an `Option` is that there
/// is no honest value to insert, and a fallback is what sent a silent zero to the core. And
/// without the `applied == 0` guard a fully refused edit still stamps a new `last_date` and
/// re-syncs every strategy of the core for nothing.
#[test]
fn a_refused_field_leaves_the_strategy_untouched() {
    let arm = command_arm(SRC, "fn handle_edit_fields(", "fn handle_delete(");
    assert!(
        arm.contains("let Some(value) = fv_from_str(existing.as_ref(), stype, val) else"),
        "a refused conversion must skip the field, not substitute one"
    );
    assert!(
        arm.contains("if applied == 0 {"),
        "a strategy whose every field was refused must not claim a new revision"
    );
    assert!(
        !arm.contains("fv_from_str(existing.as_ref(), stype, val).unwrap"),
        "no fallback value may be substituted for a refused conversion"
    );
}

/// Only strategies this command actually changed may be claimed as locally edited.
///
/// Plausible edit this catches: marking up front "because we are about to edit them" — a refused
/// edit changes nothing, while `strat_db` spends the next 30 s attributing any genuinely external
/// change to this terminal.
#[test]
fn only_an_applied_edit_claims_local_origin() {
    let arm = command_arm(
        SRC,
        "CoreCmd::EditStrategyFields",
        "CoreCmd::DeleteStrategy",
    );
    let mark = arm
        .find("local_strat_edits.mark(")
        .expect("the arm must still claim local origin for what it edits");
    let rebuild = arm
        .find("handle_edit_fields(")
        .expect("the arm delegates the rebuild of the full set");
    assert!(
        mark > rebuild,
        "the claim must follow the rebuild that decides what was actually edited"
    );
}

/// Every creation site sends the revision stamp — the paste/create batch, the restore of a deleted
/// strategy, and the automation create, which used to send moonproto's editor format 1 (#1286).
#[test]
fn every_creation_site_sends_the_revision_stamp() {
    let create = command_arm(SRC, "fn handle_create(", "fn handle_restore(");
    let restore = command_arm(SRC, "fn handle_restore(", "fn handle_move(");
    // The automation create builds its snapshot through moonproto's editor, which stamps format 1.
    let automation = include_str!("../../../automation/strategies.rs");
    let automation = command_arm(automation, "StrategyEditor::new(", "Action::StrategyDelete");
    for (name, arm) in [
        ("create", create),
        ("restore", restore),
        ("automation create", automation),
    ] {
        assert!(
            arm.contains("revision_stamp(full)"),
            "{name} arm lost the stamp"
        );
    }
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
