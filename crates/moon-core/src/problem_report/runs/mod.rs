//! Marks one run of the terminal leaves for the next one: alive, frozen, crashed, closed.

mod crash;
mod record;
mod verdict;
pub use verdict::{Assessment, Verdict, newest_unseen, verdict};

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub use crash::{CrashLog, CrashRecord, Incident};
pub use record::{Fact, Facts, OpenFreeze, RunRecord, State};

use crate::config::paths;
use crate::util::now_unix_ms_i64;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

static CURRENT: OnceLock<Current> = OnceLock::new();

/// Feed writers only hold the facts lock in memory. The disk writer takes a copy.
struct Current {
    crash: CrashLog,
    facts: Mutex<Facts>,
}

/// An independent crash header can survive damage to both run slots.
#[derive(Debug)]
pub struct PreviousRun {
    pub id: String,
    pub run: Option<RunRecord>,
    pub crash: Option<CrashRecord>,
}

/// Scan only regular files in our namespace and pair them by id, never by directory order.
pub fn previous_runs(dir: &Path) -> io::Result<Vec<PreviousRun>> {
    let mut ids = BTreeSet::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("run" | "crash")
            )
        {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((start, pid)) = id.split_once('-') else {
            continue;
        };
        if start.parse::<i64>().is_ok_and(|n| n > 0) && pid.parse::<u32>().is_ok() {
            ids.insert(id.to_owned());
        }
    }
    Ok(ids
        .into_iter()
        .filter_map(|id| {
            let open = |ext| {
                let path = dir.join(&id).with_extension(ext);
                path.symlink_metadata()
                    .ok()?
                    .is_file()
                    .then(|| File::open(path).ok())?
            };
            let run = open("run").and_then(|file| record::read(file, &id));
            let crash = open("crash").and_then(|file| crash::read(file, &id));
            (run.is_some() || crash.is_some()).then_some(PreviousRun { id, run, crash })
        })
        .collect())
}

/// Read under the instance lock. Judge before pruning so a run lost to retention still counts today.
pub fn review_previous(now: i64) -> io::Result<Vec<PreviousRun>> {
    let dir = paths::runs_dir();
    let runs = previous_runs(&dir)?;
    for id in verdict::expired(&runs, now) {
        for extension in ["run", "crash"] {
            let path = dir.join(id).with_extension(extension);
            if let Err(error) = fs::remove_file(path) {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("run cleanup failed: {}", error.kind());
                }
            }
        }
    }
    Ok(runs)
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
        recovered: bool,
    ) -> io::Result<()> {
        let run = self.writer.run();
        if run.state >= State::Quitting {
            return Ok(());
        }
        if ui.is_some() {
            run.state = State::Running;
            run.ui = ui;
        }
        run.last_alive = now;
        run.freeze = freeze;
        run.disk_logging = crate::applog::file_logging_enabled();
        self.writer
            .save(facts.then(snapshot).flatten(), recovered)?;
        if let Some(log) = crash_log().filter(|_| recovered) {
            log.sync()?;
        }
        Ok(())
    }

    /// Shutdown only advances. A panic during teardown is distinguishable from a clean exit.
    pub fn shutdown(&mut self, now: i64, clean: bool) -> io::Result<()> {
        let run = self.writer.run();
        let state = if clean { State::Clean } else { State::Quitting };
        if run.state >= state {
            return Ok(());
        }
        run.state = state;
        run.last_alive = now;
        run.quitting_at.get_or_insert(now);
        run.freeze = None;
        self.writer.save(snapshot(), true)
    }
}

/// Absent in the station and in lock-exempt launches.
pub fn crash_log() -> Option<&'static CrashLog> {
    CURRENT.get().map(|current| &current.crash)
}

/// Make a short-lived copy before touching the filesystem.
fn snapshot() -> Option<Facts> {
    Some(CURRENT.get()?.facts.lock().ok()?.clone())
}

/// Append one observation without holding a lock across I/O.
pub fn note(fact: Fact) {
    if let Some(mut facts) = CURRENT.get().and_then(|c| c.facts.lock().ok()) {
        facts.push(fact);
    }
}

/// Replace the feed's independent snapshot, preserving all other kinds of observations.
pub fn set_link_drops(uid: u64, drops: &[(i64, Option<i64>)]) {
    if let Some(mut facts) = CURRENT.get().and_then(|c| c.facts.lock().ok()) {
        facts
            .entries
            .retain(|f| !matches!(f, Fact::LinkDrop { uid: old, .. } if *old == uid));
        for &(from, to) in drops {
            facts.push(Fact::LinkDrop { uid, from, to });
        }
    }
}

/// The feed owns this for the same lifetime as its rotating log writer.
pub struct LogInterval {
    uid: u64,
    from: i64,
}

/// Store the sanitized filename label. The daily prefix is chosen by the rotating writer.
pub fn note_log_file(uid: u64, label: &str) -> Option<LogInterval> {
    CURRENT.get()?;
    let from = now_unix_ms_i64();
    note(Fact::LogFile {
        uid,
        file: crate::applog::sanitize_label(label),
        from,
        to: None,
    });
    Some(LogInterval { uid, from })
}

impl Drop for LogInterval {
    /// Close only this writer's interval, including early exits from the feed.
    fn drop(&mut self) {
        let Some(mut facts) = CURRENT.get().and_then(|c| c.facts.lock().ok()) else {
            return;
        };
        if let Some(Fact::LogFile { to, .. }) = facts.entries.iter_mut().find(|f|
                matches!(f, Fact::LogFile { uid, from, to: None, .. } if *uid == self.uid && *from == self.from))
        {
            *to = Some(now_unix_ms_i64());
        }
    }
}

#[cfg(test)]
mod tests;
