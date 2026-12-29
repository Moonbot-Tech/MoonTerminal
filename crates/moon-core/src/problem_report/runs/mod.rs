//! Marks one run of the terminal leaves for the next one: alive, frozen, crashed, closed.

mod crash;
mod opening;
mod record;
mod verdict;
pub use opening::PendingReport;
pub use verdict::{Assessment, Kind, Verdict, newest_unseen, verdict};

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub use crash::{CrashLog, CrashRecord, Incident, catch_unwind, catching};
pub use record::{Fact, Facts, OpenFreeze, RunRecord, State, WriterHistory};

use crate::config::paths;
use crate::util::now_unix_ms_i64;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

static LOG_REVISION: AtomicU64 = AtomicU64::new(0);

/// Writer changes have a shorter publication deadline than periodic statistics.
pub fn log_revision() -> u64 {
    LOG_REVISION.load(Ordering::Acquire)
}

static CURRENT: OnceLock<Current> = OnceLock::new();

/// Feed writers only hold the facts lock in memory. The disk writer takes a copy.
struct Current {
    crash: CrashLog,
    facts: Mutex<Facts>,
    logging: Mutex<record::Logging>,
}

/// Keep transitions in memory until the watchdog publishes them, without I/O on the UI.
pub(crate) fn note_logging(now: i64, enabled: bool) {
    if let Some(mut log) = CURRENT
        .get()
        .and_then(|current| current.logging.lock().ok())
    {
        log.changed(now, enabled);
        LOG_REVISION.fetch_add(1, Ordering::Release);
    }
}

/// The live report and the watchdog must see the same history between checkpoints.
pub(super) fn capture_logging(run: &mut RunRecord) {
    if let Some(log) = CURRENT
        .get()
        .and_then(|current| current.logging.lock().ok())
    {
        log.copy_to(run);
    }
}

/// An independent crash header can survive damage to both run slots.
#[derive(Clone, Debug)]
pub struct PreviousRun {
    pub id: String,
    pub run: Option<RunRecord>,
    pub crash: Option<CrashRecord>,
}

/// Readers of individual incidents can still use the intact half of an incomplete pair.
pub fn previous_runs(dir: &Path) -> io::Result<Vec<PreviousRun>> {
    Ok(scan_history(dir, now_unix_ms_i64())?.entries)
}

/// File-level uncertainty is distinct from a correctly read, empty crash record.
#[derive(Default)]
pub struct RunHistory {
    pub entries: Vec<PreviousRun>,
    pub unreadable: bool,
}

impl RunHistory {
    /// An older retention pass may have removed evidence still within the report window.
    pub fn pruned_in_day(&self, now: i64) -> bool {
        self.entries.iter().any(|pair| {
            pair.run
                .as_ref()
                .and_then(|r| r.facts.pruned_through)
                .is_some_and(|at| verdict::recent(at, now, DAY))
        })
    }
}

/// Pair regular files by id and retain scan failures for the daily count.
pub fn scan_history(dir: &Path, now: i64) -> io::Result<RunHistory> {
    scan(dir, now, |_| {})
}

/// A lost header can belong to a long-running process. Its start alone cannot date a crash.
fn could_affect_day(dir: &Path, pair: &PreviousRun, now: i64) -> bool {
    let last = pair.run.as_ref().map(|r| r.last_alive).or_else(|| {
        ["run", "crash"]
            .into_iter()
            .filter_map(|ext| {
                let metadata = dir
                    .join(&pair.id)
                    .with_extension(ext)
                    .symlink_metadata()
                    .ok()?;
                if !metadata.is_file() {
                    return None;
                }
                let elapsed = metadata
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                i64::try_from(elapsed.as_millis()).ok()
            })
            .max()
    });
    last.is_none_or(|at| verdict::recent(at, now, DAY))
}

/// Let retention spare unreadable evidence while it could still affect the daily count.
fn scan(dir: &Path, now: i64, mut incomplete: impl FnMut(&PreviousRun)) -> io::Result<RunHistory> {
    let mut history = RunHistory::default();
    let mut ids = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else {
            history.unreadable = true;
            continue;
        };
        let path = entry.path();
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("run" | "crash")
        ) {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((start, pid)) = id.split_once('-') else {
            continue;
        };
        if start.parse::<i64>().is_ok_and(|n| n > 0) && pid.parse::<u32>().is_ok() {
            match entry.file_type() {
                Ok(t) if t.is_file() => {
                    ids.insert(id.to_owned());
                }
                Err(_) => history.unreadable = true,
                _ => {}
            }
        }
    }
    history.entries = ids
        .into_iter()
        .map(|id| {
            let open = |ext| {
                let path = dir.join(&id).with_extension(ext);
                path.symlink_metadata()
                    .ok()?
                    .is_file()
                    .then(|| File::open(path).ok())?
            };
            let run = open("run").and_then(|file| record::read(file, &id));
            let crash = open("crash").and_then(|file| crash::read(file, &id).ok());
            let failed = run.is_none() || crash.is_none();
            let crash = crash.filter(|c| c.native.is_some() || !c.panics.is_empty());
            let pair = PreviousRun { id, run, crash };
            if failed && could_affect_day(dir, &pair, now) {
                history.unreadable = true;
                incomplete(&pair);
            }
            pair
        })
        .collect();
    Ok(history)
}

/// Never strand a survived panic without the run that proves recovery.
fn remove_pair(dir: &Path, id: &str) {
    for extension in ["crash", "run"] {
        let path = dir.join(id).with_extension(extension);
        if let Err(error) = fs::remove_file(path) {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("run cleanup failed: {}", error.kind());
                break;
            }
        }
    }
}

/// One owner moves from startup to the watchdog. No file lock is shared with the UI.
pub struct RunOwner {
    writer: record::Writer,
}

impl RunOwner {
    /// Called only by the primary instance. Keep the crash descriptors for process lifetime.
    pub fn open(build: &str, now: i64) -> io::Result<Self> {
        let dir = paths::runs_dir();
        fs::create_dir_all(&dir)?;
        let run = RunRecord::new(now, build);
        let base = dir.join(&run.id);
        let file = File::create_new(base.with_extension("run"))?;
        let crash = CrashLog::create(&base.with_extension("crash"), &run.id)?;
        let writer = record::Writer::create(file, run)?;
        CURRENT
            .set(Current {
                crash,
                facts: Mutex::default(),
                logging: Mutex::default(),
            })
            .map_err(|_| io::Error::other("run already open"))?;
        Ok(Self { writer })
    }

    /// Publish liveness and occasionally a fresh facts page. Recovery reaches disk before
    /// forcing the corresponding panic so a survived panic is never synced on its own.
    pub fn checkpoint(
        &mut self,
        now: i64,
        ui: Option<i64>,
        freeze: Option<OpenFreeze>,
        facts: bool,
        recovered: u64,
    ) -> io::Result<()> {
        let run = self.writer.run();
        if run.state >= State::Quitting {
            return Ok(());
        }
        if ui.is_some() {
            run.state = State::Running;
            run.ui = ui;
        }
        run.recovered = Some(run.recovered.unwrap_or_default().max(recovered));
        run.last_alive = now;
        run.freeze = freeze;
        capture_logging(run);
        self.writer
            .save(facts.then(|| snapshot(now)).flatten(), recovered != 0)?;
        if let Some(log) = crash_log().filter(|_| recovered != 0) {
            log.sync()?;
        }
        Ok(())
    }

    /// Shutdown only advances. A panic during teardown is distinguishable from a clean exit.
    pub fn shutdown(&mut self, now: i64, clean: bool, recovered: u64) -> io::Result<()> {
        self.shutdown_with(now, clean, recovered, snapshot(now))
    }

    /// Keep the last committed page if the final observations cannot be written.
    fn shutdown_with(
        &mut self,
        now: i64,
        clean: bool,
        recovered: u64,
        facts: Option<Facts>,
    ) -> io::Result<()> {
        let run = self.writer.run();
        let state = if clean { State::Clean } else { State::Quitting };
        if run.state >= state {
            return Ok(());
        }
        let previous = run.clone();
        run.state = state;
        run.recovered = Some(run.recovered.unwrap_or_default().max(recovered));
        run.last_alive = now;
        run.quitting_at.get_or_insert(now);
        capture_logging(run);
        run.freeze = None;
        let mut result = self.writer.save(facts, true);
        if clean && result.is_err() {
            result = self.writer.save(None, true);
        }
        if result.is_err() {
            *self.writer.run() = previous;
        }
        result
    }
}

/// Absent in the station and in lock-exempt launches.
pub fn crash_log() -> Option<&'static CrashLog> {
    CURRENT.get().map(|current| &current.crash)
}

/// Make a short-lived copy before touching the filesystem.
fn snapshot(now: i64) -> Option<Facts> {
    let mut facts = CURRENT.get()?.facts.lock().ok()?.clone();
    set_link_drops(&mut facts, super::feed_record::registered_drops(now));
    facts.expire(now);
    Some(facts)
}

/// Pair the live writer intervals with this launch, even before the next facts checkpoint.
pub fn current_facts() -> Option<(&'static str, Facts)> {
    Some((crash_log()?.native_file().0, snapshot(now_unix_ms_i64())?))
}

/// Append one observation without holding a lock across I/O.
pub fn note(fact: Fact) {
    if let Some(mut facts) = CURRENT.get().and_then(|c| c.facts.lock().ok()) {
        facts.push(fact);
    }
}

/// Merge all registered feeds on the watchdog's private copy, outside the facts lock.
fn set_link_drops(facts: &mut Facts, snapshots: Vec<(u64, super::link_drops::DropSnapshot)>) {
    facts
        .entries
        .retain(|f| !matches!(f, Fact::LinkDrop { .. }));
    for (uid, snapshot) in snapshots {
        if snapshot.count > snapshot.drops.len() as u64 && !facts.omitted {
            facts.writers = Some(WriterHistory::Complete);
            facts.omitted = true;
        }
        for drop in snapshot.drops {
            facts.push(Fact::LinkDrop {
                uid,
                from: drop.lost_ms,
                to: drop.back_ms.or(drop.ended_ms),
                observation_ended: drop.ended_ms.map(|_| true),
            });
        }
    }
}

/// The feed owns this for the same lifetime as its rotating log writer.
pub struct LogInterval {
    uid: u64,
    from: i64,
}

/// The feed has constructed its lazy writer but has not written a single row yet.
/// A core's calendar can be one date either side of the terminal's UTC date.
fn log_prefixes(dir: &Path, file: &str, now: i64) -> Vec<(String, u64)> {
    [-DAY, 0, DAY]
        .into_iter()
        .filter_map(|delta| {
            let date = crate::applog::split_unix_ms(now.saturating_add(delta)).0;
            let name = crate::applog::file_name(&date, file);
            let bytes = match dir.join(&name).symlink_metadata() {
                Ok(meta) if meta.is_file() => meta.len(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                _ => return None,
            };
            Some((prefix_key(&name), bytes))
        })
        .collect()
}

/// Match the case folding used by writer ownership on the host filesystem.
pub(crate) fn prefix_key(name: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

/// A writer may have started between reading the run index and opening the log snapshot.
pub(crate) fn live_prefix(id: &str, name: &str) -> Option<u64> {
    let current = CURRENT.get().filter(|c| c.crash.native_file().0 == id)?;
    current.facts.lock().ok()?.prefixes.get(name).copied()
}

/// Keep the first boundary across reconnects. Never hold the facts lock over disk I/O.
pub fn note_log_file(uid: u64, label: &str) -> Option<LogInterval> {
    let current = CURRENT.get()?;
    let file = crate::applog::sanitize_label(label);
    let now = now_unix_ms_i64();
    let prefixes = log_prefixes(&paths::logs_dir_no_create(), &file, now);
    let mut facts = current.facts.lock().ok()?;
    for (name, bytes) in prefixes {
        if facts.prefixes.len() < 3 * 1024 {
            facts.prefixes.entry(name).or_insert(bytes);
        }
    }
    let from = facts.open_log(uid, file, now);
    LOG_REVISION.fetch_add(1, Ordering::Release);
    Some(LogInterval { uid, from })
}

impl Drop for LogInterval {
    /// Close only this writer's interval, including early exits from the feed.
    fn drop(&mut self) {
        let Some(mut facts) = CURRENT.get().and_then(|c| c.facts.lock().ok()) else {
            return;
        };
        facts.close_log(self.uid, self.from, now_unix_ms_i64());
        LOG_REVISION.fetch_add(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests;
