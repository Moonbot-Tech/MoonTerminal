//! Select only attributable records and pass each whole line through the caller's cleaner.

mod clock;
mod limit;
mod read;
mod source;
mod span;

use super::runs::{self, Verdict};
use crate::applog::{self, LogLine};
use crate::config::paths;
use crate::feed::CoreTimeOffsetStatus;

pub use clock::correct_disk_lines;
pub use limit::{CleanRecord, Omission};

/// Maximum lookback for a report, including both endpoints.
pub const WINDOW_MS: i64 = 30 * 60 * 1000;

/// Sources chosen at the click, in report order.
pub struct LogRequest {
    pub until_utc_ms: i64,
    pub window_ms: i64,
    pub terminal: bool,
    pub cores: Vec<CoreSource>,
    pub attached: Option<Attached>,
}

impl LogRequest {
    /// A frozen UI stops before the watchdog does. Keep the evidence between the two.
    pub fn ending_at(now: i64, verdict: &Verdict) -> Self {
        Self {
            until_utc_ms: match verdict {
                Verdict::None => now,
                Verdict::Crash { at } => *at,
                Verdict::Frozen { last_alive, .. } => *last_alive,
            },
            window_ms: WINDOW_MS,
            terminal: true,
            cores: Vec::new(),
            attached: None,
        }
    }
}

/// The label is the feed writer's label. Memory timestamps are already UTC.
pub struct CoreSource {
    pub uid: u64,
    pub label: String,
    pub clock: CoreTimeOffsetStatus,
    pub stream_on: bool,
    pub memory: Vec<LogLine>,
}

/// Keep an attached task and the surrounding activity for as long as space permits.
#[derive(Clone, Copy)]
pub struct Attached {
    pub uid: u64,
    pub task: i64,
}

/// No user-defined label crosses the report boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Terminal,
    Core(u64),
}

/// One state per source. Additional losses are counted in the notes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoverageState {
    Whole,
    Cut,
    StreamOff,
    DiskOff,
    Busy,
    NoLines,
    NotTaken(Reason),
}

/// Why a source could not be included or a particular day was skipped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Shared,
    TerminalCollision,
    UnknownWriter,
    Unlabelled,
    Missing,
    Permission,
    ReadError,
    NoRunLog,
}

/// Evidence for the coverage section, independent of how the composer words it.
#[derive(Default, Debug)]
pub struct Notes {
    pub offset_secs: Option<i32>,
    pub memory_lines: usize,
    pub incomplete: usize,
    pub malformed: usize,
    pub unlabelled: usize,
    pub labelled_from: Option<i64>,
    pub excluded: usize,
    pub cleaner_drops: usize,
    pub skipped_days: Vec<Reason>,
    pub read_limit: bool,
    pub middle: Option<Omission>,
    pub protected: Option<Omission>,
    pub shortened: usize,
    pub last_ms: Option<i64>,
}

/// Records in writer order, with the original time in milliseconds on the reported clock.
pub struct LogBlock {
    pub source: Source,
    pub state: CoverageState,
    pub notes: Notes,
    pub records: Vec<CleanRecord>,
}

impl LogBlock {
    /// Charge one LF per record. The caller budgets headings and omission notes separately.
    pub fn bytes(&self) -> usize {
        self.records.iter().map(CleanRecord::bytes).sum()
    }
}

/// Blocking collection. The cleaner sees complete TSV records and returns None to omit a line.
/// No logs are trusted if the run directory itself cannot be read.
pub fn collect(
    request: &LogRequest,
    budget: usize,
    clean: impl FnMut(Source, &str) -> Option<String>,
) -> std::io::Result<Vec<LogBlock>> {
    let mut runs = runs::previous_runs(&paths::runs_dir())?;
    let live = runs::current_facts().and_then(|(id, facts)| {
        let run = runs.iter_mut().find(|pair| pair.id == id)?.run.as_mut()?;
        run.facts = facts;
        run.disk_logging = applog::file_logging_enabled();
        Some(id)
    });
    let memory = if request.terminal && live.is_some() {
        applog::snapshot(400)
    } else {
        Vec::new()
    };
    Ok(source::collect_in(
        &paths::logs_dir_no_create(),
        request,
        &runs,
        live,
        &memory,
        budget,
        clean,
    ))
}

#[cfg(test)]
mod tests;
