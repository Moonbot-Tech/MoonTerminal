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
    /// Bind the source installation before the terminal's saved address changes.
    pub(crate) local: Option<moon_core::local_core::LocalCore>,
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
    /// Stop further work without discarding either copy.
    Cancel,
}

/// The last action sent to either server. A lost reply does not undo it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Nothing,
    Installing,
    Stopping,
    OldStopped,
    Starting,
    Running,
}

impl Stage {
    fn cancellation(self, old: &str, new: &str, dir: &str) -> String {
        let status = t!(match self {
            Self::Nothing | Self::Installing => "core_move.cancel_before_stop",
            Self::Stopping => "core_move.cancel_stopping",
            Self::OldStopped => "core_move.cancel_stopped",
            Self::Starting => "core_move.cancel_starting",
            Self::Running => "core_move.cancel_running",
        });
        format!(
            "{}\n{}",
            t!("core_move.locations", old = old, new = new, dir = dir),
            status
        )
    }
}

/// Read the server's host key and report it; sends no credential.
pub(super) fn probe(target: Target, tx: &mpsc::Sender<Event>) {
    let event = match setup::probe_host_key(target) {
        Ok(key) => Event::Probed(key),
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
            let event = if matches!(
                step,
                MoveStep::AutoStartOff | MoveStep::Warning(MoveWarning::CheckStartup, _)
            ) {
                Event::AutoStart(line)
            } else {
                Event::Line(line)
            };
            let _ = self.tx.send(event);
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
    let source = old.as_ref().map(CoreTarget::text).unwrap_or_default();
    let destination = format!("{}:{}", form.public_ip, form.proto_port);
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
        _ if cancelled() => Event::Cancelled(stage.cancellation(&source, &destination, &form.dir)),
        Ok(true) => Event::Started {
            interrupted: stage.cancellation(&source, &destination, &form.dir),
            address: destination,
        },
        Ok(false) => Event::Cancelled(stage.cancellation(&source, &destination, &form.dir)),
        Err(e) => Event::Failed {
            reason: login_failure_text(&e, &form.first),
            step: Some(progress.current.get()),
            outcome: match stage {
                Stage::Nothing => FailOutcome::OldRuns,
                Stage::Installing | Stage::Stopping => FailOutcome::NewLeft { dir: form.dir },
                Stage::OldStopped => FailOutcome::OldStopped { dir: form.dir },
                Stage::Starting | Stage::Running => FailOutcome::Started { dir: form.dir },
            },
        },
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
) -> anyhow::Result<bool> {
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
    *stage = Stage::Installing;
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
            report_pending: plan.report_uid.is_some(),
            egress,
        },
        say,
        cancelled,
    )?;
    if let Some(line) = swap_line(&installed.swap) {
        send(Event::Line(line));
    }
    if let Some(line) = keep_ip_line(&installed.keep_ip) {
        send(Event::Line(line));
    }
    let dir = installed.dir;
    form.dir = dir.clone();
    progress.mark(
        StepId::Install,
        StepState::Done,
        StepNote::Installed { dir: dir.clone() },
    );
    // After the install, so a server the core never got onto is left exactly as it was found;
    // before the old core's stop, which may wait for hours with no session to do it through.
    // The start after it logs in again with the terminal's key once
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
        before = None;
        *stage = Stage::Stopping;
        let answer = plan.stop_old(
            say,
            cancelled,
            &mut || before = report_stamp(true),
            form.local.is_some(),
        );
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
                    _ => return Ok(false),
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
                _ => return Ok(false),
            }
        }
        if waiting {
            send(Event::Waiting);
            if next_stop_attempt(answers, WATCH) != Command::Retry {
                return Ok(false);
            }
        }
        send(Event::Resumed);
    }
    *stage = Stage::OldStopped;
    progress.mark(StepId::StopOld, StepState::Done, StepNote::OldStopped);
    progress.mark(StepId::StartNew, StepState::Running, StepNote::Starting);
    let receiving = initial.is_some_and(|stamp| stamp.ended_at_stop(before, report_stamp(false)));
    let address = format!("{}:{}", form.public_ip, form.proto_port);
    let locations = t!(
        "core_move.locations",
        old = &from,
        new = &address,
        dir = &dir
    )
    .to_string();
    let check =
        |reason: &str, confirm| review_step(tx, answers, format!("{locations}\n{reason}"), confirm);
    let mut retry = false;
    let mut local_retired = false;
    loop {
        // Reconnect to the prepared installation. Never ask the stopped source for another archive.
        let attempt = (|| -> anyhow::Result<Option<Command>> {
            anyhow::ensure!(!cancelled(), "move cancelled");
            if let Some(local) = &form.local
                && !local_retired
            {
                local.keep_down().map_err(|error| {
                    anyhow::anyhow!(
                        "{}",
                        t!(
                            "local_core.left.autostart",
                            folder = local.dir().display(),
                            reason = error
                        )
                    )
                })?;
                local_retired = true;
                say(MoveStep::AutoStartOff);
                anyhow::ensure!(!cancelled(), "move cancelled");
            }
            // A start may have succeeded before the reply was lost. The owner
            // may have edited the destination while checking the two services.
            if matches!(*stage, Stage::Running | Stage::Starting) && plan.strategies.is_some() {
                match check(&t!("core_move.replace_strategies"), true) {
                    Command::Confirm => {}
                    action => return Ok(Some(action)),
                }
            }
            anyhow::ensure!(!cancelled(), "move cancelled");
            let (conn, privilege) = setup::provider_login(&form.target, &form.first, &form.pin)?;
            let dest = core_move::destination(&conn, &privilege, &dir, Some(form.proto_port))?;
            let next = next_action(*stage, dest)?;
            if next == Next::Copy {
                if let Some(sink) = &reports {
                    anyhow::ensure!(
                        sink.flush(Duration::from_secs(30)),
                        "{}",
                        t!("core_move.report_pending")
                    );
                }
                anyhow::ensure!(!cancelled(), "move cancelled");
                let report = plan.copy_report(&conn, &privilege, &dir, say, cancelled)?;
                if report.is_some() {
                    progress.mark(
                        StepId::Settings,
                        StepState::Done,
                        StepNote::SettingsTaken {
                            strategies: progress.strategies.get(),
                            history: true,
                        },
                    );
                }
                let current = receiving
                    && reports.is_some()
                    && report.as_ref().is_some_and(|db| {
                        db.open_rows == 0 && db.epoch.is_some() && !plan.report_conflicts(db)
                    });
                if !current {
                    match check(&t!("core_move.report_unsure"), true) {
                        Command::Confirm => retry = true,
                        action => return Ok(Some(action)),
                    }
                }
            }
            anyhow::ensure!(!cancelled(), "move cancelled");
            // A delayed owner response or failed start invalidates an earlier
            // observation of silence. Recheck before another action.
            if let Some(local) = &form.local {
                anyhow::ensure!(
                    local.state()? == moon_core::local_core::State::Stopped,
                    "{}",
                    t!("core_move.recheck_source")
                );
            } else if !plan.source_still_stopped()? && retry {
                match check(&t!("core_move.recheck_source"), true) {
                    Command::Confirm => {
                        anyhow::ensure!(plan.old_is_silent()?, "{}", t!("core_move.recheck_source"))
                    }
                    action => return Ok(Some(action)),
                }
            }
            anyhow::ensure!(!cancelled(), "move cancelled");
            if next != Next::Continue {
                *stage = Stage::Starting;
                core_move::start(&conn, &privilege, &dir, say)?;
            }
            *stage = Stage::Running;
            anyhow::ensure!(!cancelled(), "move cancelled");
            let logged_in = settle(&conn, &privilege, &dir, &send);
            anyhow::ensure!(!cancelled(), "move cancelled");
            progress.strategies_unconfirmed.set(false);
            plan.carry_strategies(say)?;
            if progress.strategies_unconfirmed.get() {
                match check(&t!("core_move.check_strategies"), true) {
                    Command::Confirm => {}
                    action => return Ok(Some(action)),
                }
            }
            anyhow::ensure!(!cancelled(), "move cancelled");
            if let Err(error) = core_move::finish(&conn, &privilege, &dir, say) {
                send(Event::CleanupWarning(
                    t!(
                        "core_move.cleanup",
                        dir = &dir,
                        reason = format!("{error:#}")
                    )
                    .to_string(),
                ));
            }
            anyhow::ensure!(!cancelled(), "move cancelled");
            progress.mark(
                StepId::StartNew,
                StepState::Done,
                StepNote::Started {
                    logged_in,
                    strategies: !progress.strategies_unconfirmed.get(),
                },
            );
            Ok(None)
        })();
        let decision = match attempt {
            Ok(None) => break,
            Ok(Some(action)) => action,
            Err(_) if cancelled() => return Ok(false),
            Err(error) => check(
                &format!(
                    "{}\n{}",
                    t!("core_move.recheck_source"),
                    login_failure_text(&error, &form.first)
                ),
                false,
            ),
        };
        if decision != Command::Retry {
            return Ok(false);
        }
        retry = true;
    }
    progress.mark(StepId::Switch, StepState::Running, StepNote::Switching);
    Ok(true)
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Copy,
    Start,
    Continue,
}

/// A lost start reply does not mean the service needs starting again.
fn next_action(stage: Stage, destination: core_move::Destination) -> anyhow::Result<Next> {
    use core_move::Destination;
    match (stage, destination) {
        (Stage::OldStopped, Destination::Fresh | Destination::ReportPending) => Ok(Next::Copy),
        (Stage::Starting | Stage::Running, Destination::Running) => Ok(Next::Continue),
        (
            Stage::Starting,
            Destination::Fresh | Destination::ReportPending | Destination::Stopped,
        )
        | (Stage::Running, Destination::Stopped) => Ok(Next::Start),
        _ => anyhow::bail!("the destination changed outside this move"),
    }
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

#[cfg(test)]
mod tests;
