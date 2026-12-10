use super::*;
use std::sync::mpsc;

#[test]
fn agent_market_stats_quarantine_survives_timeout_until_the_old_event() {
    let now = Instant::now();
    let (a, a_result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply: a,
            deadline: now,
        },
        ..Default::default()
    };
    probes.observe_stats(&[], now, "");
    assert!(
        matches!(probes.stats, StatsSlot::Quarantined),
        "new request is refused while the old SDK result is possible"
    );
    probes.connection_lost();
    assert!(matches!(probes.stats, StatsSlot::Quarantined));
    assert_eq!(
        a_result.try_recv().unwrap(),
        MarketProbeReceipt::StatsBlocked
    );
    probes.observe_stats(
        &[Event::Markets(MarketsEvent::StatsUpdated { count: 1 })],
        now,
        "",
    );
    assert!(matches!(probes.stats, StatsSlot::Idle));
    assert!(matches!(
        a_result.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));

    let (b, b_result) = mpsc::sync_channel(1);
    probes.stats = StatsSlot::Waiting {
        reply: b,
        deadline: now + Duration::from_secs(1),
    };
    probes.observe_stats(
        &[Event::Markets(MarketsEvent::StatsUpdated { count: 0 })],
        now,
        "",
    );
    let MarketProbeReceipt::Ready(ready) = b_result.try_recv().unwrap() else {
        panic!("ready expected");
    };
    assert_eq!(ready["rows_applied"], 0);
}

#[test]
fn agent_market_stats_failure_distinguishes_the_sdk_failure_from_silence() {
    let now = Instant::now();
    let (reply, result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply,
            deadline: now + Duration::from_secs(1),
        },
        ..Default::default()
    };
    let failed = Event::Markets(MarketsEvent::StatsRefreshFailed {
        message: "unsupported".into(),
    });
    probes.observe_stats(&[failed], now, "");
    assert_eq!(
        result.try_recv().unwrap(),
        MarketProbeReceipt::Failed("unsupported".into())
    );
}

fn rows(market: &str, filters: Vec<String>) -> Event {
    Event::ChartText(moonproto::state::ChartTextSnapshot {
        market_name: market.into(),
        filter_lines: filters,
        debug_lines: vec!["never projected".into()],
    })
}

#[test]
fn agent_market_chart_wrong_market_empty_reply_and_restoration() {
    let now = Instant::now();
    let (reply, received) = mpsc::sync_channel(1);
    let chart = ChartRead {
        market: "@206".into(),
        requested_at_ms: 17,
        deadline: now + Duration::from_secs(1),
        reply,
    };
    assert!(chart_result(&chart, &[rows("UENAUSDT", vec![])], true, now, "").is_none());
    let result = chart_result(&chart, &[rows("@206", vec![])], true, now, "").unwrap();
    let mut restored = false;
    finish_chart(chart, result, || {
        restored = true;
        true
    });
    let MarketProbeReceipt::Ready(answer) = received.try_recv().unwrap() else {
        panic!("ready expected");
    };
    assert!(restored);
    assert_eq!(answer["filter_lines"], json!([]));
    assert_eq!(answer["reported_filter_lines"], 0);
    assert_eq!(answer["requested_at_ms"], 17);
    assert_eq!(answer["restore_queued"], true);
    assert!(answer["causal_request_match"].is_null());
}

#[test]
fn agent_market_chart_timeout_restores_and_never_uses_a_late_cached_row() {
    let now = Instant::now();
    let (reply, received) = mpsc::sync_channel(1);
    let chart = ChartRead {
        market: "BTCUSDT".into(),
        requested_at_ms: 17,
        deadline: now,
        reply,
    };
    let result = chart_result(&chart, &[rows("BTCUSDT", vec![])], true, now, "").unwrap();
    let mut restored = false;
    finish_chart(chart, result, || {
        restored = true;
        true
    });
    assert!(restored);
    assert!(matches!(
        received.try_recv().unwrap(),
        MarketProbeReceipt::Unknown(_)
    ));
}

#[test]
fn agent_market_declined_chart_restore_stays_pending() {
    let now = Instant::now();
    let mut probes = MarketProbes::default();
    let mut coordinator = ChartTextWanted::default();
    assert!(!probes.record_restore(&mut coordinator, now, false));
    assert!(probes.chart_active());
    assert_eq!(probes.wait(now, true), Some(RESTORE_RETRY));
    assert_eq!(probes.wait(now, false), None);
    assert!(probes.record_restore(&mut coordinator, now, true));
    assert!(!probes.chart_active());
}
