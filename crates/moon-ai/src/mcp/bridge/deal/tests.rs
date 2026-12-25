//! What the client is told when the order, the report and the recorded end disagree or are missing.

use moon_core::station_api::mcp::EntryFill;

use super::*;

fn order(bought_quantity: f64, end: Option<(OrderEndKind, bool)>) -> TracedOrder {
    TracedOrder {
        market: "0GUSDT".into(),
        short: false,
        uid: u64::MAX,
        entry_created_ms: Some(1_000),
        core_offset_secs: None,
        entry: Some(EntryFill {
            ordered_quantity: Some(129.0),
            bought_quantity,
            seen_ms: 2_000,
        }),
        end: end.map(|(how, fill_resolved)| OrderEnd {
            how,
            fill_resolved,
            seen_ms: 3_000,
        }),
    }
}

fn answer(order: TracedOrder, absent: Absent, report: Result<ReportDeal>) -> Value {
    DealRead {
        scope: Default::default(),
        order,
        coins: Vec::new(),
        absent,
        report_sync: json!({"state":"catch_up_observed"}),
        unsaved: None,
    }
    .answer(report)
}

fn row(closed: bool) -> Result<ReportDeal> {
    Ok(ReportDeal::Found(ReportTrade {
        new_rec_id: 8,
        report_uid: Some(-9),
        closed,
        bought_quantity: Some(40.0),
        trade: closed.then(Default::default),
    }))
}

/// The request this exists for: an hour after the cancel one call says nothing was bought, also
/// when the report cannot be read at all.
#[test]
fn a_recorded_cancel_answers_with_or_without_the_report() {
    let cancelled = || order(0.0, Some((OrderEndKind::Cancelled, true)));
    for report in [
        Ok(ReportDeal::NotFound),
        Ok(ReportDeal::Unknown("no clock offset".into())),
        Err(anyhow::anyhow!("replica unavailable")),
    ] {
        let deal = answer(cancelled(), Absent::Unreachable, report);
        assert_eq!(deal["status"], "cancelled", "{deal}");
        assert_eq!(deal["bought_quantity"], 0.0);
        assert_eq!(deal["ordered_quantity"], 129.0);
        assert_eq!(deal["source"], "core_final_state");
        assert_eq!(deal["final_state_at_ms"], 3_000);
        assert_eq!(deal["traced_order"]["uid"], u64::MAX.to_string());
        assert!(deal.get("instruction").is_none());
    }
}

/// A cancel the core never checked is no zero: the client is told not to place the entry again.
#[test]
fn an_unchecked_cancel_stays_unknown() {
    let deal = answer(
        order(20.0, Some((OrderEndKind::Cancelled, false))),
        Absent::NotListed,
        Ok(ReportDeal::NotFound),
    );
    assert_eq!(deal["status"], "unknown");
    assert!(deal["bought_quantity"].is_null());
    assert_eq!(deal["last_seen"]["bought_quantity"], 20.0);
    assert!(
        deal["instruction"]
            .as_str()
            .unwrap()
            .contains("do not place")
    );
}

/// A report row proves a fill, whatever the final state said before it arrived.
#[test]
fn a_report_row_stands_over_a_recorded_cancel() {
    for (closed, status) in [(false, "open"), (true, "closed")] {
        let deal = answer(
            order(0.0, Some((OrderEndKind::Cancelled, true))),
            Absent::NotListed,
            row(closed),
        );
        assert_eq!(deal["status"], status);
        assert_eq!(deal["bought_quantity"], 40.0);
        assert!(deal["note"].as_str().unwrap().contains("report row stands"));
        assert_eq!(
            (&deal["new_rec_id"], &deal["report_uid"]),
            (&json!("8"), &json!("-9"))
        );
    }
}

/// The exit can end before its closed row reaches the replica: an open row is then the stale half.
#[test]
fn an_ended_exit_is_not_answered_as_an_open_position() {
    let ended = || order(129.0, Some((OrderEndKind::ExitDone, true)));
    for report in [row(false), Ok(ReportDeal::NotFound)] {
        assert_eq!(
            answer(ended(), Absent::NotListed, report)["status"],
            "finished"
        );
    }
    assert_eq!(
        answer(ended(), Absent::NotListed, row(true))["status"],
        "closed"
    );
    let cancelled_exit = answer(
        order(129.0, Some((OrderEndKind::ExitCancelled, true))),
        Absent::NotListed,
        Ok(ReportDeal::NotFound),
    );
    assert_eq!(cancelled_exit["bought_quantity"], 129.0);
    assert!(
        cancelled_exit["note"]
            .as_str()
            .unwrap()
            .contains("may still be held")
    );
}

/// The Station was down when the order ended: no order and no row is no cancel.
#[test]
fn a_missed_end_is_unknown_with_what_was_last_seen() {
    let deal = answer(
        order(20.0, None),
        Absent::NotListed,
        Ok(ReportDeal::NotFound),
    );
    assert_eq!(deal["status"], "unknown");
    assert!(deal["reason"].as_str().unwrap().contains("not proof"));
    assert_eq!(deal["last_seen"]["bought_quantity"], 20.0);
    assert_eq!(deal["last_seen"]["first_read_at_ms"], 2_000);
    assert_eq!(
        deal["report_sync_observation"]["state"],
        "catch_up_observed"
    );
    assert!(
        deal["instruction"]
            .as_str()
            .unwrap()
            .contains("not treat the order as cancelled")
    );
    // The row that arrives later settles it.
    let late = answer(order(20.0, None), Absent::NotListed, row(false));
    assert_eq!(
        (&late["status"], &late["bought_quantity"]),
        (&json!("open"), &json!(40.0))
    );
    // An unreachable core says so.
    let deal = answer(
        order(0.0, None),
        Absent::Unreachable,
        Ok(ReportDeal::NotFound),
    );
    assert_eq!(deal["status"], "unknown");
    assert!(deal["reason"].as_str().unwrap().contains("not connected"));
}

/// The core ended the order and its final state is on the way: the client waits instead of being
/// told the outcome is lost, and a row not closed yet does not make the order look working.
#[test]
fn an_end_still_arriving_is_pending() {
    for (report, bought) in [
        (Ok(ReportDeal::NotFound), Value::Null),
        (Err(anyhow::anyhow!("replica unavailable")), Value::Null),
        (row(false), json!(40.0)),
    ] {
        let deal = answer(order(20.0, None), Absent::Finishing, report);
        assert_eq!(deal["status"], "pending", "{deal}");
        assert_eq!(deal["bought_quantity"], bought);
        assert!(deal["reason"].as_str().unwrap().contains("still arriving"));
        let instruction = deal["instruction"].as_str().unwrap();
        assert!(instruction.contains("again in a few seconds"));
        assert!(instruction.contains("do not place"));
    }
    let closed = answer(order(20.0, None), Absent::Finishing, row(true));
    assert_eq!(closed["status"], "closed");
    assert!(closed.get("instruction").is_none());
}

/// What was refused bought nothing, and says it was never placed.
#[test]
fn a_refused_entry_says_so() {
    let deal = answer(
        order(0.0, Some((OrderEndKind::Refused, true))),
        Absent::NotListed,
        Ok(ReportDeal::NotFound),
    );
    assert_eq!(
        (&deal["status"], &deal["bought_quantity"]),
        (&json!("refused"), &json!(0.0))
    );
}
