use std::time::{Duration, Instant};

use moon_remote::core_cmds::{Cmd, Located, PortAdmission, ServiceInfo};
use moon_remote::core_new::{CoreState, CoreStatus};
use zeroize::Zeroizing;

use super::{
    CmdArgs, CmdError, CmdPhase, CoreCmdsState, CoreWorker, LogPull, LogPullOutcome, MenuForm,
    StreamPortState, core_facts, menu_form, ssh_target_port, worker, worker_endpoint_matches,
};

/// Build a located core with only its installation ownership varied.
fn located(ours: bool) -> Located {
    Located {
        dir: "/root/moonbot-a".into(),
        unit: "UNIT_01.service".into(),
        ours,
        has_mb: true,
        active: None,
        port_known: true,
    }
}

/// Build a status whose exchange login failed with the server's own reason.
fn login_error() -> CoreStatus {
    CoreStatus {
        state: CoreState::LoginError,
        exchange: "EX-XX".into(),
        exchange_name: "CORE_A".into(),
        has_api_keys: true,
        login_error: "429 Too Many Requests".into(),
        moonproto_enabled: true,
        moonproto_listening: true,
        moonproto_error: String::new(),
        moonproto_port: 3302,
        emulator: None,
    }
}

/// Reordering these branches could offer reconfiguration before identity or login is known, and
/// reading the marker again would grey every core MoonBot's own installer put on a server.
#[test]
fn menu_form_follows_login_location_and_the_wrapper() {
    assert_eq!(menu_form(false, None), MenuForm::NoLogin);
    assert_eq!(menu_form(false, Some(&located(true))), MenuForm::NoLogin);
    assert_eq!(menu_form(true, None), MenuForm::Checking);
    assert_eq!(menu_form(true, Some(&located(true))), MenuForm::Managed);
    assert_eq!(menu_form(true, Some(&located(false))), MenuForm::Managed);
    let no_mb = Located {
        has_mb: false,
        ..located(true)
    };
    assert_eq!(menu_form(true, Some(&no_mb)), MenuForm::NoWrapper);
}

/// A status event must feed both the Connections card and the Status page's terminal phase.
#[test]
fn status_event_caches_login_error_and_finishes_status() {
    let mut state = CoreCmdsState::default();
    state
        .facts
        .insert(7, core_facts("root@203.0.113.7:22".into(), 3302));

    state
        .facts
        .get_mut(&7)
        .unwrap()
        .apply(worker::Event::Status(login_error()));

    let facts = state.facts.get(&7).unwrap();
    assert_eq!(facts.status.as_ref(), Some(&login_error()));
    assert!(matches!(
        facts.phases.get(&Cmd::Status),
        Some(CmdPhase::Done)
    ));
    assert!(facts.checked_at.is_some());
}

/// Ignoring the freshness timestamp would turn every card selection into another SSH login.
#[test]
fn request_status_inside_sixty_seconds_queues_nothing() {
    let mut state = CoreCmdsState::default();
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.checked_at = Some(Instant::now() - Duration::from_secs(61));
    state.facts.insert(7, facts);

    state.request_status(7);
    state.request_status(7);

    assert_eq!(state.pending.len(), 1);
    assert!(matches!(
        state.pending.first(),
        Some((
            7,
            super::CmdRequest::Run {
                cmd: Cmd::Status,
                args: CmdArgs::None,
            }
        ))
    ));
    state.pending.clear();
    state.facts.get_mut(&7).unwrap().checked_at = Some(Instant::now());
    state.request_status(7);
    assert!(
        state.pending.is_empty(),
        "a fresh answer with no pending request must suppress another SSH status check"
    );
}

/// Deriving or forwarding Debug must never expose a fetched MoonProto connection key.
#[test]
fn facts_debug_hides_connection_key() {
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.phases.insert(
        Cmd::ConnectionKey,
        CmdPhase::Running {
            since: Instant::now(),
            seen: None,
        },
    );
    facts.apply(worker::Event::Key(Zeroizing::new(
        "TEST_CONNECTION_KEY".into(),
    )));

    let debug = format!("{facts:?}");
    assert!(!debug.contains("TEST_CONNECTION_KEY"));
    assert!(debug.contains("<hidden>"));
}

/// Hiding a key must retain the worker and cached status and reject a reply already in flight.
#[test]
fn forget_erases_only_key_and_drops_late_key() {
    let mut state = CoreCmdsState::default();
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.apply(worker::Event::Status(login_error()));
    facts.phases.insert(
        Cmd::ConnectionKey,
        CmdPhase::Running {
            since: Instant::now(),
            seen: None,
        },
    );
    facts.apply(worker::Event::Key(Zeroizing::new(
        "TEST_CONNECTION_KEY".into(),
    )));
    assert!(facts.key.is_some());
    state.facts.insert(7, facts);
    let (sender, _receiver) = std::sync::mpsc::channel();
    state.workers.insert(
        7,
        CoreWorker {
            target: moon_remote::ssh::Target {
                host: "203.0.113.7".into(),
                port: 22,
            },
            port: 3302,
            generation: 1,
            sender,
        },
    );

    state.forget_key(7);
    let facts = state.facts.get_mut(&7).expect("facts survive Forget");
    assert_eq!(facts.status.as_ref(), Some(&login_error()));
    assert!(facts.key.is_none());
    facts.apply(worker::Event::Phase(
        Cmd::ConnectionKey,
        CmdPhase::Running {
            since: Instant::now(),
            seen: None,
        },
    ));
    facts.apply(worker::Event::Key(Zeroizing::new("LATE_TEST_KEY".into())));
    assert!(facts.key.is_none());
    assert!(state.workers.contains_key(&7));
}

/// A first request without credentials must leave an actionable failure, not an endless loader.
#[test]
fn first_request_without_login_records_refused_phase() {
    let _locale = crate::test_locale::force("en");
    let mut state = CoreCmdsState::default();
    state.no_login(7, Cmd::Status, "203.0.113.7".into(), 3302);
    let facts = state.facts.get(&7).expect("first request creates facts");
    assert_eq!(facts.target, "203.0.113.7");
    assert!(matches!(
        facts.phases.get(&Cmd::Status),
        Some(CmdPhase::Failed(CmdError::Refused(_)))
    ));
}

/// Hardcoding SSH port 22 would make pinned and session logins unreachable on their real port.
#[test]
fn ssh_targets_keep_their_login_port() {
    for target in [
        "root@203.0.113.7:2222",
        "203.0.113.7:2222",
        "root@[2001:db8::7]:2222",
    ] {
        assert_eq!(ssh_target_port(target), Some(2222));
    }
    assert_eq!(ssh_target_port("root@203.0.113.7"), None);
}

/// A worker's later Done must not erase a local endpoint-save failure shown to the user.
#[test]
fn address_save_failure_survives_late_worker_done() {
    let mut facts = core_facts("root@203.0.113.7:22".into(), 3302);
    facts.phases.insert(
        Cmd::MoonProtoAddress,
        CmdPhase::Failed(CmdError::PortNotSaved(5502)),
    );

    assert!(!facts.apply(worker::Event::Phase(Cmd::MoonProtoAddress, CmdPhase::Done,)));
    assert!(matches!(
        facts.phases.get(&Cmd::MoonProtoAddress),
        Some(CmdPhase::Failed(CmdError::PortNotSaved(5502)))
    ));
}

/// The exchange's key reaches the row only from the worker of the endpoint it was made for, and a
/// row that could not take it keeps the switch failed past the worker's own Done.
#[test]
fn exchange_key_reaches_the_row_only_from_its_endpoint() {
    let mut state = CoreCmdsState::default();
    state
        .facts
        .insert(7, core_facts("203.0.113.7:22".into(), 3302));
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    let mut reconnect = Vec::new();
    let key = || worker::Event::ExchangeKey(Zeroizing::new("TEST_EXCHANGE_KEY".into()));

    let effects = state.apply_event(
        7,
        1,
        key(),
        Some(("203.0.113.7".into(), 3302)),
        &mut reconnect,
    );
    assert_eq!(
        effects.exchange_key.as_deref().map(String::as_str),
        Some("TEST_EXCHANGE_KEY")
    );
    let effects = state.apply_event(
        7,
        1,
        key(),
        Some(("203.0.113.7".into(), 5502)),
        &mut reconnect,
    );
    assert!(effects.exchange_key.is_none());

    let facts = state.facts.get_mut(&7).unwrap();
    facts.phases.insert(
        Cmd::SwitchExchange,
        CmdPhase::Failed(CmdError::Refused("not saved".into())),
    );
    assert!(!facts.apply(worker::Event::Phase(Cmd::SwitchExchange, CmdPhase::Done)));
}

/// Build a worker pinned to one SSH host and MoonProto port.
fn command_worker(host: &str, port: u16) -> CoreWorker {
    let (sender, _receiver) = std::sync::mpsc::channel();
    CoreWorker {
        target: moon_remote::ssh::Target {
            host: host.into(),
            port: 22,
        },
        port,
        generation: 1,
        sender,
    }
}

/// Accepting an old worker's address event after an endpoint edit would overwrite the newer edit.
#[test]
fn stale_worker_address_event_requires_the_original_endpoint() {
    let worker = command_worker("203.0.113.7", 3302);
    assert!(worker_endpoint_matches(
        &worker,
        Some(("203.0.113.7".into(), 3302))
    ));
    assert!(!worker_endpoint_matches(
        &worker,
        Some(("203.0.113.8".into(), 3302))
    ));
    assert!(!worker_endpoint_matches(
        &worker,
        Some(("203.0.113.7".into(), 5502))
    ));
    assert!(!worker_endpoint_matches(&worker, None));
}

/// The dispatch handler must withhold an old worker's address result from endpoint persistence.
#[test]
fn stale_worker_event_is_rejected_by_dispatch() {
    let mut state = CoreCmdsState::default();
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    state
        .facts
        .insert(7, core_facts("203.0.113.7:22".into(), 3302));
    let event = || worker::Event::AddressChanged {
        host: "0.0.0.0".into(),
        port: 4402,
    };
    let endpoint = Some(("203.0.113.7".to_string(), 3302));
    let mut reconnect = Vec::new();

    let stale = state.apply_event(7, 2, event(), endpoint.clone(), &mut reconnect);
    assert!(!stale.changed);
    assert!(stale.address.is_none());
    assert_eq!(state.facts.get(&7).unwrap().port, 3302);

    let current = state.apply_event(7, 1, event(), endpoint, &mut reconnect);
    assert_eq!(current.address, Some(("0.0.0.0".into(), 4402)));
    assert!(reconnect.is_empty());
}

#[test]
fn restart_grace_is_scoped_to_the_current_worker() {
    let mut state = CoreCmdsState::default();
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    let started = Instant::now();
    let mut dispatch = |uid, generation, port| {
        state
            .apply_event(
                uid,
                generation,
                worker::Event::RestartWindow {
                    started,
                    refused: false,
                },
                Some(("203.0.113.7".into(), port)),
                &mut Vec::new(),
            )
            .restart
    };
    assert_eq!(dispatch(7, 1, 3302), Some((started, false)));
    assert_eq!(dispatch(8, 1, 3302), None);
    assert_eq!(dispatch(7, 2, 3302), None);
    assert_eq!(dispatch(7, 1, 3303), None);
}

/// A state with one core, its worker, and the day revision it starts from.
fn day_state() -> (CoreCmdsState, u64) {
    let mut state = CoreCmdsState::default();
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    state
        .facts
        .insert(7, core_facts("203.0.113.7:22".into(), 3302));
    let rev = state.day_rev;
    (state, rev)
}

/// Pulling the same day twice leaves the pull reading the same; without a count that moves, a
/// panel showing that file would never learn it was replaced under its index.
#[test]
fn every_stored_day_moves_the_save_count_and_the_day_revision() {
    let (mut state, start) = day_state();
    let saved = || worker::Event::LogDaySaved {
        date: "2026-01-02".into(),
        file: "2026-01-02_CORE_A.server.log".into(),
    };
    let mut reconnect = Vec::new();

    state.apply_event(7, 1, saved(), None, &mut reconnect);
    let first = (state.facts.get(&7).unwrap().day_log.clone(), state.day_rev);
    state.apply_event(7, 1, saved(), None, &mut reconnect);
    let second = (state.facts.get(&7).unwrap().day_log.clone(), state.day_rev);

    assert_eq!(first.0.pull, second.0.pull);
    assert_eq!((first.0.saves, second.0.saves), (1, 2));
    assert_ne!(first.1, start);
    assert_ne!(second.1, first.1);
}

/// A status answer for the same core must not look like day-pull news: every Log tab would
/// re-resolve its core and re-list its files on each status poll.
#[test]
fn only_day_events_move_the_day_revision() {
    let (mut state, start) = day_state();
    let mut reconnect = Vec::new();

    state.apply_event(
        7,
        1,
        worker::Event::Status(login_error()),
        None,
        &mut reconnect,
    );
    state.apply_event(
        7,
        1,
        worker::Event::Phase(Cmd::Status, CmdPhase::Done),
        None,
        &mut reconnect,
    );
    assert_eq!(state.day_rev, start);

    state.apply_event(
        7,
        1,
        worker::Event::LogDays(Vec::new()),
        None,
        &mut reconnect,
    );
    assert_ne!(state.day_rev, start);
}

/// A pull that failed, or whose worker was replaced, must stop reading as under way — the menu
/// would keep every day disabled behind a "downloading" row that never ends.
#[test]
fn a_failed_or_orphaned_pull_stops_reading_as_running() {
    let running = || {
        Some(LogPull {
            date: "2026-01-02".into(),
            outcome: LogPullOutcome::Running,
        })
    };
    let (mut state, _) = day_state();
    let mut reconnect = Vec::new();

    // A listing that fails ahead of the queued pull, and the failure of some other day, are not
    // this pull's end: clearing it there would let a second pull of the same day through.
    state.facts.get_mut(&7).unwrap().day_log.pull = running();
    for not_this_pull in [
        worker::Event::Phase(Cmd::LogDay, CmdPhase::Failed(CmdError::Timeout)),
        worker::Event::LogDayFailed {
            date: "2026-01-09".into(),
        },
    ] {
        state.apply_event(7, 1, not_this_pull, None, &mut reconnect);
        assert_eq!(state.facts.get(&7).unwrap().day_log.pull, running());
    }
    state.apply_event(
        7,
        1,
        worker::Event::LogDayFailed {
            date: "2026-01-02".into(),
        },
        None,
        &mut reconnect,
    );
    assert_eq!(state.facts.get(&7).unwrap().day_log.pull, None);

    state.facts.get_mut(&7).unwrap().day_log.pull = running();
    let before = state.day_rev;
    assert!(state.invalidate_worker(7));
    assert_eq!(state.facts.get(&7).unwrap().day_log.pull, None);
    assert_ne!(state.day_rev, before);
}

/// A successful address change must let the same worker accept a later change on the new port.
#[test]
fn accepted_address_change_advances_worker_endpoint() {
    let mut worker = command_worker("203.0.113.7", 3302);
    worker.address_changed(4402);
    assert!(worker_endpoint_matches(
        &worker,
        Some(("203.0.113.7".into(), 4402))
    ));
}

/// Endpoint replacement must clear old-core facts and release both running and finished results.
#[test]
fn worker_invalidation_clears_endpoint_dependent_facts() {
    let mut state = CoreCmdsState::default();
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.located = Some(located(true));
    facts.info = Some(ServiceInfo {
        located: located(true),
        active: "active".into(),
        uptime_s: Some(60),
        memory: None,
        egress: Default::default(),
    });
    facts.status = Some(login_error());
    facts.log = Some(Default::default());
    facts.key = Some(Zeroizing::new("TEST_CONNECTION_KEY".into()));
    facts.exchanges = Some(Vec::new());
    facts.checked_at = Some(Instant::now());
    facts.exchange_switched = true;
    facts.phases.insert(
        Cmd::RetryLogin,
        CmdPhase::Running {
            since: Instant::now(),
            seen: None,
        },
    );
    facts.phases.insert(Cmd::Start, CmdPhase::Done);
    state.facts.insert(7, facts);
    state.workers.insert(7, command_worker("203.0.113.7", 3302));

    state.invalidate_worker(7);

    assert!(!state.workers.contains_key(&7));
    let facts = state.facts.get(&7).unwrap();
    assert!(facts.located.is_none());
    assert!(facts.info.is_none());
    assert!(facts.status.is_none());
    assert!(facts.log.is_none());
    assert!(facts.key.is_none());
    assert!(facts.exchanges.is_none());
    assert!(facts.checked_at.is_none());
    assert!(!facts.exchange_switched);
    for cmd in [Cmd::RetryLogin, Cmd::Start] {
        assert!(matches!(facts.phases.get(&cmd), Some(CmdPhase::Idle)));
    }
}

/// Saving a different endpoint must invalidate the worker before any later command is queued.
#[test]
fn settings_reconciliation_invalidates_a_changed_endpoint_worker() {
    fn config(endpoint: &str) -> moon_core::config::AppConfig {
        let mut server: moon_core::config::ServerConfig =
            serde_json::from_value(serde_json::json!({"id": 7, "uid": 7})).unwrap();
        server.key = moon_core::config::Secret::new(
            "sX85BQAAAAD4HMdln7gLXlN0DqD1Qs810ml1VLTx0vkRfwzU9VrjS+XMkD1SzrhZWGd2JDVy92AArwH8gJLfmM/47yuKci+sFrrtNibJShbRnc1HGycnqLRazhICIMdoPAhGryNcv1KZClUCEhH6mRG/Np81EodJlA==",
        );
        server.endpoint_override = endpoint.into();
        moon_core::config::AppConfig::headless(vec![server])
    }
    let before = config("203.0.113.7:3302");
    let after = config("203.0.113.8:5502");
    let mut state = CoreCmdsState::default();
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    state
        .facts
        .insert(7, core_facts("203.0.113.7:22".into(), 3302));

    let stop = || super::CmdRequest::Run {
        cmd: Cmd::Stop,
        args: CmdArgs::None,
    };
    state.pending.push((7, stop()));
    state.reconcile_workers(&before.servers, &before.servers);
    assert_eq!(state.pending.len(), 1);
    assert!(state.workers.contains_key(&7));
    state.workers.get_mut(&7).unwrap().address_changed(5502);
    let same = config("203.0.113.7:5502");
    state.reconcile_workers(&before.servers, &same.servers);
    assert!(state.pending.is_empty());
    assert!(state.facts.contains_key(&7));
    assert!(state.workers.contains_key(&7));
    state.pending.push((7, stop()));
    state.reconcile_workers(&same.servers, &after.servers);
    assert!(state.pending.is_empty());
    assert!(!state.workers.contains_key(&7));
    let late = state.apply_event(
        7,
        1,
        worker::Event::Key(Zeroizing::new("old".into())),
        Some(("203.0.113.8".into(), 5502)),
        &mut Vec::new(),
    );
    assert!(!late.changed);
    assert!(!state.facts.contains_key(&7));
}

/// A partial retarget failure must leave the owned directory available to Retry.
#[test]
fn address_change_preserves_location_for_retarget_retry() {
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.located = Some(located(true));

    facts.address_changed(4402);

    assert_eq!(facts.port, 4402);
    assert_eq!(facts.located.as_ref(), Some(&located(true)));
    assert!(facts.checked_at.is_none());
}

/// Retry completion must retain its own duration after the window is recreated.
#[test]
fn retry_done_keeps_the_attempt_duration() {
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.phases.insert(
        Cmd::RetryLogin,
        CmdPhase::Running {
            since: Instant::now() - Duration::from_secs(42),
            seen: None,
        },
    );

    facts.apply(worker::Event::Phase(Cmd::RetryLogin, CmdPhase::Done));

    let elapsed = facts.retry_elapsed.expect("completed retry duration");
    assert!(elapsed >= Duration::from_secs(42));
    assert!(elapsed < Duration::from_secs(43));
}

/// The shared dispatch must retire old key results and queue the affected core's existing reconnect.
#[test]
fn exchange_dispatch_resets_keys_and_requests_reconnect() {
    let mut state = CoreCmdsState::default();
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.phases.insert(Cmd::ApiKeys, CmdPhase::Done);
    facts.begin_exchange_attempt();
    assert!(matches!(
        facts.phases.get(&Cmd::ApiKeys),
        Some(CmdPhase::Idle)
    ));
    facts
        .phases
        .insert(Cmd::ApiKeys, CmdPhase::Failed(CmdError::Timeout));
    facts.begin_exchange_attempt();
    assert!(matches!(
        facts.phases.get(&Cmd::ApiKeys),
        Some(CmdPhase::Idle)
    ));
    state.facts.insert(7, facts);
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    let mut reconnect = Vec::new();

    let effects = state.apply_event(7, 1, worker::Event::ExchangeSwitched, None, &mut reconnect);

    assert!(effects.changed);
    assert_eq!(reconnect, [7]);
    assert!(state.facts.get(&7).unwrap().exchange_switched);
}

/// A newer login failure must retire the earlier successful Retry page and its duration.
#[test]
fn login_error_retires_completed_retry_result() {
    let mut facts = core_facts("203.0.113.7:22".into(), 3302);
    facts.phases.insert(Cmd::RetryLogin, CmdPhase::Done);
    facts.retry_elapsed = Some(Duration::from_secs(42));

    facts.apply(worker::Event::Status(login_error()));

    assert!(matches!(
        facts.phases.get(&Cmd::RetryLogin),
        Some(CmdPhase::Idle)
    ));
    assert!(facts.retry_elapsed.is_none());
}

/// Old-marker info must not discard recovery while Retry runs or after its Done arrives.
#[test]
fn retarget_recovery_survives_backend_info_refresh() {
    for phase in [
        CmdPhase::Running {
            since: Instant::now(),
            seen: None,
        },
        CmdPhase::Done,
    ] {
        let mut facts = core_facts("203.0.113.7:22".into(), 3302);
        facts.located = Some(located(true));
        facts.address_changed(4402);
        facts.phases.insert(Cmd::MoonProtoAddress, phase);
        let mut found = located(false);
        found.active = Some(false);

        facts.apply(worker::Event::Info(ServiceInfo {
            located: found,
            active: "inactive".into(),
            uptime_s: None,
            memory: None,
            egress: Default::default(),
        }));

        let cached = facts.located.as_ref().expect("location");
        assert!(cached.ours);
        assert_eq!(cached.active, Some(false));
        assert!(facts.info.as_ref().is_some_and(|info| info.located.ours));
        assert!(facts.retarget_recovery);

        facts.apply(worker::Event::Info(ServiceInfo {
            located: located(true),
            active: "active".into(),
            uptime_s: Some(1),
            memory: None,
            egress: Default::default(),
        }));
        assert!(!facts.retarget_recovery);
    }
}

/// Breakage: an answer kept without its port number would read "open" for the port the core
/// reports after an exchange switch, which nobody opened.
#[test]
fn a_stream_port_answer_speaks_only_for_the_port_it_was_asked_about() {
    let mut facts = core_facts("root@203.0.113.7:22".into(), 3302);
    assert_eq!(facts.stream_port_state(2503), StreamPortState::Idle);
    facts.apply(worker::Event::StreamPort {
        port: 2503,
        admission: PortAdmission::Opened,
    });
    facts.apply(worker::Event::Phase(Cmd::OpenStreamPort, CmdPhase::Done));
    assert_eq!(
        facts.stream_port_state(2503),
        StreamPortState::Done(PortAdmission::Opened)
    );
    assert_eq!(facts.stream_port_state(2501), StreamPortState::Idle);
    // Another server behind the core's row: what was opened on the old one says nothing.
    facts.invalidate_endpoint();
    assert_eq!(facts.stream_port_state(2503), StreamPortState::Idle);
}

#[test]
fn host_updates_revoke_previous_workers_but_keep_a_fresh_login() {
    let mut state = CoreCmdsState::default();
    let host = "203.0.113.7";
    let session = || super::SessionLogin {
        target: format!("{host}:22"),
        first: moon_remote::setup::FirstAccess::Password {
            user: "fixture".into(),
            password: Zeroizing::new("fixture".into()),
        },
        pin: "pinned".into(),
    };
    let saved = || {
        let mut hosts = moon_remote::hosts::Hosts::default();
        hosts.pin("203.0.113.7:22", "pinned").unwrap();
        hosts.set_key_login("203.0.113.7:22", "fixture").unwrap();
        hosts
    };
    state.logins.insert(host.into(), session());
    state.workers.insert(7, command_worker(host, 3302));
    state.update_hosts(saved());
    assert!(state.has_login(host));
    assert!(!state.logins.contains_key(host));
    assert!(!state.workers.contains_key(&7));
    state.logins.insert(host.into(), session());
    state.update_hosts(saved());
    assert!(state.logins.contains_key(host));
    state.update_hosts(Default::default());
    assert!(!state.has_login(host));
}

#[test]
fn a_changed_station_pin_requires_the_station_page() {
    let mut state = CoreCmdsState::default();
    state.workers.insert(7, command_worker("203.0.113.7", 3302));
    let address = state.workers[&7].target.addr();
    state.facts.insert(7, core_facts(address.clone(), 3302));
    state.hosts.pin(&address, "old").unwrap();
    state.hosts.set_admin(&address, "fixture").unwrap();
    state.apply_event(
        7,
        1,
        worker::Event::Phase(Cmd::Status, CmdPhase::Failed(CmdError::HostKeyChanged)),
        None,
        &mut Vec::new(),
    );
    assert!(matches!(
        state.facts[&7].phases[&Cmd::Status],
        CmdPhase::Failed(CmdError::StationKeyChanged)
    ));
}
