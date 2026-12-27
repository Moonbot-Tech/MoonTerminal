//! Crash-resilient replacement of a confirmed-damaged reports replica.
//!
//! Recovery is copy-first: the main SQLite file and its WAL/SHM sidecars are copied into a
//! staging directory, SHA-256 verified, described by versioned metadata, and published with one
//! directory rename. Only that published snapshot authorizes atomically retiring the live sources
//! into its `originals/` subdirectory. No damaged source is deleted. A completion marker lets the
//! next process distinguish a finished recovery from a crash during finalization.
//!
//! A full check that could not run is never a pass, so it moves nothing by itself. It parks the
//! writer instead, and the user may set the unchecked set aside through the same snapshot path
//! ([`start_fresh_replica`]); a set-aside that fails puts back whatever it moved.
//!
//! A dedicated SQLite transaction provides the process-lifetime interprocess lease. Every current
//! MoonTerminal writer must own the private [`ReportWritePermit`], so a second current process
//! cannot inspect, replace, or write the same portable replica concurrently.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::integrity::{self, Integrity};
use crate::config::paths;
use crate::util::{now_unix_ms_i64, utc_stamp_compact};

/// Metadata schema written into every published recovery snapshot.
const METADATA_SCHEMA: u32 = 1;

/// Minimum interval between automatic replacements of independently damaged replicas.
const RECOVERY_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1_000;

/// Prefix identifying published report-recovery snapshots.
const SNAPSHOT_PREFIX: &str = "reports-";

/// Prefix identifying unpublished staging directories.
const STAGING_PREFIX: &str = ".incoming-reports-";

/// Sequence making staging directories unique inside one process.
static STAGING_SEQ: AtomicU32 = AtomicU32::new(0);

/// Process-lifetime lease connection. The open exclusive transaction releases on process exit.
static LEASE: OnceLock<Mutex<Connection>> = OnceLock::new();

/// Write and maintenance access becomes live only after the full recovery preflight succeeds.
static ACCESS_ENABLED: AtomicBool = AtomicBool::new(false);

/// Read access opens after the cheap gate, before the full check completes.
static READ_ACCESS_ENABLED: AtomicBool = AtomicBool::new(false);

/// Process-lifetime recovery notice consumed by Report and Analytics.
static NOTICE: OnceLock<RecoveryNotice> = OnceLock::new();

/// How long the background full check may run before Report and Analytics say that it is running.
///
/// A replica of a few hundred megabytes is checked in seconds and needs no notice. Past this
/// point the user has been reading a history that records nothing new for long enough to wonder
/// why, and the answer is not an error: the check of a large file takes minutes.
const SLOW_CHECK_NOTICE_AFTER: Duration = Duration::from_secs(120);

/// Pauses before repeating a full check that could not run at all.
///
/// Such a failure is a file held or briefly unreadable far more often than a lasting fault —
/// antivirus and sync software take large files right after a start — and accepting the first
/// one costs the whole session's recording. Bounded, because a scan that fails late repeats its
/// entire read every time.
const CHECK_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];

/// Whether the background full check has started and has not published its verdict yet.
static CHECK_PENDING: AtomicBool = AtomicBool::new(false);

/// When the background full check started; read only while [`CHECK_PENDING`] is set.
static CHECK_STARTED: OnceLock<Instant> = OnceLock::new();

/// A failure after the write gate opened supersedes any successful startup notice.
static WRITER_STOPPED: OnceLock<RecoveryNotice> = OnceLock::new();

/// A notice that is not latched: it stands only while the full check is still running.
static CHECK_RUNNING_NOTICE: RecoveryNotice = RecoveryNotice::CheckRunning;

/// Where the user's way out of a check that could not run stands ([`start_fresh_replica`]).
static FRESH: Mutex<FreshReplica> = Mutex::new(FreshReplica::Unavailable);

/// Opens for the parked writer once a fresh replica is in place; never resolves closed.
static FRESH_GATE: StartupGate = StartupGate {
    allowed: Mutex::new(None),
    ready: Condvar::new(),
};

/// The outcome the set-aside latched: a started fresh replica, or a set left half moved.
static FRESH_NOTICE: OnceLock<RecoveryNotice> = OnceLock::new();

/// Shown while the user's set-aside runs; derived from [`FRESH`], like the running check's.
static FRESH_RUNNING_NOTICE: RecoveryNotice = RecoveryNotice::FreshReplicaRunning;

/// Shown after a set-aside that left every file where it was; the next attempt replaces it.
static FRESH_FAILED_NOTICE: RecoveryNotice = RecoveryNotice::FreshReplicaFailed;

/// The incomplete-check notice again, once the parked writer has made the action available.
///
/// Equal in value to [`NOTICE`] but a different address. The UI learns about notices by
/// identity (`startup.rs::recovery_notice_changed`), and the writer parks a moment after the
/// notice is published: without a new address, a surface that rendered in between would show no
/// button until some unrelated repaint.
static OFFERED_NOTICE: OnceLock<RecoveryNotice> = OnceLock::new();

/// Whether a writer holds the permit and has not yet decided between recording and parking.
///
/// True from the moment the writer starts waiting for the verdict until it either opens the
/// replica or has offered (or declined to offer) the fresh-replica action, so a surface can
/// wait out that moment instead of polling for the rest of the session.
static OFFER_PENDING: AtomicBool = AtomicBool::new(false);

/// Snapshot cause recorded for a set-aside the user asked for. It is not a damage verdict.
const FRESH_REPLICA_CAUSE: &str = "The full integrity check could not run, and the user set the \
                                   replica aside to start a fresh one. No damage was found.";

/// How often a surface showing the running set-aside asks whether it has finished.
///
/// The copy of a replica of several gigabytes takes minutes, and every answer repaints the
/// window that asked, so this is slower than the integrity poll's first interval.
const FRESH_POLL_HINT: Duration = Duration::from_secs(2);

/// Lifecycle of the user's fresh-replica action, one per process.
///
/// Only the writer, parked after a check that could not run, moves it out of `Unavailable`: the
/// action is offered exactly when a writer is waiting to open what it creates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FreshReplica {
    /// No writer is waiting: the check passed, is still running, or recovery stopped otherwise.
    Unavailable,
    /// A writer is parked and the current files are untouched; the user may start.
    Offered,
    /// The set-aside runs on its own thread; a second start is refused.
    Running,
    /// The last attempt left every file in place; the user may try again.
    Failed,
    /// The files were set aside and the writer was released. Terminal.
    Started,
    /// The files could be neither set aside nor put back; the next start finishes the move.
    /// Terminal.
    Stuck,
}

/// Private capability required to start the reports writer.
///
/// Only [`prepare`] can construct this value. Its wait gate keeps every database write behind
/// the background full-integrity verdict without delaying the first window.
pub struct ReportWritePermit {
    /// Shared startup verdict signaled exactly once by recovery.
    gate: Arc<StartupGate>,
    /// Shared read-only connection dropped before recovery and held through writer initialization.
    anchor: Arc<Mutex<Option<Connection>>>,
}

/// Writer authorization published by the synchronous cheap gate or background full check.
struct StartupGate {
    /// `None` while the full check runs; `Some` is whether the writer may open the replica.
    allowed: Mutex<Option<bool>>,
    /// Wakes the writer when `allowed` becomes final.
    ready: Condvar,
}

/// Process-wide write verdict awaited by maintenance and Report preference persistence.
static WRITE_ACCESS: StartupGate = StartupGate {
    allowed: Mutex::new(None),
    ready: Condvar::new(),
};

impl StartupGate {
    /// Create a permit gate that the background full check must resolve.
    fn pending() -> Arc<Self> {
        Arc::new(Self {
            allowed: Mutex::new(None),
            ready: Condvar::new(),
        })
    }

    /// Create an already-resolved gate after synchronous recovery.
    fn resolved(allowed: bool) -> Arc<Self> {
        let gate = Self::pending();
        gate.finish(allowed);
        gate
    }

    /// Publish the final writer authorization and wake its thread.
    fn finish(&self, allowed: bool) {
        let mut slot = self.allowed.lock().unwrap_or_else(|p| p.into_inner());
        *slot = Some(allowed);
        self.ready.notify_all();
    }

    /// Wait without holding the UI thread, then return whether writes may begin.
    fn wait(&self) -> bool {
        let mut allowed = self.allowed.lock().unwrap_or_else(|p| p.into_inner());
        while allowed.is_none() {
            allowed = self.ready.wait(allowed).unwrap_or_else(|p| p.into_inner());
        }
        allowed.unwrap_or(false)
    }
}

impl ReportWritePermit {
    /// Wait for the full verdict and hand the writer its WAL anchor and authorization.
    ///
    /// A closed verdict leaves the writer's decision pending until [`wait_for_fresh_replica`]
    /// has made it.
    pub(crate) fn wait(self) -> (bool, Arc<Mutex<Option<Connection>>>) {
        OFFER_PENDING.store(true, Ordering::Release);
        let allowed = self.gate.wait();
        if allowed {
            OFFER_PENDING.store(false, Ordering::Release);
        }
        (allowed, self.anchor)
    }
}

/// User-facing startup recovery state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecoveryNotice {
    /// Recording stopped after startup. Retain the path if this replica replaced another.
    RecordingStopped { snapshot_dir: Option<PathBuf> },
    /// The full check is still running; history is readable and recording starts when it passes.
    ///
    /// Unlike every other notice this one goes away by itself, so [`status`] derives it from the
    /// running check instead of storing it.
    CheckRunning,
    /// The full check could not run; existing history remains readable but recording is off.
    CheckIncomplete {
        /// Technical reason recorded for diagnostics.
        detail: String,
    },
    /// The process lease could not be acquired; recovery never started.
    LeaseUnavailable {
        /// Technical reason recorded for diagnostics.
        detail: String,
    },
    /// A damaged file set was preserved and replaced with a fresh replica.
    Recovered {
        /// Published directory containing the old main/WAL/SHM files and metadata.
        snapshot_dir: PathBuf,
    },
    /// Recovery deliberately left the current replica untouched.
    Blocked {
        /// Technical reason recorded for diagnostics.
        detail: String,
        /// Most relevant earlier snapshot, when one was found.
        snapshot_dir: Option<PathBuf>,
    },
    /// Recovery could not establish its safety guarantees.
    Failed {
        /// Technical reason recorded for diagnostics.
        detail: String,
    },
    /// The user is setting the replica aside after a check that could not run; reads are
    /// closed until it finishes. Not latched: [`status`] derives it from the running action.
    FreshReplicaRunning,
    /// The user's set-aside failed and left every file where it was; recording is still off and
    /// the action is offered again. Not latched: the next attempt replaces it.
    FreshReplicaFailed,
    /// The user set the unchecked replica aside and a fresh one records again.
    FreshReplicaStarted {
        /// Published directory containing the previous main/WAL/SHM files and metadata.
        snapshot_dir: PathBuf,
    },
}

/// Internal preflight decision before it is mapped onto a writer permit and UI notice.
#[derive(Debug, Eq, PartialEq)]
enum Decision {
    /// The existing replica is healthy, absent, or could not be conclusively classified.
    Ready,
    /// A published snapshot was finalized and the original paths are ready for a fresh replica.
    Recovered(PathBuf),
    /// A safety policy intentionally refused automatic replacement.
    Blocked {
        /// Technical reason for refusing replacement.
        detail: String,
        /// Earlier snapshot associated with the refusal.
        snapshot_dir: Option<PathBuf>,
    },
    /// An I/O or metadata failure prevented safe recovery.
    Failed(String),
}

/// Versioned description of one published damaged-replica snapshot.
#[derive(Debug, Deserialize, Serialize)]
struct RecoveryMetadata {
    /// Metadata schema version.
    schema_version: u32,
    /// UTC Unix timestamp when recovery started.
    created_unix_ms: i64,
    /// Generic explanation that does not identify a storage vendor.
    cause: String,
    /// SQLite diagnostics returned by the integrity check.
    diagnostics: Vec<String>,
    /// Expected state and fingerprint of every main/WAL/SHM path.
    files: Vec<SnapshotFile>,
}

/// Fingerprint of one member of the reports-replica file set.
#[derive(Debug, Deserialize, Serialize)]
struct SnapshotFile {
    /// Base file name, never a path.
    name: String,
    /// Whether this member existed when the snapshot was assembled.
    present: bool,
    /// Exact source length, or zero for an absent member.
    size_bytes: u64,
    /// Lowercase SHA-256, or an empty string for an absent member.
    sha256: String,
}

/// Current recovery notice.
///
/// Returns:
///     [`RecoveryNotice::CheckRunning`] while a long full check is still in flight, otherwise the
///     process-lifetime notice, or `None` when no recovery action was needed.
pub fn status() -> Option<&'static RecoveryNotice> {
    WRITER_STOPPED.get().or_else(|| status_at(Instant::now()))
}

/// [`status`] as of a given moment, so the age of a running check can be tested without waiting.
///
/// The user's set-aside outranks the startup notice it answers: every value it publishes is a
/// later fact about the same replica.
fn status_at(now: Instant) -> Option<&'static RecoveryNotice> {
    if CHECK_PENDING.load(Ordering::Acquire) && check_is_slow(CHECK_STARTED.get().copied(), now) {
        return Some(&CHECK_RUNNING_NOTICE);
    }
    match fresh_state() {
        FreshReplica::Running => Some(&FRESH_RUNNING_NOTICE),
        FreshReplica::Failed => Some(&FRESH_FAILED_NOTICE),
        FreshReplica::Started | FreshReplica::Stuck => FRESH_NOTICE.get().or_else(|| NOTICE.get()),
        FreshReplica::Offered => OFFERED_NOTICE.get().or_else(|| NOTICE.get()),
        FreshReplica::Unavailable => NOTICE.get(),
    }
}

/// Whether the fresh-replica action may still appear: a writer holds the permit and has not
/// decided yet. Brief — the writer decides as soon as the verdict is published.
pub fn fresh_replica_offer_pending() -> bool {
    OFFER_PENDING.load(Ordering::Acquire)
}

/// Current fresh-replica lifecycle, read under its lock.
fn fresh_state() -> FreshReplica {
    *FRESH.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether the user can set the current replica aside and start a fresh one right now.
///
/// True only after a full check that could not run, with the writer parked waiting for exactly
/// this ([`wait_for_fresh_replica`]), no set-aside running, and the files still in place. A check
/// still in progress never offers it: the writer parks only after the verdict.
pub fn fresh_replica_offered() -> bool {
    matches!(fresh_state(), FreshReplica::Offered | FreshReplica::Failed)
        && !CHECK_PENDING.load(Ordering::Acquire)
}

/// How long a surface showing [`RecoveryNotice::FreshReplicaRunning`] waits before asking again.
pub fn fresh_replica_poll_hint() -> Duration {
    FRESH_POLL_HINT
}

/// Whether report writes are off for the rest of this session as things stand.
///
/// `false` while the full check is still deciding — a write sent then waits for the writer —
/// and once a writer is authorized. A caller that would hand the writer work it must confirm
/// asks this first: a message to a writer that never opens is never answered.
pub fn recording_stopped() -> bool {
    WRITER_STOPPED.get().is_some() || (!write_access_pending() && !access_permitted())
}

/// A denied startup already has a more specific explanation.
pub(super) fn writer_stopped() {
    if access_permitted() {
        let snapshot_dir = match status() {
            Some(
                RecoveryNotice::Recovered { snapshot_dir }
                | RecoveryNotice::FreshReplicaStarted { snapshot_dir },
            ) => Some(snapshot_dir.clone()),
            _ => None,
        };
        let _ = WRITER_STOPPED.set(RecoveryNotice::RecordingStopped { snapshot_dir });
    }
}

/// Set the current replica aside and start a fresh one, off the calling thread.
///
/// The way out of a check that could not run, offered only while [`fresh_replica_offered`]. The
/// main/WAL/SHM files are copied, verified and moved into a recovery snapshot exactly as for
/// confirmed damage; the parked writer then opens a new replica and every core's catch-up,
/// which waited for it, is declared from the start. A check that could not run is still not a
/// pass: nothing is written to the unchecked files.
///
/// Returns:
///     `true` when the set-aside started; `false` when it is not offered — including a second
///     press while one runs — or its thread could not start, which [`status`] then reports.
pub fn start_fresh_replica() -> bool {
    if !begin_fresh_replica() {
        return false;
    }
    match std::thread::Builder::new()
        .name("reports-fresh".into())
        .spawn(run_fresh_replica)
    {
        Ok(_) => true,
        Err(error) => {
            log::error!("reports: the fresh-replica thread did not start: {error}");
            *FRESH.lock().unwrap_or_else(|p| p.into_inner()) = FreshReplica::Failed;
            false
        }
    }
}

/// Claim the set-aside for one caller: the only transition into `Running`.
///
/// Returns:
///     `true` for exactly one caller while the action is offered.
fn begin_fresh_replica() -> bool {
    let mut state = FRESH.lock().unwrap_or_else(|p| p.into_inner());
    if !matches!(*state, FreshReplica::Offered | FreshReplica::Failed)
        || CHECK_PENDING.load(Ordering::Acquire)
    {
        return false;
    }
    *state = FreshReplica::Running;
    true
}

/// Body of the set-aside thread: close reads, move the files, and release the parked writer.
///
/// Reads close first because a reader's open handle keeps Windows from renaming the file, and a
/// rename under a live reader would hand it a vanished replica. They reopen on any outcome that
/// leaves the files in place.
fn run_fresh_replica() {
    let files = paths::reports_db_files();
    let recovery_root = paths::damaged_reports_dir();
    let reason = match NOTICE.get() {
        Some(RecoveryNotice::CheckIncomplete { detail }) => detail.clone(),
        _ => "reports full integrity check did not complete".to_string(),
    };
    let _unfinished = FreshRun;
    READ_ACCESS_ENABLED.store(false, Ordering::Release);
    let Some(readers) = super::reader_budget::quiesce() else {
        READ_ACCESS_ENABLED.store(true, Ordering::Release);
        log::error!("reports: readers did not drain; the replica was not set aside");
        *FRESH.lock().unwrap_or_else(|p| p.into_inner()) = FreshReplica::Failed;
        return;
    };
    match set_aside(&files, &recovery_root, now_unix_ms_i64(), reason) {
        SetAside::Done(snapshot_dir) => {
            log::warn!(
                "reports: unchecked replica set aside in {}; starting a fresh replica",
                snapshot_dir.display()
            );
            // Damage a reader recorded on the parked replica went with its files, exactly as
            // after a recovery; left latched, the writer would stop on the fresh one.
            integrity::clear_after_recovery();
            ACCESS_ENABLED.store(true, Ordering::Release);
            READ_ACCESS_ENABLED.store(true, Ordering::Release);
            // Before the state: `status` reads this notice once the state says `Started`.
            let _ = FRESH_NOTICE.set(RecoveryNotice::FreshReplicaStarted { snapshot_dir });
            *FRESH.lock().unwrap_or_else(|p| p.into_inner()) = FreshReplica::Started;
            WRITE_ACCESS.finish(true);
            FRESH_GATE.finish(true);
        }
        SetAside::Untouched(error) => {
            READ_ACCESS_ENABLED.store(true, Ordering::Release);
            log::error!(
                "reports: the replica could not be set aside and was left in place: {error:#}"
            );
            *FRESH.lock().unwrap_or_else(|p| p.into_inner()) = FreshReplica::Failed;
        }
        SetAside::Stuck { error, in_place } => {
            // Reads reopen only over a complete live set; a half-moved one stays closed.
            READ_ACCESS_ENABLED.store(in_place, Ordering::Release);
            let detail = format!(
                "the replica could not be set aside and its published copy could not be \
                 withdrawn; the next start finishes the move: {error:#}"
            );
            log::error!("reports: {detail}");
            let _ = FRESH_NOTICE.set(RecoveryNotice::Failed { detail });
            *FRESH.lock().unwrap_or_else(|p| p.into_inner()) = FreshReplica::Stuck;
        }
    }
    drop(readers);
}

/// Ends a set-aside thread that panicked as stuck rather than as running forever.
///
/// The outcome arms move the state out of `Running` themselves; this covers a panic between,
/// which would otherwise leave the running notice up and the action withdrawn for the session.
/// Stuck, not failed: the files may be half moved, so no retry is offered and reads stay closed.
struct FreshRun;

impl Drop for FreshRun {
    fn drop(&mut self) {
        let mut state = FRESH.lock().unwrap_or_else(|p| p.into_inner());
        if *state == FreshReplica::Running {
            let detail = "the fresh-replica thread stopped before it finished".to_string();
            log::error!("reports: {detail}");
            let _ = FRESH_NOTICE.set(RecoveryNotice::Failed { detail });
            *state = FreshReplica::Stuck;
        }
    }
}

/// Park the writer after a check that could not run, until the user starts a fresh replica.
///
/// Before this the writer exited, and nothing in the session could bring recording back. Parked,
/// it has not finished initializing, so every core keeps its report catch-up undeclared — exactly
/// as while a check runs — and declares it from the start once the fresh replica is open.
///
/// Args:
///     anchor: The permit's read-only WAL anchor, closed here: no writer will need it, and its
///         open handle would keep the main file from being moved.
///
/// Returns:
///     `true` once a fresh replica is in place; `false` at once when the verdict was anything
///     but a check that could not run. Otherwise it does not return until the user acts.
pub(crate) fn wait_for_fresh_replica(anchor: &Mutex<Option<Connection>>) -> bool {
    let offered = offer_fresh_replica(anchor);
    OFFER_PENDING.store(false, Ordering::Release);
    if !offered {
        return false;
    }
    log::warn!(
        "reports: recording waits for a fresh replica, which Report and Analytics offer after a \
         check that could not run"
    );
    FRESH_GATE.wait()
}

/// Offer the fresh-replica action when the published verdict is a check that could not run.
///
/// Args:
///     anchor: WAL anchor to close before the action can move the main file.
///
/// Returns:
///     Whether the action is now offered; it is offered at most once per process.
fn offer_fresh_replica(anchor: &Mutex<Option<Connection>>) -> bool {
    let Some(notice @ RecoveryNotice::CheckIncomplete { .. }) = NOTICE.get() else {
        return false;
    };
    if integrity::writes_blocked() || access_permitted() {
        return false;
    }
    anchor.lock().unwrap_or_else(|p| p.into_inner()).take();
    let mut state = FRESH.lock().unwrap_or_else(|p| p.into_inner());
    if *state != FreshReplica::Unavailable {
        return false;
    }
    // Before the state, under its lock: `status` reads this notice once the state says
    // `Offered`, and its new address is what tells the UI to show the button.
    let _ = OFFERED_NOTICE.set(notice.clone());
    *state = FreshReplica::Offered;
    true
}

/// Outcome of moving an unchecked file set into a recovery snapshot.
#[derive(Debug)]
enum SetAside {
    /// Every member is in the finalized snapshot and the live paths are free.
    Done(PathBuf),
    /// Nothing moved, or everything that moved was put back and its copy withdrawn: the live set
    /// is as it was and no later start touches it.
    Untouched(anyhow::Error),
    /// The published snapshot stays, unfinalized, so the next start's [`resume_pending`] finishes
    /// what the user asked for; no retry may publish a second one. Either a member could not be
    /// put back (`in_place` false) or every member is back but the copy could not be withdrawn.
    Stuck {
        /// Why the move stopped.
        error: anyhow::Error,
        /// Whether every member is at its live path again.
        in_place: bool,
    },
}

/// Copy, verify and move an unchecked file set aside the way confirmed damage is, or put it back.
///
/// The usual reason the check could not run is that something holds the file, so the move is
/// expected to fail now and then. A failed copy never touched the sources; a failed retirement
/// is rolled back, and the published copy is withdrawn so that no later start completes a move
/// the user saw fail. A copy that cannot be withdrawn makes the outcome stuck, not untouched.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     recovery_root: Directory for published snapshots.
///     now_ms: Snapshot timestamp.
///     reason: Why the check could not run, kept in the snapshot's metadata.
///
/// Returns:
///     Where the files are now.
fn set_aside(files: &[PathBuf; 3], recovery_root: &Path, now_ms: i64, reason: String) -> SetAside {
    let snapshot = match stage_and_publish(
        files,
        recovery_root,
        now_ms,
        FRESH_REPLICA_CAUSE,
        vec![reason],
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => return SetAside::Untouched(error),
    };
    let error = match finalize_snapshot(files, &snapshot, now_ms) {
        Ok(()) => return SetAside::Done(snapshot),
        Err(error) => error,
    };
    match restore_unfinalized(files, &snapshot) {
        Ok(true) => SetAside::Untouched(error),
        Ok(false) => SetAside::Stuck {
            error,
            in_place: true,
        },
        Err(restore) => SetAside::Stuck {
            error: error.context(format!("{restore:#}")),
            in_place: false,
        },
    }
}

/// Put retired members back at their live paths and withdraw the published snapshot.
///
/// Withdrawing renames the snapshot back to a staging name before anything is removed: an
/// unpublished directory is one [`cleanup_abandoned_staging`] clears, never one
/// [`resume_pending`] would finish by retiring the live files again.
///
/// Args:
///     files: Canonical main/WAL/SHM paths.
///     snapshot: Published, unfinalized snapshot of those files.
///
/// Returns:
///     Whether the snapshot was withdrawn, once every retired member is back at its live path.
///     `false` leaves it published: the next start would finish the move, so the caller must
///     not offer a retry that publishes a second one. A withdrawn copy whose removal failed is
///     only logged — as staging, nothing will ever act on it.
fn restore_unfinalized(files: &[PathBuf; 3], snapshot: &Path) -> anyhow::Result<bool> {
    let originals = paths::report_recovery_originals_dir(snapshot);
    for source in files {
        let Some(name) = source.file_name() else {
            anyhow::bail!("report source has no file name: {}", source.display());
        };
        let retired = originals.join(name);
        if !regular_file_state(&retired)? {
            continue;
        }
        if regular_file_state(source)? {
            anyhow::bail!(
                "report source exists at both live and retired paths: {}",
                source.display()
            );
        }
        std::fs::rename(&retired, source).with_context(|| {
            format!(
                "put report source back from {} to {}",
                retired.display(),
                source.display()
            )
        })?;
    }
    let withdrawn = snapshot.with_file_name(format!(
        "{STAGING_PREFIX}{}-{}",
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(error) = std::fs::rename(snapshot, &withdrawn) {
        log::error!(
            "reports: the files are back in place, but the recovery copy {} could not be \
             withdrawn: {error}",
            snapshot.display()
        );
        return Ok(false);
    }
    let cleared = match withdrawn.parent() {
        Some(root) => cleanup_abandoned_staging(files, root),
        None => Ok(()),
    };
    if let Err(error) = cleared {
        log::error!(
            "reports: the files are back in place, but the unused recovery copy was not removed: \
             {error:#}"
        );
    }
    Ok(true)
}

/// Whether a full check that began at `started` has run long enough to be announced.
///
/// Args:
///     started: When the check began; `None` before any check was started.
///     now: The moment the question is asked.
///
/// Returns:
///     `true` from [`SLOW_CHECK_NOTICE_AFTER`] on.
fn check_is_slow(started: Option<Instant>, now: Instant) -> bool {
    started.is_some_and(|started| now.saturating_duration_since(started) >= SLOW_CHECK_NOTICE_AFTER)
}

/// Whether the full check has yet to decide if this process may write the replica.
///
/// A caller that would otherwise park a shared worker in [`wait_for_write_access`] asks this
/// first: on a large replica the answer stays `true` for minutes.
pub fn write_access_pending() -> bool {
    WRITE_ACCESS
        .allowed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_none()
}

/// Clears [`CHECK_PENDING`] when the recovery worker ends, however it ends.
///
/// The verdict paths clear it themselves, before they publish; this covers a worker that panics,
/// which would otherwise leave the still-running notice standing for the rest of the session.
struct PendingCheck;

impl Drop for PendingCheck {
    fn drop(&mut self) {
        CHECK_PENDING.store(false, Ordering::Release);
    }
}

/// The pause before repeating a full check, or `None` when its verdict stands.
///
/// Only a check that could not run is repeated. A pass, an absent file and confirmed damage are
/// final, and so is a failure once the attempts are spent.
///
/// Args:
///     verdict: What the check just returned.
///     failed_attempts: How many earlier attempts already failed to run.
///
/// Returns:
///     The pause to take before the next attempt.
fn retry_delay(verdict: &Integrity, failed_attempts: usize) -> Option<Duration> {
    match verdict {
        Integrity::CheckFailed(_) => CHECK_RETRY_DELAYS.get(failed_attempts).copied(),
        Integrity::Ok | Integrity::NotPresent | Integrity::Damaged(_) => None,
    }
}

/// Run the full check, repeating one that could not run, and return the verdict that stands.
///
/// Args:
///     run: One attempt at the full check.
///     pause: Waits out the pause between two attempts; injected so tests do not sleep.
///
/// Returns:
///     The first verdict [`retry_delay`] does not ask to repeat.
fn full_check(mut run: impl FnMut() -> Integrity, mut pause: impl FnMut(Duration)) -> Integrity {
    let mut failed_attempts = 0;
    loop {
        let verdict = run();
        let Some(delay) = retry_delay(&verdict, failed_attempts) else {
            return verdict;
        };
        failed_attempts += 1;
        log::warn!("reports: the full integrity check could not run; repeating it in {delay:?}");
        pause(delay);
    }
}

/// Return whether this process owns the reports-replica lease and may write or checkpoint it.
///
/// Returns:
///     `true` only after the full integrity check authorized write and maintenance access.
pub(super) fn access_permitted() -> bool {
    LEASE.get().is_some() && ACCESS_ENABLED.load(Ordering::Acquire)
}

/// Require full write and maintenance authorization.
#[cfg(test)]
pub(crate) fn ensure_access() -> anyhow::Result<()> {
    anyhow::ensure!(
        access_permitted(),
        "reports replica access requires the process lease and completed integrity check"
    );
    Ok(())
}

/// Wait until the full check has decided whether this process may write the replica.
///
/// Blocks for as long as the check runs — minutes on a large replica — so it is for a thread
/// with nothing else to do: the parked Report preference writes own one. Anything that serves
/// other work asks [`write_access_pending`] first and comes back later, as daily compaction does.
pub fn wait_for_write_access() -> anyhow::Result<()> {
    anyhow::ensure!(
        WRITE_ACCESS.wait(),
        "reports replica writes require a conclusive full integrity check"
    );
    Ok(())
}

/// Require the cheap read gate while writes remain behind the full integrity check.
pub(crate) fn ensure_read_access() -> anyhow::Result<()> {
    anyhow::ensure!(
        LEASE.get().is_some() && READ_ACCESS_ENABLED.load(Ordering::Acquire),
        "reports replica reads require the process lease and cheap integrity gate"
    );
    Ok(())
}

/// Hold a read-only WAL connection through the transition to the asynchronous writer.
///
/// After the full check opens write access, preference readers may acquire writable connections
/// before writer initialization finishes. The anchor prevents their last-connection checkpoint.
fn startup_read_anchor(path: &Path) -> anyhow::Result<Option<Connection>> {
    match std::fs::metadata(path) {
        Ok(_) => {
            let conn =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .with_context(|| format!("open read-only WAL anchor {}", path.display()))?;
            conn.query_row("PRAGMA main.schema_version", [], |row| row.get::<_, i64>(0))
                .context("initialize WAL anchor read")?;
            Ok(Some(conn))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("inspect WAL anchor path {}", path.display()))
        }
    }
}

/// Acquire the process lease, run the cheap recovery gate, and start the full check.
///
/// A lease failure publishes its own notice because recovery has not started in that case.
/// Confirmed page damage is still recovered synchronously. A cheap pass enables readers and the
/// first window immediately, while the returned permit keeps the writer closed until the
/// background full check and any recovery it requires have finished. That check has no time
/// limit and is repeated when it could not run ([`full_check`]), so the permit resolves late on
/// a large replica rather than resolving closed. A thread that serves anything else must not
/// wait on it: a core's feed asks for its start state without blocking, and daily compaction
/// defers the replica while [`write_access_pending`].
///
/// Returns:
///     A private writer permit after the cheap gate, or `None` on a fail-closed decision.
pub fn prepare() -> Option<ReportWritePermit> {
    let lease = match acquire_lease(&paths::reports_recovery_lease_path()) {
        Ok(lease) => lease,
        Err(error) => {
            let detail = format!("reports replica lease unavailable: {error:#}");
            log::error!("{detail}");
            let _ = NOTICE.set(RecoveryNotice::LeaseUnavailable { detail });
            WRITE_ACCESS.finish(false);
            return None;
        }
    };
    if LEASE.set(Mutex::new(lease)).is_err() {
        let detail = "reports recovery preflight was invoked more than once".to_string();
        log::error!("{detail}");
        let _ = NOTICE.set(RecoveryNotice::Failed { detail });
        WRITE_ACCESS.finish(false);
        return None;
    }

    let files = paths::reports_db_files();
    let recovery_root = paths::damaged_reports_dir();
    let decision = prepare_at(&files, &recovery_root, now_unix_ms_i64());
    match decision {
        Decision::Ready => {
            let anchor = match startup_read_anchor(&files[0]) {
                Ok(anchor) => anchor,
                Err(error) => {
                    let detail = format!("reports WAL startup anchor failed: {error:#}");
                    log::error!("{detail}");
                    let _ = NOTICE.set(RecoveryNotice::Failed { detail });
                    WRITE_ACCESS.finish(false);
                    return None;
                }
            };
            let anchor = Arc::new(Mutex::new(anchor));
            let thread_anchor = anchor.clone();
            ACCESS_ENABLED.store(false, Ordering::Release);
            READ_ACCESS_ENABLED.store(true, Ordering::Release);
            let gate = StartupGate::pending();
            let thread_gate = gate.clone();
            let _ = CHECK_STARTED.set(Instant::now());
            CHECK_PENDING.store(true, Ordering::Release);
            let spawned = std::thread::Builder::new()
                .name("reports-integrity".into())
                .spawn(move || {
                    let _pending = PendingCheck;
                    let verdict = full_check(|| integrity::run(&files[0]), std::thread::sleep);
                    let _readers = if matches!(verdict, Integrity::Damaged(_)) {
                        // The check is over, and what follows closes the readers and replaces
                        // the replica: "still running, history is readable" would be false.
                        CHECK_PENDING.store(false, Ordering::Release);
                        thread_anchor
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .take();
                        ACCESS_ENABLED.store(false, Ordering::Release);
                        READ_ACCESS_ENABLED.store(false, Ordering::Release);
                        match super::reader_budget::quiesce() {
                            Some(readers) => Some(readers),
                            None => {
                                CHECK_PENDING.store(false, Ordering::Release);
                                integrity::publish(verdict.clone());
                                thread_gate.finish(false);
                                WRITE_ACCESS.finish(false);
                                let detail =
                                    "readers did not drain for report recovery".to_string();
                                log::error!("{detail}");
                                let _ = NOTICE.set(RecoveryNotice::Failed { detail });
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    let decision = decide_integrity(
                        &files,
                        &recovery_root,
                        now_unix_ms_i64(),
                        verdict.clone(),
                    );
                    thread_gate.finish(finish_background(decision, verdict));
                });
            match spawned {
                Ok(_) => Some(ReportWritePermit { gate, anchor }),
                Err(error) => {
                    CHECK_PENDING.store(false, Ordering::Release);
                    ACCESS_ENABLED.store(false, Ordering::Release);
                    let detail = format!("reports integrity thread did not start: {error}");
                    log::error!("{detail}");
                    let _ = NOTICE.set(RecoveryNotice::CheckIncomplete { detail });
                    gate.finish(false);
                    WRITE_ACCESS.finish(false);
                    None
                }
            }
        }
        Decision::Recovered(_) => {
            let allowed = finish_background(decision, Integrity::NotPresent);
            Some(ReportWritePermit {
                gate: StartupGate::resolved(allowed),
                anchor: Arc::new(Mutex::new(None)),
            })
        }
        Decision::Blocked {
            detail,
            snapshot_dir,
        } => {
            WRITE_ACCESS.finish(false);
            log::error!("reports: automatic recovery blocked: {detail}");
            let _ = NOTICE.set(RecoveryNotice::Blocked {
                detail,
                snapshot_dir,
            });
            None
        }
        Decision::Failed(detail) => {
            WRITE_ACCESS.finish(false);
            log::error!("reports: automatic recovery failed closed: {detail}");
            let _ = NOTICE.set(RecoveryNotice::Failed { detail });
            None
        }
    }
}

/// Return whether the full check completed conclusively rather than failing to run.
fn conclusive(verdict: &Integrity) -> bool {
    matches!(verdict, Integrity::Ok | Integrity::NotPresent)
}

/// Apply the background full-check decision and publish its final writer authorization.
///
/// Args:
///     decision: Recovery result after the full scan.
///     verdict: Full-scan diagnostics retained for status and write blocking.
///
/// Returns:
///     `true` only after a conclusive pass or completed recovery with no damage latched.
fn finish_background(decision: Decision, verdict: Integrity) -> bool {
    // Before anything is published: a poller that reads the verdict must not still be told that
    // the check is running, or it stops polling with that notice on screen.
    CHECK_PENDING.store(false, Ordering::Release);
    let allowed = match decision {
        Decision::Ready => {
            let readable = !integrity::writes_blocked();
            let allowed = conclusive(&verdict) && readable;
            if readable && !conclusive(&verdict) {
                let detail = format!("reports full integrity check did not complete: {verdict:?}");
                log::warn!("{detail}");
                let _ = NOTICE.set(RecoveryNotice::CheckIncomplete { detail });
            }
            integrity::publish(verdict);
            ACCESS_ENABLED.store(allowed, Ordering::Release);
            READ_ACCESS_ENABLED.store(readable, Ordering::Release);
            allowed
        }
        Decision::Recovered(snapshot_dir) => {
            integrity::clear_after_recovery();
            integrity::publish(Integrity::NotPresent);
            ACCESS_ENABLED.store(true, Ordering::Release);
            READ_ACCESS_ENABLED.store(true, Ordering::Release);
            log::warn!(
                "reports: damaged replica preserved in {}; starting a fresh replica",
                snapshot_dir.display()
            );
            let _ = NOTICE.set(RecoveryNotice::Recovered { snapshot_dir });
            true
        }
        Decision::Blocked {
            detail,
            snapshot_dir,
        } => {
            ACCESS_ENABLED.store(false, Ordering::Release);
            READ_ACCESS_ENABLED.store(false, Ordering::Release);
            integrity::publish(verdict);
            log::error!("reports: automatic recovery blocked: {detail}");
            let _ = NOTICE.set(RecoveryNotice::Blocked {
                detail,
                snapshot_dir,
            });
            false
        }
        Decision::Failed(detail) => {
            ACCESS_ENABLED.store(false, Ordering::Release);
            READ_ACCESS_ENABLED.store(false, Ordering::Release);
            integrity::publish(verdict);
            log::error!("reports: automatic recovery failed closed: {detail}");
            let _ = NOTICE.set(RecoveryNotice::Failed { detail });
            false
        }
    };
    WRITE_ACCESS.finish(allowed);
    allowed
}

/// Open the coordination database and begin an exclusive process-lifetime transaction.
///
/// Args:
///     path: Dedicated SQLite path used only for recovery/writer coordination.
///
/// Returns:
///     The connection holding the exclusive lease.
fn acquire_lease(path: &Path) -> anyhow::Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create lease directory {}", parent.display()))?;
    }
    let conn =
        Connection::open(path).with_context(|| format!("open reports lease {}", path.display()))?;
    conn.busy_timeout(Duration::from_millis(250))
        .context("configure reports lease timeout")?;
    conn.execute_batch("BEGIN EXCLUSIVE TRANSACTION")
        .context("another MoonTerminal process owns the reports replica")?;
    Ok(conn)
}

/// Testable recovery core with injected paths and clock.
///
/// Args:
///     files: Main, WAL, and SHM paths in that exact order.
///     recovery_root: Directory for published damaged-replica snapshots.
///     now_ms: Current UTC Unix timestamp in milliseconds.
///
/// Returns:
///     A fail-closed startup decision.
fn prepare_at(files: &[PathBuf; 3], recovery_root: &Path, now_ms: i64) -> Decision {
    if let Err(error) = cleanup_abandoned_staging(files, recovery_root) {
        return Decision::Failed(format!("{error:#}"));
    }
    match resume_pending(files, recovery_root, now_ms) {
        Ok(Some(snapshot)) => return Decision::Recovered(snapshot),
        Ok(None) => {}
        Err(error) => return Decision::Failed(format!("{error:#}")),
    }

    let verdict = integrity::active_damage().unwrap_or_else(|| integrity::quick(&files[0]));
    decide_integrity(files, recovery_root, now_ms, verdict)
}

/// Remove only recognized files from unpublished staging left by a crashed recovery.
///
/// The process lease makes every matching staging directory abandoned. Cleanup is deliberately
/// non-recursive and refuses a symlinked root; an unexpected child preserves the directory for
/// manual inspection instead of allowing file synchronization software to broaden deletion.
///
/// Args:
///     files: Canonical report paths whose base names are recognized staging members.
///     recovery_root: Parent directory containing staging and published snapshots.
///
/// Returns:
///     Success after every safely recognizable abandoned staging directory is cleaned or retained.
fn cleanup_abandoned_staging(files: &[PathBuf; 3], recovery_root: &Path) -> anyhow::Result<()> {
    let entries = match std::fs::symlink_metadata(recovery_root) {
        Ok(metadata) if metadata.is_dir() => std::fs::read_dir(recovery_root)?,
        Ok(_) => anyhow::bail!(
            "recovery root is not a regular directory: {}",
            recovery_root.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || !entry
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX)
        {
            continue;
        }
        let staging = entry.path();
        for source in files {
            let Some(name) = source.file_name() else {
                anyhow::bail!("report source has no file name: {}", source.display());
            };
            remove_staging_file(&staging.join(name))?;
        }
        remove_staging_file(&paths::report_recovery_metadata_path(&staging))?;
        let originals = paths::report_recovery_originals_dir(&staging);
        match std::fs::symlink_metadata(&originals) {
            Ok(metadata) if metadata.is_dir() => {
                let _ = std::fs::remove_dir(&originals);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        match std::fs::remove_dir(&staging) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                log::warn!(
                    "reports: abandoned recovery staging contains unexpected files and was \
                     preserved: {}",
                    staging.display()
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Remove one recognized staging member without following links or removing directories.
///
/// Args:
///     path: Exact expected file path inside unpublished staging.
///
/// Returns:
///     Success when the path is absent, removed as a file/link, or retained as a directory.
fn remove_staging_file(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_dir() => std::fs::remove_file(path)?,
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Apply one already-obtained integrity verdict to the recovery policy.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     recovery_root: Directory for published snapshots.
///     now_ms: Current UTC Unix timestamp in milliseconds.
///     verdict: Integrity-check outcome.
///
/// Returns:
///     Recovery decision after cooldown and snapshot handling.
fn decide_integrity(
    files: &[PathBuf; 3],
    recovery_root: &Path,
    now_ms: i64,
    verdict: Integrity,
) -> Decision {
    match verdict {
        Integrity::Ok | Integrity::NotPresent => Decision::Ready,
        Integrity::CheckFailed(reason) => {
            log::warn!(
                "reports: startup integrity preflight was inconclusive; leaving the replica \
                 untouched: {reason}"
            );
            Decision::Ready
        }
        Integrity::Damaged(diagnostics) => match recent_snapshot(recovery_root, now_ms) {
            Ok(Some(snapshot)) => Decision::Blocked {
                detail: format!(
                    "the replica was damaged again within {} hours; current files were left \
                     untouched",
                    RECOVERY_COOLDOWN_MS / 3_600_000
                ),
                snapshot_dir: Some(snapshot),
            },
            Ok(None) => match create_snapshot(files, recovery_root, now_ms, diagnostics) {
                Ok(snapshot) => Decision::Recovered(snapshot),
                Err(error) => Decision::Failed(format!("{error:#}")),
            },
            Err(error) => Decision::Failed(format!("{error:#}")),
        },
    }
}

/// Resume the sole published snapshot whose source-removal marker is missing.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     recovery_root: Directory containing published snapshots.
///     now_ms: Current UTC Unix timestamp used when resumed finalization completes.
///
/// Returns:
///     The finalized snapshot path, or `None` when no interrupted finalization exists.
fn resume_pending(
    files: &[PathBuf; 3],
    recovery_root: &Path,
    now_ms: i64,
) -> anyhow::Result<Option<PathBuf>> {
    let pending = pending_snapshots(recovery_root)?;
    if pending.len() > 1 {
        anyhow::bail!(
            "multiple unfinished report recoveries require manual inspection: {}",
            recovery_root.display()
        );
    }
    let Some(snapshot) = pending.into_iter().next() else {
        return Ok(None);
    };
    finalize_snapshot(files, &snapshot, now_ms)
        .with_context(|| format!("resume recovery {}", snapshot.display()))?;
    Ok(Some(snapshot))
}

/// List published snapshots that lack the finalization marker.
///
/// Args:
///     recovery_root: Directory containing published snapshots.
///
/// Returns:
///     Recognized unfinished snapshot directories.
fn pending_snapshots(recovery_root: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(recovery_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(anyhow::Error::from(error).context(format!(
                "read recovery directory {}",
                recovery_root.display()
            )));
        }
    };
    let mut pending = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(SNAPSHOT_PREFIX) {
            continue;
        }
        let path = entry.path();
        let marker = paths::report_recovery_finalized_path(&path);
        match std::fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() && read_finalized_ms(&path).is_ok() => {}
            Ok(metadata) if metadata.is_file() => pending.push(path),
            Ok(_) => anyhow::bail!(
                "recovery finalization marker is not a file: {}",
                path.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => pending.push(path),
            Err(error) => return Err(error.into()),
        }
    }
    pending.sort();
    Ok(pending)
}

/// Find a completed recovery inside the automatic-recovery cooldown.
///
/// Args:
///     recovery_root: Directory containing published snapshots.
///     now_ms: Current UTC Unix timestamp in milliseconds.
///
/// Returns:
///     The newest recent snapshot, if one exists.
fn recent_snapshot(recovery_root: &Path, now_ms: i64) -> anyhow::Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(recovery_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut newest: Option<(i64, PathBuf)> = None;
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || !entry
                .file_name()
                .to_string_lossy()
                .starts_with(SNAPSHOT_PREFIX)
        {
            continue;
        }
        let snapshot = entry.path();
        let marker = paths::report_recovery_finalized_path(&snapshot);
        match std::fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => anyhow::bail!(
                "recovery finalization marker is not a regular file: {}",
                marker.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
        // A set-aside the user asked for is not a damage recovery, so it never trips the breaker
        // that stops a chain of automatic replacements.
        if read_metadata(&snapshot)?.cause == FRESH_REPLICA_CAUSE {
            continue;
        }
        let finalized_ms = read_finalized_ms(&snapshot)?;
        let age = now_ms.saturating_sub(finalized_ms);
        if age <= RECOVERY_COOLDOWN_MS
            && newest
                .as_ref()
                .is_none_or(|(timestamp, _)| finalized_ms > *timestamp)
        {
            newest = Some((finalized_ms, snapshot));
        }
    }
    Ok(newest.map(|(_, path)| path))
}

/// Copy, verify, publish, and finalize one confirmed-damaged file set.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     recovery_root: Directory for published snapshots.
///     now_ms: Recovery timestamp.
///     diagnostics: SQLite integrity diagnostics.
///
/// Returns:
///     Published and finalized snapshot directory.
fn create_snapshot(
    files: &[PathBuf; 3],
    recovery_root: &Path,
    now_ms: i64,
    diagnostics: Vec<String>,
) -> anyhow::Result<PathBuf> {
    let snapshot = stage_and_publish(
        files,
        recovery_root,
        now_ms,
        "SQLite reported database corruption. Storage errors, interrupted writes, or file \
         synchronization software can be involved.",
        diagnostics,
    )?;
    finalize_snapshot(files, &snapshot, now_ms)
        .with_context(|| format!("finalize published snapshot {}", snapshot.display()))?;
    Ok(snapshot)
}

/// Copy and verify one file set into staging, describe it, and publish it with one rename.
///
/// The sources are only read: until [`finalize_snapshot`] retires them, a failure anywhere here
/// leaves the live set exactly as it was and removes the staging it built.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     recovery_root: Directory for published snapshots.
///     now_ms: Recovery timestamp.
///     cause: Generic explanation recorded in the metadata.
///     diagnostics: What the integrity check reported.
///
/// Returns:
///     Published, not yet finalized snapshot directory.
fn stage_and_publish(
    files: &[PathBuf; 3],
    recovery_root: &Path,
    now_ms: i64,
    cause: &str,
    diagnostics: Vec<String>,
) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(recovery_root)
        .with_context(|| format!("create recovery directory {}", recovery_root.display()))?;
    let root_metadata = std::fs::symlink_metadata(recovery_root)?;
    if !root_metadata.is_dir() {
        anyhow::bail!(
            "recovery root is not a regular directory: {}",
            recovery_root.display()
        );
    }
    let staging = recovery_root.join(format!(
        "{STAGING_PREFIX}{}-{}",
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&staging)
        .with_context(|| format!("create recovery staging {}", staging.display()))?;
    std::fs::create_dir(paths::report_recovery_originals_dir(&staging)).with_context(|| {
        format!(
            "create recovery originals directory {}",
            paths::report_recovery_originals_dir(&staging).display()
        )
    })?;

    let assembled = (|| -> anyhow::Result<RecoveryMetadata> {
        let mut snapshots = Vec::with_capacity(files.len());
        for source in files {
            snapshots.push(copy_and_verify(source, &staging)?);
        }
        let metadata = RecoveryMetadata {
            schema_version: METADATA_SCHEMA,
            created_unix_ms: now_ms,
            cause: cause.to_string(),
            diagnostics,
            files: snapshots,
        };
        write_metadata(&staging, &metadata)?;
        Ok(metadata)
    })();
    if let Err(error) = assembled {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }

    match publish_snapshot(&staging, recovery_root, now_ms) {
        Ok(snapshot) => Ok(snapshot),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Copy one source member and prove that the copy has identical length and SHA-256.
///
/// Args:
///     source: Main, WAL, or SHM source path.
///     staging: Unpublished snapshot directory.
///
/// Returns:
///     Serializable source/copy fingerprint, including an explicit absent state.
fn copy_and_verify(source: &Path, staging: &Path) -> anyhow::Result<SnapshotFile> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            anyhow::anyhow!("report source has no UTF-8 file name: {}", source.display())
        })?
        .to_string();
    let source_metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => anyhow::bail!("report source is not a file: {}", source.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SnapshotFile {
                name,
                present: false,
                size_bytes: 0,
                sha256: String::new(),
            });
        }
        Err(error) => {
            return Err(anyhow::Error::from(error)
                .context(format!("read report source {}", source.display())));
        }
    };
    let destination = staging.join(&name);
    let copied = std::fs::copy(source, &destination).with_context(|| {
        format!(
            "copy report source {} to {}",
            source.display(),
            destination.display()
        )
    })?;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&destination)?
        .sync_all()?;
    let source_hash = sha256_file(source)?;
    let destination_hash = sha256_file(&destination)?;
    if copied != source_metadata.len()
        || source_metadata.len() != destination_hash.0
        || source_hash != destination_hash
    {
        anyhow::bail!(
            "report source changed while it was copied: {}",
            source.display()
        );
    }
    Ok(SnapshotFile {
        name,
        present: true,
        size_bytes: source_hash.0,
        sha256: source_hash.1,
    })
}

/// Write and durably flush versioned metadata inside an unpublished snapshot.
///
/// Args:
///     snapshot: Staging snapshot directory.
///     metadata: Complete file fingerprints and diagnostics.
///
/// Returns:
///     Success after metadata bytes and their file handle are flushed.
fn write_metadata(snapshot: &Path, metadata: &RecoveryMetadata) -> anyhow::Result<()> {
    let path = paths::report_recovery_metadata_path(snapshot);
    let bytes = serde_json::to_vec_pretty(metadata)?;
    let mut file = std::fs::File::create(&path)
        .with_context(|| format!("create recovery metadata {}", path.display()))?;
    file.write_all(&bytes)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

/// Publish a complete staging directory with one rename.
///
/// Args:
///     staging: Fully assembled unpublished directory.
///     recovery_root: Parent directory for final snapshots.
///     now_ms: Recovery timestamp used in the readable directory name.
///
/// Returns:
///     Unique published directory path.
fn publish_snapshot(staging: &Path, recovery_root: &Path, now_ms: i64) -> anyhow::Result<PathBuf> {
    let base = format!("{SNAPSHOT_PREFIX}{}", utc_stamp_compact(now_ms));
    let mut last_error = None;
    for attempt in 0..=99u32 {
        let name = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}-{attempt:02}")
        };
        let destination = recovery_root.join(name);
        if destination.exists() {
            continue;
        }
        match std::fs::rename(staging, &destination) {
            Ok(()) => return Ok(destination),
            Err(error) => last_error = Some(error),
        }
    }
    match last_error {
        Some(error) => Err(error.into()),
        None => anyhow::bail!("all recovery snapshot names are occupied for {base}"),
    }
}

/// Atomically retire current sources into a published snapshot and mark it complete.
///
/// Args:
///     files: Current main/WAL/SHM paths.
///     snapshot: Published snapshot authorizing source retirement.
///     finalized_ms: UTC Unix timestamp recorded when retirement completes.
///
/// Returns:
///     Success after every expected source is retired and both copies verify.
fn finalize_snapshot(
    files: &[PathBuf; 3],
    snapshot: &Path,
    finalized_ms: i64,
) -> anyhow::Result<()> {
    let metadata = read_metadata(snapshot)?;
    validate_metadata_files(files, &metadata)?;
    validate_snapshot_files(snapshot, &metadata)?;
    let originals = paths::report_recovery_originals_dir(snapshot);
    let originals_metadata = std::fs::symlink_metadata(&originals)
        .with_context(|| format!("inspect recovery originals {}", originals.display()))?;
    if !originals_metadata.is_dir() {
        anyhow::bail!(
            "recovery originals path is not a directory: {}",
            originals.display()
        );
    }

    for (source, expected) in files.iter().zip(&metadata.files) {
        let retired = originals.join(&expected.name);
        let live_state = regular_file_state(source)?;
        let retired_state = regular_file_state(&retired)?;
        if !expected.present {
            if live_state || retired_state {
                anyhow::bail!(
                    "unexpected report file appeared during recovery: {}",
                    source.display()
                );
            }
            continue;
        }
        if live_state && retired_state {
            anyhow::bail!(
                "report source exists at both live and retired paths: {}",
                source.display()
            );
        }
        if live_state {
            std::fs::rename(source, &retired).with_context(|| {
                format!(
                    "retire report source {} into {}",
                    source.display(),
                    retired.display()
                )
            })?;
        } else if !retired_state {
            anyhow::bail!(
                "report source is missing from both live and retired paths: {}",
                source.display()
            );
        }
        let current = sha256_file(&retired)?;
        if current.0 != expected.size_bytes || current.1 != expected.sha256 {
            anyhow::bail!(
                "retired report source no longer matches published snapshot: {}",
                retired.display()
            );
        }
    }
    validate_snapshot_files(snapshot, &metadata)?;
    for source in files {
        if regular_file_state(source)? {
            anyhow::bail!(
                "report source reappeared at its live path during recovery: {}",
                source.display()
            );
        }
    }
    write_finalized_marker(snapshot, finalized_ms)?;
    Ok(())
}

/// Return whether a path is a regular non-symlink file, rejecting every other existing type.
///
/// Args:
///     path: Candidate live, retired, or snapshot path.
///
/// Returns:
///     `true` for a regular file, `false` only when the path is absent.
fn regular_file_state(path: &Path) -> anyhow::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => anyhow::bail!("recovery path is not a regular file: {}", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Prove that published files still match the fingerprints authorizing source retirement.
///
/// Args:
///     snapshot: Published snapshot directory.
///     metadata: Parsed and schema-validated snapshot metadata.
///
/// Returns:
///     Success when each present copy matches and each absent member remains absent.
fn validate_snapshot_files(snapshot: &Path, metadata: &RecoveryMetadata) -> anyhow::Result<()> {
    for expected in &metadata.files {
        let copy = snapshot.join(&expected.name);
        match std::fs::symlink_metadata(&copy) {
            Ok(_current) if !expected.present => {
                anyhow::bail!("unexpected file in recovery snapshot: {}", copy.display())
            }
            Ok(current) if !current.is_file() => {
                anyhow::bail!("recovery snapshot member is not a file: {}", copy.display())
            }
            Ok(_) => {
                let actual = sha256_file(&copy)?;
                if actual.0 != expected.size_bytes || actual.1 != expected.sha256 {
                    anyhow::bail!(
                        "recovery snapshot member failed verification: {}",
                        copy.display()
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !expected.present => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                anyhow::bail!("recovery snapshot member is missing: {}", copy.display())
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Read and validate one published snapshot's metadata schema.
///
/// Args:
///     snapshot: Published snapshot directory.
///
/// Returns:
///     Parsed metadata with the supported schema version.
fn read_metadata(snapshot: &Path) -> anyhow::Result<RecoveryMetadata> {
    let path = paths::report_recovery_metadata_path(snapshot);
    let bytes = std::fs::read(&path)
        .with_context(|| format!("read recovery metadata {}", path.display()))?;
    let metadata: RecoveryMetadata = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse recovery metadata {}", path.display()))?;
    if metadata.schema_version != METADATA_SCHEMA {
        anyhow::bail!(
            "unsupported recovery metadata schema {} in {}",
            metadata.schema_version,
            path.display()
        );
    }
    Ok(metadata)
}

/// Validate metadata file order and names against the canonical report set.
///
/// Args:
///     files: Canonical main/WAL/SHM paths.
///     metadata: Parsed snapshot metadata.
///
/// Returns:
///     Success when metadata contains the canonical members in canonical order.
fn validate_metadata_files(
    files: &[PathBuf; 3],
    metadata: &RecoveryMetadata,
) -> anyhow::Result<()> {
    if metadata.files.len() != files.len() {
        anyhow::bail!(
            "recovery metadata contains {} files instead of {}",
            metadata.files.len(),
            files.len()
        );
    }
    for (source, expected) in files.iter().zip(&metadata.files) {
        let actual_name = source.file_name().and_then(|name| name.to_str());
        if actual_name != Some(expected.name.as_str()) {
            anyhow::bail!("recovery metadata file order does not match canonical report paths");
        }
    }
    Ok(())
}

/// Create and flush the timestamp marker proving original-file retirement completed.
///
/// Args:
///     snapshot: Published snapshot directory.
///     finalized_ms: UTC Unix timestamp of successful finalization.
///
/// Returns:
///     Success after the marker exists and its contents are flushed.
fn write_finalized_marker(snapshot: &Path, finalized_ms: i64) -> anyhow::Result<()> {
    anyhow::ensure!(
        finalized_ms >= 0,
        "recovery finalization timestamp cannot be negative"
    );
    let path = paths::report_recovery_finalized_path(snapshot);
    let staging = paths::report_recovery_finalizing_path(snapshot);
    remove_staging_file(&staging)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .with_context(|| format!("create recovery finalization marker {}", staging.display()))?;
    writeln!(file, "{finalized_ms}")?;
    file.sync_all()?;
    drop(file);

    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && read_finalized_ms(snapshot).is_ok() => {
            std::fs::remove_file(&staging)?;
            return Ok(());
        }
        Ok(metadata) if metadata.is_file() => std::fs::remove_file(&path)?,
        Ok(_) => anyhow::bail!(
            "recovery finalization marker is not a regular file: {}",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    std::fs::rename(&staging, &path).with_context(|| {
        format!(
            "publish recovery finalization marker {} to {}",
            staging.display(),
            path.display()
        )
    })?;
    Ok(())
}

/// Read and validate the completion time from a finalized recovery marker.
///
/// Args:
///     snapshot: Published snapshot directory.
///
/// Returns:
///     Non-negative UTC Unix timestamp in milliseconds.
fn read_finalized_ms(snapshot: &Path) -> anyhow::Result<i64> {
    let path = paths::report_recovery_finalized_path(snapshot);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("read recovery finalization marker {}", path.display()))?;
    let finalized_ms: i64 = text
        .trim()
        .parse()
        .with_context(|| format!("parse recovery finalization marker {}", path.display()))?;
    anyhow::ensure!(
        finalized_ms >= 0,
        "recovery finalization timestamp cannot be negative"
    );
    Ok(finalized_ms)
}

/// Stream a file into SHA-256 without loading the replica into memory.
///
/// Args:
///     path: File to fingerprint.
///
/// Returns:
///     Exact byte length and lowercase SHA-256.
fn sha256_file(path: &Path) -> anyhow::Result<(u64, String)> {
    let mut file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    // Keep the large I/O buffer off the fixed-size Windows startup thread stack.
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut hex, "{byte:02x}")?;
    }
    Ok((total, hex))
}

#[cfg(test)]
mod tests;
