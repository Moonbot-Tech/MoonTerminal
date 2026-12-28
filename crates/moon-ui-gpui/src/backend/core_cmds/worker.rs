//! One blocking SSH worker per core, with a pure event-collecting command runner for tests.

use std::net::Ipv4Addr;
use std::sync::mpsc;
use std::time::Instant;

use moon_remote::core_cmds::{
    self, Cmd, LocateResult, Located, LogDay, LogDayUnusable, LogLines, LogTail, Login,
    PortAdmission, Refusal, ServiceAction, ServiceFailed, ServiceInfo,
};
use moon_remote::core_new::{self, ApiKeys, CoreStatus, Exchange};
use moon_remote::script::Privilege;
use moon_remote::ssh::{Conn, Target};
use zeroize::Zeroizing;

use super::{CmdArgs, CmdError, CmdPhase, CmdRequest};

#[cfg(test)]
mod tests;

/// A fact or lifecycle transition produced by a core command.
pub(crate) enum Event {
    Phase(Cmd, CmdPhase),
    /// A command that may interrupt the service has begun, or was refused.
    RestartWindow {
        started: Instant,
        refused: bool,
    },
    Located(Located),
    Status(CoreStatus),
    Settling(CoreStatus),
    Info(ServiceInfo),
    Log(LogTail),
    Key(Zeroizing<String>),
    Exchanges(Vec<Exchange>),
    ExchangeSwitched,
    /// The connection key of the exchange the core switched to. MoonBot keeps MoonProto settings
    /// per exchange, so an exchange configured before brings its own key back: the backend points
    /// the core's row at it, or this terminal would lose the core.
    ExchangeKey(Zeroizing<String>),
    AddressChanged {
        host: String,
        port: u16,
    },
    /// What letting `port` through the server's firewall came to.
    StreamPort {
        port: u16,
        admission: PortAdmission,
    },
    /// The daily trading logs the core still has, newest first.
    LogDays(Vec<LogDay>),
    /// One day was pulled and stored under `file` in the terminal's log folder.
    LogDaySaved {
        date: String,
        file: String,
    },
    /// The pull of that day ended in a failure. Reported apart from the command's phase: a listing
    /// and a pull share one phase, and a listing that fails ahead of a queued pull is not the end
    /// of that pull.
    LogDayFailed {
        date: String,
    },
    /// The core has no trading log for that day.
    LogDayAbsent {
        date: String,
    },
}

/// The server calls needed by the command runner, isolated from SSH for deterministic tests.
pub(crate) trait Runner {
    /// Resolve the core that owns `port`.
    fn locate(&self, port: u16) -> anyhow::Result<LocateResult>;
    /// Read service state and resource use for `port`.
    fn info(&self, port: u16) -> anyhow::Result<Option<ServiceInfo>>;
    /// Change a core's service state, with an optional unit hint for start.
    fn service(
        &self,
        action: ServiceAction,
        port: u16,
        unit_hint: Option<&str>,
    ) -> anyhow::Result<String>;
    /// Read a bounded core log tail, with the cached directory as a stopped-core fallback.
    fn log_tail(&self, port: u16, n: LogLines, dir_hint: Option<&str>) -> anyhow::Result<LogTail>;
    /// Read the core's exchange and MoonProto state.
    fn status(&self, dir: &str) -> anyhow::Result<CoreStatus>;
    /// Ask the core to retry its exchange login.
    fn retry_login(&self, dir: &str) -> anyhow::Result<()>;
    /// Wait for a retry to connect, require user action, or exhaust its deadline.
    fn wait_settled(
        &self,
        dir: &str,
        seen: &mut dyn FnMut(CoreStatus),
    ) -> anyhow::Result<CoreStatus>;
    /// List exchanges offered by the core.
    fn exchanges(&self, dir: &str) -> anyhow::Result<Vec<Exchange>>;
    /// Select an exchange by its core identifier.
    fn select_exchange(&self, dir: &str, name: &str) -> anyhow::Result<()>;
    /// Wait until the switch to exchange `name` finished and bring its MoonProto server up at
    /// `host:port`, returning that exchange's connection key.
    fn moonproto_after_switch(
        &self,
        dir: &str,
        name: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<Zeroizing<String>>;
    /// Send an exchange key pair as JSON over stdin.
    fn set_api_keys(
        &self,
        dir: &str,
        key: Zeroizing<String>,
        secret: Zeroizing<String>,
    ) -> anyhow::Result<()>;
    /// Configure MoonProto and return its key plus any retarget failure.
    fn set_moonproto_address(
        &self,
        dir: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<(Zeroizing<String>, Option<String>)>;
    /// Read the existing MoonProto connection key.
    fn moonproto_key(&self, dir: &str) -> anyhow::Result<Zeroizing<String>>;
    /// List the core's daily trading logs, with the cached directory as a stopped-core fallback.
    fn log_days(&self, port: u16, dir_hint: Option<&str>) -> anyhow::Result<Vec<LogDay>>;
    /// Pull one whole day of the core's trading log, or `None` when it has no file for that day.
    fn log_day(
        &self,
        port: u16,
        date: &str,
        dir_hint: Option<&str>,
    ) -> anyhow::Result<Option<Vec<u8>>>;
    /// Store a pulled day in the terminal's log folder and return the stored file's name.
    fn save_log_day(&self, date: &str, label: &str, raw: &[u8]) -> std::io::Result<String>;
    /// Bind the core on `port` to `address` (`None`: unbind): a running core is restarted there, a
    /// stopped one stays stopped and takes it on its next start.
    fn egress(&self, port: u16, address: Option<Ipv4Addr>) -> anyhow::Result<()>;
    /// Let UDP port `open` of the core on `port` through the server's firewall.
    fn open_udp(&self, port: u16, open: u16) -> anyhow::Result<PortAdmission>;
}

/// The cached location facts needed to execute one request.
pub(super) struct FactsSnapshot {
    /// The address this terminal reaches the core at; `None` when it is not an IPv4 address.
    host: Option<Ipv4Addr>,
    port: u16,
    located: Option<Located>,
}

/// A live SSH connection and its detected privilege path.
struct SshRunner {
    conn: Conn,
    privilege: Privilege,
}

impl SshRunner {
    /// Open one authenticated SSH session for a worker.
    fn open(target: &Target, login: &Login) -> anyhow::Result<Self> {
        let (conn, privilege) = core_cmds::open(target, login)?;
        Ok(Self { conn, privilege })
    }
}

impl Runner for SshRunner {
    fn locate(&self, port: u16) -> anyhow::Result<LocateResult> {
        core_cmds::locate(&self.conn, &self.privilege, port)
    }

    fn info(&self, port: u16) -> anyhow::Result<Option<ServiceInfo>> {
        core_cmds::info(&self.conn, &self.privilege, port)
    }

    fn service(
        &self,
        action: ServiceAction,
        port: u16,
        unit_hint: Option<&str>,
    ) -> anyhow::Result<String> {
        core_cmds::service(&self.conn, &self.privilege, action, port, unit_hint)
    }

    fn log_tail(&self, port: u16, n: LogLines, dir_hint: Option<&str>) -> anyhow::Result<LogTail> {
        core_cmds::log_tail(&self.conn, &self.privilege, port, n, dir_hint)
    }

    fn status(&self, dir: &str) -> anyhow::Result<CoreStatus> {
        core_cmds::status(&self.conn, &self.privilege, dir)
    }

    fn retry_login(&self, dir: &str) -> anyhow::Result<()> {
        core_cmds::retry_login(&self.conn, &self.privilege, dir)
    }

    fn wait_settled(
        &self,
        dir: &str,
        seen: &mut dyn FnMut(CoreStatus),
    ) -> anyhow::Result<CoreStatus> {
        core_cmds::wait_settled(
            &self.conn,
            &self.privilege,
            dir,
            core_new::SETTLE_TIMEOUT,
            &mut |status| seen(status.clone()),
        )
    }

    fn exchanges(&self, dir: &str) -> anyhow::Result<Vec<Exchange>> {
        core_cmds::exchanges(&self.conn, &self.privilege, dir)
    }

    fn select_exchange(&self, dir: &str, name: &str) -> anyhow::Result<()> {
        core_cmds::select_exchange(&self.conn, &self.privilege, dir, name)
    }

    fn moonproto_after_switch(
        &self,
        dir: &str,
        name: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<Zeroizing<String>> {
        core_cmds::moonproto_after_switch(&self.conn, &self.privilege, dir, name, host, port)
    }

    fn set_api_keys(
        &self,
        dir: &str,
        key: Zeroizing<String>,
        secret: Zeroizing<String>,
    ) -> anyhow::Result<()> {
        core_cmds::set_api_keys(
            &self.conn,
            &self.privilege,
            dir,
            &ApiKeys::Pair {
                api_key: key,
                api_secret: secret,
            },
        )
    }

    fn set_moonproto_address(
        &self,
        dir: &str,
        host: Ipv4Addr,
        port: u16,
    ) -> anyhow::Result<(Zeroizing<String>, Option<String>)> {
        core_cmds::set_moonproto_address(&self.conn, &self.privilege, dir, host, port)
    }

    fn moonproto_key(&self, dir: &str) -> anyhow::Result<Zeroizing<String>> {
        core_cmds::moonproto_key(&self.conn, &self.privilege, dir)
    }

    fn egress(&self, port: u16, address: Option<Ipv4Addr>) -> anyhow::Result<()> {
        moon_remote::egress::set(&self.conn, &self.privilege, port, address)
    }

    fn open_udp(&self, port: u16, open: u16) -> anyhow::Result<PortAdmission> {
        core_cmds::open_udp(&self.conn, &self.privilege, port, open)
    }

    fn log_days(&self, port: u16, dir_hint: Option<&str>) -> anyhow::Result<Vec<LogDay>> {
        core_cmds::log_days(&self.conn, &self.privilege, port, dir_hint)
    }

    fn log_day(
        &self,
        port: u16,
        date: &str,
        dir_hint: Option<&str>,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        core_cmds::log_day(&self.conn, &self.privilege, port, date, dir_hint)
    }

    fn save_log_day(&self, date: &str, label: &str, raw: &[u8]) -> std::io::Result<String> {
        moon_core::applog::server_day::write_server_day(date, label, raw).map(|saved| saved.file)
    }
}

/// Start a named worker thread whose events carry this spawn's generation.
pub(super) fn spawn(
    uid: u64,
    generation: u64,
    target: Target,
    login: Login,
    port: u16,
    located: Option<Located>,
    events: mpsc::Sender<(u64, u64, Event)>,
) -> Option<mpsc::Sender<CmdRequest>> {
    let (commands, answers) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("core-cmds-{uid}"))
        .spawn(move || {
            serve(
                uid, generation, target, login, port, located, answers, events,
            )
        })
        .ok()?;
    Some(commands)
}

/// Serve requests until the backend forgets the core or drops its channel.
fn serve(
    uid: u64,
    generation: u64,
    target: Target,
    login: Login,
    mut port: u16,
    mut located: Option<Located>,
    commands: mpsc::Receiver<CmdRequest>,
    events: mpsc::Sender<(u64, u64, Event)>,
) {
    let mut runner = None;
    let mut recover_address = false;
    while let Ok(request) = commands.recv() {
        let cmd = match &request {
            CmdRequest::Run { cmd, .. } => *cmd,
            CmdRequest::Refresh => Cmd::Status,
            CmdRequest::Forget => break,
        };
        let send = |event: Event| {
            let _ = events.send((uid, generation, event));
        };
        send(Event::Phase(
            cmd,
            CmdPhase::Running {
                since: Instant::now(),
                seen: None,
            },
        ));
        if runner.is_none() {
            match SshRunner::open(&target, &login) {
                Ok(opened) => runner = Some(opened),
                Err(error) => {
                    located = None;
                    log::warn!(
                        "core-cmds {} {cmd:?}: login failed: {}",
                        moon_core::feed::core_label(uid),
                        super::super::core_new::failure_kind(&error)
                    );
                    send(Event::Phase(cmd, CmdPhase::Failed(ssh_failure(error))));
                    if let Some(date) = pulled_day(&request) {
                        send(Event::LogDayFailed { date });
                    }
                    continue;
                }
            }
        }
        let mut reconnect = false;
        let ok = run_with(
            runner.as_ref().expect("runner opened"),
            FactsSnapshot {
                host: target.host.parse().ok(),
                port,
                located: located.clone(),
            },
            request,
            &mut |event| {
                match &event {
                    Event::Located(_) => {
                        update_location(&mut located, &event, recover_address);
                        recover_address = false;
                    }
                    Event::Info(info) => {
                        update_location(&mut located, &event, recover_address);
                        if info.located.ours {
                            recover_address = false;
                        }
                    }
                    Event::AddressChanged { port: changed, .. } => {
                        port = *changed;
                        recover_address = true;
                    }
                    Event::Phase(_, CmdPhase::Failed(CmdError::Ssh(_))) => {
                        reconnect = true;
                        update_location(&mut located, &event, recover_address);
                    }
                    Event::Phase(_, CmdPhase::Failed(CmdError::NoCore { .. })) => {
                        update_location(&mut located, &event, recover_address);
                    }
                    _ => {}
                }
                send(event);
            },
        );
        if reconnect {
            runner = None;
        }
        log::info!(
            "core-cmds {uid} {cmd:?}: {}",
            if ok { "ok" } else { "failed" }
        );
    }
}

/// The day a request pulls, when it is a day pull.
fn pulled_day(request: &CmdRequest) -> Option<String> {
    match request {
        CmdRequest::Run {
            cmd: Cmd::LogDay,
            args: CmdArgs::LogDay { date, .. },
        } => Some(date.clone()),
        _ => None,
    }
}

/// Execute one request, publishing facts and progress as they arrive.
///
/// A day pull that fails anywhere on the way — at the locate, at the gate, in the transfer or in
/// the write — is also reported as that pull's own failure; see [`Event::LogDayFailed`].
fn run_with(
    runner: &dyn Runner,
    facts_snapshot: FactsSnapshot,
    request: CmdRequest,
    emit: &mut dyn FnMut(Event),
) -> bool {
    let pulled = pulled_day(&request);
    let ok = run_request(runner, facts_snapshot, request, emit);
    if !ok && let Some(date) = pulled {
        emit(Event::LogDayFailed { date });
    }
    ok
}

/// Expect a drop only at the service call, after location and argument checks.
/// A later readback failure cannot undo an accepted restart.
fn restarting<T>(
    emit: &mut dyn FnMut(Event),
    run: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let started = Instant::now();
    emit(Event::RestartWindow {
        started,
        refused: false,
    });
    let result = run();
    if result.is_err() {
        emit(Event::RestartWindow {
            started,
            refused: true,
        });
    }
    result
}

/// Run the command a request names against the located core.
fn run_request(
    runner: &dyn Runner,
    facts_snapshot: FactsSnapshot,
    request: CmdRequest,
    emit: &mut dyn FnMut(Event),
) -> bool {
    let (cmd, args) = match request {
        CmdRequest::Run { cmd, args } => (cmd, args),
        CmdRequest::Refresh => (Cmd::Status, CmdArgs::None),
        CmdRequest::Forget => return true,
    };
    let port = facts_snapshot.port;
    let host = facts_snapshot.host;
    let located = match facts_snapshot.located {
        Some(located) => located,
        None => match runner.locate(port) {
            Ok(LocateResult::Found(located)) => {
                emit(Event::Located(located.clone()));
                located
            }
            Ok(LocateResult::None | LocateResult::Candidates(_)) => {
                return fail(cmd, CmdError::NoCore { port }, emit);
            }
            Err(error) => return fail(cmd, ssh_failure(error), emit),
        },
    };
    if let Err(Refusal::NoMb) = core_cmds::gate(&located, cmd) {
        return fail(
            cmd,
            CmdError::Refused("the core has no command wrapper".into()),
            emit,
        );
    }

    match cmd {
        Cmd::Status => match runner.status(&located.dir) {
            Ok(status) => {
                emit(Event::Status(status));
                info_after(runner, cmd, port, None, emit)
            }
            Err(error) => {
                info_after_status_failure(runner, port, &located, emit);
                fail(cmd, ssh_failure(error), emit)
            }
        },
        Cmd::RetryLogin => {
            if let Err(error) = runner.retry_login(&located.dir) {
                return fail(cmd, ssh_failure(error), emit);
            }
            match runner.wait_settled(&located.dir, &mut |status| {
                emit(Event::Settling(status));
            }) {
                Ok(status) => {
                    emit(Event::Status(status.clone()));
                    if status.connectable() {
                        done(cmd, emit)
                    } else if status.needs_user() {
                        let reason = if status.login_error.is_empty() {
                            format!("{:?}", status.state)
                        } else {
                            status.login_error
                        };
                        fail(cmd, CmdError::Refused(reason), emit)
                    } else {
                        fail(cmd, CmdError::Timeout, emit)
                    }
                }
                Err(error) => fail(cmd, ssh_failure(error), emit),
            }
        }
        Cmd::Log => {
            let lines = match args {
                CmdArgs::Log(lines) => lines,
                _ => LogLines::L200,
            };
            match runner.log_tail(port, lines, Some(&located.dir)) {
                Ok(log) => {
                    emit(Event::Log(log));
                    done(cmd, emit)
                }
                Err(error) => fail(cmd, ssh_failure(error), emit),
            }
        }
        Cmd::Restart | Cmd::Stop | Cmd::Start => {
            let action = match cmd {
                Cmd::Restart => ServiceAction::Restart,
                Cmd::Stop => ServiceAction::Stop,
                Cmd::Start => ServiceAction::Start,
                _ => unreachable!(),
            };
            let hint = (cmd == Cmd::Start).then_some(located.unit.as_str());
            let run = || runner.service(action, port, hint);
            let result = if cmd == Cmd::Restart {
                restarting(emit, run)
            } else {
                run()
            };
            match result {
                Ok(_) => info_after(
                    runner,
                    cmd,
                    port,
                    (cmd == Cmd::Stop).then_some(located.clone()),
                    emit,
                ),
                Err(error) => fail(cmd, ssh_failure(error), emit),
            }
        }
        Cmd::SwitchExchange => match args {
            CmdArgs::None => match runner.exchanges(&located.dir) {
                Ok(exchanges) => {
                    emit(Event::Exchanges(exchanges));
                    done(cmd, emit)
                }
                Err(error) => fail(cmd, ssh_failure(error), emit),
            },
            CmdArgs::Exchange(name) => {
                // Refused before the switch: once the core is on the new exchange, MoonProto has
                // to be brought up at an address this terminal can give it.
                let Some(host) = host else {
                    return fail(
                        cmd,
                        CmdError::Refused("the core's address is not an IPv4 address".into()),
                        emit,
                    );
                };
                match restarting(emit, || runner.select_exchange(&located.dir, &name)) {
                    Ok(()) => {
                        emit(Event::ExchangeSwitched);
                        // The exchange comes with MoonProto settings of its own — none for a fresh
                        // one, another key for one configured before. They are brought up at the
                        // address this terminal reaches the core at, and the key goes to its row.
                        match runner.moonproto_after_switch(&located.dir, &name, host, port) {
                            Ok(key) => emit(Event::ExchangeKey(key)),
                            // The server answered the switch: a wait that ran out or a core that
                            // handed back no key is the core's answer, not a lost connection, and
                            // the session and the location it found stay.
                            Err(error) => {
                                return fail(
                                    cmd,
                                    CmdError::Refused(format!(
                                        "the core switched exchange, but its MoonProto did not come \
                                     up: {error:#}"
                                    )),
                                    emit,
                                );
                            }
                        }
                        match runner.status(&located.dir) {
                            Ok(status) => {
                                emit(Event::Status(status));
                                match runner.exchanges(&located.dir) {
                                    Ok(exchanges) => {
                                        emit(Event::Exchanges(exchanges));
                                        done(cmd, emit)
                                    }
                                    Err(error) => fail(cmd, ssh_failure(error), emit),
                                }
                            }
                            Err(error) => fail(cmd, ssh_failure(error), emit),
                        }
                    }
                    Err(error) => fail(cmd, ssh_failure(error), emit),
                }
            }
            _ => invalid_args(cmd, emit),
        },
        Cmd::ApiKeys => match args {
            CmdArgs::ApiKeys { key, secret } => {
                match runner.set_api_keys(&located.dir, key, secret) {
                    Ok(()) => done(cmd, emit),
                    Err(error) => fail(cmd, ssh_failure(error), emit),
                }
            }
            _ => invalid_args(cmd, emit),
        },
        Cmd::ConnectionKey => match runner.moonproto_key(&located.dir) {
            Ok(key) => {
                emit(Event::Key(key));
                done(cmd, emit)
            }
            Err(error) => fail(cmd, ssh_failure(error), emit),
        },
        Cmd::MoonProtoAddress => match args {
            CmdArgs::Address { host, port } => match host.parse::<Ipv4Addr>() {
                Ok(host) => match runner.set_moonproto_address(&located.dir, host, port) {
                    Ok((key, retarget)) => {
                        emit(Event::Key(key));
                        emit(Event::AddressChanged {
                            host: host.to_string(),
                            port,
                        });
                        if let Some(error) = retarget {
                            fail(cmd, CmdError::Refused(error), emit)
                        } else {
                            done(cmd, emit)
                        }
                    }
                    Err(error) => fail(cmd, ssh_failure(error), emit),
                },
                Err(_) => invalid_args(cmd, emit),
            },
            _ => invalid_args(cmd, emit),
        },
        // Opening the page reads the binding and the server's addresses; a choice restarts the
        // core on it, and the fresh info shows whether it took.
        Cmd::Egress => match args {
            CmdArgs::None => info_after(runner, cmd, port, None, emit),
            CmdArgs::Egress(address) => match restarting(emit, || runner.egress(port, address)) {
                Ok(()) => info_after(runner, cmd, port, None, emit),
                Err(error) => {
                    // The script puts the previous binding back on a failure: show what stands.
                    if let Ok(Some(info)) = runner.info(port) {
                        emit(Event::Info(info));
                    }
                    fail(cmd, ssh_failure(error), emit)
                }
            },
            _ => invalid_args(cmd, emit),
        },
        Cmd::OpenStreamPort => match args {
            CmdArgs::StreamPort(open) => match runner.open_udp(port, open) {
                Ok(admission) => {
                    emit(Event::StreamPort {
                        port: open,
                        admission,
                    });
                    done(cmd, emit)
                }
                Err(error) => fail(cmd, ssh_failure(error), emit),
            },
            _ => invalid_args(cmd, emit),
        },
        Cmd::UpdateCore => match runner.status(&located.dir) {
            Ok(status) => {
                emit(Event::Status(status));
                done(cmd, emit)
            }
            Err(error) => fail(cmd, ssh_failure(error), emit),
        },
        // A pull holds this core's one session for as long as the day takes to arrive — a couple
        // of seconds on an ordinary link — and every other command for the core waits behind it.
        // A second session only for the log would need the server login opened twice.
        Cmd::LogDay => match args {
            CmdArgs::LogDay { date, label } => {
                match runner.log_day(port, &date, Some(&located.dir)) {
                    Ok(Some(raw)) => match runner.save_log_day(&date, &label, &raw) {
                        Ok(file) => {
                            emit(Event::LogDaySaved { date, file });
                            done(cmd, emit)
                        }
                        Err(error) => fail(
                            cmd,
                            CmdError::Refused(format!("the log could not be saved: {error}")),
                            emit,
                        ),
                    },
                    Ok(None) => {
                        emit(Event::LogDayAbsent { date });
                        done(cmd, emit)
                    }
                    Err(error) => fail(cmd, ssh_failure(error), emit),
                }
            }
            CmdArgs::None => match runner.log_days(port, Some(&located.dir)) {
                Ok(days) => {
                    emit(Event::LogDays(days));
                    done(cmd, emit)
                }
                Err(error) => fail(cmd, ssh_failure(error), emit),
            },
            _ => invalid_args(cmd, emit),
        },
    }
}

/// Keep the worker's identity cache current and force a fresh locate after stale-core failures.
fn update_location(located: &mut Option<Located>, event: &Event, recover_address: bool) {
    match event {
        Event::Located(found) => *located = Some(found.clone()),
        Event::Info(info) => {
            let mut info = info.clone();
            if recover_address && let Some(recovery) = located.as_ref() {
                preserve_retarget_location(recovery, &mut info);
            }
            *located = Some(info.located);
        }
        Event::Phase(_, CmdPhase::Failed(CmdError::NoCore { .. } | CmdError::Ssh(_))) => {
            *located = None;
        }
        _ => {}
    }
}

/// Preserve an owned installation when its old marker makes post-retarget info look hand-installed.
pub(super) fn preserve_retarget_location(recovery: &Located, info: &mut ServiceInfo) {
    if recovery.ours && !info.located.ours && recovery.dir == info.located.dir {
        info.located.ours = true;
        info.located.has_mb = recovery.has_mb;
    }
}

/// Refresh independent systemd facts without hiding the core-status failure that triggered them.
fn info_after_status_failure(
    runner: &dyn Runner,
    port: u16,
    located: &Located,
    emit: &mut dyn FnMut(Event),
) {
    match runner.info(port) {
        Ok(Some(info)) => emit(Event::Info(info)),
        Ok(None) => {
            let mut located = located.clone();
            located.active = Some(false);
            emit(Event::Info(ServiceInfo {
                located,
                active: "inactive".into(),
                uptime_s: None,
                memory: None,
                egress: Default::default(),
            }));
        }
        Err(_) => {}
    }
}

/// Publish refreshed service information, preserving a stopped core when location now finds nothing.
fn info_after(
    runner: &dyn Runner,
    cmd: Cmd,
    port: u16,
    stopped: Option<Located>,
    emit: &mut dyn FnMut(Event),
) -> bool {
    match runner.info(port) {
        Ok(Some(info)) => {
            emit(Event::Info(info));
            done(cmd, emit)
        }
        Ok(None) => match stopped {
            Some(mut located) => {
                located.active = Some(false);
                emit(Event::Info(ServiceInfo {
                    located,
                    active: "inactive".into(),
                    uptime_s: None,
                    memory: None,
                    egress: Default::default(),
                }));
                done(cmd, emit)
            }
            None => fail(cmd, CmdError::NoCore { port }, emit),
        },
        Err(error) => fail(cmd, ssh_failure(error), emit),
    }
}

/// Publish a successful command result.
fn done(cmd: Cmd, emit: &mut dyn FnMut(Event)) -> bool {
    emit(Event::Phase(cmd, CmdPhase::Done));
    true
}

/// Publish a typed command failure.
fn fail(cmd: Cmd, error: CmdError, emit: &mut dyn FnMut(Event)) -> bool {
    emit(Event::Phase(cmd, CmdPhase::Failed(error)));
    false
}

/// Refuse a malformed request without making a server call for the command.
fn invalid_args(cmd: Cmd, emit: &mut dyn FnMut(Event)) -> bool {
    fail(
        cmd,
        CmdError::Refused("the command arguments are not valid".into()),
        emit,
    )
}

/// Preserve core and service refusals; only transport and location failures become SSH errors.
///
/// A day's log that arrived unusable is a refusal too: the connection carried it fine, and
/// reopening the session — what an SSH error makes the worker do — would fetch the same thing.
fn ssh_failure(error: anyhow::Error) -> CmdError {
    use moon_remote::ssh::OpenError;
    match error.downcast_ref::<OpenError>() {
        Some(OpenError::Refused { .. }) => return CmdError::LoginRefused,
        Some(OpenError::HostKeyChanged { .. }) => return CmdError::HostKeyChanged,
        _ => {}
    }
    if error.is::<ServiceFailed>()
        || error.is::<core_new::CoreRefusal>()
        || error.is::<LogDayUnusable>()
        || error.is::<moon_remote::script::StepRefused>()
    {
        CmdError::Refused(error.to_string())
    } else {
        CmdError::Ssh(format!("{error:#}"))
    }
}
