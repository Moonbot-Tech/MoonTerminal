//! Shared data for core server commands; worker and window behavior lands in later batches.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use moon_remote::core_cmds::{Cmd, Located, LogDay, LogLines, LogTail, PortAdmission, ServiceInfo};
use moon_remote::core_new::{CoreState, CoreStatus, Exchange};
use moon_remote::hosts::Hosts;
use moon_remote::setup::FirstAccess;
use moon_remote::ssh::Target;
use zeroize::Zeroizing;

/// The command menu's form for the current login and location knowledge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuForm {
    /// The core has its command wrapper: every command, whoever installed the core.
    Managed,
    /// The core has no command wrapper (`mb`): only the service-level commands.
    NoWrapper,
    NoLogin,
    /// A login exists but no `Located` value has been cached yet.
    Checking,
}

/// How letting one stream port of a core through its server's firewall stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamPortState {
    /// Not asked for in this session, or asked about another port.
    Idle,
    Running,
    Done(PortAdmission),
    Failed(CmdError),
}

/// A core command failure suitable for the command window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CmdError {
    Ssh(String),
    LoginRefused,
    HostKeyChanged,
    StationKeyChanged,
    PortNotSaved(u16),
    NoCore { port: u16 },
    Refused(String),
    Timeout,
}

/// The lifecycle of one command for a core.
#[derive(Debug, Clone)]
pub(crate) enum CmdPhase {
    Idle,
    Running {
        since: Instant,
        seen: Option<CoreState>,
    },
    Done,
    Failed(CmdError),
}

/// Cached server facts and command results for one configured core.
pub(crate) struct CoreFacts {
    pub(crate) target: String,
    pub(crate) port: u16,
    pub(crate) located: Option<Located>,
    pub(crate) status: Option<CoreStatus>,
    pub(crate) info: Option<ServiceInfo>,
    pub(crate) log: Option<LogTail>,
    pub(crate) key: Option<Zeroizing<String>>,
    pub(crate) exchanges: Option<Vec<Exchange>>,
    pub(crate) phases: HashMap<Cmd, CmdPhase>,
    pub(crate) checked_at: Option<Instant>,
    pub(crate) retry_elapsed: Option<Duration>,
    /// Whether old-marker replies must preserve ownership for an address-change recovery.
    pub(crate) retarget_recovery: bool,
    /// A completed exchange switch still needs its API key page opened once.
    pub(crate) exchange_switched: bool,
    /// The core's daily trading logs on its server, for the Log tab's day pull.
    pub(crate) day_log: DayLog,
    /// The stream port last asked to be let through the server's firewall, and what it came to.
    /// Kept with its number: the core reports another port after an exchange switch, and this
    /// answer says nothing about that one.
    pub(crate) stream_port: Option<(u16, PortAdmission)>,
}

/// What the terminal knows about a core's daily trading logs on its server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DayLog {
    /// Days the core still had when last asked, newest first; `None` until the first answer.
    pub(crate) days: Option<Vec<LogDay>>,
    /// The most recent pull of one day, kept after it ends so a panel can pick its result up.
    pub(crate) pull: Option<LogPull>,
    /// How many days were stored for this core. A panel compares it with the count it last saw:
    /// pulling the same day again leaves `pull` reading the same, and the file under it replaced.
    pub(crate) saves: u64,
}

/// One pull of a day of a core's log onto this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogPull {
    /// The server's calendar day that was asked for.
    pub(crate) date: String,
    pub(crate) outcome: LogPullOutcome,
}

/// How a day pull stands. A failure is not one of these: it is the command's `CmdPhase::Failed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LogPullOutcome {
    Running,
    /// Stored under this file name in the terminal's log folder.
    Saved {
        file: String,
    },
    /// The core has no file for that day.
    Absent,
}

impl std::fmt::Debug for CoreFacts {
    /// Format core facts without exposing the MoonProto connection key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreFacts")
            .field("target", &self.target)
            .field("port", &self.port)
            .field("located", &self.located)
            .field("status", &self.status)
            .field("info", &self.info)
            .field("log", &self.log)
            .field("key", &self.key.as_ref().map(|_| "<hidden>"))
            .field("exchanges", &self.exchanges)
            .field("phases", &self.phases)
            .field("checked_at", &self.checked_at)
            .finish()
    }
}

/// A request queued for a core's command worker.
#[derive(Debug)]
pub(crate) enum CmdRequest {
    Run { cmd: Cmd, args: CmdArgs },
    Refresh,
    Forget,
}

/// Arguments for a core command, with secret material held in zeroizing storage.
pub(crate) enum CmdArgs {
    None,
    Log(LogLines),
    Exchange(String),
    ApiKeys {
        key: Zeroizing<String>,
        secret: Zeroizing<String>,
    },
    Address {
        host: String,
        port: u16,
    },
    /// Pull one server day of the core's log and store it under this source label. Without it,
    /// `Cmd::LogDay` lists the days the core has.
    LogDay {
        date: String,
        label: String,
    },
    /// Bind the core's outgoing connections to this server address, or unbind them with `None`.
    /// Without it (`CmdArgs::None`), `Cmd::Egress` only reads the binding and the choices.
    Egress(Option<std::net::Ipv4Addr>),
    /// The UDP port of the core's stream server, for `Cmd::OpenStreamPort`.
    StreamPort(u16),
}

impl std::fmt::Debug for CmdArgs {
    /// Format command arguments without exposing either exchange API credential.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Log(lines) => f.debug_tuple("Log").field(lines).finish(),
            Self::Exchange(exchange) => f.debug_tuple("Exchange").field(exchange).finish(),
            Self::ApiKeys { .. } => f
                .debug_struct("ApiKeys")
                .field("key", &"<hidden>")
                .field("secret", &"<hidden>")
                .finish(),
            Self::Address { host, port } => f
                .debug_struct("Address")
                .field("host", host)
                .field("port", port)
                .finish(),
            Self::LogDay { date, label } => f
                .debug_struct("LogDay")
                .field("date", date)
                .field("label", label)
                .finish(),
            Self::Egress(address) => f.debug_tuple("Egress").field(address).finish(),
            Self::StreamPort(port) => f.debug_tuple("StreamPort").field(port).finish(),
        }
    }
}

/// A provider login held only for this terminal session.
pub(crate) struct SessionLogin {
    pub(crate) target: String,
    pub(crate) first: FirstAccess,
    pub(crate) pin: String,
}

impl std::fmt::Debug for SessionLogin {
    /// Format a session login without exposing its password, private key, or sudo secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionLogin")
            .field("target", &self.target)
            .field("first", &"<hidden>")
            .field("pin", &self.pin)
            .finish()
    }
}

/// A worker channel pinned to one SSH endpoint, core port, and spawn generation.
pub(crate) struct CoreWorker {
    pub target: Target,
    pub port: u16,
    pub generation: u64,
    pub sender: mpsc::Sender<CmdRequest>,
}

impl CoreWorker {
    /// Keep the worker's endpoint identity in step with an accepted MoonProto address change.
    pub(crate) fn address_changed(&mut self, port: u16) {
        self.port = port;
    }
}

/// Backend-owned queues, cached facts, host metadata, logins, and worker channels.
#[derive(Default)]
pub(crate) struct CoreCmdsState {
    pub pending: Vec<(u64, CmdRequest)>,
    pub facts: HashMap<u64, CoreFacts>,
    pub logins: HashMap<String, SessionLogin>,
    pub hosts: Hosts,
    pub workers: HashMap<u64, CoreWorker>,
    pub next_generation: u64,
    /// Moves whenever anything a Log tab's day pull shows may have changed, for any core: its
    /// days, a pull, the command's phase, a login. Panels compare this one number on a backend
    /// notification instead of resolving their core each time.
    pub day_rev: u64,
}

/// Choose the menu form from login presence and the cached location. The command wrapper decides,
/// not the installation marker: MoonBot's own installer and the terminal's put the same package
/// and service on the server.
pub(crate) fn menu_form(has_login: bool, located: Option<&Located>) -> MenuForm {
    if !has_login {
        return MenuForm::NoLogin;
    }
    match located {
        None => MenuForm::Checking,
        Some(located) if located.has_mb => MenuForm::Managed,
        Some(_) => MenuForm::NoWrapper,
    }
}
