use super::*;

fn pending(now: Instant, evidence: MarketProbeReceipt) -> Receipt {
    let (send, reply) = mpsc::sync_channel(1);
    send.send(evidence).unwrap();
    Receipt {
        started: now,
        reply: Some(reply),
        result: json!({"status":"pending"}),
    }
}

#[test]
fn market_receipt_rejects_unobserved_old_reply_but_keeps_historical_result() {
    let now = Instant::now();
    let mut stale = pending(now, MarketProbeReceipt::Ready(json!({"rows_applied":7})));
    stale.observe(false, now);
    assert_eq!(stale.result["status"], "unknown");
    assert!(stale.result["evidence"].is_null());
    stale.observe(true, now);
    assert_eq!(stale.result["status"], "unknown");

    let mut historical = pending(now, MarketProbeReceipt::Ready(json!({"rows_applied":0})));
    historical.observe(true, now + WAIT);
    historical.observe(false, now + WAIT);
    assert_eq!(historical.result["status"], "ready");
    assert_eq!(historical.result["evidence"]["rows_applied"], 0);
}

#[test]
fn market_receipt_reports_a_pending_stats_refresh_as_busy() {
    let now = Instant::now();
    let mut busy = pending(now, MarketProbeReceipt::StatsBusy);
    busy.observe(true, now);
    assert_eq!(busy.result["status"], "busy");
}

/// The per-core cooldown may share a receipt only for the same caller and selection.
#[test]
fn chart_cooldown_never_hands_out_another_markets_receipt() {
    let caller = ActionIdentity::Mcp("mine".into());
    let other = ActionIdentity::Mcp("other".into());
    let mut diagnostics = Diagnostics::<()>::default();
    let (send, reply) = mpsc::channel();
    let chart = "market_chart_text";
    let first = diagnostics
        .start(&caller, 79, chart, Some("A"), |_| Ok(((), reply)))
        .unwrap();
    let id = first["request_id"].as_str().unwrap();
    assert_eq!(first["market"], "A");
    assert_eq!(first["result"]["status"], "pending");

    let dispatch = |_| panic!("a second start during the cooldown must not dispatch");
    let sibling = diagnostics
        .start(&caller, 79, chart, Some("B"), dispatch)
        .unwrap();
    assert_eq!(sibling["market"], "B");
    assert_eq!(sibling["result"]["status"], "rate_limited");
    assert!(sibling.get("next_poll").is_none());
    let repeat = diagnostics
        .start(&caller, 79, chart, Some("A"), dispatch)
        .unwrap();
    assert_eq!(repeat["market"], "A");
    assert_eq!(repeat["next_poll"], first["next_poll"]);
    let foreign = diagnostics
        .start(&other, 79, chart, Some("A"), dispatch)
        .unwrap();
    assert!(foreign.get("next_poll").is_none());
    assert!(diagnostics.poll(&other, 79, chart, id, |_| true).is_err());
    assert!(diagnostics.poll(&caller, 81, chart, id, |_| true).is_err());

    let pending = diagnostics.poll(&caller, 79, chart, id, |_| true).unwrap();
    assert_eq!(pending["result"]["status"], "pending");
    assert_eq!(pending["market"], "A");
    assert_eq!(pending["next_poll"], first["next_poll"]);
    send.send(MarketProbeReceipt::Ready(json!({"text":"observed"})))
        .unwrap();
    let ready = diagnostics.poll(&caller, 79, chart, id, |_| true).unwrap();
    assert_eq!(ready["market"], "A");
    assert_eq!(ready["result"]["evidence"]["text"], "observed");
    assert!(ready.get("next_poll").is_none());

    let (send, reply) = mpsc::channel();
    let stats = "market_stats_refresh";
    let first = diagnostics
        .start(&caller, 79, stats, None, |_| Ok(((), reply)))
        .unwrap();
    let duplicate = diagnostics
        .start(&caller, 79, stats, None, dispatch)
        .unwrap();
    assert_eq!(duplicate["next_poll"], first["next_poll"]);
    assert!(duplicate.get("market").is_none());
    send.send(MarketProbeReceipt::Ready(json!({"rows_applied":7})))
        .unwrap();
    let ready = diagnostics
        .poll(
            &caller,
            79,
            stats,
            first["request_id"].as_str().unwrap(),
            |_| true,
        )
        .unwrap();
    assert_eq!(ready["readback"]["tool"], "market_catalogue");
    assert!(ready.get("market").is_none());
}

#[test]
fn retained_diagnostics_for_other_cores_do_not_block_the_next_core() {
    let mut diagnostics = Diagnostics::default();
    let actor = ActionIdentity::Mcp("owner".into());
    for core in 1..=65 {
        let answer = diagnostics
            .start(&actor, core, "market_stats_refresh", None, |_| {
                Ok(((), mpsc::channel().1))
            })
            .unwrap();
        assert_eq!(answer["result"]["status"], "pending");
    }
}
