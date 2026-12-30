//! A fresh core put on a Linux server by the connect wizard, owned by the backend: the install
//! outlives the wizard's window, and opening the wizard again shows where it stands.
//!
//! One install at a time. It runs in two threads, one after the other: the host-key probe, which
//! sends no credential, and — once the user confirmed that key — the install itself
//! ([`worker::run`] over `moon_remote::core_new`). The second thread logs in, checks the server
//! and then waits for the user's next step (install, the exchange keys, a new login, removal),
//! keeping the provider's login in memory only for as long as the install lives. Both report
//! through a channel the backend drains on a timer.
//!
//! A demo install ([`NewForm::demo`]) starts the core on MoonBot's demo settings: the core logs in
//! to MoonBot's demo account by itself, so the worker goes from the install straight to the
//! connection key and the keys step is skipped. An archive install ([`NewForm::archive`]) does the
//! same on a settings archive the user saved in MoonBot, and a row that already holds the key the
//! core hands back — the core's own, restored at its old address — is reused, not doubled.
//!
//! Once the core hands out its connection key — after the user picked the exchange, since MoonBot
//! keeps MoonProto settings per exchange, or right after a demo install, for the exchange the
//! demo settings selected — the backend adds the core's row to the settings
//! ([`Backend::wizard_add_row`]), and points it at the new key when another exchange is picked
//! later ([`Backend::wizard_set_key`]); once the core is logged in, the wizard waits until this
//! terminal is connected to it — the one check that the core can be reached from outside.

#[cfg(test)]
mod tests;
mod worker;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use moon_core::diagnostics::CORE_MOVE_TARGET;
use moon_core::feed::ConnStatus;
use moon_remote::core_cmds::RunningCore;
use moon_remote::core_move::{CoreVersion, ServerCheck};
use moon_remote::core_new::{CoreState, CoreStatus, Exchange};
use moon_remote::ssh::Target;
use moon_ui::MoonPalette;
use rust_i18n::t;
use zeroize::Zeroizing;

pub(crate) use worker::{NewCommand, NewForm, close_password, keep_ip_line, swap_line};
#[cfg(windows)]
pub(super) use worker::{connect_on_settings_on, download_line, retry_on, set_keys_on};

use crate::Backend;
use crate::design;

/// How often the backend drains the install's channel and looks at the new core's connection.
pub(super) const POLL: Duration = Duration::from_millis(250);
/// Progress lines the install keeps; the oldest go first.
const MAX_LINES: usize = 300;
/// How long a logged-in core may take to be connected to before it reads as unreachable: the
/// terminal's own connect plus the core's initialization.
const CONNECT_WAIT: Duration = Duration::from_secs(90);

/// Where the install stands, as the wizard shows it.
#[derive(Clone, Debug)]
pub(crate) enum NewPhase {
    /// The server's host key is being read; nothing has been sent to it.
    Probing,
    /// The host key is read and waits for the user's confirmation.
    Review(moon_remote::setup::HostKey),
    /// Logging in and checking the server.
    Checking,
    /// The server can run the core; waits for "Install".
    Checked { check: ServerCheck },
    /// Looking for a resumable Windows service.
    #[cfg(windows)]
    CheckingLocal,
    /// The user decides whether to resume the existing service or install a separate core.
    #[cfg(windows)]
    ExistingLocal { port: u16 },
    /// Downloading, installing and starting the core.
    Installing,
    /// The core on this computer is installed and being started.
    Starting,
    /// The core runs and waits for its exchange and keys.
    Keys,
    /// The core is logging in: with the keys the user gave it or, on a demo install, with those
    /// of its demo settings.
    LoggingIn,
    /// The core stopped on something only the user can change, or a step failed while the core
    /// is on the server. `status` is the core's last word, `error` the failed step's.
    Stuck {
        status: Option<CoreStatus>,
        error: Option<String>,
    },
    /// The core is logged in; this terminal is connecting to it.
    Connecting { since: Instant },
    /// This terminal did not get through to the logged-in core in time.
    Unreachable,
    /// Connected: the core works.
    Done,
    /// The install is being taken out.
    Removing,
    /// Taken out again; nothing is left on the server.
    Removed,
    /// The install stopped before anything was put on the server.
    Failed { reason: String },
}

impl NewPhase {
    /// Name the step without formatting its host, fingerprint or server reply.
    fn step(&self) -> &'static str {
        match self {
            Self::Probing => "probe",
            Self::Review { .. } => "review",
            Self::Checking | Self::Checked { .. } => "check",
            #[cfg(windows)]
            Self::CheckingLocal | Self::ExistingLocal { .. } => "check",
            Self::Installing => "install",
            Self::Starting => "start",
            Self::Keys => "keys",
            Self::LoggingIn => "login",
            Self::Stuck { .. } => "retry",
            Self::Connecting { .. } | Self::Unreachable => "connect",
            Self::Removing | Self::Removed => "remove",
            Self::Done | Self::Failed { .. } => "finish",
        }
    }

    /// Whether the worker is busy with a step: no other command is offered meanwhile.
    pub(crate) fn busy(&self) -> bool {
        #[cfg(windows)]
        if matches!(self, Self::CheckingLocal) {
            return true;
        }
        matches!(
            self,
            Self::Probing
                | Self::Checking
                | Self::Installing
                | Self::Starting
                | Self::LoggingIn
                | Self::Removing
        )
    }

    /// Whether a new attempt can replace this job without interrupting an install.
    pub(crate) fn ended(&self) -> bool {
        // The worker is waiting for consent. Dropping its channel leaves the service untouched.
        #[cfg(windows)]
        if matches!(self, Self::ExistingLocal { .. }) {
            return true;
        }
        matches!(
            self,
            Self::Done | Self::Removed | Self::Failed { .. } | Self::Review(_)
        )
    }
}

/// The install the wizard runs.
pub(crate) struct NewJob {
    /// A reopened wizard must show and retry the package of this install.
    pub(crate) version: CoreVersion,
    pub(crate) phase: NewPhase,
    /// The core goes onto this computer (`backend::local_core`): there is no server, no SSH worker
    /// and no command for one.
    pub(crate) local: bool,
    pub(crate) lines: Vec<String>,
    /// The core's latest `--status`, shown while it settles.
    pub(crate) status: Option<CoreStatus>,
    /// The exchanges the core offers, once it runs.
    pub(crate) exchanges: Vec<Exchange>,
    /// The cores that already ran on the server when it was checked.
    pub(crate) running: Vec<RunningCore>,
    /// The server's public address, the one the core is reached at.
    pub(crate) public_ip: String,
    pub(crate) proto_port: u16,
    /// The instance folder, once the core is installed.
    pub(crate) dir: Option<String>,
    /// The core's row in the settings, once it was added.
    pub(crate) uid: Option<u64>,
    /// The install is a demo one: the core runs on MoonBot's demo settings and account, so no
    /// keys are asked for. Cleared once keys of the user's own reached the core
    /// ([`Event::OwnKeys`]): from then on it is an ordinary install.
    pub(crate) demo: bool,
    /// The core starts on a settings archive of the user's ([`NewForm::archive`]): like a demo
    /// install it logs in with the keys its settings carry, so no keys are asked for.
    pub(crate) archive: bool,
    /// The row [`NewJob::uid`] names was there before this install — the core's key matched it —
    /// so taking the install out again leaves it in the settings.
    row_kept: bool,
    /// Why the row could not be added or pointed at the exchange's key. The worker goes on with
    /// the login meanwhile, so this outlives the phases it passes through and decides where the
    /// settled login lands: a core this terminal has no row for cannot be connected to.
    row_error: Option<String>,
    /// The worker's command channel, while it lives.
    commands: Option<mpsc::Sender<NewCommand>>,
    /// The drain of the running thread's channel, held so it is not cancelled.
    _task: Task<()>,
}

impl NewJob {
    /// An install onto this computer, carried out by `task`: the Linux one, which needs no worker
    /// thread.
    #[cfg(not(windows))]
    pub(super) fn local(demo: bool, version: CoreVersion, task: Task<()>) -> Self {
        Self {
            version,
            phase: NewPhase::Installing,
            local: true,
            lines: Vec::new(),
            status: None,
            exchanges: Vec::new(),
            running: Vec::new(),
            public_ip: String::new(),
            proto_port: 0,
            dir: None,
            uid: None,
            demo,
            archive: false,
            row_kept: false,
            row_error: None,
            commands: None,
            _task: task,
        }
    }

    /// Go on at `phase` with the next step of an install onto this computer, carried out by `task`.
    pub(super) fn follow(&mut self, phase: NewPhase, task: Task<()>) {
        self.phase = phase;
        self._task = task;
    }

    /// An install standing at `phase` with no worker behind it, for the capture build's pictures.
    ///
    /// Args:
    ///     phase: Where it stands.
    ///     lines: What it has printed.
    ///     exchanges: What the core offers.
    ///     public_ip: The server's address.
    ///
    /// Returns:
    ///     The job. Its commands go nowhere.
    #[cfg(any(uidoc, test))]
    pub(crate) fn staged(
        phase: NewPhase,
        lines: Vec<String>,
        exchanges: Vec<Exchange>,
        public_ip: String,
    ) -> Self {
        Self {
            version: CoreVersion::default(),
            phase,
            local: false,
            lines,
            status: None,
            exchanges,
            running: Vec::new(),
            public_ip,
            proto_port: 5160,
            dir: Some("mbcore".to_string()),
            uid: Some(1),
            demo: false,
            archive: false,
            row_kept: false,
            row_error: None,
            commands: None,
            _task: Task::ready(()),
        }
    }

    /// `ip:port` the core is reached at.
    pub(crate) fn address(&self) -> String {
        format!("{}:{}", self.public_ip, self.proto_port)
    }

    /// Whether the worker takes commands: it is alive and idle.
    pub(crate) fn takes_commands(&self) -> bool {
        self.commands.is_some() && !self.phase.busy()
    }
}

/// Choose a payload-free category before rendering any worker reply for the window.
pub(super) fn failure_kind(error: &anyhow::Error) -> &'static str {
    if error.is::<super::station::job::CoresChanged>() {
        return "core list changed";
    }
    if error.is::<moon_remote::station::bot::StationMayStillPoll>() {
        return "station may still poll";
    }
    if error.is::<moon_remote::station::bot::BotReturnError>() {
        return "bot return failed";
    }
    if error.is::<moon_remote::hosts::HostEditError>() {
        return "host record rejected";
    }
    if error.is::<moon_remote::station::access::RemovalError>() {
        return "station removal failed";
    }
    if let Some(local) = error.downcast_ref::<moon_core::local_core::Error>() {
        return local_failure(local);
    }
    moon_remote::setup::failure_kind(error)
}

/// A local installer error can contain an entire file path in its detail.
pub(super) fn local_failure(error: &moon_core::local_core::Error) -> &'static str {
    use moon_core::local_core::Error;
    match error {
        Error::Unsupported | Error::Unfit(_) => "unsupported system",
        Error::Declined | Error::NoAdminPrompt | Error::OutOfReach => {
            "administrator access unavailable"
        }
        Error::Download(_) => "download failed",
        Error::BadPackage(_) => "invalid package",
        Error::Unsigned => "signature rejected",
        Error::Setup(_) => "installer failed",
        Error::DiskFull => "no space left",
        Error::Blocked(_) => "blocked by system",
        Error::NoFreePort | Error::PortTaken(_) => "port unavailable",
        Error::ConfigRefused => "configuration refused",
        Error::Exited(_) => "core exited",
        Error::NotListening => "core not listening",
        Error::StillRunning => "core still running",
        Error::BadKey => "invalid core key",
        Error::Local(_) => "local operation failed",
    }
}

/// What the install's threads report.
pub(super) enum Event {
    Probed(moon_remote::setup::HostKey),
    /// A progress line, already in the user's language.
    Line(String),
    /// The server can run the core; these cores run on it already.
    Checked(ServerCheck, Vec<RunningCore>),
    /// The core is installed and initialized; it offers these exchanges.
    Installed {
        dir: String,
        exchanges: Vec<Exchange>,
    },
    /// The picked exchange's connection key: the row is added with it, or follows it.
    Key(Zeroizing<String>),
    /// Keys of the user's own reached the core: it left MoonBot's demo account, if it was on it.
    OwnKeys,
    /// The exchanges the core offers, read again by a retry.
    Exchanges(Vec<Exchange>),
    /// A step began: the worker is busy until its result.
    Busy(NewPhase),
    /// One `--status` while the core settles.
    Status(CoreStatus),
    /// The core settled (or the wait ran out) with this status.
    Settled(CoreStatus),
    /// A step failed while the core is on the server; the worker waits for the next command.
    StepFailed(&'static str, String),
    Removed,
    /// The install ended before anything was left on the server.
    Failed(&'static str, String),
    /// The core installed or explicitly resumed on this computer. The backend knows
    /// it from now on, by its folder and port.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "only the Windows install runs a worker")
    )]
    Local(moon_core::local_core::LocalCore),
}

impl Backend {
    /// Read the host key of the server a new core goes to. Sends no credential. `demo` is the
    /// wizard's demo tick: the job carries it from here on, so a wizard window opened again over
    /// the job reads it back rather than forgetting it.
    pub(crate) fn core_new_probe(&mut self, target: Target, demo: bool, cx: &mut Context<Self>) {
        if self.core_new.as_ref().is_some_and(|job| !job.phase.ended()) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("core-new-probe".into())
            .spawn(move || worker::probe(target, &tx))
            .ok();
        self.core_new_track(NewPhase::Probing, None, rx, String::new(), 0, demo, cx);
    }

    /// Log in with the form the user confirmed in the review and check the server; the worker
    /// then waits for [`NewCommand`]s.
    pub(crate) fn core_new_start(&mut self, form: NewForm, cx: &mut Context<Self>) {
        if !matches!(
            self.core_new.as_ref().map(|job| &job.phase),
            Some(NewPhase::Review(_))
        ) {
            return;
        }
        let (public_ip, proto_port) = (form.public_ip.to_string(), form.proto_port);
        let demo = form.demo;
        let version = form.version;
        let archive = form.archive.is_some();
        let (tx, rx) = mpsc::channel();
        let (commands, answers) = mpsc::channel();
        std::thread::Builder::new()
            .name("core-new".into())
            .spawn(move || worker::run(form, &tx, &answers))
            .ok();
        self.core_new_track(
            NewPhase::Checking,
            Some(commands),
            rx,
            public_ip,
            proto_port,
            demo,
            cx,
        );
        if let Some(job) = self.core_new.as_mut() {
            job.version = version;
            job.archive = archive;
        }
    }

    /// Pass the user's next step to the install.
    pub(crate) fn core_new_command(&mut self, command: NewCommand, cx: &mut Context<Self>) {
        let Some(job) = self.core_new.as_mut() else {
            return;
        };
        if !job.takes_commands() {
            return;
        }
        let busy = match &command {
            #[cfg(windows)]
            NewCommand::LocalChoice { resume } => {
                if !matches!(job.phase, NewPhase::ExistingLocal { .. }) {
                    return;
                }
                if *resume {
                    NewPhase::Starting
                } else {
                    NewPhase::Installing
                }
            }
            NewCommand::Install { .. } => NewPhase::Installing,
            NewCommand::SetKeys { .. } | NewCommand::Retry => NewPhase::LoggingIn,
            NewCommand::Remove => NewPhase::Removing,
        };
        if let Some(commands) = job.commands.as_ref()
            && commands.send(command).is_ok()
        {
            // A new login attempt: the last status describes the previous one, perhaps on
            // another exchange, and must not stand beside this attempt's error.
            if matches!(busy, NewPhase::LoggingIn) {
                job.status = None;
            }
            job.phase = busy;
            cx.notify();
        }
    }

    /// Wait again for this terminal to reach a core that read as unreachable.
    pub(crate) fn core_new_reconnect(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.core_new.as_mut() else {
            return;
        };
        if let (NewPhase::Unreachable, Some(uid)) = (&job.phase, job.uid) {
            job.phase = NewPhase::Connecting {
                since: Instant::now(),
            };
            self.reconnect_request.push(uid);
            cx.notify();
        }
    }

    /// Drop an install that is over, so the wizard starts afresh. The worker, if alive, ends
    /// with its channel and forgets the provider's login.
    pub(crate) fn core_new_forget(&mut self, cx: &mut Context<Self>) {
        if self.core_new.as_ref().is_some_and(|job| !job.phase.busy()) {
            self.core_new = None;
            cx.notify();
        }
    }

    /// Register the install's thread and drain its channel until it ends.
    pub(super) fn core_new_track(
        &mut self,
        phase: NewPhase,
        commands: Option<mpsc::Sender<NewCommand>>,
        rx: mpsc::Receiver<Event>,
        public_ip: String,
        proto_port: u16,
        demo: bool,
        cx: &mut Context<Self>,
    ) {
        // The probe opens a fresh install; the install itself continues the probe's log.
        let lines = match phase {
            NewPhase::Probing => Vec::new(),
            _ => self
                .core_new
                .take()
                .map(|job| job.lines)
                .unwrap_or_default(),
        };
        let task = cx.spawn(async move |this, cx| {
            let mut gone = false;
            loop {
                cx.background_executor().timer(POLL).await;
                let mut events = Vec::new();
                while !gone {
                    match rx.try_recv() {
                        Ok(event) => events.push(event),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => gone = true,
                    }
                }
                let alive = this.update(cx, |b, cx| {
                    let mut changed = !events.is_empty();
                    for event in events {
                        b.core_new_event(event, cx);
                    }
                    changed |= b.core_new_watch_connection();
                    // A thread gone in the middle of a step still ends it here: nothing else would.
                    // The probe thread holds no command channel, so the phase decides, not the
                    // channel.
                    if gone && let Some(job) = b.core_new.as_mut() {
                        changed |= job.commands.take().is_some();
                        if job.phase.busy() {
                            log::warn!(target: CORE_MOVE_TARGET, "core install: its thread ended without a word");
                            job.phase = NewPhase::Failed {
                                reason: t!("connect_wizard.lost").to_string(),
                            };
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                    // The drain lives while its thread does, or the job has something to watch.
                    !gone
                        || b.core_new.as_ref().is_some_and(|job| {
                            job.commands.is_some()
                                || matches!(job.phase, NewPhase::Connecting { .. })
                        })
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.core_new = Some(NewJob {
            version: CoreVersion::default(),
            phase,
            local: false,
            lines,
            status: None,
            exchanges: Vec::new(),
            running: Vec::new(),
            public_ip,
            proto_port,
            dir: None,
            uid: None,
            demo,
            archive: false,
            row_kept: false,
            row_error: None,
            commands,
            _task: task,
        });
        cx.notify();
    }

    /// Apply one event of the install.
    fn core_new_event(&mut self, event: Event, cx: &mut Context<Self>) {
        if matches!(&event, Event::Installed { .. } | Event::Failed(..)) {
            self.refresh_command_hosts(cx);
        }
        let Some(job) = self.core_new.as_mut() else {
            return;
        };
        // Keep installation progress without copying host identities or directories.
        match &event {
            Event::Probed(_) => {
                log::info!(target: CORE_MOVE_TARGET, "core install: host key received")
            }
            // Localized progress can include the login and installation directory.
            Event::Line(_) => {}
            Event::Checked(check, running) => {
                log::info!(target: CORE_MOVE_TARGET, "core install: server checked, running cores={} available_mb={} total_mb={} ufw={}", running.len(), check.mem_available_mb, check.mem_total_mb, check.ufw_active)
            }
            Event::Installed { .. } => {
                log::info!(target: CORE_MOVE_TARGET, "core install: installed")
            }
            Event::Key(_) => {
                log::info!(target: CORE_MOVE_TARGET, "core install: the exchange's connection key arrived")
            }
            Event::Busy(_) | Event::Status(_) | Event::Exchanges(_) | Event::OwnKeys => {}
            Event::Settled(status) => {
                let state = match &status.state {
                    CoreState::Other(_) => "unknown".to_owned(),
                    CoreState::LoginError => "LoginError".into(),
                    CoreState::Ready => "Ready".into(),
                    CoreState::Initializing => "Initializing".into(),
                    CoreState::NeedsKeys => "NeedsKeys".into(),
                    CoreState::RegistrationError => "RegistrationError".into(),
                    CoreState::ActionRequired => "ActionRequired".into(),
                };
                log::info!(target: CORE_MOVE_TARGET, "core install: settled {state} listening={}", status.moonproto_listening);
            }
            Event::StepFailed(kind, _) | Event::Failed(kind, _) => {
                log::warn!(target: CORE_MOVE_TARGET, "core install: step={} failed: {}", job.phase.step(), kind)
            }
            Event::Removed => log::info!(target: CORE_MOVE_TARGET, "core install: removed"),
            Event::Local(core) => log::info!(
                target: CORE_MOVE_TARGET,
                "core install: the core on this computer is at port {}",
                core.port()
            ),
        }
        match event {
            Event::Probed(key) => job.phase = NewPhase::Review(key),
            Event::Line(line) => push_line(&mut job.lines, line),
            Event::Checked(check, running) => {
                job.running = running;
                job.phase = NewPhase::Checked { check };
            }
            Event::Busy(phase) => job.phase = phase,
            Event::Status(status) => job.status = Some(status),
            Event::Installed { dir, exchanges } => {
                job.dir = Some(dir);
                job.exchanges = exchanges;
                // A core on ready settings — the demo's or the user's archive — needs no keys: its
                // worker goes straight on to the connection, so the keys form must not come up
                // between the two.
                job.phase = if job.demo || job.archive {
                    NewPhase::LoggingIn
                } else {
                    NewPhase::Keys
                };
            }
            Event::Exchanges(exchanges) => job.exchanges = exchanges,
            Event::Local(core) => {
                job.proto_port = core.port();
                self.local_cores.keep(core);
            }
            Event::OwnKeys => job.demo = false,
            Event::Key(key) => {
                // A row that holds this key at this address is this core: a core restored from
                // its own settings archive at its old address hands back the key its row had.
                // The same key elsewhere — the archive put on another server or port, perhaps
                // while the original still runs — is another core and gets a row of its own.
                let here = (job.public_ip.clone(), job.proto_port);
                let held = self
                    .config
                    .servers
                    .iter()
                    .find(|s| {
                        s.uid != 0
                            && same_connection_key(s.key.expose(), &key)
                            && crate::backend::core_cmds::core_host_port(s).as_ref() == Some(&here)
                    })
                    .map(|s| s.uid);
                let (local, demo) = (job.local, job.demo);
                let added = match (job.uid, job.dir.clone(), held) {
                    (Some(uid), _, _) => self.wizard_set_key(uid, &key, cx).map(|_| None),
                    (None, _, Some(uid)) => Ok(Some((uid, false))),
                    (None, _, None) if local => {
                        let base = crate::backend::local_core::row_name(demo);
                        self.wizard_add_row(&base, &key, "", cx)
                            .map(|uid| Some((uid, true)))
                    }
                    (None, dir, None) => {
                        let dir = dir.unwrap_or_default();
                        let base = dir.rsplit('/').next().unwrap_or(&dir).to_owned();
                        self.wizard_add_row(&base, &key, "", cx)
                            .map(|uid| Some((uid, true)))
                    }
                };
                let Some(job) = self.core_new.as_mut() else {
                    return;
                };
                match added {
                    Ok(added) => {
                        job.row_error = None;
                        if let Some((uid, new)) = added {
                            job.uid = Some(uid);
                            job.row_kept = !new;
                            let line = if new {
                                t!("connect_wizard.line.row_added")
                            } else {
                                t!("connect_wizard.line.row_kept")
                            };
                            push_line(&mut job.lines, line.to_string());
                        }
                    }
                    Err(e) => {
                        log::warn!(target: CORE_MOVE_TARGET, "core install: the row was not saved: {}", moon_core::config::save_error_for_log(&e));
                        job.row_error = Some(
                            t!("connect_wizard.row_failed", reason = format!("{e:#}")).to_string(),
                        );
                    }
                }
            }
            Event::Settled(status) => {
                let uid = job.uid;
                let ready = status.connectable() && job.row_error.is_none() && uid.is_some();
                job.status = Some(status.clone());
                job.phase = if ready {
                    NewPhase::Connecting {
                        since: Instant::now(),
                    }
                } else {
                    NewPhase::Stuck {
                        status: Some(status),
                        error: job.row_error.clone(),
                    }
                };
                // The session may have backed off while the core was not logged in yet.
                if ready && let Some(uid) = uid {
                    self.reconnect_request.push(uid);
                }
            }
            Event::StepFailed(_, error) => {
                job.phase = NewPhase::Stuck {
                    status: job.status.clone(),
                    error: Some(error),
                }
            }
            Event::Removed => {
                job.commands = None;
                job.phase = NewPhase::Removed;
                if job.local {
                    let port = job.proto_port;
                    self.local_cores.forget_port(port);
                }
                let Some(job) = self.core_new.as_mut() else {
                    return;
                };
                // A row the user had before this install is theirs, not the install's.
                if let Some(uid) = job.uid.take()
                    && !std::mem::take(&mut job.row_kept)
                    && let Err(e) = self.wizard_drop_row(uid, cx)
                {
                    log::warn!(target: CORE_MOVE_TARGET, "core install: the row {uid} was not removed: {}", moon_core::config::save_error_for_log(&e));
                }
            }
            Event::Failed(_, reason) => {
                job.commands = None;
                job.phase = NewPhase::Failed { reason };
            }
        }
    }

    /// Move a connecting install to done once this terminal reached the core, or to unreachable
    /// when it did not in time. Returns whether the phase changed.
    pub(super) fn core_new_watch_connection(&mut self) -> bool {
        let Some(job) = self.core_new.as_mut() else {
            return false;
        };
        let (NewPhase::Connecting { since }, Some(uid)) = (&job.phase, job.uid) else {
            return false;
        };
        if self
            .session
            .store()
            .core(uid)
            .is_some_and(|core| core.status == ConnStatus::Ready)
        {
            push_line(
                &mut job.lines,
                t!("connect_wizard.line.connected").to_string(),
            );
            job.phase = NewPhase::Done;
            // Done: the worker ends with its channel and forgets the provider's login.
            job.commands = None;
            true
        } else if since.elapsed() >= CONNECT_WAIT {
            job.phase = NewPhase::Unreachable;
            true
        } else {
            false
        }
    }

    /// Add a wizard's core row, named `base` (numbered when taken) with connection key `key`, to
    /// the saved settings — and to an open Settings draft, so saving that draft does not drop it.
    /// Returns the row's uid.
    pub(crate) fn wizard_add_row(
        &mut self,
        base: &str,
        key: &str,
        endpoint: &str,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<u64> {
        let color = design::u32_to_rgb(MoonPalette::active(cx).accent);
        let mut candidate = self.config.clone();
        let name = unique_name(base, candidate.servers.iter().map(|s| s.name.as_str()));
        let id = candidate.servers.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let mut row = crate::settings::connections::table::new_server_row(
            id,
            name,
            moon_core::config::servers::default_group(),
            key,
            color,
        );
        row.endpoint_override = endpoint.to_owned();
        candidate.servers.push(row);
        self.finish_pending_persistence();
        candidate.save()?;
        let row = candidate
            .servers
            .last()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("the new row is gone after the save"))?;
        let before = std::mem::replace(&mut self.config, candidate);
        if let Some(preview) = self.preview.as_mut() {
            mirror_wizard_row(preview, &self.config, &row);
        }
        self.servers_changed_outside = self.servers_changed_outside.wrapping_add(1);
        self.sessions_reconcile(&before.servers, cx);
        // The row is saved before its core is reached, and dropped again if it never is: the
        // second-core question waits for the connection (`workspace::second_core`).
        self.second_core_waiting.push(row.uid);
        cx.notify();
        Ok(row.uid)
    }

    /// Point core row `uid` at connection key `key` — the key of the exchange the user picked, in
    /// the wizard again after a failed login or in a core's command window, which MoonBot may keep
    /// apart from the previous exchange's. Saved like [`Backend::wizard_add_row`], into an open
    /// Settings draft too; an unchanged key returns false so the caller can explicitly request a
    /// retry.
    pub(crate) fn wizard_set_key(
        &mut self,
        uid: u64,
        key: &str,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<bool> {
        let key = key.trim();
        let point = |servers: &mut Vec<moon_core::config::ServerConfig>| -> Option<bool> {
            let row = servers.iter_mut().find(|s| s.uid == uid)?;
            if row.key.expose() == key {
                return Some(false);
            }
            row.key = moon_core::config::Secret::new(key);
            // Whatever was to replace the old key is void with it.
            row.replacement_key = None;
            row.transport = moon_core::config::seeded_transport(row.transport, key);
            Some(true)
        };
        let mut candidate = self.config.clone();
        match point(&mut candidate.servers) {
            None => anyhow::bail!("the core is no longer in the settings"),
            Some(false) => return Ok(false),
            Some(true) => {}
        }
        self.finish_pending_persistence();
        candidate.save()?;
        let before = std::mem::replace(&mut self.config, candidate);
        if let Some(preview) = self.preview.as_mut() {
            point(&mut preview.servers);
        }
        self.servers_changed_outside = self.servers_changed_outside.wrapping_add(1);
        self.sessions_reconcile(&before.servers, cx);
        cx.notify();
        Ok(true)
    }

    /// The wizard's language or theme pick: applied at once to every window and saved, as a saved
    /// Settings change would be. Refused while a Settings window holds a draft: the draft and its
    /// editors keep their own copy of both, and two writers of one value disagree.
    pub(crate) fn wizard_set_look(
        &mut self,
        language: Option<moon_core::config::Language>,
        theme: Option<moon_core::config::UiThemeMode>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.preview.is_none(),
            "the Settings window is open: change the language and theme there"
        );
        let mut candidate = self.config.clone();
        if let Some(language) = language {
            candidate.language = language;
        }
        if let Some(theme) = theme {
            candidate.ui_theme_mode = theme;
        }
        if candidate.language == self.config.language
            && candidate.ui_theme_mode == self.config.ui_theme_mode
        {
            return Ok(());
        }
        self.finish_pending_persistence();
        candidate.save()?;
        self.config = candidate;
        rust_i18n::set_locale(self.config.language.code());
        crate::window::titles::rewrite(cx);
        crate::install_moon_theme_for_config(&self.config, cx);
        cx.notify();
        cx.refresh_windows();
        Ok(())
    }

    /// Save only the wizard's missing host; the effective port and station ownership stay intact.
    /// Return whether the saved row changed and reconciliation will replace the session.
    pub(crate) fn wizard_set_address(
        &mut self,
        uid: u64,
        host: &str,
        discovered_port: Option<u16>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<bool> {
        self.finish_pending_persistence();
        let before = self.config.servers.clone();
        if !save_wizard_address(
            &mut self.config,
            &mut self.preview,
            uid,
            host,
            discovered_port,
            moon_core::config::AppConfig::save,
        )? {
            return Ok(false);
        }
        self.servers_changed_outside = self.servers_changed_outside.wrapping_add(1);
        self.sessions_reconcile(&before, cx);
        cx.notify();
        Ok(true)
    }

    /// Take a wizard's core row out of the saved settings and an open draft — the row of a
    /// removed install, or of a core the user gave up connecting to. Retire orphaned group
    /// looks here because this removal does not pass through Settings.
    pub(crate) fn wizard_drop_row(
        &mut self,
        uid: u64,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let mut candidate = self.config.clone();
        candidate.servers.retain(|s| s.uid != uid);
        self.finish_pending_persistence();
        candidate.save()?;
        let before = std::mem::replace(&mut self.config, candidate);
        self.retain_window_looks();
        if let Some(preview) = self.preview.as_mut() {
            preview.servers.retain(|s| s.uid != uid);
            crate::settings::connections::sync_groups_from_servers(
                &preview.servers,
                &mut preview.groups,
            );
        }
        self.servers_changed_outside = self.servers_changed_outside.wrapping_add(1);
        self.sessions_reconcile(&before.servers, cx);
        cx.notify();
        Ok(())
    }
}

/// A by-key host correction must contain an IP address or DNS name without a port.
#[derive(Debug)]
pub(crate) struct InvalidWizardAddress;

impl std::fmt::Display for InvalidWizardAddress {
    /// Describe the accepted input without interpreting persistence failures as validation errors.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("expected an IP address or host name without a port")
    }
}

impl std::error::Error for InvalidWizardAddress {}

/// Commit a host correction before publishing it to either config, preserving the effective port.
/// Return false without saving when the stored address already matches.
fn save_wizard_address(
    saved: &mut moon_core::config::AppConfig,
    draft: &mut Option<moon_core::config::AppConfig>,
    uid: u64,
    host: &str,
    discovered_port: Option<u16>,
    save: impl FnOnce(&mut moon_core::config::AppConfig) -> anyhow::Result<()>,
) -> anyhow::Result<bool> {
    let endpoint = moon_core::config::parse_endpoint_override(host)
        .map_err(|_| InvalidWizardAddress)?
        .filter(|endpoint| endpoint.host.is_some() && endpoint.port.is_none())
        .ok_or(InvalidWizardAddress)?;
    let mut candidate = saved.clone();
    let row = candidate
        .servers
        .iter_mut()
        .find(|row| row.uid == uid)
        .ok_or_else(|| anyhow::anyhow!("the core is no longer in the settings"))?;
    let port = moon_core::config::parse_endpoint_override(&row.endpoint_override)
        .map_err(|_| anyhow::anyhow!("invalid saved core endpoint"))?
        .and_then(|endpoint| endpoint.port);
    let host = endpoint.host.expect("validated host");
    let address = match discovered_port.or(port) {
        Some(port) => moon_core::config::CoreTarget {
            host,
            port,
            localhost_fallback: false,
        }
        .text(),
        None => host.to_string(),
    };
    if row.endpoint_override == address {
        return Ok(false);
    }
    row.endpoint_override = address.clone();
    save(&mut candidate)?;
    *saved = candidate;
    if let Some(draft) = draft
        && let Some(row) = draft.servers.iter_mut().find(|row| row.uid == uid)
    {
        row.endpoint_override = address;
    }
    Ok(true)
}

/// Why a provider login failed, in the user's words when the server refused the password.
///
/// A refused password names the login that was tried and where to find the right one — the raw
/// `the server refused the login` says neither, and a grey `root` hint in an empty Login field is
/// sent as `root`. Every other failure keeps its own diagnostic text: a changed host key must
/// never read as a wrong password. Shared by the new-core wizard, the login-only path and the
/// move, which all log in with the same provider credentials.
pub(crate) fn login_failure_text(
    error: &anyhow::Error,
    first: &moon_remote::setup::FirstAccess,
) -> String {
    if matches!(
        error.downcast_ref::<moon_remote::ssh::OpenError>(),
        Some(moon_remote::ssh::OpenError::Refused { .. })
    ) && let moon_remote::setup::FirstAccess::Password { user, .. } = first
    {
        log::warn!(target: CORE_MOVE_TARGET, "core server: password login refused");
        t!("connect_wizard.server.login_refused", user = user).to_string()
    } else {
        format!("{error:#}")
    }
}

/// A core's `--status` state in the user's words.
pub(crate) fn state_text(state: &CoreState) -> String {
    match state {
        CoreState::Initializing => t!("connect_wizard.state.initializing").to_string(),
        CoreState::Ready => t!("connect_wizard.state.ready").to_string(),
        CoreState::NeedsKeys => t!("connect_wizard.state.needs_keys").to_string(),
        CoreState::LoginError => t!("connect_wizard.state.login_error").to_string(),
        CoreState::RegistrationError => t!("connect_wizard.state.registration_error").to_string(),
        CoreState::ActionRequired => t!("connect_wizard.state.action_required").to_string(),
        CoreState::Other(name) => name.clone(),
    }
}

/// Whether connection keys `a` and `b` are one key. A core writes its packet afresh, with new
/// random stamps, every time it hands the key out, so two texts of one key never match; the key
/// container inside is what stays. Text that is not a packet is compared as text.
pub(crate) fn same_connection_key(a: &str, b: &str) -> bool {
    use moon_core::core_move::key_packet::ConnectionPacket;
    match (ConnectionPacket::parse(a), ConnectionPacket::parse(b)) {
        (Some(a), Some(b)) => a.same_key(&b),
        _ => a.trim() == b.trim(),
    }
}

/// The wizard can save the first core while an unsaved row is already
/// first in Settings. The first-run exit belongs to the wizard's group.
fn mirror_wizard_row(
    preview: &mut moon_core::config::AppConfig,
    saved: &moon_core::config::AppConfig,
    row: &moon_core::config::ServerConfig,
) {
    preview.servers.push(row.clone());
    crate::settings::connections::sync_groups_from_servers(&preview.servers, &mut preview.groups);
    if preview.newcomer_exit_pending && !saved.newcomer_exit_pending {
        preview.newcomer_exit_pending = false;
        let exit = &mut preview.group_mut(&row.group).trade.exit;
        if *exit == moon_core::config::GroupExitSettings::default() {
            *exit = saved.group(&row.group).trade.exit;
        }
    }
}

/// `base`, or `base 2`, `base 3`… — the first that no row in `taken` is named.
fn unique_name<'a>(base: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let free = |name: &str| !taken.clone().any(|t| t == name);
    if free(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| free(name))
        .unwrap_or_else(|| base.to_owned())
}

/// Append `line`, dropping the oldest past [`MAX_LINES`].
fn push_line(lines: &mut Vec<String>, line: String) {
    lines.push(line);
    if lines.len() > MAX_LINES {
        lines.drain(..lines.len() - MAX_LINES);
    }
}
