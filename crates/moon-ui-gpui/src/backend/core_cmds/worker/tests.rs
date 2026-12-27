use std::cell::RefCell;
use std::net::Ipv4Addr;

use moon_remote::core_cmds::{
    Cmd, LocateResult, Located, LogDay, LogDayUnusable, LogLines, LogTail, PortAdmission,
    ServiceAction, ServiceInfo,
};
use moon_remote::core_new::{CoreState, CoreStatus, Exchange};
use zeroize::Zeroizing;

use super::*;

/// Build a located core with neutral public fixture data.
fn located(ours: bool) -> Located {
    Located {
        dir: "/root/moonbot-a".into(),
        unit: "UNIT_01.service".into(),
        ours,
        has_mb: true,
        active: Some(true),
        port_known: true,
    }
}

/// Build a core status in `state`, ready to accept a terminal connection when requested.
fn status(state: CoreState) -> CoreStatus {
    CoreStatus {
        state,
        exchange: "EX-XX".into(),
        exchange_name: "CORE_A".into(),
        has_api_keys: true,
        login_error: String::new(),
        moonproto_enabled: true,
        moonproto_listening: true,
        moonproto_error: String::new(),
        moonproto_port: 3302,
        emulator: None,
    }
}

/// A runner that records call order and returns deterministic successful fixtures.
struct FakeRunner {
    locate_result: LocateResult,
    wait_status: CoreStatus,
    calls: RefCell<Vec<String>>,
    retarget_error: Option<String>,
    info_available: bool,
    info_active: bool,
    status_error: bool,
    /// What the server holds for the asked day: `None` is a day the core has no file for.
    day: Option<Vec<u8>>,
    /// Whether the pulled day arrives unusable instead.
    day_unusable: bool,
    /// Whether storing a pulled day fails.
    save_error: bool,
    /// Whether bringing MoonProto up after an exchange switch fails.
    switch_setup_error: bool,
}

impl FakeRunner {
    /// Build a fake with a located MoonTerminal-installed core and a connected retry result.
    fn new() -> Self {
        Self {
            locate_result: LocateResult::Found(located(true)),
            wait_status: status(CoreState::Ready),
            calls: RefCell::new(Vec::new()),
            retarget_error: None,
            info_available: true,
            info_active: true,
            status_error: false,
            day: Some(b"00:00:01  CORE_A ready\n".to_vec()),
            day_unusable: false,
            save_error: false,
            switch_setup_error: false,
        }
    }

    /// Build a fake whose locate operation returns `result`.
    fn with_locate(result: LocateResult) -> Self {
        Self {
            locate_result: result,
            ..Self::new()
        }
    }

    /// Return the cached location used by the current fixture.
    fn located(&self) -> Located {
        match &self.locate_result {
            LocateResult::Found(located) => located.clone(),
            _ => located(true),
        }
    }

    /// Record a call without recording credentials or server output.
    fn record(&self, call: impl Into<String>) {
        self.calls.borrow_mut().push(call.into());
    }
}

impl Runner for FakeRunner {
    fn locate(&self, port: u16) -> anyhow::Result<LocateResult> {
        self.record(format!("locate:{port}"));
        Ok(self.locate_result.clone())
    }

    fn info(&self, port: u16) -> anyhow::Result<Option<ServiceInfo>> {
        self.record(format!("info:{port}"));
        Ok(self.info_available.then(|| {
            let mut located = self.located();
            located.active = Some(self.info_active);
            ServiceInfo {
                located,
                active: if self.info_active {
                    "active"
                } else {
                    "inactive"
                }
                .into(),
                uptime_s: self.info_active.then_some(60),
                memory: self.info_active.then_some(1024),
                egress: Default::default(),
            }
        }))
    }

    fn service(
        &self,
        action: ServiceAction,
        port: u16,
        unit_hint: Option<&str>,
    ) -> anyhow::Result<String> {
        self.record(format!(
            "service:{}:{port}:{}",
            action.as_str(),
            unit_hint.unwrap_or("-")
        ));
        Ok("active".into())
    }

    fn log_tail(&self, port: u16, n: LogLines, dir_hint: Option<&str>) -> anyhow::Result<LogTail> {
        self.record(format!(
            "log_tail:{port}:{}:{}",
            n.count(),
            dir_hint.unwrap_or("-")
        ));
        Ok(LogTail {
            lines: vec!["CORE_A ready".into()],
        })
    }

    fn status(&self, dir: &str) -> anyhow::Result<CoreStatus> {
        self.record(format!("status:{dir}"));
        if self.status_error {
            anyhow::bail!("status unavailable");
        }
        Ok(status(CoreState::Ready))
    }

    fn retry_login(&self, dir: &str) -> anyhow::Result<()> {
        self.record(format!("retry_login:{dir}"));
        Ok(())
    }

    fn wait_settled(
        &self,
        dir: &str,
        seen: &mut dyn FnMut(CoreStatus),
    ) -> anyhow::Result<CoreStatus> {
        self.record(format!("wait_settled:{dir}"));
        seen(self.wait_status.clone());
        Ok(self.wait_status.clone())
    }

    fn exchanges(&self, dir: &str) -> anyhow::Result<Vec<Exchange>> {
        self.record(format!("exchanges:{dir}"));
        Ok(Vec::new())
    }

    fn select_exchange(&self, dir: &str, name: &str) -> anyhow::Result<()> {
        self.record(format!("select_exchange:{dir}:{name}"));
        Ok(())
    }

    fn moonproto_after_switch(
        &self,
        dir: &str,
        name: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<Zeroizing<String>> {
        self.record(format!("moonproto_after_switch:{dir}:{name}:{host}:{port}"));
        if self.switch_setup_error {
            anyhow::bail!("the core is still initializing");
        }
        Ok(Zeroizing::new("TEST_EXCHANGE_KEY".into()))
    }

    fn set_api_keys(
        &self,
        dir: &str,
        key: Zeroizing<String>,
        secret: Zeroizing<String>,
    ) -> anyhow::Result<()> {
        self.record(format!(
            "set_api_keys:{dir}:{}:{}",
            key.as_str(),
            secret.as_str()
        ));
        Ok(())
    }

    fn set_moonproto_address(
        &self,
        dir: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<(Zeroizing<String>, Option<String>)> {
        self.record(format!("set_moonproto_address:{dir}:{host}:{port}"));
        Ok((
            Zeroizing::new("TEST_CONNECTION_KEY".into()),
            self.retarget_error.clone(),
        ))
    }

    fn moonproto_key(&self, dir: &str) -> anyhow::Result<Zeroizing<String>> {
        self.record(format!("moonproto_key:{dir}"));
        Ok(Zeroizing::new("TEST_CONNECTION_KEY".into()))
    }

    fn log_days(&self, port: u16, dir_hint: Option<&str>) -> anyhow::Result<Vec<LogDay>> {
        self.record(format!("log_days:{port}:{}", dir_hint.unwrap_or("-")));
        Ok(vec![LogDay {
            date: "2026-01-02".into(),
            bytes: 23,
        }])
    }

    fn log_day(
        &self,
        port: u16,
        date: &str,
        dir_hint: Option<&str>,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        self.record(format!("log_day:{port}:{date}:{}", dir_hint.unwrap_or("-")));
        if self.day_unusable {
            return Err(LogDayUnusable("the log arrived damaged".into()).into());
        }
        Ok(self.day.clone())
    }

    fn save_log_day(&self, date: &str, label: &str, raw: &[u8]) -> std::io::Result<String> {
        self.record(format!("save_log_day:{date}:{label}:{}", raw.len()));
        if self.save_error {
            return Err(std::io::Error::other("disk full"));
        }
        Ok(format!("{date}_{label}.server.log"))
    }

    fn egress(&self, port: u16, address: Option<Ipv4Addr>) -> anyhow::Result<()> {
        self.record(format!("egress:{port}:{address:?}"));
        Ok(())
    }

    fn open_udp(&self, port: u16, open: u16) -> anyhow::Result<PortAdmission> {
        self.record(format!("open_udp:{port}:{open}"));
        Ok(PortAdmission::Opened)
    }
}

/// Build a request snapshot with no cached location.
fn snapshot() -> FactsSnapshot {
    FactsSnapshot {
        host: Some(Ipv4Addr::new(203, 0, 113, 7)),
        port: 3302,
        located: None,
    }
}

/// Build a request snapshot with the fake's current location cached.
fn cached_snapshot(fake: &FakeRunner) -> FactsSnapshot {
    FactsSnapshot {
        host: Some(Ipv4Addr::new(203, 0, 113, 7)),
        port: 3302,
        located: Some(fake.located()),
    }
}

/// Execute one request against the fake runner and collect its events.
fn run(runner: &dyn Runner, facts_snapshot: FactsSnapshot, request: CmdRequest) -> Vec<Event> {
    let mut events = Vec::new();
    run_with(runner, facts_snapshot, request, &mut |event| {
        events.push(event);
    });
    events
}

/// Return the terminal phase emitted for `cmd`.
fn phase(events: &[Event], cmd: Cmd) -> &CmdPhase {
    events
        .iter()
        .find_map(|event| match event {
            Event::Phase(found, phase) if *found == cmd => Some(phase),
            _ => None,
        })
        .expect("command must emit a terminal phase")
}

/// Treating an absent locate result as success would run later commands against an invented path.
#[test]
fn locate_none_fails_with_the_requested_port() {
    let fake = FakeRunner::with_locate(LocateResult::None);
    let events = run(
        &fake,
        snapshot(),
        CmdRequest::Run {
            cmd: Cmd::Status,
            args: CmdArgs::None,
        },
    );

    assert!(matches!(
        phase(&events, Cmd::Status),
        CmdPhase::Failed(CmdError::NoCore { port: 3302 })
    ));
    assert_eq!(fake.calls.borrow().as_slice(), ["locate:3302"]);
}

/// A core MoonBot's own installer put on the server carries no marker and must still switch
/// exchange; one without its wrapper must stop at the gate before any exchange call.
#[test]
fn switch_exchange_follows_the_wrapper_not_the_marker() {
    let fake = FakeRunner::with_locate(LocateResult::Found(located(false)));
    let events = run(
        &fake,
        snapshot(),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-YY".into()),
        },
    );
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Done
    ));
    assert!(
        fake.calls
            .borrow()
            .iter()
            .any(|call| call == "select_exchange:/root/moonbot-a:EX-YY")
    );

    let no_mb = Located {
        has_mb: false,
        ..located(true)
    };
    let fake = FakeRunner::with_locate(LocateResult::Found(no_mb));
    let events = run(
        &fake,
        snapshot(),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-YY".into()),
        },
    );
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Failed(CmdError::Refused(_))
    ));
    assert_eq!(fake.calls.borrow().as_slice(), ["locate:3302"]);
}

/// The switched-to exchange keeps MoonProto settings of its own; without bringing them up at the
/// terminal's address and handing its key on, this terminal loses the core after the switch.
#[test]
fn switch_exchange_brings_moonproto_up_and_hands_its_key_on() {
    let fake = FakeRunner::new();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-YY".into()),
        },
    );
    assert!(
        fake.calls
            .borrow()
            .iter()
            .any(|call| call == "moonproto_after_switch:/root/moonbot-a:EX-YY:203.0.113.7:3302")
    );
    assert!(events.iter().any(
        |event| matches!(event, Event::ExchangeKey(key) if key.as_str() == "TEST_EXCHANGE_KEY")
    ));

    // A setup that fails after the selection still says the core changed exchange.
    let mut fake = FakeRunner::new();
    fake.switch_setup_error = true;
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-YY".into()),
        },
    );
    assert_exchange_switched(&events);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::ExchangeKey(_)))
    );
    // The core answered: the session and its location stay, which an SSH failure would drop.
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Failed(CmdError::Refused(_))
    ));

    // Without an address to bring MoonProto up at, the core is not switched at all.
    let fake = FakeRunner::new();
    let mut facts = cached_snapshot(&fake);
    facts.host = None;
    let events = run(
        &fake,
        facts,
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-YY".into()),
        },
    );
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Failed(CmdError::Refused(_))
    ));
    assert!(fake.calls.borrow().is_empty());
}

/// A connectable retry must retain its progress event before its successful terminal phase.
#[test]
fn retry_emits_settling_then_done_when_connectable() {
    let fake = FakeRunner::new();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::RetryLogin,
            args: CmdArgs::None,
        },
    );

    assert!(matches!(events.first(), Some(Event::Settling(_))));
    assert!(matches!(events.get(1), Some(Event::Status(_))));
    assert!(matches!(
        events.last(),
        Some(Event::Phase(Cmd::RetryLogin, CmdPhase::Done))
    ));
}

/// A user-action state returned by wait_settled is a refusal, not a successful retry or a timeout.
#[test]
fn retry_login_error_fails_refused_with_server_reason() {
    let mut fake = FakeRunner::new();
    fake.wait_status = status(CoreState::LoginError);
    fake.wait_status.login_error = "429 Too Many Requests".into();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::RetryLogin,
            args: CmdArgs::None,
        },
    );

    assert!(matches!(
        phase(&events, Cmd::RetryLogin),
        CmdPhase::Failed(CmdError::Refused(reason)) if reason == "429 Too Many Requests"
    ));
}

/// wait_settled also returns normally on elapsed time, so an unfinished state must be a timeout.
#[test]
fn retry_unfinished_after_wait_fails_timeout() {
    let mut fake = FakeRunner::new();
    fake.wait_status = status(CoreState::Initializing);
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::RetryLogin,
            args: CmdArgs::None,
        },
    );

    assert!(matches!(
        phase(&events, Cmd::RetryLogin),
        CmdPhase::Failed(CmdError::Timeout)
    ));
}

/// Losing the cached unit when post-stop locate finds nothing would make Start impossible.
#[test]
fn start_after_stop_passes_cached_unit_hint() {
    let mut fake = FakeRunner::new();
    fake.locate_result = LocateResult::Found(located(false));
    fake.info_available = false;
    let stopped = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::Stop,
            args: CmdArgs::None,
        },
    );
    assert!(matches!(phase(&stopped, Cmd::Stop), CmdPhase::Done));
    let stopped = stopped
        .iter()
        .find_map(|event| match event {
            Event::Info(info) => Some(info.located.clone()),
            _ => None,
        })
        .expect("stopped location survives missing post-stop info");
    assert_eq!(stopped.active, Some(false));

    fake.info_available = true;
    let started = run(
        &fake,
        FactsSnapshot {
            host: Some(Ipv4Addr::new(203, 0, 113, 7)),
            port: 3302,
            located: Some(stopped),
        },
        CmdRequest::Run {
            cmd: Cmd::Start,
            args: CmdArgs::None,
        },
    );
    assert!(matches!(phase(&started, Cmd::Start), CmdPhase::Done));
    let services: Vec<_> = fake
        .calls
        .borrow()
        .iter()
        .filter(|call| call.starts_with("service:"))
        .cloned()
        .collect();
    assert_eq!(
        services,
        ["service:stop:3302:-", "service:start:3302:UNIT_01.service"]
    );
}

#[test]
fn a_service_refusal_cancels_the_same_restart_window() {
    let mut events = Vec::new();
    let result =
        super::restarting::<()>(&mut |event| events.push(event), || anyhow::bail!("refused"));
    assert!(result.is_err());
    assert!(
        matches!(events.as_slice(),[Event::RestartWindow{started:a,refused:false},Event::RestartWindow{started:b,refused:true}] if a==b)
    );
}

/// Every menu command must cross the Runner boundary instead of becoming a UI-only success.
#[test]
fn every_command_reaches_its_runner_method() {
    let cases = vec![
        (Cmd::Status, CmdArgs::None, "status:"),
        (Cmd::RetryLogin, CmdArgs::None, "retry_login:"),
        (Cmd::Log, CmdArgs::Log(LogLines::L500), "log_tail:"),
        (Cmd::Restart, CmdArgs::None, "service:restart:"),
        (Cmd::Stop, CmdArgs::None, "service:stop:"),
        (Cmd::Start, CmdArgs::None, "service:start:"),
        (Cmd::SwitchExchange, CmdArgs::None, "exchanges:"),
        (
            Cmd::SwitchExchange,
            CmdArgs::Exchange("EX-XX".into()),
            "select_exchange:",
        ),
        (
            Cmd::ApiKeys,
            CmdArgs::ApiKeys {
                key: Zeroizing::new("TEST_API_KEY".into()),
                secret: Zeroizing::new("TEST_API_SECRET".into()),
            },
            "set_api_keys:",
        ),
        (Cmd::ConnectionKey, CmdArgs::None, "moonproto_key:"),
        (
            Cmd::MoonProtoAddress,
            CmdArgs::Address {
                host: "203.0.113.7".into(),
                port: 4402,
            },
            "set_moonproto_address:",
        ),
        (Cmd::UpdateCore, CmdArgs::None, "status:"),
        // Opening the page only reads; a pick reaches the egress step.
        (Cmd::Egress, CmdArgs::None, "info:"),
        (Cmd::Egress, CmdArgs::Egress(None), "egress:"),
        (
            Cmd::Egress,
            CmdArgs::Egress(Some("203.0.113.12".parse().expect("address"))),
            "egress:",
        ),
        (
            Cmd::OpenStreamPort,
            CmdArgs::StreamPort(2503),
            "open_udp:3302:2503",
        ),
        (Cmd::LogDay, CmdArgs::None, "log_days:"),
        (
            Cmd::LogDay,
            CmdArgs::LogDay {
                date: "2026-01-02".into(),
                label: "CORE_A".into(),
            },
            "log_day:",
        ),
    ];

    for (cmd, args, expected) in cases {
        let fake = FakeRunner::new();
        let restarts =
            cmd == Cmd::Restart || matches!(args, CmdArgs::Exchange(_) | CmdArgs::Egress(_));
        let events = run(&fake, cached_snapshot(&fake), CmdRequest::Run { cmd, args });
        assert_eq!(
            events
                .iter()
                .any(|ev| matches!(ev, Event::RestartWindow { refused: false, .. })),
            restarts,
            "{cmd:?}"
        );
        assert!(
            fake.calls
                .borrow()
                .iter()
                .any(|call| call.starts_with(expected)),
            "{cmd:?} did not call {expected}"
        );
        assert!(matches!(phase(&events, cmd), CmdPhase::Done), "{cmd:?}");
        if cmd == Cmd::ApiKeys {
            assert!(fake.calls.borrow().iter().any(|call| {
                call == "set_api_keys:/root/moonbot-a:TEST_API_KEY:TEST_API_SECRET"
            }));
        }
    }
}

/// Build the request that pulls the fixture's day under the fixture's label.
fn pull_day() -> CmdRequest {
    CmdRequest::Run {
        cmd: Cmd::LogDay,
        args: CmdArgs::LogDay {
            date: "2026-01-02".into(),
            label: "CORE_A".into(),
        },
    }
}

/// Opening the day menu must only list: pulling a day nobody picked would write a file unasked.
#[test]
fn listing_days_pulls_and_stores_nothing() {
    let fake = FakeRunner::new();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::LogDay,
            args: CmdArgs::None,
        },
    );

    assert!(events.iter().any(
        |event| matches!(event, Event::LogDays(days) if days.len() == 1 && days[0].bytes == 23)
    ));
    assert_eq!(*fake.calls.borrow(), ["log_days:3302:/root/moonbot-a"]);
}

/// A pull's failure must name its day whichever step it failed at, and a failed listing must name
/// none: the backend ends a pull by that day, and a listing can fail ahead of a queued pull.
#[test]
fn a_failed_pull_names_its_day_and_a_failed_listing_names_none() {
    let failed_days = |events: &[Event]| -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::LogDayFailed { date } => Some(date.clone()),
                _ => None,
            })
            .collect()
    };

    // Failed before the pull itself: no core answers on the port.
    let nowhere = FakeRunner::with_locate(LocateResult::None);
    assert_eq!(
        failed_days(&run(&nowhere, snapshot(), pull_day())),
        ["2026-01-02"]
    );
    // Failed in the pull.
    let mut damaged = FakeRunner::new();
    damaged.day_unusable = true;
    assert_eq!(
        failed_days(&run(&damaged, cached_snapshot(&damaged), pull_day())),
        ["2026-01-02"]
    );
    // A pull that worked reports no failure.
    let fine = FakeRunner::new();
    assert!(failed_days(&run(&fine, cached_snapshot(&fine), pull_day())).is_empty());
    // A listing that fails is not a pull.
    let listing = CmdRequest::Run {
        cmd: Cmd::LogDay,
        args: CmdArgs::None,
    };
    let events = run(&nowhere, snapshot(), listing);
    assert!(matches!(
        phase(&events, Cmd::LogDay),
        CmdPhase::Failed(CmdError::NoCore { port: 3302 })
    ));
    assert!(failed_days(&events).is_empty());
}

/// The pulled bytes must be stored under the asked day and label, and the stored name reported —
/// the panel opens exactly that file.
#[test]
fn a_pulled_day_is_stored_and_its_file_reported() {
    let fake = FakeRunner::new();
    let events = run(&fake, cached_snapshot(&fake), pull_day());

    assert_eq!(
        *fake.calls.borrow(),
        [
            "log_day:3302:2026-01-02:/root/moonbot-a",
            "save_log_day:2026-01-02:CORE_A:23"
        ]
    );
    assert!(events.iter().any(|event| matches!(
        event,
        Event::LogDaySaved { date, file }
            if date == "2026-01-02" && file == "2026-01-02_CORE_A.server.log"
    )));
    assert!(matches!(phase(&events, Cmd::LogDay), CmdPhase::Done));
}

/// A day the core does not have is an answer, not a failure — and must not leave an empty file.
#[test]
fn a_missing_day_is_reported_and_nothing_is_stored() {
    let mut fake = FakeRunner::new();
    fake.day = None;
    let events = run(&fake, cached_snapshot(&fake), pull_day());

    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::LogDayAbsent { date } if date == "2026-01-02"))
    );
    assert!(matches!(phase(&events, Cmd::LogDay), CmdPhase::Done));
    assert!(
        !fake
            .calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("save_log_day:"))
    );
}

/// An unusable day or a failed write is a refusal: an SSH error would drop the session and the
/// cached location for a fault the connection did not have.
#[test]
fn an_unusable_day_and_a_failed_write_refuse_without_an_ssh_failure() {
    let mut damaged = FakeRunner::new();
    damaged.day_unusable = true;
    let events = run(&damaged, cached_snapshot(&damaged), pull_day());
    assert!(matches!(
        phase(&events, Cmd::LogDay),
        CmdPhase::Failed(CmdError::Refused(reason)) if reason == "the log arrived damaged"
    ));
    assert!(
        !damaged
            .calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("save_log_day:"))
    );

    let mut full = FakeRunner::new();
    full.save_error = true;
    let events = run(&full, cached_snapshot(&full), pull_day());
    assert!(matches!(
        phase(&events, Cmd::LogDay),
        CmdPhase::Failed(CmdError::Refused(reason)) if reason.contains("disk full")
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::LogDaySaved { .. }))
    );
}

/// Opening the exchange picker must fetch choices rather than selecting an empty exchange name.
#[test]
fn switch_exchange_without_selection_lists_exchanges() {
    let fake = FakeRunner::new();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::None,
        },
    );

    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Exchanges(_)))
    );
    assert!(
        fake.calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("exchanges:"))
    );
    assert!(
        !fake
            .calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("select_exchange:"))
    );
}

/// A retarget refusal follows a successful core move, so saving the new endpoint cannot be skipped.
#[test]
fn retarget_failure_saves_address_and_refuses_without_ssh_failure() {
    let mut fake = FakeRunner::new();
    fake.retarget_error = Some("retarget refused".into());
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::MoonProtoAddress,
            args: CmdArgs::Address {
                host: "203.0.113.7".into(),
                port: 4402,
            },
        },
    );
    let address = events
        .iter()
        .position(|event| {
            matches!(event,
                Event::AddressChanged { host, port: 4402 } if host == "203.0.113.7"
            )
        })
        .expect("the core already moved");
    let failure = events
        .iter()
        .position(|event| {
            matches!(event,
                Event::Phase(Cmd::MoonProtoAddress, CmdPhase::Failed(CmdError::Refused(reason)))
                    if reason == "retarget refused"
            )
        })
        .expect("retarget failure remains a core refusal");
    assert!(address < failure);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Phase(_, CmdPhase::Failed(CmdError::Ssh(_)))))
    );
}

/// Retaining a failed location skips discovery after a core is removed or the SSH session dies.
#[test]
fn no_core_and_ssh_failures_invalidate_location_before_next_request() {
    for error in [
        CmdError::NoCore { port: 3302 },
        CmdError::Ssh("closed".into()),
    ] {
        let fake = FakeRunner::new();
        let mut location = Some(located(true));
        update_location(
            &mut location,
            &Event::Phase(Cmd::Status, CmdPhase::Failed(error)),
            false,
        );
        let events = run(
            &fake,
            FactsSnapshot {
                host: Some(Ipv4Addr::new(203, 0, 113, 7)),
                port: 3302,
                located: location,
            },
            CmdRequest::Refresh,
        );
        assert_eq!(
            fake.calls.borrow().first().map(String::as_str),
            Some("locate:3302")
        );
        assert!(matches!(phase(&events, Cmd::Status), CmdPhase::Done));
    }
}

/// Service information carries a new active state and unit which the following Start must use.
#[test]
fn info_refreshes_cached_active_state_and_unit() {
    let fake = FakeRunner::new();
    let mut found = located(true);
    found.active = Some(false);
    found.unit = "UNIT_02.service".into();
    let mut location = Some(located(true));
    update_location(
        &mut location,
        &Event::Info(ServiceInfo {
            located: found.clone(),
            active: "inactive".into(),
            uptime_s: None,
            memory: None,
            egress: Default::default(),
        }),
        false,
    );
    assert_eq!(location.as_ref().unwrap().active, Some(false));
    run(
        &fake,
        FactsSnapshot {
            host: Some(Ipv4Addr::new(203, 0, 113, 7)),
            port: 3302,
            located: location,
        },
        CmdRequest::Run {
            cmd: Cmd::Start,
            args: CmdArgs::None,
        },
    );
    assert!(
        fake.calls
            .borrow()
            .iter()
            .any(|call| call == "service:start:3302:UNIT_02.service")
    );
}

/// Selecting an exchange without refreshing would leave current status and key captions stale.
#[test]
fn selected_exchange_refreshes_status_and_choices_before_done() {
    let fake = FakeRunner::new();
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-XX".into()),
        },
    );

    assert_eq!(
        fake.calls.borrow().as_slice(),
        [
            "select_exchange:/root/moonbot-a:EX-XX",
            "moonproto_after_switch:/root/moonbot-a:EX-XX:203.0.113.7:3302",
            "status:/root/moonbot-a",
            "exchanges:/root/moonbot-a",
        ]
    );
    assert!(events.iter().any(|event| matches!(event, Event::Status(_))));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Exchanges(_)))
    );
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Done
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::ExchangeSwitched)),
        "a hot switch must request the terminal's identity refresh"
    );
}

fn assert_exchange_switched(events: &[Event]) {
    assert!(matches!(
        events,
        [
            Event::RestartWindow { refused: false, .. },
            Event::ExchangeSwitched,
            ..
        ]
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::RestartWindow { refused: true, .. }))
    );
}

/// A follow-up read failure must not hide that the core already changed exchange.
#[test]
fn selected_exchange_emits_switch_before_a_status_failure() {
    let mut fake = FakeRunner::new();
    fake.status_error = true;
    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::SwitchExchange,
            args: CmdArgs::Exchange("EX-XX".into()),
        },
    );

    assert_exchange_switched(&events);
    assert!(matches!(
        phase(&events, Cmd::SwitchExchange),
        CmdPhase::Failed(CmdError::Ssh(_))
    ));
}

/// A service refusal is not a transport failure and must not tear down the SSH session.
#[test]
fn service_failure_is_a_refusal_not_an_ssh_failure() {
    let error = ssh_failure(ServiceFailed { tail: Vec::new() }.into());
    assert!(matches!(error, CmdError::Refused(_)));
}

/// An answered core command must show its own refusal rather than an unreachable-server message.
#[test]
fn core_command_failure_is_a_refusal_not_an_ssh_failure() {
    let error =
        ssh_failure(core_new::CoreRefusal::new("exit 1: command socket unavailable").into());
    assert!(
        matches!(error, CmdError::Refused(reason) if reason == "exit 1: command socket unavailable")
    );
}

/// A stopped core whose command socket is gone must still replace stale active-service facts.
#[test]
fn status_failure_refreshes_inactive_service_before_failing() {
    let mut fake = FakeRunner::new();
    fake.status_error = true;
    fake.info_active = false;

    let events = run(
        &fake,
        cached_snapshot(&fake),
        CmdRequest::Run {
            cmd: Cmd::Status,
            args: CmdArgs::None,
        },
    );

    assert!(events.iter().any(|event| {
        matches!(event, Event::Info(info) if info.located.active == Some(false) && info.active == "inactive")
    }));
    assert!(matches!(
        phase(&events, Cmd::Status),
        CmdPhase::Failed(CmdError::Ssh(_))
    ));
    assert_eq!(
        fake.calls.borrow().as_slice(),
        ["status:/root/moonbot-a", "info:3302"]
    );
}

/// Old-marker info must not downgrade the owned location retained for an address Retry.
#[test]
fn retarget_recovery_preserves_ownership_and_refreshes_active_state() {
    let mut location = Some(located(true));
    let mut found = located(false);
    found.active = Some(false);

    update_location(
        &mut location,
        &Event::Info(ServiceInfo {
            located: found,
            active: "inactive".into(),
            uptime_s: None,
            memory: None,
            egress: Default::default(),
        }),
        true,
    );

    let location = location.expect("owned location survives");
    assert!(location.ours);
    assert_eq!(location.active, Some(false));
}

#[test]
fn login_failures_distinguish_a_changed_host_from_a_rejected_key() {
    use moon_remote::ssh::OpenError;
    assert!(matches!(
        ssh_failure(
            OpenError::HostKeyChanged {
                pinned: "old".into(),
                presented: "new".into()
            }
            .into()
        ),
        CmdError::HostKeyChanged
    ));
    assert!(matches!(
        ssh_failure(
            OpenError::Refused {
                password_offered: false
            }
            .into()
        ),
        CmdError::LoginRefused
    ));
    assert!(matches!(
        ssh_failure(OpenError::Unreachable(anyhow::anyhow!("offline")).into()),
        CmdError::Ssh(_)
    ));
}
