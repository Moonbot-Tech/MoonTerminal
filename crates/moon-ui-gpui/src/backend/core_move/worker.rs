//! The threads of a move: the host-key probe, and the move itself.

use std::cell::Cell;
use std::net::Ipv4Addr;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use moon_core::config::CoreTarget;
use moon_core::core_move::old_core::StopAnswer;
use moon_remote::core_move::plan::{KeySource, Plan, Request};
use moon_remote::core_move::{self, MoveStep, MoveWarning};
use moon_remote::core_new;
use moon_remote::script::Privilege;
use moon_remote::setup::{self, FirstAccess};
use moon_remote::ssh::{Conn, Target};
use rust_i18n::t;

use super::steps::{StepEvent, StepId, StepNote, StepState};
use super::{Event, FailOutcome, text};
use crate::backend::core_new::{
    close_password, keep_ip_line, login_failure_text, state_text, swap_line,
};

/// How often a move that waits on its old core looks whether it went down.
const WATCH: Duration = Duration::from_secs(30);

/// What the user's form gives a move.
pub(crate) struct MoveForm {
    pub(crate) target: Target,
    /// The host key the user confirmed.
    pub(crate) pin: String,
    /// The provider's login: held in memory for the move's life — the start after a long wait
    /// logs in again — and never stored.
    pub(crate) first: FirstAccess,
    /// The server's public address, the one the new core is reached at.
    pub(crate) public_ip: Ipv4Addr,
    /// The instance folder on the server.
    pub(crate) dir: String,
    /// The new core's MoonProto UDP port.
    pub(crate) proto_port: u16,
    /// Turn the server's password logins off once the new core is installed. Behind a password
    /// login the terminal's own key is authorized and proven first, and the move logs in with it
    /// from then on.
    pub(crate) close_password: bool,
    /// The server address the new core's outgoing connections leave from; `None`: the primary
    /// one. Checked against the server's addresses before anything is installed.
    pub(crate) egress: Option<Ipv4Addr>,
}

/// The user's answer to an old core that refuses to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Continue past the specific warning on screen.
    Confirm,
    /// Ask it to stop again.
    Retry,
    /// Wait until its user stops it, then go on by itself.
    WaitForStop,
    /// Give the move up and take the new core out again.
    Cancel,
}

/// How far a move got on the server — what a failure leaves behind.
enum Stage {
    /// Nothing is on the server yet.
    Nothing,
    /// The new core is installed and was never started; the old one still runs.
    Installed(String),
    /// The old core is down and the new one installed, not started: the new core is all that is
    /// left, so nothing takes it out.
    OldStopped(String),
    /// The new core was started (or its start was tried).
    Started(String),
}

/// Read the server's host key and report it; sends no credential.
pub(super) fn probe(target: Target, tx: &mpsc::Sender<Event>) {
    let event = match setup::probe_host_key(target) {
        Ok(key) => Event::Probed {
            target: key.target,
            fingerprint: key.fingerprint,
        },
        Err(e) => Event::Failed {
            reason: format!("{e:#}"),
            outcome: FailOutcome::Probe,
            step: None,
        },
    };
    let _ = tx.send(event);
}

/// The move's six steps as its thread reports them, with the facts their detail lines need.
struct Progress<'a> {
    tx: &'a mpsc::Sender<Event>,
    start: Instant,
    /// The step a failure is reported at: the step under way, unless [`Progress::fail_at`] named
    /// another one for the failure about to follow.
    current: Cell<StepId>,
    /// The old core's strategy count, once read.
    strategies: Cell<Option<usize>>,
    /// Whether the settings archive carries the report database.
    history: Cell<bool>,
    /// Whether the new core's strategies went unconfirmed.
    strategies_unconfirmed: Cell<bool>,
}

impl<'a> Progress<'a> {
    fn new(tx: &'a mpsc::Sender<Event>) -> Self {
        Self {
            tx,
            start: Instant::now(),
            current: Cell::new(StepId::Settings),
            strategies: Cell::new(None),
            history: Cell::new(false),
            strategies_unconfirmed: Cell::new(false),
        }
    }

    /// Put step `id` into `state` with `note`.
    fn mark(&self, id: StepId, state: StepState, note: StepNote) {
        if state == StepState::Running {
            self.current.set(id);
        }
        let event = StepEvent::Mark { id, state, note };
        let _ = self.tx.send(Event::Step(event, self.start.elapsed()));
    }

    /// Name step `id` as where the failure about to be returned is reported, although `id` was
    /// never marked running. Sends nothing: [`run`] reports the failure at `current`.
    ///
    /// For the provider login: it runs while the settings row is under way, yet a refusal there
    /// is the new server turning the move away, not the old core failing to hand its settings
    /// over (#1319).
    fn fail_at(&self, id: StepId) {
        self.current.set(id);
    }

    /// Report `step` as a log line and note what the step rows need from it.
    ///
    /// The snapshot's count rides the settings row's note, not the log; once the snapshot is in,
    /// the note goes back to the rest of the step (strategies, trade history), so a count that
    /// stopped moving is not left standing over work it no longer describes.
    fn saw(&self, step: &MoveStep) {
        match step {
            MoveStep::SnapshotReceiving { bytes } => self.mark(
                StepId::Settings,
                StepState::Running,
                StepNote::ReceivingSettings { bytes: *bytes },
            ),
            MoveStep::SnapshotTaken { .. } => self.mark(
                StepId::Settings,
                StepState::Running,
                StepNote::TakingSettings,
            ),
            MoveStep::OldStrategies { strategies, .. } => self.strategies.set(Some(*strategies)),
            MoveStep::Composed { report_db, .. } => self.history.set(report_db.is_some()),
            MoveStep::Warning(MoveWarning::StrategiesNotConfirmed, _) => {
                self.strategies_unconfirmed.set(true)
            }
            MoveStep::Removed => self.mark(StepId::Install, StepState::Done, StepNote::Removed),
            _ => {}
        }
        if let Some(line) = text::step(step) {
            let _ = self.tx.send(Event::Line(line));
        }
    }
}

/// Run the move of core `uid`, reached at `old` (or failing with why it cannot be), and report
/// its end.
pub(super) fn run(
    uid: u64,
    mut form: MoveForm,
    old: anyhow::Result<CoreTarget>,
    reports: Option<moon_core::db::ReportTx>,
    initial: Option<super::ReportStamp>,
    tx: &mpsc::Sender<Event>,
    answers: &mpsc::Receiver<Command>,
) {
    let progress = Progress::new(tx);
    let mut say = |step: MoveStep| progress.saw(&step);
    let mut stage = Stage::Nothing;
    let interrupted = Cell::new(false);
    let cancelled = || {
        if cancellation_requested(answers) {
            interrupted.set(true);
        }
        interrupted.get()
    };
    let moved = run_move(
        uid, &mut form, old, reports, initial, tx, answers, &progress, &mut say, &mut stage,
        &cancelled,
    );
    let event = match moved {
        _ if interrupted.get() => Event::Cancelled,
        Ok(event) => event,
        Err(e) => {
            // A refused password names the login that was tried, in the user's language,
            // exactly as the new-core wizard says it; any other failure keeps its own text.
            let reason = login_failure_text(&e, &form.first);
            let step = Some(progress.current.get());
            let outcome = match stage {
                Stage::Nothing => FailOutcome::OldRuns,
                // Never started, the new core is of no use to anyone: it goes again.
                Stage::Installed(dir) => match remove(&form, &dir, &mut say) {
                    Ok(()) => FailOutcome::NewRemoved,
                    Err(e) => {
                        let _ = tx.send(Event::Line(
                            t!("core_move.remove_failed", reason = format!("{e:#}")).to_string(),
                        ));
                        FailOutcome::NewLeft { dir }
                    }
                },
                Stage::OldStopped(dir) => FailOutcome::OldStopped { dir },
                Stage::Started(dir) => FailOutcome::Started { dir },
            };
            Event::Failed {
                reason,
                outcome,
                step,
            }
        }
    };
    let _ = tx.send(event);
}

/// The old core's `host:port` as the move's plan takes it, from where this terminal reaches it.
///
/// Resolves a host name, which may block: call it on the move's thread.
///
/// Errors:
///     A host name that does not resolve.
pub(super) fn old_core_from(target: &CoreTarget) -> anyhow::Result<String> {
    let resolved = target
        .resolve()
        .with_context(|| format!("resolve the old core's address {}", target.text()))?;
    Ok(format!("{}:{}", resolved.client_host, target.port))
}

/// The move proper; `stage` follows what is on the server, for a failure to report. Closing the
/// password logins may swap `form`'s provider login for the terminal's key.
#[allow(clippy::too_many_arguments)] // one call site; a struct would only rename the list
fn run_move(
    uid: u64,
    form: &mut MoveForm,
    old: anyhow::Result<CoreTarget>,
    reports: Option<moon_core::db::ReportTx>,
    initial: Option<super::ReportStamp>,
    tx: &mpsc::Sender<Event>,
    answers: &mpsc::Receiver<Command>,
    progress: &Progress,
    say: &mut dyn FnMut(MoveStep),
    stage: &mut Stage,
    cancelled: &dyn Fn() -> bool,
) -> anyhow::Result<Event> {
    let send = |event: Event| {
        let _ = tx.send(event);
    };
    progress.mark(
        StepId::Settings,
        StepState::Running,
        StepNote::TakingSettings,
    );
    // Before the login: a core with no known address has nothing to move from.
    let from = old_core_from(&old?)?;
    let (conn, privilege) = setup::provider_login(&form.target, &form.first, &form.pin)
        .inspect_err(|_| progress.fail_at(StepId::Server))?;
    send(Event::Line(
        t!("core_move.logged_in", user = conn.user()).to_string(),
    ));
    let request = Request {
        key: KeySource::Core(uid.to_string()),
        zip: None,
        exchange: None,
        from: Some(from.clone()),
        report_db: true,
        strategy_sync: true,
        strategies_off: false,
        public_ip: form.public_ip,
        proto_port: form.proto_port,
    };
    let mut plan = Plan::build(&request, say, cancelled)?;
    anyhow::ensure!(!cancelled(), "move cancelled");
    anyhow::ensure!(
        plan.has_old_core(),
        "the old core's address is not known, so the move cannot stop it"
    );
    progress.mark(
        StepId::Settings,
        StepState::Done,
        StepNote::SettingsTaken {
            strategies: progress.strategies.get(),
            history: progress.history.get(),
        },
    );
    progress.mark(StepId::Server, StepState::Running, StepNote::CheckingServer);
    let check = core_move::check(&conn, &privilege, form.proto_port, say)?;
    // The primary address is no binding: the core leaves from it anyway, and a binding would only
    // add rules (and drop its IPv6) for nothing — the other pickers do not offer it either.
    let egress = form
        .egress
        .filter(|address| Some(*address) != check.egress.primary);
    // Refused here, in the user's language, before the install would refuse it in the script's.
    if let Some(address) = egress {
        if !check.egress.supported() {
            progress.fail_at(StepId::Server);
            anyhow::bail!(
                "{}",
                t!(
                    "core_move.egress_old_systemd",
                    found = check.egress.systemd,
                    min = moon_remote::egress::MIN_SYSTEMD
                )
            );
        }
        if !check.egress.addresses.contains(&address) {
            progress.fail_at(StepId::Server);
            anyhow::bail!(
                "{}",
                t!("core_move.egress_missing", address = address.to_string())
            );
        }
    }
    progress.mark(
        StepId::Server,
        StepState::Done,
        StepNote::ServerFits {
            port: form.proto_port,
        },
    );
    progress.mark(StepId::Install, StepState::Running, StepNote::Installing);
    anyhow::ensure!(!cancelled(), "move cancelled");
    let installed = core_move::install(
        &conn,
        &privilege,
        &core_move::Install {
            dir: &form.dir,
            proto_port: form.proto_port,
            package_url: core_move::RELEASE_PACKAGE,
            archive: &plan.archive.bytes,
            key_packet: &plan.packet_text,
            ini_flag_added: plan.archive.ini_flag_added,
            egress,
        },
        say,
    )?;
    if let Some(line) = swap_line(&installed.swap) {
        send(Event::Line(line));
    }
    if let Some(line) = keep_ip_line(&installed.keep_ip) {
        send(Event::Line(line));
    }
    let dir = installed.dir;
    *stage = Stage::Installed(dir.clone());
    progress.mark(
        StepId::Install,
        StepState::Done,
        StepNote::Installed { dir: dir.clone() },
    );
    // After the install, so a server the core never got onto is left exactly as it was found;
    // before the old core's stop, which may wait for hours with no session to do it through.
    // The start after it, and a failure's removal, log in again: with the terminal's key once
    // the provider's password stopped working.
    anyhow::ensure!(!cancelled(), "move cancelled");
    if form.close_password {
        let done = close_password(&conn, &privilege, &form.target, &form.first, &form.pin);
        send(Event::Line(done.line));
        if let Some(relogin) = done.relogin {
            form.first = relogin;
        }
    }
    // The stop may wait for hours: no session is held open over it.
    drop(conn);
    let report_stamp = |before| {
        let (reply, rx) = mpsc::channel();
        send(Event::ReportStamp { reply, before });
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
    };
    let mut before;
    let mut waiting = false;
    loop {
        progress.mark(StepId::StopOld, StepState::Running, StepNote::Stopping);
        anyhow::ensure!(!cancelled(), "move cancelled");
        plan.refresh_strategies(say);
        before = report_stamp(true);
        let answer = plan.stop_old(say, cancelled);
        anyhow::ensure!(!cancelled(), "move cancelled");
        let open_deals = match answer {
            Ok(StopAnswer::Stopped) => break,
            Ok(StopAnswer::Refused { open_deals }) => open_deals,
            answer => {
                let reason = match &answer {
                    Ok(_) => t!("core_move.stop_unknown", old = &from, dir = &dir).to_string(),
                    Err(error) => format!("{error:#}"),
                };
                match review_step(tx, answers, reason, answer.is_ok()) {
                    Command::Retry => continue,
                    Command::Confirm if plan.old_is_silent()? => break,
                    Command::Confirm => continue,
                    _ => return Ok(Event::Cancelled),
                }
            }
        };
        progress.mark(
            StepId::StopOld,
            StepState::Hold,
            StepNote::Refused { open_deals },
        );
        if !waiting {
            send(Event::Refused { open_deals });
            match answers.recv() {
                Ok(Command::WaitForStop) => waiting = true,
                Ok(Command::Retry) => {}
                _ => return Ok(Event::Cancelled),
            }
        }
        if waiting {
            send(Event::Waiting);
            if next_stop_attempt(answers, WATCH) != Command::Retry {
                return Ok(Event::Cancelled);
            }
        }
        send(Event::Resumed);
    }
    *stage = Stage::OldStopped(dir.clone());
    progress.mark(StepId::StopOld, StepState::Done, StepNote::OldStopped);
    progress.mark(StepId::StartNew, StepState::Running, StepNote::Starting);
    let (conn, privilege) = setup::provider_login(&form.target, &form.first, &form.pin)?;
    let receiving = initial.is_some_and(|stamp| stamp.ended_at_stop(before, report_stamp(false)));
    loop {
        let report = if reports
            .as_ref()
            .is_some_and(|tx| !tx.flush(Duration::from_secs(30)))
        {
            Err(anyhow::anyhow!("{}", t!("core_move.report_pending")))
        } else {
            anyhow::ensure!(!cancelled(), "move cancelled");
            plan.copy_report(&conn, &privilege, &dir, say)
        };
        if report.as_ref().is_ok_and(Option::is_some) {
            progress.mark(
                StepId::Settings,
                StepState::Done,
                StepNote::SettingsTaken {
                    strategies: progress.strategies.get(),
                    history: true,
                },
            );
        }
        let (reason, confirm) = match report {
            Ok(Some(db))
                if receiving
                    && reports.is_some()
                    && db.open_rows == 0
                    && db.epoch.is_some()
                    && !plan.report_conflicts(&db) =>
            {
                break;
            }
            Ok(_) => (t!("core_move.report_unsure").to_string(), true),
            Err(error) => (format!("{error:#}"), false),
        };
        match review_step(tx, answers, reason, confirm) {
            Command::Retry => continue,
            Command::Confirm => break,
            _ => return Ok(Event::Cancelled),
        }
    }
    anyhow::ensure!(!cancelled(), "move cancelled");
    *stage = Stage::Started(dir.clone());
    core_move::start(&conn, &privilege, &dir, say)?;
    anyhow::ensure!(!cancelled(), "move cancelled");
    let logged_in = settle(&conn, &privilege, &dir, &send);
    anyhow::ensure!(!cancelled(), "move cancelled");
    plan.carry_strategies(say)?;
    anyhow::ensure!(!cancelled(), "move cancelled");
    core_move::finish(&conn, &privilege, &dir, say)?;
    progress.mark(
        StepId::StartNew,
        StepState::Done,
        StepNote::Started {
            logged_in,
            strategies: !progress.strategies_unconfirmed.get(),
        },
    );
    // The backend points this terminal and the station at the new core and ticks this step.
    progress.mark(StepId::Switch, StepState::Running, StepNote::Switching);
    Ok(Event::Started {
        address: format!("{}:{}", form.public_ip, form.proto_port),
    })
}

/// The owner may close a wizard while the backend remains. Only an
/// explicit cancellation or loss of the backend itself stops the worker.
fn cancellation_requested(answers: &mpsc::Receiver<Command>) -> bool {
    loop {
        match answers.try_recv() {
            Ok(Command::Cancel) | Err(mpsc::TryRecvError::Disconnected) => return true,
            Err(mpsc::TryRecvError::Empty) => return false,
            Ok(_) => {}
        }
    }
}

/// Both the background timer and the button repeat the actual request.
fn next_stop_attempt(answers: &mpsc::Receiver<Command>, delay: Duration) -> Command {
    match answers.recv_timeout(delay) {
        Ok(command) => command,
        Err(RecvTimeoutError::Timeout) => Command::Retry,
        Err(RecvTimeoutError::Disconnected) => Command::Cancel,
    }
}

/// Leave the prepared installation in place while its owner checks a step.
fn review_step(
    tx: &mpsc::Sender<Event>,
    answers: &mpsc::Receiver<Command>,
    reason: String,
    confirm: bool,
) -> Command {
    if tx.send(Event::Check { reason, confirm }).is_err() {
        return Command::Cancel;
    }
    let answer = answers.recv().unwrap_or(Command::Cancel);
    if answer != Command::Cancel {
        let _ = tx.send(Event::Resumed);
    }
    answer
}

/// Wait until the new core is logged in and listens (`mb --status`) before its strategies are
/// carried and this terminal switches to it: a core still logging in skips MoonProto commands.
/// Only reported: the old core is down, so the move goes on whatever the new one says.
///
/// Returns whether the new core logged in and listens.
fn settle(conn: &Conn, privilege: &Privilege, dir: &str, send: &dyn Fn(Event)) -> bool {
    // Every change of state is a line: the wait may take minutes, and the move shows nothing else.
    let mut last = None;
    let mut seen = |status: &core_new::CoreStatus| {
        if last.as_ref() != Some(&status.state) {
            last = Some(status.state.clone());
            send(Event::Line(
                t!("core_move.settling", state = state_text(&status.state)).to_string(),
            ));
        }
    };
    let (line, logged_in) =
        match core_new::wait_settled(conn, privilege, dir, core_new::SETTLE_TIMEOUT, &mut seen) {
            Ok(status) if status.connectable() => (t!("core_move.settled").to_string(), true),
            Ok(status) => (
                t!(
                    "core_move.not_settled",
                    state = state_text(&status.state),
                    detail = &status.login_error
                )
                .to_string(),
                false,
            ),
            Err(e) => (
                t!("core_move.status_unread", reason = format!("{e:#}")).to_string(),
                false,
            ),
        };
    send(Event::Line(line));
    logged_in
}

/// Take the new core out of the server again, over a fresh login.
fn remove(form: &MoveForm, dir: &str, say: &mut dyn FnMut(MoveStep)) -> anyhow::Result<()> {
    let (conn, privilege) = setup::provider_login(&form.target, &form.first, &form.pin)?;
    core_move::remove(&conn, &privilege, dir, say)
}

#[cfg(test)]
mod tests;
