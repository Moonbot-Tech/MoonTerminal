use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use super::{BalanceState, ConnStatus, CoreData, ExchangeKey};
use crate::feed::{
    ApiKeyExpiry, ChartTextRows, ConnFault, ConnFaultKind, CoreEndpoint, CoreIdentityFacts,
    CoreLogLine, CoreStartupStatus, CoreSysStatus, DetectRow, FeedMsg, OrderRow, OrderTrace,
    OrderTracePoint,
};
use moon_core_settings::{
    CoreConfig, CoreConfigArea, CoreConfigEditEvent, CoreConfigEditPhase, CoreConfigEditResult,
    CoreConfigEditRow, CoreConfigRejection, FieldMask,
};

#[test]
fn live_health_waits_for_a_new_ping_but_keeps_compact() {
    let mut data = CoreData::new();
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    let old = CoreSysStatus {
        extreme_memory_mode: Some(true),
        round_trip_ms: Some(500),
        used_memory_mb: Some(900),
        system_cpu_percent: Some(95),
        ..Default::default()
    };
    data.apply(FeedMsg::SysStatus(old));
    assert_eq!(data.live_sys(), old);
    for status in [ConnStatus::Stage("reconnecting…".into()), ConnStatus::Ready] {
        data.apply(FeedMsg::Status(status));
        assert_eq!(
            data.live_sys(),
            CoreSysStatus {
                extreme_memory_mode: Some(true),
                ..Default::default()
            }
        );
        assert_eq!(data.sys, old);
    }
    data.apply(FeedMsg::SysStatus(CoreSysStatus {
        system_cpu_percent: Some(20),
        ..Default::default()
    }));
    assert_eq!(data.live_sys().system_cpu_percent, Some(20));
    assert!(data.live_sys().is_compact());
}

#[test]
fn loss_is_timed_from_ready_across_reconnect_stages() {
    use std::time::{Duration, Instant};
    let mut core = CoreData::new();
    let retry = || FeedMsg::Status(ConnStatus::Stage("reconnecting…".into()));
    core.apply(retry());
    assert!(!core.lost_connection(Instant::now() + Duration::from_secs(20)));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(retry());
    let start = core.lost_at.unwrap();
    core.apply(FeedMsg::Status(ConnStatus::Stage("connecting…".into())));
    assert!(!core.lost_connection(start + Duration::from_millis(4999)));
    assert!(core.lost_connection(start + Duration::from_secs(5)));
    core.begin_connection_attempt();
    assert!(core.lost_connection(start + Duration::from_secs(6)));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(!core.lost_connection(start + Duration::from_secs(7)));
    core.begin_connection_attempt();
    assert!(!core.lost_connection(start + Duration::from_secs(8)));
    core.apply(FeedMsg::Status(ConnStatus::Failed("failed".into())));
    core.link_lost = core.lost_connection(start + Duration::from_secs(9));
    assert!(core.link_lost);
    core.begin_connection_attempt();
    assert!(core.lost_connection(start + Duration::from_secs(11)));
    core.apply(retry());
    assert!(core.lost_connection(start + Duration::from_secs(14)));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(!core.lost_connection(start + Duration::from_secs(18)));
}

#[test]
fn planned_reconnects_get_bounded_grace() {
    use std::time::Duration;
    for dex in [true, false] {
        let mut core = CoreData::new();
        core.apply(FeedMsg::Status(ConnStatus::Ready));
        if dex {
            core.apply(FeedMsg::DexSwitchSent("new".into()));
        } else {
            core.expect_market_switch();
        }
        core.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting…".into())));
        let lost = core.lost_at.unwrap();
        assert!(!core.lost_connection(lost + Duration::from_secs(60)));
        assert!(core.lost_connection(lost + Duration::from_secs(66)));
    }
}

#[test]
fn quick_switches_can_restart_before_their_reply() {
    use crate::feed::{EngineActionKind, EngineActionResult};
    use std::time::Duration;
    for (kind, compact) in [
        (EngineActionKind::ExtremeMemoryMode { on: true }, true),
        (
            EngineActionKind::SpotCurrency {
                currency: "USDC".into(),
            },
            false,
        ),
    ] {
        // A missing answer on a live connection cannot silence a subsequent outage.
        for (reason, lost_first, expected) in [
            ("pending Engine API action timed out", false, false),
            ("pending Engine API action timed out", true, true),
            (
                "pending Engine API action receiver closed before response",
                true,
                true,
            ),
            ("exchange access timed out", true, false),
            ("wrong mode", true, false),
            ("", false, compact),
        ] {
            let mut core = CoreData::new();
            core.apply(FeedMsg::Status(ConnStatus::Ready));
            core.sys.extreme_memory_mode = Some(false);
            core.apply(FeedMsg::ReconnectExpected(kind.clone()));
            if lost_first {
                core.apply(FeedMsg::Status(ConnStatus::Connecting));
            }
            core.apply(FeedMsg::EngineActions(vec![EngineActionResult {
                kind: kind.clone(),
                success: reason.is_empty(),
                error_code: 0,
                error_msg: reason.into(),
            }]));
            if !lost_first {
                core.apply(FeedMsg::Status(ConnStatus::Connecting));
            }
            let lost = core.lost_at.unwrap();
            assert_eq!(
                core.lost_connection(lost + Duration::from_secs(5)),
                !expected
            );
            assert_eq!(
                core.lost_connection(lost + Duration::from_secs(60)),
                !expected
            );
            assert!(core.lost_connection(lost + Duration::from_secs(180)));
        }
    }
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.sys.extreme_memory_mode = Some(true);
    core.apply(FeedMsg::ReconnectExpected(
        EngineActionKind::ExtremeMemoryMode { on: true },
    ));
    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert!(core.lost_connection(core.lost_at.unwrap() + Duration::from_secs(5)));
}

#[test]
fn service_restart_cannot_hide_an_existing_or_later_outage() {
    use std::time::{Duration, Instant};
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    let at = Instant::now();
    core.service_restart(at, false);
    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    core.begin_connection_attempt();
    core.apply(FeedMsg::Status(ConnStatus::Failed("switching".into())));
    assert!(!core.lost_connection(at + Duration::from_secs(6)));
    assert!(core.lost_connection(at + Duration::from_secs(180)));
    core.service_restart(at, true);
    assert!(core.lost_connection(at + Duration::from_secs(7)));
    core.service_restart(at + Duration::from_secs(8), false);
    assert!(core.lost_connection(at + Duration::from_secs(9)));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.service_restart(at, false);
    core.begin_connection_attempt();
    core.apply(FeedMsg::Status(ConnStatus::Failed("old address".into())));
    assert!(!core.lost_connection(at + Duration::from_secs(10)));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert!(core.lost_connection(at + Duration::from_secs(20)));
}

/// Dropping the shared bump, or bumping unchanged messages, must invalidate this fleet cache test.
#[test]
fn time_offset_epoch_bumps_only_on_changed_offset() {
    let mut store = super::CoreStore::default();
    store.ensure(41);
    store.ensure(42);
    assert_eq!(store.time_offset_epoch(), 0);
    let status = crate::feed::CoreTimeOffsetStatus {
        offset_secs: Some(3_600),
        observed_at_utc: 10_000,
        ..Default::default()
    };
    store
        .core_mut(41)
        .unwrap()
        .apply(FeedMsg::TimeOffset(status));
    assert_eq!(store.time_offset_epoch(), 1);
    store.ensure(41);
    store
        .core_mut(41)
        .unwrap()
        .apply(FeedMsg::TimeOffset(status));
    store
        .core_mut(42)
        .unwrap()
        .apply(FeedMsg::TimeOffset(status));
    assert_eq!(store.time_offset_epoch(), 2);
    store
        .core_mut(41)
        .unwrap()
        .apply(FeedMsg::TimeOffset(crate::feed::CoreTimeOffsetStatus {
            offset_secs: Some(7_200),
            ..status
        }));
    assert_eq!(store.time_offset_epoch(), 3);
    assert_eq!(store.core(41).unwrap().time_offset_rev, 2);
    store.remove(41);
    assert_eq!(store.time_offset_epoch(), 4);
    store.remove(99);
    assert_eq!(store.time_offset_epoch(), 5);
}

/// A core with the given freshness inputs; everything else stays at its default.
fn core(assets_rev: u64, rate_known: bool, stale: bool, status: ConnStatus) -> CoreData {
    let mut cd = CoreData::new();
    cd.assets_rev = assets_rev;
    cd.assets.global.usd_rate_known = rate_known;
    cd.assets_stale = stale;
    cd.status = status;
    cd
}

/// Build a completed failure whose retention is visible while a retry is connecting.
fn connection_fault() -> ConnFault {
    ConnFault {
        kind: ConnFaultKind::ConnectTimedOut { timeout_ms: 10_000 },
        identity: CoreIdentityFacts::default(),
        startup: CoreStartupStatus::default(),
    }
}

/// `store.rs:CoreData::begin_connection_attempt` must not add `self.fault = None`; clearing the
/// last failure during retry would return users to an unexplained Connection 0/1 state each backoff
/// cycle.
#[test]
fn a_replacement_attempt_retains_the_last_fault_to_explain_the_retry() {
    let fault = connection_fault();
    let mut core = CoreData::new();
    core.apply(FeedMsg::ConnFault(fault.clone()));

    core.begin_connection_attempt();

    assert_eq!(core.fault, Some(fault));
}

/// `store.rs:CoreData::apply` must keep its `ConnStatus::Ready` fault clear; removing that clear
/// would leave a red connection verdict on a healthy core and keep Settings repainting behind it.
#[test]
fn a_ready_status_erases_the_failure_that_preceded_it() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::ConnFault(connection_fault()));

    core.apply(FeedMsg::Status(ConnStatus::Ready));

    assert_eq!(core.fault, None);
}

#[test]
fn only_a_snapshot_confirms_the_current_order_table() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    for boundary in [
        FeedMsg::Status(ConnStatus::Stage("reconnecting".into())),
        FeedMsg::CoreProcessRestarted,
    ] {
        core.apply(FeedMsg::Orders(Vec::new().into()));
        assert!(!core.orders_confirmed);
        core.apply(FeedMsg::OrdersConfirmed);
        assert!(core.orders_confirmed);
        let rev = core.orders_table_rev;
        core.apply(boundary);
        core.apply(FeedMsg::Status(ConnStatus::Ready));
        assert!(!core.orders_confirmed);
        assert_eq!(core.orders_table_rev, rev);
    }
}

#[test]
fn report_catch_up_requires_completion_on_the_current_connection() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(!core.report_caught_up);
    core.apply(FeedMsg::ReportSync(None));
    assert!(core.report_caught_up);
    core.begin_connection_attempt();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(!core.report_caught_up);
    core.apply(FeedMsg::ReportSync(None));
    core.apply(FeedMsg::CoreProcessRestarted);
    assert!(!core.report_caught_up);
}

/// `store.rs:CoreData::apply` must clear a reported build on every non-Ready status; removing
/// that clear makes a reconnect to another MoonBot retain the previous host's build in Core Status.
#[test]
fn core_status_version_belongs_only_to_the_ready_connection_that_reported_it() {
    let mut core = CoreData::new();

    core.apply(FeedMsg::CoreVersion {
        version: 734,
        suffix: None,
        api_key: None,
    });
    assert_eq!(core.server_version, Some(734));
    assert_eq!(core.server_version_suffix, None);

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(
        core.server_version,
        Some(734),
        "Ready keeps the reported build"
    );
    assert_eq!(core.server_version_suffix, None);

    for status in [
        ConnStatus::Stage("reconnecting".to_string()),
        ConnStatus::Connecting,
        ConnStatus::Disconnected,
        ConnStatus::Failed("replacement failed".to_string()),
    ] {
        core.apply(FeedMsg::CoreVersion {
            version: 735,
            suffix: None,
            api_key: None,
        });
        core.apply(FeedMsg::Status(status));
        assert_eq!(
            core.server_version, None,
            "a non-Ready state must not speak for the previous connection"
        );
        assert_eq!(core.server_version_suffix, None);
    }
}

/// `store.rs` must keep the handshake letter beside the build and drop both together.
///
/// Clearing only the number would leave the previous MoonBot's letter on the next connection.
/// Folding `Some("")` into `None` would call a release an older core.
#[test]
fn core_status_version_suffix_follows_the_build_that_reported_it() {
    let mut core = CoreData::new();

    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some("R3".to_string()),
        api_key: None,
    });
    assert_eq!(core.server_version, Some(771));
    assert_eq!(core.server_version_suffix.as_deref(), Some("R3"));

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(core.server_version, Some(771));
    assert_eq!(core.server_version_suffix.as_deref(), Some("R3"));

    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some(String::new()),
        api_key: None,
    });
    assert_eq!(core.server_version_suffix.as_deref(), Some(""));

    core.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert_eq!(core.server_version, None);
    assert_eq!(core.server_version_suffix, None);

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some("R3".to_string()),
        api_key: None,
    });
    core.begin_connection_attempt();
    assert_eq!(core.server_version, None);
    assert_eq!(core.server_version_suffix, None);
}

/// The exchange key shown must be the one this very connection reported: kept past a disconnect or
/// a replaced feed it would be the previous exchange's or another core's. And its absence must say
/// which of three things it is — nothing read yet, a build that reports no key, a core without one.
#[test]
fn the_exchange_key_belongs_to_the_connection_that_reported_it() {
    let report = |api_key: Option<&str>| FeedMsg::CoreVersion {
        version: 773,
        suffix: Some("N9".into()),
        api_key: api_key.map(crate::config::Secret::new),
    };
    let mut core = CoreData::new();
    assert!(matches!(core.exchange_key(), ExchangeKey::Unread));
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(matches!(core.exchange_key(), ExchangeKey::Unread));

    core.apply(report(Some("PUBLICxKEYxA")));
    assert!(matches!(core.exchange_key(), ExchangeKey::Set(key) if key.expose() == "PUBLICxKEYxA"));
    assert!(!format!("{:?}", core.exchange_key()).contains("PUBLICxKEYxA"));
    assert!(!format!("{:?}", report(Some("PUBLICxKEYxA"))).contains("PUBLICxKEYxA"));

    core.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting".into())));
    assert!(matches!(core.exchange_key(), ExchangeKey::Unread));

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(report(Some("PUBLICxKEYxB")));
    core.begin_connection_attempt();
    assert!(matches!(core.exchange_key(), ExchangeKey::Unread));

    // A hot exchange switch leaves the connection up, with the previous exchange's key on it.
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(report(Some("PUBLICxKEYxB")));
    core.forget_exchange_key();
    assert!(matches!(core.exchange_key(), ExchangeKey::Unread));

    core.apply(report(Some("")));
    assert!(matches!(core.exchange_key(), ExchangeKey::NotSet));
    core.apply(report(None));
    assert!(matches!(core.exchange_key(), ExchangeKey::NotReported));
}

/// A retained test offer keeps its comparison build across an ordinary disconnect, so the Updates
/// header can disable it as offline. A replacement connection clears that basis with the discovery.
#[test]
fn test_offer_version_survives_disconnect_but_not_replacement() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::CoreVersion {
        version: 773,
        suffix: Some("N7".to_string()),
        api_key: None,
    });
    core.apply(FeedMsg::Status(ConnStatus::Disconnected));

    assert_eq!(core.server_version, None);
    assert_eq!(core.test_offer_version, Some(773));
    assert_eq!(core.test_offer_version_suffix.as_deref(), Some("N7"));

    core.begin_connection_attempt();
    assert_eq!(core.test_offer_version, None);
    assert_eq!(core.test_offer_version_suffix, None);
}

/// `store.rs:CoreData::apply` must replace a letter with `None` when the next handshake omits it.
///
/// Keeping the previous `Some("R3")` would show a letter the core no longer reports.
#[test]
fn a_later_handshake_without_a_letter_clears_the_previous_one() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some("R3".to_string()),
        api_key: None,
    });

    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: None,
        api_key: None,
    });

    assert_eq!(core.server_version, Some(771));
    assert_eq!(core.server_version_suffix, None);
}

/// A non-Ready status, which is what `ServerRestart` publishes, drops the letter until a fresh
/// `CoreVersion` arrives.
///
/// Breaks when the clear covers only `server_version`: the exited process's `R2` stays on screen.
#[test]
fn a_server_restart_clears_the_letter_until_a_fresh_core_version() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some("R2".to_string()),
        api_key: None,
    });

    core.apply(FeedMsg::Status(ConnStatus::Stage(
        "server restart…".to_string(),
    )));

    assert_eq!(core.server_version, None);
    assert_eq!(core.server_version_suffix, None);

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(
        core.server_version_suffix, None,
        "Ready alone must not restore the letter the restart cleared"
    );

    core.apply(FeedMsg::CoreVersion {
        version: 771,
        suffix: Some("R3".to_string()),
        api_key: None,
    });
    assert_eq!(core.server_version, Some(771));
    assert_eq!(core.server_version_suffix.as_deref(), Some("R3"));
}

/// No snapshot yet is UNKNOWN, never zero — the distinction the Assets panel exists to make.
#[test]
fn without_a_snapshot_the_balance_is_awaiting() {
    let cd = core(0, true, false, ConnStatus::Ready);
    assert_eq!(cd.balance_state(), BalanceState::Awaiting);
    assert!(!cd.balance_state().has_value());
}

/// An unvaluable snapshot outranks staleness: there is no number, so its age is moot.
#[test]
fn unpriced_outranks_stale() {
    let cd = core(7, false, true, ConnStatus::Disconnected);
    assert_eq!(cd.balance_state(), BalanceState::Unpriced);
    assert!(!cd.balance_state().has_value());
}

/// A live connection is not enough on its own. `assets_rev` and the snapshot both survive a
/// reconnect, so a core back at `Ready` still carries the retained figure until a new snapshot
/// clears the marker — without this the pre-outage balance would be re-promoted to Live.
#[test]
fn a_reconnected_core_stays_stale_until_the_marker_clears() {
    let reconnected = core(7, true, true, ConnStatus::Ready);
    assert_eq!(reconnected.balance_state(), BalanceState::Stale);
    // A retained figure is still a figure: it is shown, but only with its stale marker.
    assert!(reconnected.balance_state().has_value());
    assert!(!reconnected.balance_state().is_current());
}

/// The other half of staleness: a snapshot that arrived before the link ever reached `Ready`.
#[test]
fn a_snapshot_from_a_not_ready_link_is_stale() {
    let cd = core(7, true, false, ConnStatus::Connecting);
    assert_eq!(cd.balance_state(), BalanceState::Stale);
}

/// Ready, priced, and with no stale marker — the only combination that renders at full
/// strength.
#[test]
fn ready_priced_and_unmarked_is_live() {
    let cd = core(7, true, false, ConnStatus::Ready);
    assert_eq!(cd.balance_state(), BalanceState::Live);
    assert!(cd.balance_state().has_value());
    assert!(cd.balance_state().is_current());
}

/// `code()` must separate every variant: it is hashed into a render signature, so a collision
/// would let one trust state be cached as another.
#[test]
fn every_state_hashes_distinctly() {
    let all = [
        BalanceState::Live,
        BalanceState::Stale,
        BalanceState::Awaiting,
        BalanceState::Unpriced,
    ];
    let mut codes: Vec<u64> = all.iter().map(|s| s.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), all.len());
    // Only Live is current, and only Live/Stale carry a number.
    assert_eq!(all.iter().filter(|s| s.is_current()).count(), 1);
    assert_eq!(all.iter().filter(|s| s.has_value()).count(), 2);
}

/// `store.rs:CoreData::apply` must compare endpoint updates before bumping `sys_rev`; removing the
/// comparison churns Core Status on duplicate messages, while ignoring a changed endpoint leaves
/// the process displayed under the wrong server.
#[test]
fn an_endpoint_change_invalidates_core_status_once() {
    let first = CoreEndpoint {
        address: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
        port: 3000,
    };
    let second = CoreEndpoint {
        address: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11)),
        port: 3000,
    };
    let mut core = CoreData::new();

    core.apply(FeedMsg::Endpoint(first));
    assert_eq!(core.endpoint, Some(first));
    assert_eq!(core.sys_rev, 1);

    core.apply(FeedMsg::Endpoint(first));
    assert_eq!(core.sys_rev, 1);

    core.apply(FeedMsg::Endpoint(second));
    assert_eq!(core.endpoint, Some(second));
    assert_eq!(core.sys_rev, 2);
}

/// `store.rs:CoreData::begin_connection_attempt` must clear both endpoint and telemetry; retaining
/// either moves the previous machine's CPU/RAM under a replacement key before fresh health arrives.
#[test]
fn a_replacement_feed_clears_endpoint_scoped_health() {
    let endpoint = CoreEndpoint {
        address: IpAddr::V4(Ipv4Addr::new(203, 0, 113, 8)),
        port: 3000,
    };
    let health = CoreSysStatus {
        process_cpu_percent: Some(21),
        system_cpu_percent: Some(44),
        used_memory_mb: Some(512),
        free_physical_memory_mb: Some(4096),
        logical_cpu_count: Some(16),
        round_trip_ms: Some(180),
        order_api_latency_ms: Some(60),
        extreme_memory_mode: None,
        updated_ms: 123,
    };
    let mut core = CoreData::new();
    core.apply(FeedMsg::Endpoint(endpoint));
    core.apply(FeedMsg::SysStatus(health));
    let previous_rev = core.sys_rev;

    core.begin_connection_attempt();

    assert_eq!(core.status, ConnStatus::Connecting);
    assert_eq!(core.endpoint, None);
    assert_eq!(core.sys, CoreSysStatus::default());
    assert_eq!(core.sys_rev, previous_rev + 1);
}

/// A replacement feed may reach a different MoonBot (an edited address, a respawn), so the
/// Compact mark of the previous connection must not survive it: every core list would otherwise
/// badge a core on the old one's word. The next report decides again.
#[test]
fn a_replacement_feed_drops_the_compact_mark_until_the_core_reports_again() {
    let report = |mode| CoreSysStatus {
        extreme_memory_mode: mode,
        ..CoreSysStatus::default()
    };
    let mut core = CoreData::new();
    assert!(!core.is_compact(), "never reported");
    core.apply(FeedMsg::SysStatus(report(Some(true))));
    assert!(core.is_compact());

    core.begin_connection_attempt();
    assert!(!core.is_compact());
    core.apply(FeedMsg::SysStatus(report(Some(true))));
    assert!(core.is_compact());
}

/// moonproto reports health with the mode unset after a hard reconnect, before the next Ping. On
/// the same connection that is "not reported yet", not "no longer Compact": the mark stays until
/// the core reports a mode again, and a reported change still lands.
#[test]
fn an_unset_mode_on_the_same_connection_keeps_the_compact_mark() {
    let report = |mode| CoreSysStatus {
        extreme_memory_mode: mode,
        ..CoreSysStatus::default()
    };
    let mut core = CoreData::new();
    core.apply(FeedMsg::SysStatus(report(Some(true))));
    core.apply(FeedMsg::SysStatus(report(None)));
    assert!(
        core.is_compact(),
        "a reconnect's unset mode is not a change"
    );
    core.apply(FeedMsg::SysStatus(report(Some(false))));
    assert!(!core.is_compact(), "a reported mode still replaces it");
}

/// The API-key poll re-reports the same answer every few hours, and MoonProto rebuilds the absolute
/// date from the CURRENT clock each time, so a byte-equal answer never arrives. The revision must
/// track what the answer SAYS — anything watching it would otherwise see a change every six hours
/// on a key that did not move.
#[test]
fn an_unchanged_key_answer_does_not_bump_the_revision() {
    let mut core = CoreData::new();
    let first = ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(30),
        at_unix: Some(1_800_000_000),
        checked_ms: 1_000,
    };
    core.apply(FeedMsg::ApiExpiry(first));
    let after_first = core.api_expiry_rev;

    core.apply(FeedMsg::ApiExpiry(ApiKeyExpiry {
        checked_ms: 1_000 + 6 * 60 * 60 * 1_000,
        ..first
    }));

    assert_eq!(core.api_expiry_rev, after_first, "same answer, later check");
    assert_eq!(
        core.api_expiry.map(|e| e.checked_ms),
        Some(1_000 + 6 * 60 * 60 * 1_000),
        "the newer receipt time is still retained"
    );
}

/// A key that lost a day is a real change and must reach the panel.
#[test]
fn a_changed_day_count_bumps_the_revision() {
    let mut core = CoreData::new();
    let first = ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(8),
        at_unix: Some(1_800_000_000),
        checked_ms: 1_000,
    };
    core.apply(FeedMsg::ApiExpiry(first));
    let after_first = core.api_expiry_rev;

    core.apply(FeedMsg::ApiExpiry(ApiKeyExpiry {
        days_left: Some(7),
        ..first
    }));

    assert_eq!(core.api_expiry_rev, after_first + 1);
}

/// Feeds `msgs` through the real `ServerLog` path so both counters advance as they do in production.
fn feed_log(cd: &mut CoreData, msgs: &[&str]) {
    cd.apply(FeedMsg::ServerLog(
        msgs.iter()
            .map(|msg| crate::feed::CoreLogLine {
                time_ms: 0,
                recv_ms: 0,
                msg: (*msg).to_string(),
            })
            .collect(),
    ));
}

/// With a UTC+3 core, the live ring and raw archive deliberately use different clocks.
#[test]
fn server_log_displays_utc_and_retains_original_core_time() {
    let mut core = CoreData::new();
    let line = CoreLogLine {
        time_ms: 12_600_000,
        recv_ms: 1_800_250,
        msg: "entry".into(),
    };
    core.apply(FeedMsg::ServerLog(vec![line.clone()]));
    assert_eq!(core.log.back().unwrap().ts, "1970-01-01 00:30:00.250");
    core.apply(FeedMsg::TimeOffset(crate::feed::CoreTimeOffsetStatus {
        offset_secs: Some(10_800),
        ..Default::default()
    }));
    core.apply(FeedMsg::ServerLog(vec![line]));
    assert_eq!(core.log.back().unwrap().ts, "1970-01-01 00:30:00.000");
    assert_eq!(core.server_log_raw.back().unwrap().time_ms, 12_600_000);
}

/// `log_seq` counts LINES, unlike `log_rev`, which counts batches.
///
/// The Log panel subtracts cursors from it to learn how many lines it missed; advancing it per
/// batch would report one missed line for a batch of two hundred.
#[test]
fn log_seq_counts_lines_not_batches() {
    let mut cd = CoreData::new();
    feed_log(&mut cd, &["a", "b", "c"]);
    feed_log(&mut cd, &["d"]);

    assert_eq!(cd.log_seq, 4);
    assert_eq!(cd.log_rev, 2, "the batch counter must keep its own meaning");
}

/// A cursor reads each line exactly once, which is what makes appending safe.
#[test]
fn log_since_hands_over_each_line_once() {
    let mut cd = CoreData::new();
    feed_log(&mut cd, &["a", "b"]);

    let (lines, cursor) = cd.log_since(0);
    assert_eq!(
        lines.map(|l| l.msg.clone()).collect::<Vec<_>>(),
        ["a", "b"],
        "a zero cursor reads the whole ring"
    );

    let (lines, cursor) = cd.log_since(cursor);
    assert_eq!(lines.count(), 0, "nothing new means nothing returned");

    feed_log(&mut cd, &["c"]);
    let (lines, _) = cd.log_since(cursor);
    assert_eq!(lines.map(|l| l.msg.clone()).collect::<Vec<_>>(), ["c"]);
}

/// A minimal open order at the given wire creation time, otherwise an unused but plausible default.
fn order_row(uid: u64, create_time_ms: f64) -> OrderRow {
    OrderRow {
        market: "BTCUSDT".into(),
        market_display: "BTCUSDT".into(),
        coin: "BTC".into(),
        quote: "USDT".into(),
        is_short: false,
        size: 0.01,
        remaining_size: 0.01,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 60_000.0,
        sell_price: 0.0,
        create_time_ms,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 60_000.0,
        fill_pct: 0.0,
        strat: "test".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid,
        target: uid.into(),
        emulator: false,
        job_is_done: false,
        pending: false,
        filled: false,
        stop_loss: None,
        trailing: None,
        take_profit: None,
        vstop: None,
        pending_cond: None,
        liq: None,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        buy_trace: None,
        sell_trace: None,
    }
}

/// Time one initial full Orders snapshot per core with payload allocation outside the sample.
#[test]
#[ignore = "synthetic 60-core connect ingestion timing"]
fn bench_s_orders_batch_ingest_connect() {
    use std::time::Instant;

    const CORES: usize = 60;
    const ROWS: u64 = 100;
    const SAMPLES: usize = 50;
    let mut samples = Vec::with_capacity(SAMPLES);
    for iteration in 0..SAMPLES + 2 {
        let mut cores: Vec<_> = (0..CORES).map(|_| CoreData::new()).collect();
        let batches: Vec<_> = (0..CORES)
            .map(|_| {
                let rows: Vec<_> = (1..=ROWS)
                    .map(|uid| order_row(uid, 1_700_000_040_000.0 + uid as f64))
                    .collect();
                FeedMsg::Orders(rows.into())
            })
            .collect();
        let start = Instant::now();
        for (core, batch) in cores.iter_mut().zip(batches) {
            core.apply(batch);
        }
        let elapsed = start.elapsed();
        std::hint::black_box(cores);
        if iteration >= 2 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    let ms = |index: usize| samples[index].as_secs_f64() * 1000.0;
    println!(
        "BENCH orders_batch_ingest_connect cores={CORES} rows_per_core={ROWS} n={SAMPLES} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",
        ms(SAMPLES.div_ceil(2) - 1),
        ms((SAMPLES * 95).div_ceil(100) - 1),
        ms(SAMPLES - 1),
    );
}

/// An order row carrying a LOOSE trace sample: `create_time_ms - anchor_ms` is the skew these
/// tests want the estimator to adopt. Since HIGH 4, `create_time_ms - now_ms` alone can no longer
/// feed the estimator (see `session::clock_skew`), so every store-level test that needs an actual
/// adoption must supply trace data instead — the estimator has no `WARMUP_MS` gate on that class.
fn traced_order_row(uid: u64, create_time_ms: f64, anchor_ms: f64) -> OrderRow {
    let mut r = order_row(uid, create_time_ms);
    r.buy_trace = Some(OrderTrace {
        points: vec![
            OrderTracePoint {
                time_ms: create_time_ms,
                price: 60_000.0,
            },
            OrderTracePoint {
                time_ms: anchor_ms,
                price: 60_000.0,
            },
        ],
        tmp_point: None,
        stop_price: None,
        stop_time_ms: None,
    });
    r
}

/// A raw skewed batch, once corrected, must land the retained AND table times within a second of
/// true UTC — not just move them by some plausible-looking amount.
#[test]
fn a_skewed_batch_lands_within_a_second_of_true_utc() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let raw = now + 7_200_000.0;

    cd.apply(FeedMsg::Orders(
        vec![traced_order_row(1, raw, now), traced_order_row(2, raw, now)].into(),
    ));

    assert!((cd.orders[0].create_time_ms - now).abs() < 1_000.0);
    let retained = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must be retained")
        .create_ms;
    assert!((retained - now).abs() < 1_000.0);
}

/// An honest UTC core must never adopt a correction, so its batch passes through untouched and
/// `order_lines_rev` advances exactly as it did before this estimator existed.
#[test]
fn an_honest_utc_core_passes_through_byte_identical() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();

    cd.apply(FeedMsg::Orders(
        vec![order_row(1, now), order_row(2, now)].into(),
    ));

    assert_eq!(cd.orders[0].create_time_ms, now);
    assert_eq!(cd.orders[1].create_time_ms, now);
    assert_eq!(cd.clock_skew.skew_ms(), 0.0);
    assert_eq!(cd.order_lines_rev, 1);
}

/// `ingest_order_rows` must observe the RAW batch once and correct it once — calling `correct`
/// twice, or observing an already-corrected batch, would subtract the skew a second time.
#[test]
fn the_same_raw_batch_applied_twice_does_not_shift_twice() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let raw = now + 7_200_000.0;
    let batch = || vec![traced_order_row(1, raw, now), traced_order_row(2, raw, now)];

    cd.apply(FeedMsg::Orders(batch().into()));
    let first = cd.orders[0].create_time_ms;

    cd.apply(FeedMsg::Orders(batch().into()));
    let second = cd.orders[0].create_time_ms;

    assert_eq!(first, second);
}

#[test]
fn replacing_the_trace_feed_is_not_a_core_update_receipt() {
    let mut core = CoreData::new();
    let first = core.trace_source;
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::Status(ConnStatus::Stage("reconnect".into())));
    assert_eq!(core.trace_source, first);
    core.apply(FeedMsg::Status(ConnStatus::Failed("resolve".into())));
    let failed = core.trace_source;
    assert_ne!(failed, first);
    core.begin_connection_attempt();
    let second = core.trace_source;
    assert_ne!(second, failed);
    assert_eq!(core.report_traces_epoch, 0);
    core.apply(FeedMsg::CoreProcessRestarted);
    assert_ne!(core.trace_source, second);
    assert_eq!(core.report_traces_epoch, 1);
}

/// A replacement feed may be a different MoonBot on a different clock: the previous connection's
/// estimate must not survive it.
#[test]
fn begin_connection_attempt_clears_the_clock_skew_estimate() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let raw = now + 7_200_000.0;
    cd.apply(FeedMsg::Orders(
        vec![traced_order_row(1, raw, now), traced_order_row(2, raw, now)].into(),
    ));
    assert_eq!(cd.clock_skew.skew_ms(), 7_200_000.0);

    cd.begin_connection_attempt();

    assert_eq!(cd.clock_skew.skew_ms(), 0.0);
}

/// An estimate that only becomes adoptable on a LATER batch must repair the lines a prior batch
/// already retained with raw wire time, not just correct batches from that point forward.
///
/// Uses a core two hours AHEAD with orders three hours old, so the raw wire time is still in the
/// PAST: a raw time in the future would be folded to "now" by `order_lines.rs:wire_line_start`'s
/// own guard before this estimator ever gets a second vote, masking exactly the pre-adoption state
/// this test needs to observe. A lagging clock cannot stand in here: a LOOSE sample is a lower
/// bound, and a negative one is refused (#1661). Each trace moved 30 s after its creation, so its
/// sample is the skew less those 30 s.
#[test]
fn a_later_adoption_repairs_lines_retained_by_an_earlier_batch() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let created = now - 10_800_000.0;
    let raw = created + 7_200_000.0;
    let first_move = created + 30_000.0;

    // Batch 1: a single new order — one vote, not enough to adopt yet, so it is retained raw.
    cd.apply(FeedMsg::Orders(
        vec![traced_order_row(1, raw, first_move)].into(),
    ));
    let rev_after_batch1 = cd.order_lines_rev;
    let retained_before = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must be retained")
        .create_ms;
    assert!(
        (retained_before - raw).abs() < 1.0,
        "batch 1 alone must not adopt"
    );

    // Batch 2: two more new orders agreeing on the same bucket — now enough votes to adopt.
    cd.apply(FeedMsg::Orders(
        vec![
            traced_order_row(1, raw, first_move),
            traced_order_row(2, raw, first_move),
            traced_order_row(3, raw, first_move),
        ]
        .into(),
    ));

    let retained_after = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must still be retained")
        .create_ms;
    assert!(
        (retained_after - created).abs() < 1_000.0,
        "batch 1's line must be repaired once the estimate is adopted, got {retained_after} against {created}"
    );
    assert!(cd.order_lines_rev > rev_after_batch1);
}

/// HIGH 3's pin: a reconnect must not leave retained lines double-shifted once a NEW estimate is
/// adopted on the replacement connection. `begin_connection_attempt` resets the skew AND bumps the
/// correction generation, so a retained order that reappears on the new connection RE-DERIVES its
/// `create_ms` from the row under the new estimate, rather than compounding the previous
/// connection's shift with the new one's delta.
#[test]
fn a_reconnect_then_a_new_adoption_leaves_retained_create_ms_correct() {
    let now1 = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let raw1 = now1 + 7_200_000.0;

    // First connection adopts a +2h skew and retains uid 1 corrected under it.
    cd.apply(FeedMsg::Orders(
        vec![
            traced_order_row(1, raw1, now1),
            traced_order_row(2, raw1, now1),
        ]
        .into(),
    ));
    assert_eq!(cd.clock_skew.skew_ms(), 7_200_000.0);
    let retained_first = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must be retained")
        .create_ms;
    assert!((retained_first - now1).abs() < 1_000.0);

    // A replacement feed resets the estimate; the retained order survives the reconnect untouched
    // until the next batch.
    cd.begin_connection_attempt();
    assert_eq!(cd.clock_skew.skew_ms(), 0.0);

    // The new connection is a DIFFERENT clock: +3h this time, on orders four hours old so the raw
    // time stays in the past and no fold can mask a compounded shift. uid 1 reappears alongside a
    // fresh uid agreeing on the same bucket; each trace moved 30 s after its creation.
    let now2 = crate::util::now_unix_ms();
    let created2 = now2 - 14_400_000.0;
    let raw2 = created2 + 10_800_000.0;
    let first_move2 = created2 + 30_000.0;
    cd.apply(FeedMsg::Orders(
        vec![
            traced_order_row(1, raw2, first_move2),
            traced_order_row(10, raw2, first_move2),
        ]
        .into(),
    ));
    assert_eq!(cd.clock_skew.skew_ms(), 10_800_000.0);

    let retained_second = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must still be retained")
        .create_ms;
    assert!(
        (retained_second - created2).abs() < 1_000.0,
        "must re-derive under the NEW connection's skew, not compound it with the old one's shift, \
         got {retained_second} against {created2}"
    );
}

/// An ordinary reconnect on an UNCHANGED core must re-adopt the same offset without moving a
/// retained start. The deleted `shift_wire_times` path double-shifted here: after `reset`,
/// `observe` returned `0 - skew` and that delta was applied to already-corrected retained times.
///
/// `store.rs:ingest_order_rows` applying that observe-delta to uids the store already knew, after
/// `update` has re-derived them, would land the entry two hours LEFT of the candles.
#[test]
fn a_reconnect_on_the_same_core_does_not_move_a_retained_start() {
    let now = crate::util::now_unix_ms();
    let mut cd = CoreData::new();
    let raw = now + 7_200_000.0;

    cd.apply(FeedMsg::Orders(
        vec![traced_order_row(1, raw, now), traced_order_row(2, raw, now)].into(),
    ));
    assert_eq!(cd.clock_skew.skew_ms(), 7_200_000.0);
    let retained_before = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must be retained");
    let create_before = retained_before.create_ms;
    let step0_before = retained_before.lines[0].steps[0].0;
    assert!((create_before - now).abs() < 1_000.0);

    cd.begin_connection_attempt();
    assert_eq!(cd.clock_skew.skew_ms(), 0.0);

    cd.apply(FeedMsg::Orders(
        vec![traced_order_row(1, raw, now), traced_order_row(2, raw, now)].into(),
    ));
    assert_eq!(cd.clock_skew.skew_ms(), 7_200_000.0);

    let retained_after = cd
        .order_lines
        .iter_market("BTCUSDT")
        .find(|o| o.uid == 1)
        .expect("order must still be retained");
    assert!(
        (retained_after.create_ms - create_before).abs() < 1.0,
        "reconnect + same offset must not move create_ms, got {} against {}",
        retained_after.create_ms,
        create_before
    );
    assert!(
        (retained_after.lines[0].steps[0].0 - step0_before).abs() < 1.0,
        "reconnect + same offset must not move steps[0], got {} against {}",
        retained_after.lines[0].steps[0].0,
        step0_before
    );
}

/// A cursor ahead of the counter means the store restarted under the reader: read the ring again.
///
/// Saturating the subtraction to zero instead would leave that core's rows frozen forever, because
/// every later comparison stays below the stale cursor.
#[test]
fn log_since_recovers_from_a_restarted_counter() {
    let mut cd = CoreData::new();
    feed_log(&mut cd, &["fresh"]);

    let (lines, _) = cd.log_since(9_000);

    assert_eq!(lines.map(|l| l.msg.clone()).collect::<Vec<_>>(), ["fresh"]);
}

/// A repeated run-state report must not churn its revision, and losing `Ready` must move it.
///
/// Breakage: bumping on every repeat wakes every cached surface gated on the token whenever a core
/// re-states what it already said; not bumping when the confirmation drops leaves a control
/// claiming a state the current connection never reported.
#[test]
fn a_repeated_run_state_report_is_silent_but_a_lost_connection_is_not() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::RuntimeState(crate::feed::RuntimeState {
        is_started: true,
        auto_detect_active: true,
        prepared_release_version: None,
    }));
    core.apply(FeedMsg::StrategiesRunning(true, None));
    let (runtime_rev, trading_rev) = (core.runtime_state_rev, core.strategies_running_rev);

    core.apply(FeedMsg::StrategiesRunning(true, None));
    assert_eq!(
        core.strategies_running_rev, trading_rev,
        "same value, same connection"
    );
    assert_eq!(core.runtime_state_rev, runtime_rev);

    core.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert_ne!(core.strategies_running_rev, trading_rev);
    assert_ne!(core.runtime_state_rev, runtime_rev);
    let trading_rev = core.strategies_running_rev;

    // The same value again, but now it re-confirms a connection that had reported nothing.
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::StrategiesRunning(true, None));
    assert_ne!(
        core.strategies_running_rev, trading_rev,
        "re-confirmation is a change a control renders"
    );
}

/// The strategy engine and the market runtime are reported over different commands, so one must
/// never move the other's revision.
///
/// Breakage: folding them into one counter makes a pending "start trading" intent look answered by
/// an unrelated auto-detect flip, and the button hands itself back showing the pre-command state.
#[test]
fn each_run_state_half_moves_only_its_own_revision() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    let (runtime_rev, trading_rev) = (core.runtime_state_rev, core.strategies_running_rev);

    core.apply(FeedMsg::StrategiesRunning(false, None));
    assert_ne!(core.strategies_running_rev, trading_rev);
    assert_eq!(core.runtime_state_rev, runtime_rev);

    let trading_rev = core.strategies_running_rev;
    core.apply(FeedMsg::RuntimeState(crate::feed::RuntimeState {
        is_started: true,
        auto_detect_active: false,
        prepared_release_version: None,
    }));
    assert_ne!(core.runtime_state_rev, runtime_rev);
    assert_eq!(core.strategies_running_rev, trading_rev);
}

/// A reconnect must not LOSE the core's run state — MoonProto repeats neither init nor its
/// post-init resync on `Connected { fresh: false }`, and the protocol has no request for either
/// half, so a value dropped here is a value nobody will ever send again.
///
/// Breakage (the one this test was written for): clearing the fields on a non-`Ready` status left
/// every core that survived one link blip with an "unknown" run state for the rest of the session,
/// while the core itself was `Ready` and trading.
#[test]
fn a_reconnect_keeps_the_run_state_but_marks_it_unconfirmed() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::RuntimeState(crate::feed::RuntimeState {
        is_started: true,
        auto_detect_active: true,
        prepared_release_version: None,
    }));
    core.apply(FeedMsg::StrategiesRunning(true, None));
    assert!(core.runtime_state_confirmed && core.strategies_running_confirmed);
    let (runtime_rev, trading_rev) = (core.runtime_state_rev, core.strategies_running_rev);

    // The link blips: Reconnecting, then Ready again with no fresh push behind it.
    core.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting".into())));
    core.apply(FeedMsg::Status(ConnStatus::Ready));

    assert_eq!(
        core.runtime_state.map(|state| state.is_started),
        Some(true),
        "the last known runtime state must survive the reconnect"
    );
    assert_eq!(
        core.strategies_running,
        Some(true),
        "the last known trading state must survive the reconnect"
    );
    assert!(
        !core.runtime_state_confirmed && !core.strategies_running_confirmed,
        "but neither half may still claim to be confirmed by THIS connection"
    );
    assert_ne!(
        (core.runtime_state_rev, core.strategies_running_rev),
        (runtime_rev, trading_rev),
        "losing confirmation changes what a control draws, so both revisions must move"
    );

    // A fresh push re-confirms its own half only.
    core.apply(FeedMsg::StrategiesRunning(true, None));
    assert!(core.strategies_running_confirmed);
    assert!(!core.runtime_state_confirmed);
}

/// A DIFFERENT MoonBot answering on the same connection must not inherit the previous one's run
/// state — unlike a reconnect, this drops the values themselves.
///
/// Breakage: MoonProto keeps its retained settings and strategy state across a server restart (it
/// clears only news and session profits), so a terminal that merely un-confirms would keep showing
/// — and let a button act on — the state of a process that no longer exists.
#[test]
fn a_server_restart_forgets_the_previous_instances_run_state() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::RuntimeState(crate::feed::RuntimeState {
        is_started: true,
        auto_detect_active: true,
        prepared_release_version: None,
    }));
    core.apply(FeedMsg::StrategiesRunning(true, None));
    let (runtime_rev, trading_rev) = (core.runtime_state_rev, core.strategies_running_rev);

    core.apply(FeedMsg::RunStateForgotten);

    assert_eq!(core.runtime_state, None);
    assert_eq!(core.strategies_running, None);
    assert!(!core.runtime_state_confirmed && !core.strategies_running_confirmed);
    assert_ne!(core.runtime_state_rev, runtime_rev);
    assert_ne!(core.strategies_running_rev, trading_rev);

    // Idempotent: a second notice about the same restart is not a change.
    let (runtime_rev, trading_rev) = (core.runtime_state_rev, core.strategies_running_rev);
    core.apply(FeedMsg::RunStateForgotten);
    assert_eq!(core.runtime_state_rev, runtime_rev);
    assert_eq!(core.strategies_running_rev, trading_rev);
}

/// A restart the client survives no longer runs `begin_connection_attempt`, so the account facts
/// that belong to the departed process are dropped on `RunStateForgotten` instead.
///
/// Mutation: drop the API-key or quota reset in that arm. A core restarted onto another API key
/// would keep warning about the old key's days, and the quota of the previous account would stand.
#[test]
fn a_server_restart_forgets_the_departed_processes_key_and_quota() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::ApiExpiry(ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(3),
        at_unix: Some(1_800_000_000),
        checked_ms: 1_000,
    }));
    core.apply(FeedMsg::ApiQuota(Some(1_065_447)));
    let (expiry_rev, quota_rev) = (core.api_expiry_rev, core.api_quota_rev);

    core.apply(FeedMsg::RunStateForgotten);

    assert_eq!(core.api_expiry, None);
    assert_eq!(core.api_quota, None);
    assert_ne!(core.api_expiry_rev, expiry_rev);
    assert_ne!(core.api_quota_rev, quota_rev);
}

/// The build's features are kept while the core is up and forgotten whenever it may not be the
/// same process any more.
///
/// Mutation: drop either reset line in the `Status` or `RunStateForgotten` arm. A core updated
/// from N2 to an older build, or one that has just lost its link, would keep offering a forced
/// cancellation the process now answering ignores.
#[test]
fn core_features_are_forgotten_with_the_process_that_reported_them() {
    let n2 = crate::feed::CoreFeatures::from_runtime_report(Some(true), Some(()));
    let mut core = CoreData::new();
    assert_eq!(core.features, crate::feed::CoreFeatures::default());
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreFeatures(n2));
    assert_eq!(core.features, n2);

    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert_eq!(core.features, crate::feed::CoreFeatures::default());

    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreFeatures(n2));
    core.apply(FeedMsg::RunStateForgotten);
    assert_eq!(core.features, crate::feed::CoreFeatures::default());
}

/// The core republishes its API request quota every few minutes, usually with the same number. The
/// revision must track the VALUE, or every reader watching it would rebuild on an unchanged quota
/// several times an hour.
#[test]
fn an_unchanged_quota_does_not_bump_the_revision() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::ApiQuota(Some(1_065_447)));
    let after_first = core.api_quota_rev;

    core.apply(FeedMsg::ApiQuota(Some(1_065_447)));
    assert_eq!(core.api_quota_rev, after_first, "same quota, later push");

    core.apply(FeedMsg::ApiQuota(Some(1_065_400)));
    assert_eq!(
        core.api_quota_rev,
        after_first + 1,
        "a new number is a change"
    );
    assert_eq!(core.api_quota, Some(1_065_400));
}

/// The projection one attempt of an edit carried, as the sequence builds it: the core's own
/// snapshot with the edited area laid over it.
///
/// `drift` moves a field NO mask here names, which is what a second attempt picks up when a trader
/// changes something in Moonbot's own dialogs between two sends of the same edit.
fn attempt(drift: bool) -> CoreConfig {
    let mut cfg = moonproto::shared_config::SharedConfig::default();
    if drift {
        // Asserted, not assumed: were this ever the wire default, the drift would be no drift and
        // the regression tests below would pass against any implementation.
        assert_ne!(
            cfg.trading.multi_orders.buy_move_click, 7,
            "the drifted value must differ from the wire default"
        );
        cfg.trading.multi_orders.buy_move_click = 7;
    }
    let mut projected = moon_core_settings::core_config_from_proto(&cfg);
    // The edit itself, identical on every attempt.
    projected.general.take_profit_pct = 7.5;
    projected
}

/// One `Submitted` for that attempt, under the mask the SEND named — the union of everything
/// queued, which is not always the mask of one user edit.
fn submitted_with(config: CoreConfig, touched: FieldMask) -> FeedMsg {
    FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Submitted(Box::new(
        CoreConfigEditRow {
            phase: CoreConfigEditPhase::Pending,
            submitted_at_ms: 0,
            config,
            touched,
            mismatches: None,
        },
    )))
}

/// The common case: one edit of the General page.
fn submitted(config: CoreConfig) -> FeedMsg {
    submitted_with(config, FieldMask::EMPTY.with_general())
}

/// The core's verdict on the areas it refused.
fn rejected() -> FeedMsg {
    FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Resolved(
        CoreConfigEditResult::NotApplied(CoreConfigRejection::Areas(vec![CoreConfigArea::General])),
    ))
}

/// The rejection currently on the retained row, if any.
fn retained_rejection(cd: &CoreData) -> Option<&CoreConfigRejection> {
    cd.core_config_edit
        .as_ref()
        .expect("a submitted edit is retained")
        .mismatches
        .as_ref()
}

/// Regression target: a RETRY of the same edit must keep the rejection it already received.
///
/// The row's `config` is the store's only way to ask "same edit or a new one", and the sequence
/// fills it with the projection of the SENT PACKET — the core's snapshot with the edited area laid
/// over it. So a field the write never named, moved on the core between two attempts, made the two
/// projections differ, the retry read as a fresh edit, and the "the core refused these areas"
/// notice the trader had been shown was dropped.
#[test]
fn a_retry_keeps_its_rejection_when_an_untouched_area_drifted() {
    let mut cd = CoreData::new();

    // Both preconditions, asserted rather than assumed: the drift must survive INTO the
    // projection (a field dropped from `CoreConfig` would make it no drift at all), and the
    // rejection must actually reach the row.
    assert_ne!(
        attempt(false),
        attempt(true),
        "the drift must be visible in the projection this predicate compares"
    );
    cd.apply(submitted(attempt(false)));
    cd.apply(rejected());
    assert!(
        retained_rejection(&cd).is_some(),
        "the rejection must reach the row first, or this test proves nothing"
    );

    // The same edit, sent again on a snapshot that drifted outside its mask.
    cd.apply(submitted(attempt(true)));

    assert!(
        retained_rejection(&cd).is_some(),
        "a retry of the SAME edit must keep the rejection it already received"
    );
}

/// A send's mask is the UNION of everything queued, so it NARROWS when a coalesced batch's head is
/// confirmed and the rest goes out again. That is the same work still in flight and must keep its
/// verdict — mask EQUALITY would call it a different edit, and this is the commonest retry there is.
///
/// Unlike its neighbours this guards the new predicate's SHAPE rather than the shipped bug: the old
/// whole-projection comparison passed it by accident, since the two submissions were identical.
#[test]
fn a_batch_that_narrowed_after_a_partial_apply_keeps_its_rejection() {
    let mut cd = CoreData::new();

    cd.apply(submitted_with(
        attempt(false),
        FieldMask::EMPTY.with_general().with_special(),
    ));
    cd.apply(rejected());

    // The `special` half was confirmed and left the queue; the rest re-sends under what remains.
    cd.apply(submitted_with(
        attempt(false),
        FieldMask::EMPTY.with_general(),
    ));

    assert!(
        retained_rejection(&cd).is_some(),
        "a narrowed batch is still the same work and keeps its verdict"
    );
}

/// Scope GROWING is a new user edit joining the batch, and that starts fresh: the old verdict
/// describes a packet which did not carry the new area.
#[test]
fn a_batch_that_grew_by_coalescing_starts_fresh() {
    let mut cd = CoreData::new();

    cd.apply(submitted(attempt(false)));
    cd.apply(rejected());

    cd.apply(submitted_with(
        attempt(false),
        FieldMask::EMPTY.with_general().with_special(),
    ));

    assert!(
        retained_rejection(&cd).is_none(),
        "a batch that gained an area is not a retry of the old one"
    );
}

/// A row that already gave up describes work which LEFT the queue. A later submission repeating the
/// same values is a new edit, and inheriting the dead one's verdict would show a refusal for a
/// write nobody has answered yet.
#[test]
fn a_submission_after_a_give_up_does_not_inherit_its_verdict() {
    let mut cd = CoreData::new();

    cd.apply(submitted(attempt(false)));
    cd.apply(rejected());
    cd.apply(FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Resolved(
        CoreConfigEditResult::GaveUp,
    )));

    cd.apply(submitted(attempt(false)));

    assert!(
        retained_rejection(&cd).is_none(),
        "the dead edit's verdict must not attach to a new one"
    );
}

/// The other half of the rule: a genuinely different edit must NOT inherit the previous one's
/// rejection, or the notice would name areas the new write never asked about.
///
/// It held before the mask was carried too — whole-projection equality separated these two as
/// well — but it is NOT redundant: it is the only test that fails if the within-mask comparison is
/// dropped, because it is the only one where two submissions differ inside the mask and nowhere
/// else.
#[test]
fn a_different_edit_does_not_inherit_the_previous_rejection() {
    let mut cd = CoreData::new();

    cd.apply(submitted(attempt(false)));
    cd.apply(rejected());

    let mut other = attempt(false);
    other.general.take_profit_pct = 9.25;
    cd.apply(submitted(other));

    assert!(
        retained_rejection(&cd).is_none(),
        "a fresh edit starts without a verdict"
    );
}

/// One core problem, with only the fields the store's rules actually read varied by the caller.
fn problem(kind: u8, kind_name: &str) -> crate::feed::CoreProblem {
    crate::feed::CoreProblem {
        kind,
        kind_name: kind_name.to_string(),
        category: crate::feed::CoreProblemCategory::Machine,
        title: "t".to_string(),
        message: "m".to_string(),
        technical_details: String::new(),
        first_seen_ms: Some(1_000),
        confirmed_ms: Some(2_000),
        confirmations: 1,
    }
}

/// A replacement connection returns the core to "nothing known", never to "clean".
///
/// The store already decided this question for every other per-core fact: `api_expiry`, `api_quota`
/// and the clock-skew estimate are all cleared by `begin_connection_attempt` because a replacement
/// feed may point at a DIFFERENT MoonBot. Diagnostics are no different, and carrying `supported`
/// forward would be worse than carrying a stale row: a core downgraded below the extension could
/// never go back to unknown, so its silence would read as health for the rest of the session.
#[test]
fn a_replacement_connection_returns_problems_to_nothing_known() {
    let mut core = CoreData::new();
    assert!(!core.problems.supported, "nothing known before any list");

    core.apply(FeedMsg::Problems(crate::feed::CoreProblems {
        supported: true,
        items: vec![problem(1, "paging")],
    }));
    assert!(core.problems.supported);
    assert_eq!(core.problems_rev, 1);
    let rev = core.problems_rev;

    core.begin_connection_attempt();

    assert!(
        !core.problems.supported,
        "the replaced MoonBot's capability says nothing about the new one"
    );
    assert!(core.problems.items.is_empty());
    assert_ne!(core.problems_rev, rev, "clearing is a change consumers see");
}

/// The list is REPLACED, never merged, and the revision moves only on a real change.
///
/// Merging by kind would keep a resolved finding on screen forever: the protocol has no per-row
/// "resolved" — a row simply stops appearing. The revision gate matters because the core
/// republishes the identical list on reconnect and on every newly confirmed row.
#[test]
fn a_new_problem_list_replaces_the_old_one_and_gates_the_revision() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Problems(crate::feed::CoreProblems {
        supported: true,
        items: vec![problem(1, "paging"), problem(2, "region-blocked")],
    }));
    assert_eq!(core.problems.items.len(), 2);
    let after_first = core.problems_rev;

    // Identical republication: no repaint.
    core.apply(FeedMsg::Problems(crate::feed::CoreProblems {
        supported: true,
        items: vec![problem(1, "paging"), problem(2, "region-blocked")],
    }));
    assert_eq!(core.problems_rev, after_first);

    // The core dropped one finding; it must leave the panel.
    core.apply(FeedMsg::Problems(crate::feed::CoreProblems {
        supported: true,
        items: vec![problem(2, "region-blocked")],
    }));
    assert_eq!(core.problems.items.len(), 1);
    assert_eq!(core.problems.items[0].kind, 2);
    assert_eq!(core.problems_rev, after_first + 1);
}

/// `session/store.rs:CoreData::apply` and `begin_connection_attempt` must treat every Telegram
/// snapshot as a receipt, retain a stale snapshot only as non-actionable, and clear it for a
/// replacement connection; otherwise Settings can leave a sent-action banner hanging or expose a
/// pre-outage QR as live.
#[test]
fn telegram_receipts_advance_the_revision_and_the_freshness_latch() {
    let mut core = CoreData::new();
    let snapshot = std::sync::Arc::new(crate::feed::CoreTelegramState {
        enabled: true,
        ..Default::default()
    });

    core.apply(FeedMsg::Telegram(Some(snapshot.clone())));
    let first_receipt = core.telegram_rev;
    assert_eq!(core.telegram.as_deref(), Some(snapshot.as_ref()));
    assert!(core.telegram_fresh, "a received snapshot is actionable");

    core.apply(FeedMsg::Telegram(Some(snapshot.clone())));
    assert_eq!(
        core.telegram_rev,
        first_receipt + 1,
        "an identical reply still acknowledges a pending action"
    );

    let before_stale = core.telegram_rev;
    core.apply(FeedMsg::TelegramStale);
    assert_eq!(core.telegram.as_deref(), Some(snapshot.as_ref()));
    assert!(
        !core.telegram_fresh,
        "a stale snapshot cannot enable actions"
    );
    assert_eq!(core.telegram_rev, before_stale + 1);

    core.apply(FeedMsg::Telegram(Some(snapshot.clone())));
    let before_disconnect = core.telegram_rev;
    core.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert!(
        !core.telegram_fresh,
        "lost contact makes a retained snapshot stale"
    );
    assert_eq!(core.telegram_rev, before_disconnect + 1);

    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert_eq!(
        core.telegram_rev,
        before_disconnect + 1,
        "another non-Ready status does not re-announce an already stale snapshot"
    );

    core.apply(FeedMsg::Telegram(Some(snapshot)));
    let before_replacement = core.telegram_rev;
    core.begin_connection_attempt();
    assert!(
        core.telegram.is_none(),
        "a replacement core cannot inherit a Telegram snapshot"
    );
    assert!(
        !core.telegram_fresh,
        "a replacement core starts without a current Telegram snapshot"
    );
    assert!(
        core.telegram_rev > before_replacement,
        "clearing retained Telegram state must wake Settings"
    );
}

/// The observer snapshot's epoch must move exactly when its row ids stop being current, and a
/// request in flight must settle as lost then — otherwise the expert window would send an edit with
/// a previous session's ids, or wait forever on an answer that cannot come.
///
/// Mutations caught: bumping the epoch on every receipt (the window would drop the user's edit on
/// every push), never bumping it on a stale link (old ids survive a reconnect), and leaving
/// `pending` set across a disconnect (the banner hangs).
#[test]
fn watchdog_epoch_moves_with_the_session_and_settles_lost_requests() {
    use crate::feed::{
        CoreServiceResult, CoreWatchdogState, ServiceAction, ServiceDomain, ServiceVerdict,
    };
    let mut core = CoreData::new();
    let snapshot = std::sync::Arc::new(CoreWatchdogState {
        revision: 4,
        available: true,
        ..Default::default()
    });
    core.apply(FeedMsg::Watchdog(Some(snapshot.clone())));
    let epoch = core.watchdog_epoch;
    assert!(core.watchdog_fresh);
    core.apply(FeedMsg::Watchdog(Some(snapshot.clone())));
    assert_eq!(core.watchdog_epoch, epoch, "a receipt is not a new session");

    core.apply(FeedMsg::ServiceRequest {
        action: ServiceAction::WatchdogApply,
        sent: Ok(11),
    });
    // Someone else's acknowledgement updates nothing the banner reads.
    let rev = core.watchdog_rev;
    core.apply(FeedMsg::ServiceResult(CoreServiceResult {
        domain: ServiceDomain::Watchdog,
        request_id: Some(99),
        applied: true,
        error: String::new(),
    }));
    assert_eq!(core.watchdog_rev, rev);
    assert!(core.service.watchdog.pending.is_some());

    core.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert!(!core.watchdog_fresh);
    assert_eq!(core.watchdog_epoch, epoch + 1);
    assert_eq!(
        core.service.watchdog.outcome,
        Some((ServiceAction::WatchdogApply, ServiceVerdict::Lost))
    );
    assert!(core.watchdog.is_some(), "a stale snapshot stays on screen");
    let rev = core.watchdog_rev;
    core.apply(FeedMsg::Status(ConnStatus::Connecting));
    core.apply(FeedMsg::WatchdogStale);
    assert_eq!(core.watchdog_epoch, epoch + 1, "one outage is one epoch");
    assert_eq!(core.watchdog_rev, rev);

    core.apply(FeedMsg::Watchdog(Some(snapshot)));
    core.begin_connection_attempt();
    assert!(
        core.watchdog.is_none(),
        "a replacement core starts with none"
    );
    assert_eq!(core.watchdog_epoch, epoch + 2);
}

/// An outgoing-bot request moves its own revision — neither the observer block's nor the Settings
/// window's reader receipt — and a lost link settles it as lost.
///
/// Mutations caught: bumping `watchdog_rev` for a Telegram acknowledgement (the Remote banner would
/// never repaint), bumping `telegram_rev` (the Settings tab's "sent, waiting" for a reader intent
/// would clear on a Remote request), and leaving it pending across `TelegramStale` (the banner
/// hangs).
#[test]
fn outgoing_bot_requests_live_on_their_own_revision() {
    use crate::feed::{CoreServiceResult, ServiceAction, ServiceDomain, ServiceVerdict};
    let mut core = CoreData::new();
    let (tg, svc, wd) = (
        core.telegram_rev,
        core.telegram_service_rev,
        core.watchdog_rev,
    );
    core.apply(FeedMsg::ServiceRequest {
        action: ServiceAction::TelegramChannelPin,
        sent: Ok(5),
    });
    assert_eq!(core.telegram_service_rev, svc + 1);
    assert_eq!(core.telegram_rev, tg);
    assert_eq!(core.watchdog_rev, wd);
    core.apply(FeedMsg::ServiceResult(CoreServiceResult {
        domain: ServiceDomain::Telegram,
        request_id: Some(5),
        applied: true,
        error: String::new(),
    }));
    assert_eq!(
        core.service.telegram.outcome,
        Some((ServiceAction::TelegramChannelPin, ServiceVerdict::Applied))
    );
    core.apply(FeedMsg::ServiceRequest {
        action: ServiceAction::TelegramResetChannel,
        sent: Ok(6),
    });
    core.apply(FeedMsg::TelegramStale);
    assert_eq!(
        core.service.telegram.outcome,
        Some((ServiceAction::TelegramResetChannel, ServiceVerdict::Lost))
    );
    assert!(core.service.watchdog.outcome.is_none());
}

/// The folder tree follows the same rule as the diagnostics beside it, and for the same reason: a
/// replacement feed may point at a MoonBot that cannot hold an empty folder at all. Carrying
/// `supported` forward would leave the window promising a persistence the new core does not offer.
#[test]
fn a_replacement_connection_returns_folders_to_nothing_known() {
    let mut core = CoreData::new();
    assert!(!core.folders.supported, "nothing known before any tree");

    core.apply(FeedMsg::Folders(crate::feed::CoreFolders {
        supported: true,
        editable: true,
        paths: vec!["Research".to_string()],
    }));
    assert!(core.folders.supported);
    assert_eq!(core.folders_rev, 1);

    core.begin_connection_attempt();

    assert!(!core.folders.supported);
    assert!(core.folders.paths.is_empty());
    assert_eq!(core.folders_rev, 2, "clearing is a change consumers see");
}

/// The tree is republished whenever the strategies move, which on a busy account is constantly.
/// Only a real difference may advance the revision — `session::lifecycle` wakes the window on that
/// counter, and the whole strategy tree is rebuilt behind it.
#[test]
fn an_unchanged_folder_tree_does_not_advance_its_revision() {
    let mut core = CoreData::new();
    let tree = crate::feed::CoreFolders {
        supported: true,
        editable: true,
        paths: vec!["Research".to_string(), "Research/Deep".to_string()],
    };

    core.apply(FeedMsg::Folders(tree.clone()));
    let after_first = core.folders_rev;
    core.apply(FeedMsg::Folders(tree));
    assert_eq!(after_first, core.folders_rev, "the same tree said twice");

    core.apply(FeedMsg::Folders(crate::feed::CoreFolders {
        supported: true,
        editable: true,
        paths: vec!["Research".to_string()],
    }));
    assert_ne!(after_first, core.folders_rev, "a folder that went away");
}

/// The whole list and a single lookup answer with ONE deadline rule, and neither counts an expired
/// row as a ban.
///
/// Breakage this pins: reading the remainder as the deadline, or letting `temp_bans` list a row the
/// core reports as expired. The queue treats a lift of such a row as already done and sends
/// nothing, so a dropdown row for it would carry a button that can never do anything.
#[test]
fn the_ban_list_and_one_lookup_read_the_same_deadline() {
    let mut core = CoreData::new();
    assert_eq!(core.temp_bans().count(), 0, "nothing before a snapshot");

    core.temp_blacklist = vec![
        crate::feed::TempBlacklistRow {
            symbol: "DOTUSDT".to_string(),
            remaining: std::time::Duration::from_secs(3_600),
        },
        crate::feed::TempBlacklistRow {
            symbol: "ADAUSDT".to_string(),
            remaining: std::time::Duration::ZERO,
        },
    ];
    // Still nothing: without an arrival instant a remainder cannot be laid on the clock.
    assert_eq!(
        core.temp_bans().count(),
        0,
        "no arrival instant, no deadline"
    );

    core.temp_blacklist_at_ms = Some(1_000_000);
    let listed: Vec<_> = core.temp_bans().collect();
    assert_eq!(listed, vec![("DOTUSDT", 1_000_000 + 3_600_000)]);
    assert_eq!(
        core.temp_ban_until_ms("dotusdt"),
        Some(1_000_000 + 3_600_000),
        "the single lookup matches the list, case aside"
    );
    assert_eq!(
        core.temp_ban_until_ms("ADAUSDT"),
        None,
        "an expired row is not a ban"
    );
}

/// `CoreData::core_blacklist_blocks` answers whether the core TRADES the coin, which is what the
/// chart's lock closes on — not merely whether the coin is written on the list.
///
/// Breakage this pins: dropping the `use_blacklist` half (a switched-off list would then paint every
/// listed coin as banned), or matching an empty coin against an empty list, which
/// `coin_list::contains` alone reports as a hit.
#[test]
fn core_blacklist_blocks_only_on_a_switched_on_list() {
    let settings = |on: bool, text: &str| crate::feed::ClientSettings {
        take_profit_pct: 0.0,
        take_profit_main_pct: 0.0,
        take_profit_extended: false,
        take_profit_mode: crate::config::TakeProfitMode::Normal,
        fixed_sell_mode: false,
        stop_loss_pct: 0.0,
        trailing_drop_pct: 0.0,
        use_global_take_profit: false,
        global_take_profit_pct: 0.0,
        panic_if_price_drop: false,
        emu_mode: false,
        buy_iceberg: false,
        sell_iceberg: false,
        sign_orders: false,
        use_stop_market: false,
        vol_drop_level: 0,
        use_blacklist: on,
        blacklist_text: text.to_string(),
        fixed_sell_pcts: [0.0; 6],
        fixed_sell_slot: 1,
        use_manual_strategy: false,
        manual_strategy_id: 0,
    };
    let mut core = CoreData::new();
    assert!(
        !core.core_blacklist_blocks("PARTI"),
        "no settings yet: nothing is known to be blocked"
    );

    core.client_settings = Some(settings(true, "BTC, parti ,ETH"));
    assert!(
        core.core_blacklist_blocks("PARTI"),
        "listed on a switched-on list, matched the way the core matches it"
    );
    assert!(
        !core.core_blacklist_blocks("ACE"),
        "an unlisted coin trades"
    );

    core.client_settings = Some(settings(false, "BTC,PARTI"));
    assert!(
        !core.core_blacklist_blocks("PARTI"),
        "a switched-off list blocks nothing"
    );

    core.client_settings = Some(settings(true, ""));
    assert!(
        !core.core_blacklist_blocks(""),
        "an unnamed coin is never blocked by an empty list"
    );
}

/// `store.rs:FeedMsg::ChartText` must drop the previous selection and ignore an identical repeat.
#[test]
fn chart_text_tracks_selection_and_ignores_an_identical_repeat() {
    let mut core = CoreData::new();
    core.apply(FeedMsg::ChartText(vec![ChartTextRows {
        market: "ROSEUSDT".into(),
        filter_lines: vec!["Daily vol. doesnt match".into()],
    }]));
    assert_eq!(core.chart_text_rev, 1);
    assert_eq!(
        core.chart_text.get("ROSEUSDT").map(Vec::as_slice),
        Some(["Daily vol. doesnt match".to_string()].as_slice())
    );

    core.apply(FeedMsg::ChartText(vec![ChartTextRows {
        market: "BTCUSDT".into(),
        filter_lines: vec!["must have TradFi tag".into()],
    }]));
    assert_eq!(core.chart_text_rev, 2);
    assert_eq!(core.chart_text.len(), 1);
    assert!(!core.chart_text.contains_key("ROSEUSDT"));

    let rev = core.chart_text_rev;
    core.apply(FeedMsg::ChartText(vec![ChartTextRows {
        market: "BTCUSDT".into(),
        filter_lines: vec!["must have TradFi tag".into()],
    }]));
    assert_eq!(
        core.chart_text_rev, rev,
        "identical rows must not wake the chart"
    );

    core.apply(FeedMsg::ChartText(Vec::new()));
    assert!(core.chart_text.is_empty());
    assert_eq!(core.chart_text_rev, rev + 1);
}

/// Measure a synthetic day of 100,000 former markets disappearing on the next selection.
#[test]
#[ignore = "manual chart-text selection retention scale measurement"]
fn bench_chart_text_selection_day() {
    let mut samples = Vec::new();
    for _ in 0..5 {
        let mut core = CoreData::new();
        core.chart_text = (0..100_000)
            .map(|uid| (format!("XALPHA{uid}USDT"), vec!["stale".to_string()]))
            .collect();
        let before = core.chart_text.len();
        let start = std::time::Instant::now();
        core.apply(FeedMsg::ChartText(vec![ChartTextRows {
            market: "XALPHAUSDT".into(),
            filter_lines: vec!["live".into()],
        }]));
        samples.push(start.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!((before, core.chart_text.len()), (100_000, 1));
        assert!(core.chart_text.contains_key("XALPHAUSDT"));
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] chart-text markets retained=100000 -> 1 selection median={:.6} ms",
        samples[2]
    );
}

/// The exit-cancel flag appearing or vanishing is a change of the projection, although the core's
/// shutdown behaviour is the same either way: a core updated to 7.73 N2 starts sending
/// `Some(false)`, and the expert window's row must turn live — so the store has to publish it.
/// The other way round is the compact overlay's `Some(false)` followed by an older core's full
/// snapshot without the field, where the row must turn back off.
#[test]
fn the_exit_cancel_flag_appearing_or_vanishing_bumps_the_config_revision() {
    let project = |flag: Option<bool>| {
        let mut wire = moonproto::shared_config::SharedConfig::default();
        wire.trading.auto_start_2.cancel_buys_on_exit = flag;
        moon_core_settings::core_config_from_proto(&wire)
    };
    for (from, to) in [(None, Some(false)), (Some(false), None)] {
        let mut cd = CoreData::new();
        cd.apply(FeedMsg::CoreConfig {
            config: project(from),
            from_full_snapshot: true,
        });
        let rev = cd.core_config_rev;
        cd.apply(FeedMsg::CoreConfig {
            config: project(to),
            from_full_snapshot: true,
        });
        assert_eq!(
            cd.core_config_rev,
            rev.wrapping_add(1),
            "{from:?} -> {to:?}"
        );
        assert_eq!(
            cd.core_config
                .as_ref()
                .map(|c| c.order_rules.cancel_buys_on_exit),
            Some(to),
            "{from:?} -> {to:?}"
        );
    }
}

/// The drain counter is the barrier a surface waits on for what it sent (see the field's doc):
/// it moves on the drain alone, and touches neither the data revisions nor the edit row.
#[test]
fn a_drained_queue_advances_its_own_revision_and_nothing_else() {
    let mut cd = CoreData::new();
    let before = (
        cd.core_config_drained_rev,
        cd.core_config_rev,
        cd.core_config_recv_rev,
    );

    cd.apply(FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Drained));

    assert_eq!(cd.core_config_drained_rev, before.0.wrapping_add(1));
    assert_eq!(
        (cd.core_config_rev, cd.core_config_recv_rev),
        (before.1, before.2)
    );
    assert!(cd.core_config_edit.is_none(), "a drain is not a verdict");
}

/// A give-up is followed by the drain that its leaving the queue causes, and the drain must not
/// clear the verdict: the surface that reads the drain also draws the banner off this row.
#[test]
fn a_drain_after_a_give_up_keeps_the_verdict() {
    let mut cd = CoreData::new();
    cd.apply(submitted(attempt(false)));
    cd.apply(FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Resolved(
        CoreConfigEditResult::GaveUp,
    )));

    cd.apply(FeedMsg::CoreConfigEdit(CoreConfigEditEvent::Drained));

    assert_eq!(
        cd.core_config_edit.as_ref().map(|row| row.phase),
        Some(CoreConfigEditPhase::GaveUp)
    );
}

/// The raw ring is a diagnostic tail, not a second copy of the formatted log.
///
/// Breakage: trimming `server_log_raw` with `MAX_LOG` keeps six thousand lines in memory, and
/// cloning every line of a long batch pays for rows FireTest never reads. The snapshot must stay
/// oldest-to-newest, or the latency measurement reads the batch backwards.
#[test]
fn raw_server_log_keeps_the_newest_512_of_a_long_batch() {
    let mut cd = CoreData::new();
    let lines: Vec<CoreLogLine> = (0..6_000)
        .map(|index| CoreLogLine {
            time_ms: index,
            recv_ms: index,
            msg: index.to_string(),
        })
        .collect();

    cd.apply(FeedMsg::ServerLog(lines));

    assert_eq!(cd.server_log_raw.len(), 512);
    assert_eq!(cd.log.len(), 5_000);
    assert_eq!(
        cd.log.front().map(|line| line.msg.as_str()),
        Some("1000"),
        "the formatted ring drops the oldest lines"
    );
    assert_eq!(cd.log.back().map(|line| line.msg.as_str()), Some("5999"));
    assert_eq!(
        cd.server_log_raw.front().map(|line| line.msg.as_str()),
        Some("5488")
    );
    assert_eq!(
        cd.server_log_raw.back().map(|line| line.msg.as_str()),
        Some("5999")
    );
    let (snapshot, _, gap) = cd.raw_server_log_since(cd.log_seq - 300);
    assert!(!gap);
    let expected: Vec<String> = (5_700..6_000).map(|index| index.to_string()).collect();
    let got: Vec<String> = snapshot.map(|line| line.msg.clone()).collect();
    assert_eq!(got, expected);
}

fn detect_row(seq: u64, market: &str) -> DetectRow {
    DetectRow {
        native: None,
        seq,
        market: market.to_string(),
        time_ms: 0.0,
        sound_alert: false,
        keep_alert_secs: 60,
        add_to_chart: 0,
        keep_in_chart_secs: 60,
        sound_name: None,
        is_alert: false,
        kind: 0,
        is_short: false,
        msg: String::new(),
        strat_name: String::new(),
    }
}

/// Five thousand detects over ten markets keep the ring at `MAX_DETECTS` and share the newest row.
///
/// Breakage: cloning the row into `latest_detect` keeps a second full copy, and `Arc::ptr_eq`
/// fails. Evicting the newest of a market, or keeping more than two thousand rows, fails the
/// length and sequence checks.
#[test]
fn the_detect_index_shares_the_newest_row_in_the_ring() {
    let mut cd = CoreData::new();
    let rows: Vec<DetectRow> = (0..5_000)
        .map(|seq| detect_row(seq, &format!("M{}", seq % 10)))
        .collect();

    cd.apply(FeedMsg::Detects(rows));

    assert_eq!(cd.detects.len(), 2_000);
    assert_eq!(cd.latest_detect.len(), 10);
    for market_index in 0..10 {
        let market = format!("M{market_index}");
        let latest = cd
            .latest_detect
            .get(&market)
            .unwrap_or_else(|| panic!("missing {market}"));
        let newest = cd
            .detects
            .iter()
            .rev()
            .find(|row| row.market == market)
            .unwrap_or_else(|| panic!("ring missing {market}"));
        assert!(
            Arc::ptr_eq(latest, newest),
            "{market} index must be the ring row"
        );
        // A standalone `CoreData` owns a fresh counter, so the batch's row `k` carries `k + 1`
        // whatever number it was handed.
        assert_eq!(latest.seq, 4_991 + market_index);
    }
}

/// Keeping a market after its last retained detect leaves its row alive forever.
#[test]
fn detect_index_evicts_markets_with_their_last_ring_row() {
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::Detects(vec![detect_row(0, "COIN_A")]));
    let evicted = Arc::downgrade(cd.latest_detect.get("COIN_A").unwrap());
    cd.apply(FeedMsg::Detects(
        (0..super::MAX_DETECTS)
            .map(|i| detect_row(0, &format!("COIN_{i}")))
            .collect(),
    ));
    assert!(evicted.upgrade().is_none());
    assert_eq!(cd.latest_detect.len(), super::MAX_DETECTS);
    assert!(!cd.latest_detect.contains_key("COIN_A"));
}

/// Measure retained memory and ingest cost as distinct markets outlive the detect ring.
#[test]
#[ignore = "synthetic station detect retention measurement"]
fn station_detect_retention_measurement() {
    for _ in 0..5 {
        let mut cd = CoreData::new();
        let started = std::time::Instant::now();
        for batch in 0..100 {
            cd.apply(FeedMsg::Detects(
                (0..1_000)
                    .map(|i| detect_row(0, &format!("COIN_{}", batch * 1_000 + i)))
                    .collect(),
            ));
        }
        println!(
            "detect 100000: {:.3} ms, ring={}, index={}",
            started.elapsed().as_secs_f64() * 1_000.0,
            cd.detects.len(),
            cd.latest_detect.len()
        );
    }
}

/// A rebuilt connection and a removed-then-restored core both keep numbering detects right after
/// the last number the UI cursors hold, one by one, whatever another core fires in between. The
/// rows hand in a restarted count, as the feed's own counter once did, to prove the store ignores
/// it.
///
/// Breakage: numbering detects anywhere that restarts with a connection (a `live::run` local) or
/// with the core's data (a `CoreData` field) hands the next detect a number at or below the
/// cursors, and the detect cards, sound and auto-opened charts all skip it. One counter shared by
/// the fleet leaves gaps, and the sound diagnostic, which counts new detects as the distance
/// between numbers, then reports detects that never arrived.
#[test]
fn detect_numbers_continue_one_by_one_across_a_new_connection_and_a_rebuilt_core() {
    let mut store = super::CoreStore::default();
    store.ensure(7);
    store.ensure(8);
    store.core_mut(7).unwrap().apply(FeedMsg::Detects(vec![
        detect_row(1, "A"),
        detect_row(2, "B"),
        detect_row(3, "C"),
    ]));
    // Another core firing in between must not move this core's numbers.
    store.core_mut(8).unwrap().apply(FeedMsg::Detects(vec![
        detect_row(1, "X"),
        detect_row(2, "Y"),
    ]));
    let newest = |store: &super::CoreStore| store.core(7).unwrap().detects.back().unwrap().seq;
    assert_eq!(newest(&store), 3);

    // Respawn or retry: the same store, a new feed counting from one again.
    let core = store.core_mut(7).unwrap();
    core.begin_connection_attempt();
    core.apply(FeedMsg::Detects(vec![detect_row(1, "D")]));
    assert_eq!(newest(&store), 4, "a new connection continues the count");

    // Deactivated and re-activated: the core's data is rebuilt under the same id.
    store.remove(7);
    store.ensure(7);
    store
        .core_mut(7)
        .unwrap()
        .apply(FeedMsg::Detects(vec![detect_row(1, "E")]));
    assert_eq!(newest(&store), 5, "a rebuilt core continues the count");
}

/// Flattening captured turns into only the final row loses the 101 reprice before 102.
#[test]
fn coalesced_turns_preserve_every_line_reprice_for_both_publications() {
    let now = crate::util::now_unix_ms();
    let turns: Vec<Vec<OrderRow>> = [100.0, 101.0, 102.0]
        .into_iter()
        .map(|price| {
            let mut row = order_row(991, now - 10_000.0);
            row.market = "SYNQUOTE".into();
            row.buy_price = price;
            vec![row]
        })
        .collect();
    let prices = |core: &CoreData| -> Vec<f32> {
        core.order_lines
            .iter_market("SYNQUOTE")
            .find(|o| o.uid == 991)
            .unwrap()
            .lines[0]
            .steps
            .iter()
            .map(|(_, price)| *price)
            .collect()
    };
    let mut sequential = CoreData::new();
    for turn in &turns {
        sequential.apply(FeedMsg::OrderLines(turn.clone().into()));
    }
    assert_eq!(prices(&sequential), [100.0, 101.0, 102.0]);
    for table in [false, true] {
        let mut core = CoreData::new();
        let payload = crate::feed::OrderRows {
            round_trip_fee_pct: None,
            rows: turns.last().unwrap().clone(),
            captured_turns: turns.clone(),
            finals: Vec::new(),
        };
        core.apply(if table {
            FeedMsg::Orders(payload)
        } else {
            FeedMsg::OrderLines(payload)
        });
        assert_eq!(prices(&core), prices(&sequential));
        assert_eq!(core.order_lines.rev, sequential.order_lines.rev);
        assert!(core.order_lines.rev > core.order_lines_rev);
    }
}

/// A removed cancelled UID must be retained as Cancel rather than disappear into BackstopMissing.
#[test]
fn coalesced_terminal_row_survives_an_empty_snapshot() {
    let mut row = order_row(992, crate::util::now_unix_ms() - 10_000.0);
    row.market = "SYNQUOTE".into();
    row.status = "Cancel".into();
    row.job_is_done = true;
    let mut core = CoreData::new();
    core.apply(FeedMsg::Orders(crate::feed::OrderRows {
        round_trip_fee_pct: None,
        rows: vec![row.clone()],
        captured_turns: vec![vec![row]],
        finals: Vec::new(),
    }));
    let retained = core
        .order_lines
        .iter_market("SYNQUOTE")
        .find(|o| o.uid == 992)
        .unwrap();
    assert_eq!(
        retained.closed_reason,
        Some(crate::session::order_lines::OrderCloseReason::Cancel)
    );
}

/// An order cancelled between two publications is in no snapshot: its final state must stay with
/// the closed order the turn left behind, and go once the same uid is worked again.
#[test]
fn a_final_state_stays_with_the_closed_order_until_the_uid_lives_again() {
    use crate::automation::order_trace::OrderFinal;
    use crate::station_api::mcp::{EntryFill, OrderEnd, OrderEndKind};
    let live = order_row(993, crate::util::now_unix_ms() - 10_000.0);
    let mut ended = live.clone();
    ended.job_is_done = true;
    let last = OrderFinal {
        uid: 993,
        entry_created_ms: Some(1),
        entry: Some(EntryFill {
            ordered_quantity: Some(129.0),
            bought_quantity: 0.0,
            seen_ms: 50,
        }),
        end: OrderEnd {
            how: OrderEndKind::Cancelled,
            fill_resolved: true,
            seen_ms: 50,
        },
    };
    let mut core = CoreData::new();
    core.apply(FeedMsg::Orders(crate::feed::OrderRows {
        round_trip_fee_pct: None,
        rows: Vec::new(),
        captured_turns: vec![vec![ended], Vec::new()],
        finals: vec![last],
    }));
    assert_eq!(core.order_lines.final_state(993), Some(&last));
    let ended = |market| core.order_lines.market_finals(market).count();
    assert_eq!((ended("BTCUSDT"), ended("ETHUSDT")), (1, 0));
    core.apply(FeedMsg::Orders(vec![live].into()));
    assert_eq!(core.order_lines.final_state(993), None);
}

/// Complete-snapshot replay of partial turns would close and revive unrelated orders after a gap.
#[test]
fn coalesced_partial_turns_after_a_gap_do_not_close_unrelated_orders() {
    let now = crate::util::now_unix_ms();
    let rows: Vec<_> = [993, 994]
        .into_iter()
        .map(|uid| {
            let mut row = order_row(uid, now - 10_000.0);
            row.market = "SYNQUOTE".into();
            row.buy_price = 100.0;
            row
        })
        .collect();
    let mut cases = Vec::new();
    for table in [false, true] {
        for empty in [false, true] {
            let mut core = CoreData::new();
            core.apply(FeedMsg::Orders(rows.clone().into()));
            let revision = core.order_lines.rev;
            cases.push((core, table, empty, revision));
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(2_600));
    for (mut core, table, empty, revision) in cases {
        let payload = crate::feed::OrderRows {
            round_trip_fee_pct: None,
            rows: rows.clone(),
            captured_turns: vec![if empty { vec![] } else { vec![rows[0].clone()] }],
            finals: Vec::new(),
        };
        core.apply(if table {
            FeedMsg::Orders(payload)
        } else {
            FeedMsg::OrderLines(payload)
        });
        assert_eq!(
            core.order_lines.rev, revision,
            "no transient close or revival"
        );
        for uid in [993, 994] {
            let state = core.order_lines.order_state(uid).unwrap();
            assert!(state.active);
            assert_eq!(state.closed_reason, None);
            assert_eq!(state.closed_rev, None);
        }
    }
}

#[test]
fn strategy_watches_ignore_past_replies_and_follow_one_shared_echo() {
    use crate::feed::{
        StrategyEditOutcome::*, StrategyEditPhase, StrategyEditRow, StrategyEditSnapshot,
    };

    let mut core = CoreData::new();
    core.apply(resolutions(7..8));
    let timeout = |submitted_at_ms| {
        FeedMsg::StrategyEdits(StrategyEditSnapshot {
            open: vec![StrategyEditRow {
                id: 7,
                phase: StrategyEditPhase::TimedOut,
                submitted_at_ms,
                fields: Vec::new(),
            }],
            resolved: Vec::new(),
        })
    };
    core.apply(timeout(10));
    let first = core.strategy_edit_cursor(7);
    assert_eq!(core.resolve_strategy_edit(first), Pending);
    let second = core.strategy_edit_cursor(7);
    let other = core.strategy_edit_cursor(8);
    core.apply(timeout(20));
    assert_eq!(core.resolve_strategy_edit(first), TimedOut);
    core.begin_connection_attempt();
    core.apply(resolutions(7..8));
    for watch in [first, second] {
        assert!(matches!(core.resolve_strategy_edit(watch), Resolved(note) if note.seq == 2));
    }
    assert_eq!(core.resolve_strategy_edit(other), Pending);
    core.apply(FeedMsg::CoreProcessRestarted);
    core.apply(resolutions(8..9));
    assert_eq!(core.resolve_strategy_edit(other), Interrupted);
}

#[test]
fn same_batch_reply_does_not_hide_a_newer_edit() {
    use crate::feed::{
        StrategyEditOutcome::*, StrategyEditPhase, StrategyEditResult, StrategyEditRow,
    };
    let mut core = CoreData::new();
    let cursor = core.strategy_edit_cursor(7);
    let FeedMsg::StrategyEdits(mut batch) = resolutions(7..8) else {
        unreachable!()
    };
    batch.open.push(StrategyEditRow {
        id: 7,
        phase: StrategyEditPhase::Pending,
        submitted_at_ms: 100,
        fields: Vec::new(),
    });
    core.apply(FeedMsg::StrategyEdits(batch.clone()));
    assert_eq!(core.resolve_strategy_edit(cursor), Pending);
    batch.open.clear();
    let mut adjusted = batch.resolved[0].clone();
    adjusted.result = StrategyEditResult::Adjusted;
    batch.resolved.push(adjusted);
    core.apply(FeedMsg::StrategyEdits(batch));
    assert!(
        matches!(core.resolve_strategy_edit(cursor), Resolved(note) if note.result == StrategyEditResult::Adjusted)
    );
}

/// A same-name row cannot authorize a cut. A dropped sizing unit survives even a clean echo.
#[test]
fn a_created_row_needs_its_own_complete_echo() {
    use crate::feed::{CreatedStrategy::*, StrategyEditResult, StrategyRow};
    use moon_strategy_ops::{
        fields::{FieldOmission, OmittedField},
        ops::create::{CreateItem, CreateOutcome, CreateRefusal},
    };
    let mut core = CoreData::new();
    let row = |id| StrategyRow {
        id,
        name: "same".into(),
        kind: "Manual".into(),
        kind_ordinal: 0,
        folder_path: String::new(),
        checked: false,
        last_edit_ms: 7,
        active: Some(false),
        is_short: false,
        fields: Vec::new(),
    };
    let mut batch = CreateOutcome {
        last_date: 7,
        sync: Default::default(),
        items: vec![CreateItem::Queued(7)],
        refusals: Vec::new(),
    };
    core.apply(FeedMsg::Strategies(vec![row(8)]));
    core.apply(resolutions(8..9));
    assert_eq!(core.created_strategies(&batch), None);
    let FeedMsg::StrategyEdits(mut replies) = resolutions(7..8) else {
        unreachable!()
    };
    let actual = Arc::make_mut(&mut replies.resolved[0].actual);
    actual.strategy_id = 7;
    actual.last_date = 7;
    core.apply(FeedMsg::StrategyEdits(replies.clone()));
    assert_eq!(core.created_strategies(&batch), None);
    core.apply(FeedMsg::Strategies(vec![row(8), row(7)]));
    let omitted = |name: &str, reason| CreateRefusal {
        id: 7,
        fields: vec![OmittedField {
            name: name.into(),
            value: "YES".into(),
            reason,
        }],
    };
    batch.refusals = vec![omitted("Active", FieldOmission::Service)];
    assert_eq!(core.created_strategies(&batch), Some(vec![Confirmed(7)]));
    batch.refusals = vec![omitted("OrderSizePercent", FieldOmission::Absent)];
    core.apply(FeedMsg::Strategies(vec![row(8)]));
    assert_eq!(core.created_strategies(&batch), None);
    core.apply(FeedMsg::Strategies(vec![row(7)]));
    assert_eq!(
        core.created_strategies(&batch),
        Some(vec![Unverified(vec!["OrderSizePercent".into()])])
    );
    batch.refusals.clear();
    batch.last_date = 8;
    assert_eq!(
        core.created_strategies(&batch),
        Some(vec![Unverified(Vec::new())])
    );
    batch.last_date = 7;
    replies.resolved[0].result = StrategyEditResult::Adjusted;
    core.apply(FeedMsg::StrategyEdits(replies.clone()));
    assert_eq!(core.created_strategies(&batch), Some(vec![Confirmed(7)]));
    replies.resolved[0]
        .changes
        .push(crate::feed::StrategyFieldChange {
            name: "OrderSize".into(),
            sent: "100".into(),
            saved: "10".into(),
        });
    core.apply(FeedMsg::StrategyEdits(replies.clone()));
    assert_eq!(
        core.created_strategies(&batch),
        Some(vec![Unverified(vec!["OrderSize".into()])])
    );
    replies.resolved[0].changes.clear();
    replies.resolved[0].result = StrategyEditResult::Superseded;
    core.apply(FeedMsg::StrategyEdits(replies));
    assert_eq!(
        core.created_strategies(&batch),
        Some(vec![Unverified(Vec::new())])
    );
}

/// A resolution message of `ids`, each confirming revision `(1, id)`.
fn resolutions(ids: std::ops::Range<u64>) -> FeedMsg {
    let actual = Arc::new(moonproto::StrategySnapshot::new(
        0,
        1,
        0,
        false,
        moonproto::StrategyKind::MANUAL,
        "",
        moonproto::StrategyFields::new(),
    ));
    FeedMsg::StrategyEdits(crate::feed::StrategyEditSnapshot {
        open: Vec::new(),
        resolved: ids
            .map(|id| crate::feed::StrategyEditResolution {
                id,
                result: crate::feed::StrategyEditResult::Confirmed,
                sent_revision: (1, id),
                actual: actual.clone(),
                changes: Vec::new(),
            })
            .collect(),
    })
}

/// The Station reads the ring once per drain. A batch resolved in one message and a single
/// resolution right behind it in the same drain used to cut the ring back to the cap, and the
/// batch's first strategies then read as unanswered although the core had confirmed them.
#[test]
fn a_large_batch_survives_the_next_resolution_of_the_same_drain() {
    let mut core = CoreData::new();
    core.apply(resolutions(0..300));
    core.apply(resolutions(1_000..1_001));
    assert_eq!(core.strategy_edit_notes_since(0).count(), 301);
    assert!(core.strategy_edit_notes_since(0).any(|note| note.id == 0));
}

/// Kept past the cap only while young: once aged, the ring is back at its cap on the next
/// resolution, so a large batch does not hold memory for good.
#[test]
fn an_aged_batch_is_trimmed_back_to_the_cap() {
    let mut core = CoreData::new();
    core.apply(resolutions(0..300));
    for note in core.strategy_edit_notes.iter_mut() {
        note.at_ms -= crate::feed::STRATEGY_EDIT_NOTE_KEEP_MS;
    }
    core.apply(resolutions(1_000..1_001));
    assert_eq!(
        core.strategy_edit_notes_since(0).count(),
        crate::feed::STRATEGY_EDIT_NOTE_CAP
    );
    assert!(
        core.strategy_edit_notes_since(0)
            .any(|note| note.id == 1_000)
    );
}

/// Breakage: the time of a wallet list dying with the list — a replacement feed starts from
/// empty, unanswered lists, and without the time it leaves behind nothing says that another core
/// of the same account now holds an OLDER list than this one once did.
#[test]
fn a_wallet_list_that_is_replaced_by_an_unanswered_one_leaves_its_time_behind() {
    let snapshot = |arrived_ms| crate::feed::TransferAssetsSnapshot {
        arrived_ms,
        ..Default::default()
    };
    let mut core = CoreData::new();
    core.apply(FeedMsg::TransferAssets(snapshot([1_000, 2_000, 0])));
    core.apply(FeedMsg::TransferAssets(snapshot([0, 0, 0])));
    assert_eq!(core.transfer_assets.arrived_ms, [0, 0, 0]);
    assert_eq!(core.transfer_seen_ms, [1_000, 2_000, 0]);
    // A later answer only ever moves it forward.
    core.apply(FeedMsg::TransferAssets(snapshot([3_000, 500, 0])));
    assert_eq!(core.transfer_seen_ms, [3_000, 2_000, 0]);
}

/// `store.rs:file_entry_price_notices` keys a notice by MARKET, so a correction on one coin never
/// lights another coin's chart; a repeat of the same market replaces the old one under a NEWER
/// `seq`, which is what restarts its display; and a stale notice is pruned on the next arrival.
#[test]
fn entry_price_notices_are_per_market_and_restart_on_repeat() {
    use crate::feed::{ENTRY_NOTICE_RETAIN, EntryPriceCorrection};
    let at = std::time::Instant::now();
    let correction = |market: &str| EntryPriceCorrection::from_wire(market, 0.5, 0.4, 0.6).unwrap();
    let mut core = CoreData::new();
    core.apply(FeedMsg::EntryPriceCorrections(vec![correction(
        "XALPHAUSDT",
    )]));
    assert!(core.entry_price_notices.contains_key("XALPHAUSDT"));
    assert!(!core.entry_price_notices.contains_key("XBETAUSDT"));
    let first = core.entry_price_notices["XALPHAUSDT"].seq;

    core.file_entry_price_notices(vec![correction("XALPHAUSDT")], at);
    let repeat = &core.entry_price_notices["XALPHAUSDT"];
    assert!(repeat.seq > first, "an identical repeat is a new notice");
    assert_eq!(repeat.received_at, at);
    assert_eq!(core.entry_price_rev, repeat.seq);

    core.file_entry_price_notices(
        vec![correction("XBETAUSDT")],
        at + ENTRY_NOTICE_RETAIN + std::time::Duration::from_millis(1),
    );
    assert!(
        !core.entry_price_notices.contains_key("XALPHAUSDT"),
        "a notice past the retention is pruned"
    );
    assert!(core.entry_price_notices.contains_key("XBETAUSDT"));
}

/// A Linux host state with packages waiting, nothing running.
fn linux_state(revision: i64) -> Arc<crate::feed::LinuxUpdateState> {
    Arc::new(crate::feed::LinuxUpdateState {
        host_id: "vps-1".to_string(),
        host: "vps".to_string(),
        revision,
        phase: crate::feed::LinuxUpdatePhase::Idle,
        available: Some(7),
        severity: crate::feed::LinuxUpdateSeverity::Noncritical,
        checked_utc: Some(1_700_000_000),
        check_error: String::new(),
        severity_error: String::new(),
        detail: String::new(),
        cores: vec!["one".to_string()],
        progress_percent: String::new(),
        progress_message: String::new(),
        events: Vec::new(),
    })
}

/// Only the answer to the request this terminal waits on settles it, and a refusal is kept for
/// the reader; an answer to an id the store gave up on changes nothing.
#[test]
fn a_linux_update_answer_settles_only_the_request_it_answers() {
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::Status(ConnStatus::Ready));
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(4))));
    assert!(cd.linux_update_fresh);

    cd.apply(FeedMsg::LinuxUpdateSent(Ok(11)));
    assert_eq!(cd.linux_update_pending, Some(11));
    let rev = cd.linux_update_rev;
    cd.apply(FeedMsg::LinuxUpdateReply {
        reply_to: 99,
        error: "stale".to_string(),
    });
    assert_eq!(cd.linux_update_pending, Some(11));
    assert_eq!(cd.linux_update_rev, rev);

    cd.apply(FeedMsg::LinuxUpdateReply {
        reply_to: 11,
        error: "revision changed".to_string(),
    });
    assert_eq!(cd.linux_update_pending, None);
    assert_eq!(cd.linux_update_error.as_deref(), Some("revision changed"));

    cd.apply(FeedMsg::LinuxUpdateSent(Ok(12)));
    assert_eq!(
        cd.linux_update_error, None,
        "a new send clears the old refusal"
    );
    cd.apply(FeedMsg::LinuxUpdateReply {
        reply_to: 12,
        error: String::new(),
    });
    assert_eq!(cd.linux_update_error, None);
}

/// A lost link keeps the phase on screen — a rebooting VPS drops its cores — but nothing may be
/// started from it, and a request sent before the drop is no longer waited on. A replacement
/// connection forgets the machine entirely.
#[test]
fn a_lost_link_keeps_the_linux_state_stale_and_a_replacement_clears_it() {
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::Status(ConnStatus::Ready));
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(4))));
    cd.apply(FeedMsg::LinuxUpdateSent(Ok(5)));
    cd.linux_update_error = Some("old".to_string());

    cd.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert!(cd.linux_update.is_some());
    assert!(!cd.linux_update_fresh);
    assert_eq!(cd.linux_update_pending, None);

    cd.begin_connection_attempt();
    assert!(cd.linux_update.is_none());
    assert_eq!(cd.linux_update_error, None);
}

/// A refusal is about the state it was refused against: a newer revision (typically another
/// terminal's maintenance starting) clears it, so it stops covering the live progress.
#[test]
fn a_newer_linux_state_clears_an_old_refusal() {
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::Status(ConnStatus::Ready));
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(4))));
    cd.apply(FeedMsg::LinuxUpdateSent(Ok(1)));
    cd.apply(FeedMsg::LinuxUpdateReply {
        reply_to: 1,
        error: "revision changed".to_string(),
    });
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(4))));
    assert!(
        cd.linux_update_error.is_some(),
        "the same revision keeps it"
    );
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(5))));
    assert_eq!(cd.linux_update_error, None);
}

/// The feed applies a status change before the settings events of the same batch, so a refusal
/// queued just behind a link drop arrives after the wait has ended — and must still be shown.
#[test]
fn a_refusal_behind_a_link_drop_is_still_reported() {
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::Status(ConnStatus::Ready));
    cd.apply(FeedMsg::LinuxUpdate(Some(linux_state(4))));
    cd.apply(FeedMsg::LinuxUpdateSent(Ok(8)));
    cd.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert_eq!(cd.linux_update_pending, None);
    cd.apply(FeedMsg::LinuxUpdateReply {
        reply_to: 8,
        error: "maintenance already running".to_string(),
    });
    assert_eq!(
        cd.linux_update_error.as_deref(),
        Some("maintenance already running")
    );
}

/// A Report panel learns a core refused its hide/restore only through this counter: the toast
/// drain names the core by display name and runs in the active window alone. Counting other
/// failures, or dropping the count when the toast queue is drained, would deselect rows the core
/// never refused or leave refused ones selected.
#[test]
fn a_rejected_report_hide_counts_once_per_refusal_and_outlives_the_toast_drain() {
    use crate::feed::{EngineActionKind, EngineActionResult};

    let mut cd = CoreData::new();
    cd.apply(FeedMsg::EngineActions(vec![
        EngineActionResult::not_sent(EngineActionKind::ReportRowsRejected, "changed".into()),
        EngineActionResult::not_sent(EngineActionKind::CoreRestart, "offline".into()),
    ]));
    assert_eq!(cd.report_rows_rejected, 1);
    // The toast is still queued for the drain, and draining it leaves the count alone.
    assert_eq!(cd.take_engine_actions().len(), 2);
    assert_eq!(cd.report_rows_rejected, 1);

    cd.apply(FeedMsg::EngineActions(vec![EngineActionResult::not_sent(
        EngineActionKind::ReportRowsRejected,
        "changed".into(),
    )]));
    assert_eq!(cd.report_rows_rejected, 2);
}

/// A chart takes down the preview of a dropped stop line only through this counter, so every failed
/// stop move has to advance it, and nothing else may: another failure arriving while a drag is being
/// confirmed would snap the line back to a price the core is about to leave.
#[test]
fn only_a_failed_stop_move_advances_its_counter() {
    use crate::feed::{EngineActionKind, EngineActionResult};

    let failed = |unknown| {
        let kind = EngineActionKind::MoveStopLoss {
            market: "GTCUSDT".into(),
            price: 0.1234,
            unknown,
        };
        EngineActionResult::not_sent(kind, "reason".into())
    };
    let mut cd = CoreData::new();
    cd.apply(FeedMsg::EngineActions(vec![EngineActionResult::not_sent(
        EngineActionKind::CoreRestart,
        "offline".into(),
    )]));
    assert_eq!(cd.stop_moves_failed, 0);
    cd.apply(FeedMsg::EngineActions(vec![failed(false), failed(true)]));
    assert_eq!(cd.stop_moves_failed, 2);
}
