//! Mutation proofs for the per-IP core-update queue.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};

use super::*;
use crate::feed::{ConnStatus, CoreEndpoint, FeedMsg, UpdateTarget};
use crate::market::{MarketDataMode, MarketDataSource, MarketStore};
use crate::session::CoreStore;
use crate::session::store::CoreData;

fn tick(ms: i64) -> UpdateTime {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    UpdateTime {
        unix_ms: ms,
        instant: *START + std::time::Duration::from_millis(ms as u64),
    }
}

/// Retaining the old handle during reconnect would leave its retry loop sleeping or retrying
/// beside the replacement feed. Exercise the same public entry point used by update respawns.
#[test]
fn backoff_explicit_reconnect_stops_the_old_retry_loop() {
    let server: crate::config::ServerConfig = serde_json::from_str(
        r#"{"id":91003,"uid":91003,"name":"reconnect fixture","synthetic":true}"#,
    )
    .unwrap();
    let config = crate::config::AppConfig::headless(vec![server.clone()]);
    let (handle, attempts, done) = crate::feed::tests::backoff_feed(server.clone());
    let commands = handle.cmd_tx.clone();
    attempts
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    assert!(matches!(
        handle.rx.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(FeedMsg::Status(ConnStatus::Failed(_)))
    ));
    let mut manager = manager();
    manager.sessions.push(crate::session::CoreSession {
        id: server.id,
        name: server.name.clone(),
        group: server.group.clone(),
        conn_sig: crate::session::conn_sig(&server),
        handle,
    });
    assert!(manager.reconnect(server.id, &config, None));
    done.recv_timeout(std::time::Duration::from_millis(500))
        .unwrap();
    assert!(
        attempts.try_recv().is_err(),
        "old feed retried after reconnect"
    );
    assert_eq!(manager.sessions.len(), 1);
    drop(commands);
    drop(manager);
}

/// Configuration-driven removal clears stop overrides, while reconnect keeps the same core alive.
#[test]
fn reconcile_removal_forgets_stop_overrides() {
    let server: crate::config::ServerConfig = serde_json::from_str(
        r#"{"id":91004,"uid":91004,"name":"removal fixture","synthetic":true}"#,
    )
    .unwrap();
    let config = crate::config::AppConfig::headless(vec![server.clone()]);
    let (_, handle) = crate::feed::trade_sound_test_feed();
    let mut manager = manager();
    manager.sessions.push(crate::session::CoreSession {
        id: server.id,
        name: server.name.clone(),
        group: server.group.clone(),
        conn_sig: crate::session::conn_sig(&server),
        handle,
    });
    crate::feed::trade::note_stop_override(server.id, 77, crate::feed::OrderStopKind::VStop, false);

    assert!(manager.reconnect(server.id, &config, None));
    assert!(!crate::feed::trade::stop_overrides_for(server.id).is_empty());
    manager.reconcile(&crate::config::AppConfig::headless(Vec::new()), None);

    assert!(crate::feed::trade::stop_overrides_for(server.id).is_empty());
}

/// Build a manager with no feed threads, so queue transitions can be driven by retained store data.
fn manager() -> SessionManager {
    let market = MarketStore::shared(0.0);
    let market_source = MarketDataSource::new(market.clone());
    SessionManager {
        blacklists_sent: std::sync::Mutex::new(HashMap::new()),
        trade_sounds: Vec::new(),
        trade_sound_epochs: HashMap::new(),
        catchup_last: HashMap::new(),
        catchup_unknown: Default::default(),
        catchup_running: Default::default(),
        sessions: Vec::new(),
        config_order: Vec::new(),
        feed_wake: None,
        order_retirement: Default::default(),
        store: CoreStore::default(),
        market,
        market_source,
        mode: MarketDataMode::default(),
        core_venue: HashMap::new(),
        core_base: HashMap::new(),
        core_market: HashMap::new(),
        core_spot_currencies: Default::default(),
        market_switches: Default::default(),
        core_provider: HashMap::new(),
        providers: HashMap::new(),
        ready_lapses: Default::default(),
        silent_providers: Default::default(),
        wanted: HashMap::new(),
        pending_drop: HashMap::new(),
        wanted_orderbook: HashMap::new(),
        pending_ob_drop: HashMap::new(),
        last_cmd: HashMap::new(),
        compact_split: Default::default(),
        core_updates: CoreUpdateQueue::default(),
        identity_respawns: Default::default(),
        dial_confirmed: Default::default(),
    }
}

/// Return a ready core snapshot at `address`, with the update-completion inputs populated.
fn ready_core(address: IpAddr) -> CoreData {
    let mut data = CoreData::new();
    data.status = ConnStatus::Ready;
    data.endpoint = Some(CoreEndpoint {
        address,
        port: 8_888,
    });
    data.server_version = Some(100);
    data.startup.state = crate::feed::CoreStartupState::Ready;
    data
}

/// Insert one retained core snapshot into a test manager without opening a live feed.
fn insert_core(manager: &mut SessionManager, core: CoreId, data: CoreData) {
    manager.store.ensure(core);
    *manager
        .store
        .core_mut(core)
        .expect("ensure must create the requested core") = data;
}

/// `core_update.rs:pop_ready_lanes` must defer a ready sibling when another in-flight core moved
/// onto its IP; deleting the cross-lane scan would start two simultaneous MoonBot updates there.
#[test]
fn moved_in_flight_core_blocks_a_ready_sibling_on_its_new_ip() {
    let old_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
    let shared_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
    let moved_core = 1;
    let queued_core = 2;
    let mut manager = manager();

    insert_core(&mut manager, moved_core, ready_core(shared_ip));
    insert_core(&mut manager, queued_core, ready_core(shared_ip));
    manager.core_updates.phases.insert(
        moved_core,
        CoreUpdatePhase::Sent {
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            epoch0: 0,
            sent_at: tick(0),
            rejects0: 0,
            addressed: None,
        },
    );
    manager.core_updates.lanes.insert(
        old_ip,
        Lane {
            order: VecDeque::new(),
            active: Some(moved_core),
            stalled: false,
        },
    );
    manager.core_updates.phases.insert(
        queued_core,
        CoreUpdatePhase::Queued {
            lane: shared_ip,
            held: false,
            not_ready_since: None,
        },
    );
    manager.core_updates.attempts.insert(
        queued_core,
        AttemptMeta {
            started: tick(0),
            core_name: "queued".to_string(),
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            restarts0: 0,
        },
    );
    manager.core_updates.lanes.insert(
        shared_ip,
        Lane {
            order: VecDeque::from([queued_core]),
            active: None,
            stalled: false,
        },
    );

    manager.pop_ready_lanes(tick(1));

    assert!(
        matches!(
            manager.core_update_phase(queued_core),
            Some(CoreUpdatePhase::Queued { lane, .. }) if *lane == shared_ip
        ),
        "a live core that moved onto this IP must defer the sibling instead of starting it"
    );
}

/// `core_update.rs:advance_in_flight_updates` must require `conn_epoch > epoch0`; changing it to
/// `>=` accepts a core that never departed and lets its IP lane advance while the update runs.
#[test]
fn unchanged_connection_epoch_keeps_a_sent_update_out_of_waiting() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 1));
    let core = 7;
    let mut manager = manager();
    let mut data = ready_core(ip);
    data.conn_epoch = 41;
    insert_core(&mut manager, core, data);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Sent {
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            epoch0: 41,
            sent_at: tick(0),
            rejects0: 0,
            addressed: None,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::new(),
            active: Some(core),
            stalled: false,
        },
    );

    manager.advance_in_flight_updates(tick(1));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Sent { epoch0: 41, .. })
        ),
        "unchanged epoch proves the core never left Ready, so this update cannot enter Waiting"
    );
}

/// A core back from its update settles on the build its kept client reports: no respawn is asked
/// for, and nothing is judged while the build is still withheld (after a restart the feed sends it
/// only once MoonProto confirms the new process). Breaks when settling waits for a fresh client
/// again, or judges a core whose build has not arrived.
#[test]
fn waiting_settles_on_the_build_the_kept_client_reports() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 2));
    let core = 8;
    let mut manager = manager();
    let mut data = ready_core(ip);
    data.conn_epoch = 12;
    data.server_version = None;
    insert_core(&mut manager, core, data);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            epoch0: 11,
            sent_at: tick(0),
            addressed: None,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::new(),
            active: Some(core),
            stalled: false,
        },
    );

    manager.advance_in_flight_updates(tick(2));
    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Waiting { .. })
        ),
        "a Ready core whose build is still withheld must not be judged"
    );

    manager
        .store
        .core_mut(core)
        .expect("inserted core must remain in the retained store")
        .server_version = Some(101);
    manager.advance_in_flight_updates(tick(3));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Done(CoreUpdateOutcome::Succeeded {
                from: Some(100),
                to: 101,
                to_suffix: None
            }))
        ),
        "the confirmed build settles the attempt on the client that never went away"
    );
    assert!(
        manager
            .take_identity_respawn_requests(std::time::Instant::now())
            .is_empty(),
        "verifying an update must not replace the client"
    );
    assert_eq!(
        manager
            .core_updates
            .lanes
            .get(&ip)
            .and_then(|lane| lane.active),
        None,
        "the settled attempt frees its lane"
    );
}

/// `core_update.rs:active_from` must keep `Waiting` active; moving it to `None` starts a sibling
/// update on the same IP while the first MoonBot update is still coming back.
#[test]
fn waiting_core_blocks_a_ready_sibling_on_its_new_ip() {
    let old_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3));
    let shared_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 4));
    let waiting_core = 3;
    let queued_core = 4;
    let mut manager = manager();

    insert_core(&mut manager, waiting_core, ready_core(shared_ip));
    insert_core(&mut manager, queued_core, ready_core(shared_ip));
    manager.core_updates.phases.insert(
        waiting_core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            epoch0: 11,
            sent_at: tick(0),
            addressed: None,
        },
    );
    manager.core_updates.lanes.insert(
        old_ip,
        Lane {
            order: VecDeque::new(),
            active: Some(waiting_core),
            stalled: false,
        },
    );
    manager.core_updates.phases.insert(
        queued_core,
        CoreUpdatePhase::Queued {
            lane: shared_ip,
            held: false,
            not_ready_since: None,
        },
    );
    manager.core_updates.attempts.insert(
        queued_core,
        AttemptMeta {
            started: tick(0),
            core_name: "queued".to_string(),
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            restarts0: 0,
        },
    );
    manager.core_updates.lanes.insert(
        shared_ip,
        Lane {
            order: VecDeque::from([queued_core]),
            active: None,
            stalled: false,
        },
    );

    manager.pop_ready_lanes(tick(2));

    assert!(
        matches!(
            manager.core_update_phase(queued_core),
            Some(CoreUpdatePhase::Queued { lane, .. }) if *lane == shared_ip
        ),
        "a waiting core that moved onto this IP must defer the sibling instead of starting it"
    );
}

/// `core_update.rs:current_lane` must recognize `Waiting` through `active_from`, and settling it
/// must release the lane; otherwise every same-IP sibling stays queued.
#[test]
fn settled_waiting_core_releases_its_lane_to_a_ready_sibling() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5));
    let waiting_core = 5;
    let queued_core = 6;
    let mut manager = manager();

    let mut waiting_data = ready_core(ip);
    waiting_data.conn_epoch = 12;
    waiting_data.server_version = None;
    insert_core(&mut manager, waiting_core, waiting_data);
    insert_core(&mut manager, queued_core, ready_core(ip));
    manager.core_updates.phases.insert(
        waiting_core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            epoch0: 11,
            sent_at: tick(0),
            addressed: None,
        },
    );
    manager.core_updates.phases.insert(
        queued_core,
        CoreUpdatePhase::Queued {
            lane: ip,
            held: false,
            not_ready_since: None,
        },
    );
    manager.core_updates.attempts.insert(
        queued_core,
        AttemptMeta {
            started: tick(0),
            core_name: "queued".to_string(),
            target: UpdateTarget::Release,
            from: Some(100),
            from_suffix: None,
            restarts0: 0,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::from([queued_core]),
            active: Some(waiting_core),
            stalled: false,
        },
    );

    manager.advance_in_flight_updates(tick(2));
    manager.pop_ready_lanes(tick(2));

    assert!(
        matches!(
            manager.core_update_phase(queued_core),
            Some(CoreUpdatePhase::Queued { lane, .. }) if *lane == ip
        ),
        "the in-flight Waiting core must keep its same-IP sibling queued"
    );

    manager
        .store
        .core_mut(waiting_core)
        .expect("inserted core must remain in the retained store")
        .server_version = Some(101);
    manager.advance_in_flight_updates(tick(3));
    manager.pop_ready_lanes(tick(3));

    assert!(
        matches!(
            manager.core_update_phase(queued_core),
            Some(CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
                UpdateFailure::NotSent
            )))
        ),
        "once the update settles, the lane must pop and attempt its ready sibling"
    );
}

/// `core_update.rs:advance_in_flight_updates` must check departure before rejection; reordering
/// those branches reports a genuinely updating named build as refused and advances its IP lane.
#[test]
fn departed_named_update_enters_waiting_before_a_later_rejection_is_considered() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 3));
    let core = 9;
    let mut manager = manager();
    let mut data = ready_core(ip);
    data.conn_epoch = 43;
    data.update_rejects = 8;
    insert_core(&mut manager, core, data);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Sent {
            target: UpdateTarget::Named("MoonBot-F8".to_string()),
            from: Some(100),
            from_suffix: None,
            epoch0: 42,
            sent_at: tick(0),
            rejects0: 7,
            addressed: None,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::new(),
            active: Some(core),
            stalled: false,
        },
    );

    manager.advance_in_flight_updates(tick(1));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Waiting { epoch0: 42, .. })
        ),
        "a moved connection epoch proves departure, so a simultaneous rejection cannot release the in-flight IP lane"
    );
}

/// `core_update.rs:advance_in_flight_updates` must gate refusal on `UpdateTarget::Named`; dropping
/// it reports a release update as refused and advances its still-in-flight IP lane.
#[test]
fn rejection_finishes_named_updates_but_leaves_release_updates_sent() {
    let release_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 4));
    let named_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 5));
    let release_core = 10;
    let named_core = 11;
    let mut manager = manager();

    for (core, ip, target) in [
        (release_core, release_ip, UpdateTarget::Release),
        (
            named_core,
            named_ip,
            UpdateTarget::Named("MoonBot-F8".to_string()),
        ),
    ] {
        let mut data = ready_core(ip);
        data.conn_epoch = 50;
        data.update_rejects = 4;
        insert_core(&mut manager, core, data);
        manager.core_updates.phases.insert(
            core,
            CoreUpdatePhase::Sent {
                target,
                from: Some(100),
                from_suffix: None,
                epoch0: 50,
                sent_at: tick(0),
                rejects0: 3,
                addressed: None,
            },
        );
        manager.core_updates.lanes.insert(
            ip,
            Lane {
                order: VecDeque::new(),
                active: Some(core),
                stalled: false,
            },
        );
    }

    manager.advance_in_flight_updates(tick(1));

    assert!(
        matches!(
            manager.core_update_phase(release_core),
            Some(CoreUpdatePhase::Sent {
                target: UpdateTarget::Release,
                ..
            })
        ),
        "a rejection line alone cannot release a sent release-update lane"
    );
    assert!(
        matches!(
            manager.core_update_phase(named_core),
            Some(CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
                UpdateFailure::Rejected
            )))
        ),
        "the same new rejection must finish a named update as refused"
    );
}

/// `store.rs:CoreData::apply` must bump `conn_epoch` only on `Ready -> not-Ready`; changing the
/// edge guard to `true` counts reconnect backoff messages as departures and falsely completes an update.
#[test]
fn reconnect_backoff_counts_as_one_connection_departure() {
    let mut data = CoreData::new();

    data.apply(FeedMsg::Status(ConnStatus::Ready));
    data.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting".into())));
    data.apply(FeedMsg::Status(ConnStatus::Connecting));

    assert_eq!(
        data.conn_epoch, 1,
        "one Ready-to-down transition is one departure even when reconnect backoff reports twice"
    );
}

/// A test build can carry the release's own number. When the core sends no letter, a
/// Named attempt that restarted onto that number is still installed.
///
/// Breaks when a missing letter is treated as a failed compare: every older core, which sends
/// no letter, would read "version did not change" after a named install.
#[test]
fn a_named_build_on_the_same_number_is_installed() {
    let named = UpdateTarget::Named("MoonBot-R2".to_string());
    assert_eq!(
        verified_outcome(&named, Some(771), 771, None, true),
        CoreUpdateOutcome::Succeeded {
            from: Some(771),
            to: 771,
            to_suffix: None,
        }
    );
    assert_eq!(
        verified_outcome(&named, Some(770), 771, None, true),
        CoreUpdateOutcome::Succeeded {
            from: Some(770),
            to: 771,
            to_suffix: None,
        }
    );
}

/// A same-number Named attempt with no proof the core process restarted (an ordinary network
/// reconnect to the same process also settles) stays `Unchanged`.
///
/// Breaks when the restart proof is ignored: a reconnect blip reads "installed".
#[test]
fn a_named_build_without_a_restart_proof_stays_unchanged() {
    let named = UpdateTarget::Named("MoonBot-R2".to_string());
    assert_eq!(
        verified_outcome(&named, Some(771), 771, None, false),
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: None,
        }
    );
}

/// A Release attempt keeps the number comparison: an equal number is `Unchanged`.
///
/// Breaks when the Named rule leaks onto Release: an already-current core would read "updated".
#[test]
fn a_release_on_the_same_number_stays_unchanged() {
    let release = UpdateTarget::Release;
    assert_eq!(
        verified_outcome(&release, Some(771), 771, Some("R3"), true),
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: Some("R3".to_string()),
        }
    );
    assert_eq!(
        verified_outcome(&release, Some(770), 771, None, true),
        CoreUpdateOutcome::Succeeded {
            from: Some(770),
            to: 771,
            to_suffix: None,
        }
    );
    assert_eq!(
        verified_outcome(&release, None, 771, None, true),
        CoreUpdateOutcome::Succeeded {
            from: None,
            to: 771,
            to_suffix: None,
        }
    );
}

/// `verified_outcome` installs a named build only when the restarted core reports that letter.
///
/// Breaks when the letter is ignored: `MoonBot-R3` would count as installed on a core that came
/// back as `R2`, as a release (`Some("")`), or without having restarted.
#[test]
fn a_named_build_is_installed_only_when_the_restarted_core_reports_its_letter() {
    let named = UpdateTarget::Named("MoonBot-R3".to_string());
    assert_eq!(
        verified_outcome(&named, Some(771), 771, Some("R3"), true),
        CoreUpdateOutcome::Succeeded {
            from: Some(771),
            to: 771,
            to_suffix: Some("R3".to_string()),
        }
    );
    assert_eq!(
        verified_outcome(&named, Some(771), 771, Some("r3"), true),
        CoreUpdateOutcome::Succeeded {
            from: Some(771),
            to: 771,
            to_suffix: Some("r3".to_string()),
        }
    );
    assert_eq!(
        verified_outcome(&named, Some(771), 771, Some("R2"), true),
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: Some("R2".into()),
        }
    );
    assert_eq!(
        verified_outcome(&named, Some(771), 771, Some(""), true),
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: Some(String::new()),
        }
    );
    assert!(
        !matches!(
            verified_outcome(&named, Some(771), 771, Some("R3"), false),
            CoreUpdateOutcome::Succeeded { .. }
        ),
        "the expected letter without a process restart is not an install"
    );
    assert_eq!(
        verified_outcome(&named, Some(770), 771, Some("R2"), true),
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: Some("R2".into()),
        }
    );
}

/// A named install is judged from the letter the restarted process reports on the kept client.
///
/// Breaks when the build is judged before it arrives, or when the restart proof
/// (`report_traces_epoch` past `restarts0`) stops reaching `verified_outcome`.
#[test]
fn a_named_install_is_judged_from_the_restarted_process_letter() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 9));
    let core = 19;
    let mut manager = manager();
    let mut data = ready_core(ip);
    data.conn_epoch = 42;
    data.server_version = None;
    data.server_version_suffix = None;
    data.report_traces_epoch = 1;
    insert_core(&mut manager, core, data);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Named("MoonBot-R3".to_string()),
            from: Some(771),
            from_suffix: Some("R2".to_string()),
            epoch0: 41,
            sent_at: tick(0),
            addressed: None,
        },
    );
    manager.core_updates.attempts.insert(
        core,
        AttemptMeta {
            started: tick(0),
            core_name: "named".to_string(),
            target: UpdateTarget::Named("MoonBot-R3".to_string()),
            from: Some(771),
            from_suffix: Some("R2".to_string()),
            restarts0: 0,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::new(),
            active: Some(core),
            stalled: false,
        },
    );

    manager.advance_in_flight_updates(tick(2));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Waiting { .. })
        ),
        "no build yet, so nothing to judge"
    );

    let data = manager
        .store
        .core_mut(core)
        .expect("inserted core must remain in the retained store");
    data.server_version = Some(771);
    data.server_version_suffix = Some("R3".to_string());
    manager.advance_in_flight_updates(tick(3));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Done(CoreUpdateOutcome::Succeeded {
                from: Some(771),
                to: 771,
                to_suffix: Some(suffix),
            })) if suffix == "R3"
        ),
        "the restarted process's R3 is the install"
    );
    assert_eq!(
        manager
            .core_update_history()
            .back()
            .map(|row| row.from_suffix.clone()),
        Some(Some("R2".to_string())),
        "the history row keeps the letter captured before the install"
    );
}

/// `cores_behind` compares build numbers. A letter must not split two cores on the same number.
#[test]
fn a_build_letter_does_not_put_a_core_behind() {
    let mut manager = manager();
    let mut named = ready_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 1)));
    named.server_version = Some(771);
    named.server_version_suffix = Some("R3".to_string());
    let mut release = ready_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 2)));
    release.server_version = Some(771);
    release.server_version_suffix = Some(String::new());
    insert_core(&mut manager, 1, named);
    insert_core(&mut manager, 2, release);

    assert!(manager.cores_behind().is_empty());
}

/// A Windows core on 7.76 and a Linux core on 7.75, both reporting `Some(0)`: neither has a
/// package ready, so nobody is offered anything. The old fleet maximum put the Linux core behind
/// the Windows core's running build, which it cannot install.
#[test]
fn a_neighbours_newer_build_offers_nothing() {
    let mut manager = manager();
    insert_core(
        &mut manager,
        1,
        release_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 1)), 776, Some(0)),
    );
    insert_core(
        &mut manager,
        2,
        release_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 2)), 775, Some(0)),
    );

    assert!(manager.cores_behind().is_empty());
    assert_eq!(manager.core_release_offer(1), None);
    assert_eq!(manager.core_release_offer(2), None);
}

/// The Linux core reports 7.77 prepared: only it is offered 7.77, the Windows core on 7.76 with
/// nothing prepared is not, and "Update the cores behind" queues exactly that number for it.
#[test]
fn only_the_core_that_prepared_a_release_is_offered_it() {
    let mut manager = manager();
    let windows = IpAddr::V4(Ipv4Addr::new(10, 1, 0, 1));
    let linux = IpAddr::V4(Ipv4Addr::new(10, 1, 0, 2));
    ready_core_on_build(&mut manager, 1, windows, "");
    ready_core_on_build(&mut manager, 2, linux, "");
    insert_core(&mut manager, 1, release_core(windows, 776, Some(0)));
    insert_core(&mut manager, 2, release_core(linux, 775, Some(777)));

    assert_eq!(manager.cores_behind(), vec![2]);
    assert_eq!(manager.core_release_offer(1), None);
    assert_eq!(manager.core_release_offer(2), Some(777));

    let report = manager.enqueue_offered_releases(&[1, 2], 10);
    assert_eq!((report.accepted, report.skipped_current), (1, 1));
    assert!(manager.core_update_phase(1).is_none());
    assert_eq!(
        manager.last_update_target(2),
        Some(UpdateTarget::ReleaseVersion(777))
    );
}

/// A prepared release from a runtime state the core has not confirmed is no data: no offer, even
/// when it is newer than the running build.
#[test]
fn an_unconfirmed_prepared_release_offers_nothing() {
    let mut manager = manager();
    let mut unconfirmed = release_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 1)), 775, Some(777));
    unconfirmed.runtime_state_confirmed = false;
    insert_core(&mut manager, 1, unconfirmed);
    insert_core(
        &mut manager,
        2,
        release_core(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 2)), 775, None),
    );

    assert!(manager.cores_behind().is_empty());
    assert_eq!(manager.core_release_offer(1), None);
    assert_eq!(manager.core_release_offer(2), None);
}

/// `core_updates.json` rows written before the letter fields still load, with those fields absent.
#[test]
fn an_old_core_update_record_deserializes_without_letter_fields() {
    let raw = r#"{
        "core": 7,
        "core_name": "core-7",
        "lane_addr": "10.0.0.7",
        "from": 771,
        "started_ms": 1,
        "ended_ms": 2,
        "target": "Release",
        "outcome": {"Unchanged": {"version": 771}}
    }"#;
    let row: CoreUpdateRecord = serde_json::from_str(raw).expect("old row must parse");
    assert_eq!(row.from, Some(771));
    assert_eq!(row.from_suffix, None);
    assert_eq!(
        row.outcome,
        CoreUpdateOutcome::Unchanged {
            version: 771,
            to_suffix: None,
        }
    );

    let succeeded: CoreUpdateOutcome =
        serde_json::from_str(r#"{"Succeeded":{"from":770,"to":771}}"#).expect("old outcome");
    assert_eq!(
        succeeded,
        CoreUpdateOutcome::Succeeded {
            from: Some(770),
            to: 771,
            to_suffix: None,
        }
    );
}

/// Put `core` on `ip` as the failed `active` of a stalled lane, with `sibling` held behind it --
/// the state a `NeverDropped` failure leaves -- and give `core` a live session to enqueue through.
fn stalled_by(manager: &mut SessionManager, core: CoreId, sibling: CoreId, ip: IpAddr) {
    let (_tx, handle) = crate::feed::trade_sound_test_feed();
    manager.sessions.push(crate::session::CoreSession {
        id: core,
        name: format!("core-{core}"),
        group: String::new(),
        conn_sig: 0,
        handle,
    });
    insert_core(manager, core, ready_core(ip));
    insert_core(manager, sibling, ready_core(ip));
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(UpdateFailure::NeverDropped)),
    );
    manager.core_updates.phases.insert(
        sibling,
        CoreUpdatePhase::Queued {
            lane: ip,
            held: true,
            not_ready_since: None,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::from([sibling]),
            active: Some(core),
            stalled: true,
        },
    );
}

/// A live, Ready core on `ip` reporting `suffix`, with a session so `eligible` accepts it.
fn ready_core_on_build(manager: &mut SessionManager, core: CoreId, ip: IpAddr, suffix: &str) {
    let (_tx, handle) = crate::feed::trade_sound_test_feed();
    manager.sessions.push(crate::session::CoreSession {
        id: core,
        name: format!("core-{core}"),
        group: String::new(),
        conn_sig: 0,
        handle,
    });
    let mut data = ready_core(ip);
    data.server_version = Some(773);
    data.server_version_suffix = Some(suffix.to_string());
    insert_core(manager, core, data);
}

/// MoonBot 7.73 N9 skips a coordinated install of the build it already runs; an addressed one —
/// what this queue sends — still downloads and restarts. So a press must not queue a core already
/// on the named build, while a core on another letter, and any release press, still go.
#[test]
fn a_named_press_skips_cores_already_on_that_build() {
    let mut manager = manager();
    ready_core_on_build(
        &mut manager,
        31,
        IpAddr::V4(Ipv4Addr::new(10, 0, 10, 1)),
        "N9",
    );
    ready_core_on_build(
        &mut manager,
        32,
        IpAddr::V4(Ipv4Addr::new(10, 0, 10, 2)),
        "n9 ",
    );
    ready_core_on_build(
        &mut manager,
        33,
        IpAddr::V4(Ipv4Addr::new(10, 0, 10, 3)),
        "N8",
    );

    let report = manager.enqueue_core_updates(
        &[31, 32, 33],
        UpdateTarget::Named("MoonBot-N9".to_string()),
        10,
    );

    assert_eq!(report.skipped_current, 2, "case and padding aside");
    assert_eq!(report.accepted, 1);
    assert!(manager.core_update_phase(31).is_none());
    assert!(manager.core_update_phase(32).is_none());
    assert!(matches!(
        manager.core_update_phase(33),
        Some(CoreUpdatePhase::Queued { .. })
    ));

    let release = manager.enqueue_core_updates(&[31], UpdateTarget::Release, 11);
    assert_eq!((release.accepted, release.skipped_current), (1, 0));
}

/// A named install that timed out and stalled its lane may still land. Pressing that build again
/// skips the core — it runs it — but must release the stall its own failure caused, or the
/// siblings on its address stay held until the terminal restarts.
#[test]
fn skipping_a_core_already_on_the_build_releases_its_own_stall() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 9, 9));
    let (core, sibling) = (35, 36);
    let mut manager = manager();
    stalled_by(&mut manager, core, sibling, ip);
    manager.store.core_mut(core).unwrap().server_version_suffix = Some("L4".to_string());

    let report =
        manager.enqueue_core_updates(&[core], UpdateTarget::Named("MoonBot-L4".to_string()), 10);

    assert_eq!((report.accepted, report.skipped_current), (0, 1));
    let lane = &manager.core_updates.lanes[&ip];
    assert!(!lane.stalled, "the press must release the stall");
    assert!(matches!(
        manager.core_update_phase(sibling),
        Some(CoreUpdatePhase::Queued { held: false, .. })
    ));
}

/// `core_update.rs:enqueue_core_update` must release the lane its own failed core stalled when
/// that core is pressed again. Restoring the old `return false` drops the press without a word and
/// leaves the lane held until the terminal restarts -- the corrected build name never goes out.
#[test]
fn a_fresh_press_on_the_core_that_stalled_its_lane_releases_it() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 9, 1));
    let (core, sibling) = (21, 22);
    let mut manager = manager();
    stalled_by(&mut manager, core, sibling, ip);

    let target = UpdateTarget::Named("MoonBot-L4".to_string());
    assert!(manager.enqueue_core_update(core, target.clone(), 10));

    let lane = &manager.core_updates.lanes[&ip];
    assert!(!lane.stalled, "the press must release the stall");
    assert_eq!(lane.active, None);
    assert_eq!(lane.order, VecDeque::from([sibling, core]));
    assert!(matches!(
        manager.core_update_phase(core),
        Some(CoreUpdatePhase::Queued { held: false, .. })
    ));
    assert!(
        matches!(
            manager.core_update_phase(sibling),
            Some(CoreUpdatePhase::Queued { held: false, .. })
        ),
        "the sibling held behind the stall must be freed with it"
    );
    assert_eq!(manager.last_update_target(core), Some(target));
}

/// The release must wait for eligibility: a stalled core that is not `Ready` any more is refused
/// and its stall stays. Clearing before the `eligible` check would free the sibling behind an
/// attempt that was never proven finished, and still send nothing for the pressed core.
#[test]
fn a_press_on_an_ineligible_stalled_core_keeps_the_stall() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 9, 2));
    let (core, sibling) = (23, 24);
    let mut manager = manager();
    stalled_by(&mut manager, core, sibling, ip);
    manager.store.core_mut(core).unwrap().status = ConnStatus::Connecting;

    assert!(!manager.enqueue_core_update(core, UpdateTarget::Release, 10));

    let lane = &manager.core_updates.lanes[&ip];
    assert!(lane.stalled);
    assert_eq!(lane.active, Some(core));
}

/// A lane is keyed by the address pinned at enqueue, so a core that failed and came back on
/// another address must still release its old lane. Looking the stall up under the CURRENT
/// address misses it: the sibling stays held forever and the core loses its retry button.
#[test]
fn a_press_after_the_core_moved_address_releases_its_old_lane() {
    let old_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 9, 3));
    let new_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 9, 4));
    let (core, sibling) = (25, 26);
    let mut manager = manager();
    stalled_by(&mut manager, core, sibling, old_ip);
    manager.store.core_mut(core).unwrap().endpoint = Some(CoreEndpoint {
        address: new_ip,
        port: 8_888,
    });

    assert!(manager.enqueue_core_update(core, UpdateTarget::Release, 10));

    let old_lane = &manager.core_updates.lanes[&old_ip];
    assert!(
        !old_lane.stalled,
        "the stall on the old address must be released"
    );
    assert!(matches!(
        manager.core_update_phase(sibling),
        Some(CoreUpdatePhase::Queued { held: false, .. })
    ));
    assert_eq!(
        manager.core_updates.lanes[&new_ip].order,
        VecDeque::from([core])
    );
}

/// One core with an addressed update in flight: `Sent` against `sends0 = 0`, its lane active.
fn addressed_in_flight(
    ip: IpAddr,
    core: CoreId,
    data: CoreData,
    sent_at_ms: i64,
) -> SessionManager {
    let mut manager = manager();
    let epoch0 = data.conn_epoch;
    insert_core(&mut manager, core, data);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Sent {
            target: UpdateTarget::Named("MoonBot-N6".to_string()),
            from: Some(773),
            from_suffix: Some("N5".to_string()),
            epoch0,
            sent_at: tick(sent_at_ms),
            rejects0: 0,
            addressed: Some(AddressedUpdate::sent(0)),
        },
    );
    manager.core_updates.attempts.insert(
        core,
        AttemptMeta {
            started: tick(sent_at_ms),
            core_name: "n6".to_string(),
            target: UpdateTarget::Named("MoonBot-N6".to_string()),
            from: Some(773),
            from_suffix: Some("N5".to_string()),
            restarts0: 0,
        },
    );
    manager.core_updates.lanes.insert(
        ip,
        Lane {
            order: VecDeque::new(),
            active: Some(core),
            stalled: false,
        },
    );
    manager
}

/// The retained stage of request `uid`.
fn progress(uid: u64, stage: CoreUpdateStage, error: &str) -> crate::feed::CoreUpdateProgress {
    crate::feed::CoreUpdateProgress {
        request_uid: uid,
        stage,
        error: error.to_string(),
    }
}

/// A stage reported under this attempt's UID is recorded on `Sent`; the core's correlated
/// refusal then closes the attempt with its own text and frees the lane.
#[test]
fn addressed_update_records_its_stage_and_closes_on_the_cores_refusal() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 1));
    let core = 20;
    let mut data = ready_core(ip);
    data.core_update_sends = 1;
    data.core_update_request = Some(0xA1);
    data.core_update_progress = Some(progress(0xA1, CoreUpdateStage::Downloading, ""));
    let mut manager = addressed_in_flight(ip, core, data, 0);

    manager.advance_in_flight_updates(tick(1));
    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Sent {
                addressed: Some(AddressedUpdate {
                    uid: Some(0xA1),
                    stage: Some(CoreUpdateStage::Downloading),
                    package_ready: false,
                    ..
                }),
                ..
            })
        ),
        "the stage under this attempt's UID must be recorded"
    );

    manager.store.core_mut(core).unwrap().core_update_reply =
        Some((0xA1, "build MoonBot-N6 not found".to_string()));
    manager.advance_in_flight_updates(tick(2));
    assert_eq!(
        manager.core_update_phase(core),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::CoreError("build MoonBot-N6 not found".to_string())
        )))
    );
    let lane = manager.core_updates.lanes.get(&ip).unwrap();
    assert!(
        lane.active.is_none() && !lane.stalled,
        "the core kept running, so the lane advances"
    );
}

/// Before the feed reports this attempt's UID, the store still holds an earlier request's UID
/// and its failure; neither may be read as this attempt's.
#[test]
fn an_earlier_requests_failure_is_not_this_attempts() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 2));
    let core = 21;
    let mut data = ready_core(ip);
    data.core_update_request = Some(0xB0);
    data.core_update_progress = Some(progress(0xB0, CoreUpdateStage::Failed, "previous attempt"));
    let mut manager = addressed_in_flight(ip, core, data, 0);

    manager.advance_in_flight_updates(tick(1));

    assert!(matches!(
        manager.core_update_phase(core),
        Some(CoreUpdatePhase::Sent {
            addressed: Some(AddressedUpdate {
                uid: None,
                stage: None,
                ..
            }),
            ..
        })
    ));
}

/// A request the feed could not send closes as not sent and frees the lane at once, instead of
/// waiting out the never-dropped budget and stalling it.
#[test]
fn an_addressed_request_the_feed_could_not_send_frees_the_lane() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 3));
    let core = 22;
    let mut data = ready_core(ip);
    data.core_update_sends = 1;
    data.core_update_request = None;
    let mut manager = addressed_in_flight(ip, core, data, 0);

    manager.advance_in_flight_updates(tick(1));

    assert_eq!(
        manager.core_update_phase(core),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NotSent
        )))
    );
    assert!(!manager.core_updates.lanes.get(&ip).unwrap().stalled);
}

/// A core still downloading past the never-dropped budget has not hung; one that reported
/// nothing has.
#[test]
fn a_downloading_core_outlasts_the_never_dropped_budget() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 4));
    let core = 23;
    let mut data = ready_core(ip);
    data.core_update_sends = 1;
    data.core_update_request = Some(0xC1);
    data.core_update_progress = Some(progress(0xC1, CoreUpdateStage::Downloading, ""));
    let mut working = addressed_in_flight(ip, core, data, 0);
    working.advance_in_flight_updates(tick(1));
    working.advance_in_flight_updates(tick(SEND_TO_DROP_TIMEOUT_MS + 1));
    assert!(matches!(
        working.core_update_phase(core),
        Some(CoreUpdatePhase::Sent { .. })
    ));

    let mut silent = addressed_in_flight(ip, core, ready_core(ip), 0);
    silent.advance_in_flight_updates(tick(SEND_TO_DROP_TIMEOUT_MS + 1));
    assert_eq!(
        silent.core_update_phase(core),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NeverDropped
        )))
    );
}

/// A link that drops and returns to the same process, which still reports this request
/// downloading, goes back to `Sent` against the new connection instead of verifying a build that
/// has not changed.
#[test]
fn a_dropped_link_back_on_the_same_downloading_process_returns_to_sent() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 5));
    let core = 24;
    let mut data = ready_core(ip);
    data.conn_epoch = 5;
    data.core_update_sends = 1;
    data.core_update_request = Some(0xD1);
    data.core_update_progress = Some(progress(0xD1, CoreUpdateStage::Downloading, ""));
    let mut manager = addressed_in_flight(ip, core, data, 0);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Named("MoonBot-N6".to_string()),
            from: Some(773),
            from_suffix: Some("N5".to_string()),
            epoch0: 4,
            sent_at: tick(0),
            addressed: Some(AddressedUpdate {
                sends0: 0,
                uid: Some(0xD1),
                stage: Some(CoreUpdateStage::Downloading),
                package_ready: false,
            }),
        },
    );

    manager.advance_in_flight_updates(tick(2));

    assert!(
        matches!(
            manager.core_update_phase(core),
            Some(CoreUpdatePhase::Sent {
                epoch0: 5,
                sent_at: UpdateTime { unix_ms: 0, .. },
                ..
            })
        ),
        "the same process is still downloading, so the update has not happened yet"
    );
}

/// A request the stale gate dropped together with the link reaches the store only after the core
/// has already left: `Waiting` must still close it as not sent, not verify an update that never
/// went out.
#[test]
fn a_request_dropped_with_the_link_closes_as_not_sent_while_waiting() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 6));
    let core = 25;
    let mut data = ready_core(ip);
    data.conn_epoch = 5;
    data.core_update_sends = 1;
    data.core_update_request = None;
    let mut manager = addressed_in_flight(ip, core, data, 0);
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Named("MoonBot-N6".to_string()),
            from: Some(773),
            from_suffix: Some("N5".to_string()),
            epoch0: 4,
            sent_at: tick(0),
            addressed: Some(AddressedUpdate::sent(0)),
        },
    );

    manager.advance_in_flight_updates(tick(2));

    assert_eq!(
        manager.core_update_phase(core),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NotSent
        )))
    );
}

/// Queue `core` on `ip` for `target` directly, the state `enqueue_core_update` leaves, without a
/// live session (so a send that IS attempted closes as `NotSent`).
fn queue_for(manager: &mut SessionManager, core: CoreId, ip: IpAddr, target: UpdateTarget) {
    manager.core_updates.phases.insert(
        core,
        CoreUpdatePhase::Queued {
            lane: ip,
            held: false,
            not_ready_since: None,
        },
    );
    manager.core_updates.attempts.insert(
        core,
        AttemptMeta {
            started: tick(0),
            core_name: format!("CORE_{core}"),
            target,
            from: Some(773),
            from_suffix: None,
            restarts0: 0,
        },
    );
    manager
        .core_updates
        .lanes
        .entry(ip)
        .or_default()
        .order
        .push_back(core);
}

/// A ready core on `ip` running `running`, reporting `prepared` as its prepared release.
fn release_core(ip: IpAddr, running: u32, prepared: Option<u32>) -> CoreData {
    let mut data = ready_core(ip);
    data.server_version = Some(running);
    data.runtime_state = Some(crate::feed::RuntimeState {
        is_started: true,
        auto_detect_active: true,
        prepared_release_version: prepared,
    });
    data.runtime_state_confirmed = true;
    data
}

/// `release_version_refusal` decides a typed release per core: send it only when that release is
/// prepared (or the core cannot say), refuse an equal-or-older one, and refuse a different package.
#[test]
fn a_typed_release_is_sent_only_when_the_core_can_install_it() {
    assert_eq!(release_version_refusal(774, Some(773), Some(774)), None);
    assert_eq!(release_version_refusal(774, Some(773), None), None);
    assert_eq!(
        release_version_refusal(774, Some(774), Some(774)),
        Some(UpdateFailure::AlreadyOnRelease {
            wanted: 774,
            running: 774,
        })
    );
    assert_eq!(
        release_version_refusal(774, Some(774), Some(0)),
        Some(UpdateFailure::AlreadyOnRelease {
            wanted: 774,
            running: 774,
        })
    );
    assert_eq!(
        release_version_refusal(773, Some(774), None),
        Some(UpdateFailure::AlreadyOnRelease {
            wanted: 773,
            running: 774,
        })
    );
    assert_eq!(
        release_version_refusal(774, Some(772), Some(773)),
        Some(UpdateFailure::ReleaseNotPrepared {
            wanted: 774,
            prepared: Some(773),
        })
    );
    assert_eq!(
        release_version_refusal(774, Some(773), Some(0)),
        Some(UpdateFailure::ReleaseNotPrepared {
            wanted: 774,
            prepared: None,
        })
    );
}

/// `pop_ready_lanes` must close a refused typed release UNSENT and leave the lane free, so its
/// sibling pops on the next tick; a send there would install a release nobody asked for, and a
/// kept `active` would wedge the lane.
#[test]
fn a_refused_typed_release_is_not_sent_and_frees_its_lane() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 1));
    let (refused, sibling) = (31, 32);
    let mut manager = manager();
    insert_core(&mut manager, refused, release_core(ip, 773, Some(773)));
    insert_core(&mut manager, sibling, release_core(ip, 773, Some(774)));
    queue_for(&mut manager, refused, ip, UpdateTarget::ReleaseVersion(774));
    queue_for(&mut manager, sibling, ip, UpdateTarget::ReleaseVersion(774));

    manager.pop_ready_lanes(tick(1));
    assert_eq!(
        manager.core_update_phase(refused),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::ReleaseNotPrepared {
                wanted: 774,
                prepared: Some(773),
            }
        )))
    );
    assert_eq!(manager.core_updates.lanes[&ip].active, None);

    manager.pop_ready_lanes(tick(2));
    // No session in this harness: the send was ATTEMPTED, which a refusal never does.
    assert_eq!(
        manager.core_update_phase(sibling),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NotSent
        )))
    );
}

/// A core already on the typed release (or past it) is refused as such, unsent; a core that does
/// not report its prepared package is sent the release.
#[test]
fn a_typed_release_the_core_already_runs_is_refused() {
    let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 2));
    let other_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 2, 3));
    let (current, unreported) = (33, 34);
    let mut manager = manager();
    insert_core(&mut manager, current, release_core(ip, 774, Some(0)));
    insert_core(&mut manager, unreported, release_core(other_ip, 773, None));
    queue_for(&mut manager, current, ip, UpdateTarget::ReleaseVersion(774));
    queue_for(
        &mut manager,
        unreported,
        other_ip,
        UpdateTarget::ReleaseVersion(774),
    );

    manager.pop_ready_lanes(tick(1));
    assert_eq!(
        manager.core_update_phase(current),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::AlreadyOnRelease {
                wanted: 774,
                running: 774,
            }
        )))
    );
    assert_eq!(
        manager.core_update_phase(unreported),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NotSent
        )))
    );
}

/// A typed release that landed on another number names both; landing on it is a success.
#[test]
fn a_typed_release_landing_elsewhere_is_reported() {
    let wanted = UpdateTarget::ReleaseVersion(774);
    assert_eq!(
        verified_outcome(&wanted, Some(772), 773, Some(""), true),
        CoreUpdateOutcome::Failed(UpdateFailure::WrongRelease {
            wanted: 774,
            landed: 773,
        })
    );
    // The link came back to the same process: no install, not a wrong one.
    assert_eq!(
        verified_outcome(&wanted, Some(773), 773, None, false),
        CoreUpdateOutcome::Unchanged {
            version: 773,
            to_suffix: None,
        }
    );
    assert_eq!(
        verified_outcome(&wanted, Some(773), 774, None, true),
        CoreUpdateOutcome::Succeeded {
            from: Some(773),
            to: 774,
            to_suffix: None,
        }
    );
}

/// The updater's `Version not found` must close a sent NAMED attempt at once as its own failure,
/// freeing the lane, and must leave a sent release (also a typed one) to its usual path.
#[test]
fn version_not_found_finishes_a_named_update_at_once() {
    let mut manager = manager();
    let cases = [
        (
            41,
            IpAddr::V4(Ipv4Addr::new(10, 0, 2, 4)),
            UpdateTarget::Named("MoonBot-N8".into()),
        ),
        (
            42,
            IpAddr::V4(Ipv4Addr::new(10, 0, 2, 5)),
            UpdateTarget::Release,
        ),
        (
            43,
            IpAddr::V4(Ipv4Addr::new(10, 0, 2, 6)),
            UpdateTarget::ReleaseVersion(774),
        ),
    ];
    for (core, ip, target) in cases.clone() {
        let mut data = ready_core(ip);
        data.conn_epoch = 5;
        data.update_rejects = 2;
        insert_core(&mut manager, core, data);
        manager.core_updates.phases.insert(
            core,
            CoreUpdatePhase::Sent {
                target,
                from: Some(773),
                from_suffix: None,
                epoch0: 5,
                sent_at: tick(0),
                rejects0: 2,
                addressed: None,
            },
        );
        manager.core_updates.lanes.insert(
            ip,
            Lane {
                order: VecDeque::new(),
                active: Some(core),
                stalled: false,
            },
        );
        manager
            .store
            .core_mut(core)
            .expect("inserted")
            .apply(FeedMsg::CoreUpdateRejected(
                crate::feed::CoreUpdateRefusal::VersionNotFound,
            ));
    }

    // One second after the send: far inside the 180 s silence budget.
    manager.advance_in_flight_updates(tick(1_000));

    assert_eq!(
        manager.core_update_phase(41),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::VersionNotFound {
                name: "MoonBot-N8".to_string(),
            }
        )))
    );
    assert_eq!(manager.core_updates.lanes[&cases[0].1].active, None);
    for core in [42, 43] {
        assert!(
            matches!(
                manager.core_update_phase(core),
                Some(CoreUpdatePhase::Sent { .. })
            ),
            "a release attempt is never closed by a Version not found line"
        );
    }
}

/// History rows written before the typed release existed still load, and the new target and
/// failures round-trip, so `cfg/core_updates.json` keeps its ring across this build.
#[test]
fn typed_release_rows_round_trip_beside_old_ones() {
    let old: CoreUpdateRecord = serde_json::from_str(
        r#"{"core":7,"core_name":"CORE_A","lane_addr":"10.0.0.7","from":771,
            "started_ms":1,"ended_ms":2,"target":{"Named":"MoonBot-N8"},
            "outcome":{"Failed":"Rejected"}}"#,
    )
    .expect("old row must parse");
    assert_eq!(
        old.outcome,
        CoreUpdateOutcome::Failed(UpdateFailure::Rejected)
    );

    let row = CoreUpdateRecord {
        target: UpdateTarget::ReleaseVersion(774),
        outcome: CoreUpdateOutcome::Failed(UpdateFailure::ReleaseNotPrepared {
            wanted: 774,
            prepared: None,
        }),
        ..old
    };
    let text = serde_json::to_string(&row).expect("serialize");
    let back: CoreUpdateRecord = serde_json::from_str(&text).expect("round trip");
    assert_eq!(back, row);
}

#[test]
fn a_clock_correction_cannot_hold_a_silent_update_past_its_budget() {
    let ip = IpAddr::from([10, 0, 0, 47]);
    let mut manager = addressed_in_flight(ip, 7, ready_core(ip), 3_600_000);
    manager.advance_in_flight_updates(UpdateTime {
        unix_ms: 86_400_000,
        ..tick(3_600_001)
    });
    assert!(matches!(
        manager.core_update_phase(7),
        Some(CoreUpdatePhase::Sent { .. })
    ));
    manager.advance_in_flight_updates(UpdateTime {
        unix_ms: SEND_TO_DROP_TIMEOUT_MS,
        ..tick(3_600_000 + SEND_TO_DROP_TIMEOUT_MS)
    });
    assert_eq!(
        manager.core_update_phase(7),
        Some(&CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(
            UpdateFailure::NeverDropped
        )))
    );
    let record = manager.core_update_history().back().unwrap();
    assert_eq!(record.ended_ms - record.started_ms, SEND_TO_DROP_TIMEOUT_MS);
}

#[test]
fn removing_the_failed_owner_releases_its_server_lane() {
    let ip = IpAddr::from([10, 0, 0, 48]);
    let mut manager = manager();
    stalled_by(&mut manager, 7, 8, ip);
    manager.sessions[0].id = 8;
    assert!(manager.reconcile_vanished_updates(tick(5).instant));
    let lane = &manager.core_updates.lanes[&ip];
    assert_eq!(lane.active, None);
    assert!(!lane.stalled);
    assert_eq!(lane.order, VecDeque::from([8]));
    assert!(matches!(
        manager.core_update_phase(8),
        Some(CoreUpdatePhase::Queued { held: false, .. })
    ));
    assert!(manager.core_update_history().is_empty());
}

#[test]
fn a_planned_update_hides_loss_only_until_the_wait_ends() {
    let ip = IpAddr::from([10, 0, 0, 49]);
    let mut manager = manager();
    ready_core_on_build(&mut manager, 1, ip, "N5");
    let data = manager.store.core_mut(1).unwrap();
    data.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting…".into())));
    let now = Instant::now() + std::time::Duration::from_secs(10);
    manager.core_updates.phases.insert(
        1,
        CoreUpdatePhase::Waiting {
            target: UpdateTarget::Named("MoonBot-N6".into()),
            from: Some(773),
            from_suffix: Some("N5".into()),
            epoch0: 0,
            sent_at: tick(0),
            addressed: None,
        },
    );
    assert!(!manager.refresh_link_warnings(now));
    manager.core_updates.phases.insert(
        1,
        CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(UpdateFailure::Timeout)),
    );
    assert!(manager.refresh_link_warnings(now));
    assert!(manager.store.core(1).unwrap().link_lost);
    manager
        .store
        .core_mut(1)
        .unwrap()
        .apply(FeedMsg::Status(ConnStatus::Ready));
    assert!(!manager.store.core(1).unwrap().link_lost);
}

#[test]
fn a_silent_core_cannot_start_a_second_restart_wait_on_disconnect() {
    use std::time::Duration;
    let mut manager = manager();
    ready_core_on_build(&mut manager, 1, IpAddr::from([10, 0, 0, 49]), "N5");
    let data = manager.store.core_mut(1).unwrap();
    data.apply(FeedMsg::CoreRestartSent(Ok(8)));
    let sent = data.restart.unwrap().sent_at;
    data.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert!(!manager.refresh_link_warnings(sent + Duration::from_secs(599)));
    assert!(manager.refresh_link_warnings(sent + Duration::from_secs(600)));
    let core = manager.store.core(1).unwrap();
    assert!(core.restart.is_none() && core.link_lost);
}
