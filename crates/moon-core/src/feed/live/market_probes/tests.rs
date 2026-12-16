use super::*;
use std::sync::mpsc;

/// A timed-out request frees the slot at once, and its late completion cannot settle the retry.
#[test]
fn agent_market_stats_timeout_frees_the_slot_and_a_late_reply_settles_only_its_own_request() {
    let now = Instant::now();
    let (a, a_result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply: a,
            deadline: now,
            request_uid: 7,
        },
        ..Default::default()
    };
    probes.observe_stats(&[], now, "");
    assert!(matches!(probes.stats, StatsSlot::Idle));
    assert!(matches!(
        a_result.try_recv().unwrap(),
        MarketProbeReceipt::Unknown(_)
    ));

    let (b, b_result) = mpsc::sync_channel(1);
    probes.stats = StatsSlot::Waiting {
        reply: b,
        deadline: now + Duration::from_secs(1),
        request_uid: 8,
    };
    let late = Event::Markets(MarketsEvent::StatsUpdated {
        request_uid: 7,
        count: 1,
    });
    probes.observe_stats(&[late], now, "");
    assert!(matches!(
        probes.stats,
        StatsSlot::Waiting { request_uid: 8, .. }
    ));
    assert!(matches!(
        b_result.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    let own = Event::Markets(MarketsEvent::StatsUpdated {
        request_uid: 8,
        count: 0,
    });
    probes.observe_stats(&[own], now, "");
    let MarketProbeReceipt::Ready(ready) = b_result.try_recv().unwrap() else {
        panic!("ready expected");
    };
    assert_eq!(ready["rows_applied"], 0);
    assert!(matches!(probes.stats, StatsSlot::Idle));
}

/// A lost connection answers the pending request and leaves the next one free to start.
#[test]
fn agent_market_stats_connection_loss_answers_unknown_and_frees_the_slot() {
    let now = Instant::now();
    let (reply, result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply,
            deadline: now + Duration::from_secs(1),
            request_uid: 3,
        },
        ..Default::default()
    };
    probes.connection_lost();
    assert!(matches!(probes.stats, StatsSlot::Idle));
    assert!(matches!(
        result.try_recv().unwrap(),
        MarketProbeReceipt::Unknown(_)
    ));
}

#[test]
fn agent_market_stats_failure_distinguishes_the_sdk_failure_from_silence() {
    let now = Instant::now();
    let (reply, result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply,
            deadline: now + Duration::from_secs(1),
            request_uid: 5,
        },
        ..Default::default()
    };
    let failed = Event::Markets(MarketsEvent::StatsRefreshFailed {
        request_uid: 5,
        message: "unsupported".into(),
    });
    probes.observe_stats(&[failed], now, "");
    assert_eq!(
        result.try_recv().unwrap(),
        MarketProbeReceipt::Failed("unsupported".into())
    );
}

/// The own completion drained in the same pass as the expiry still answers Ready.
#[test]
fn agent_market_stats_completion_drained_with_the_expiry_still_counts() {
    let now = Instant::now();
    let (reply, result) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        stats: StatsSlot::Waiting {
            reply,
            deadline: now,
            request_uid: 9,
        },
        ..Default::default()
    };
    let own = Event::Markets(MarketsEvent::StatsUpdated {
        request_uid: 9,
        count: 4,
    });
    probes.observe_stats(&[own], now, "");
    let MarketProbeReceipt::Ready(ready) = result.try_recv().unwrap() else {
        panic!("ready expected");
    };
    assert_eq!(ready["rows_applied"], 4);
    assert!(matches!(probes.stats, StatsSlot::Idle));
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

/// A chart opened while an AI reads another market's text gets its own market back when the read
/// ends, rather than the market selected before the read or none at all.
#[test]
fn the_end_of_an_agent_chart_read_installs_the_charts_latest_market() {
    // Named as the feed names its clients: MoonProto starts no nameless one. Nothing answers.
    let config = crate::feed::station::with_application(moonproto::ClientConfig::new(
        "127.0.0.1".to_owned(),
        9,
        [0; 16],
        [0; 16],
    ));
    let offline = MoonClient::connect(
        config,
        moonproto::ConnectConfig::new(moonproto::InitConfig::default()),
    )
    .unwrap();
    let now = Instant::now();
    let mut wanted = ChartTextWanted::default();
    wanted.wants("BTCUSDT".into(), true, now);
    let (reply, received) = mpsc::sync_channel(1);
    let mut probes = MarketProbes {
        chart: Some(ChartRead {
            market: "DOGEUSDT".into(),
            requested_at_ms: 17,
            deadline: now,
            reply,
        }),
        ..Default::default()
    };
    wanted.wants("ETHUSDT".into(), true, now);
    assert!(probes.chart_active());
    assert!(!wanted.accepts("DOGEUSDT"));

    probes.drive(&offline, &mut wanted, &[], true, "");

    assert!(matches!(
        received.try_recv().unwrap(),
        MarketProbeReceipt::Unknown(_)
    ));
    assert!(!probes.chart_active());
    assert!(wanted.accepts("ETHUSDT"));
    assert!(!wanted.due(now));
}
