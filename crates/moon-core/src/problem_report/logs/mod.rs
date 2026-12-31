//! Select only attributable records and pass each whole line through the caller's cleaner.

mod clock;
mod limit;
mod read;
mod source;
mod span;

use super::runs::{self, Verdict};
use crate::applog;
use crate::config::paths;
use crate::db::OffsetSegment;
use crate::feed::CoreTimeOffsetStatus;

pub use limit::{CleanRecord, Omission};
pub(super) use read::clock_ms;
#[cfg(test)]
pub(super) use tests::collect_in;

/// Maximum lookback for a report, including both endpoints.
pub const WINDOW_MS: i64 = 30 * 60 * 1000;

/// Bound the snapshot even when the configured ring is larger.
const TERMINAL_TAIL: usize = 400;
const CORE_TAIL: usize = 200;

/// Sources chosen at the click, in report order.
pub struct LogRequest {
    pub until_utc_ms: i64,
    pub window_ms: i64,
    pub terminal: bool,
    pub cores: Vec<CoreSource>,
    /// Offset history for other writers, including removed cores still known to storage.
    pub peers: Vec<(u64, Vec<OffsetSegment>)>,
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
            peers: Vec::new(),
            attached: None,
        }
    }
}

/// The raw ring preserves both the writer's clock and the terminal's receipt time.
pub struct CoreSource {
    pub uid: u64,
    pub label: String,
    pub clock: CoreTimeOffsetStatus,
    pub offsets: Vec<OffsetSegment>,
    pub stream_on: bool,
    pub memory: Vec<crate::feed::CoreLogLine>,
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
#[derive(Clone, Default, Debug)]
pub struct Notes {
    pub offset_secs: Option<i32>,
    pub memory_lines: usize,
    /// Every row taken from memory follows the last row taken from disk.
    pub memory_is_tail: bool,
    /// A full memory copy shares no row with the disk, so rows may be missing between them.
    pub join_unproven: bool,
    /// Rows printed at their receipt time because the core's clock was never measured.
    pub receipt_rows: usize,
    /// The rows needed more than one clock correction.
    pub clock_shifted: bool,
    /// Largest gap past the last terminal mark. The feed can outlive that periodic
    /// checkpoint, so this alone cannot establish a clock error.
    pub ahead_ms: Option<i64>,
    pub incomplete: usize,
    pub malformed: usize,
    pub unlabelled: usize,
    pub labelled_from: Option<i64>,
    /// Rows written between two known launches, with the times of that gap.
    pub between_launches: Option<Omission>,
    pub commands: usize,
    pub outside_writer: usize,
    /// Unplaced receipts, repeated stamps and uncertain rows near an ended launch.
    pub unresolved_near_window: usize,
    /// File freshness alone cannot identify the first row written by this launch.
    pub ownership_unproven: bool,
    pub clock_ran_back: bool,
    pub disk_off_from: Option<i64>,
    pub disk_on_from: Option<i64>,
    pub cleaner_drops: usize,
    pub skipped_days: Vec<Reason>,
    pub read_limit: bool,
    /// True only when the size budget is the sole reason for partial coverage.
    pub size_only: bool,
    pub middle: Option<Omission>,
    pub protected: Option<Omission>,
    pub shortened: usize,
    pub last_ms: Option<i64>,
}

/// Records in writer order, with the original time in milliseconds on the reported clock.
#[derive(Clone)]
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
/// Raw boundaries allow command handling. Clean boundaries include the provisional, fitted prefix.
pub fn collect(
    request: &LogRequest,
    budget: usize,
    clean: impl FnMut(Source, &str) -> Option<String>,
    progress: impl FnMut(usize, usize, Option<Vec<LogBlock>>),
) -> std::io::Result<Vec<LogBlock>> {
    let mut runs = runs::previous_runs(&paths::runs_dir())?;
    let live = runs::current_facts().and_then(|(id, facts)| {
        let run = runs.iter_mut().find(|pair| pair.id == id)?.run.as_mut()?;
        run.facts = facts;
        runs::capture_logging(run);
        Some(id)
    });
    let memory = if request.terminal && live.is_some() {
        applog::snapshot_with_cursor(TERMINAL_TAIL)
    } else {
        (Vec::new(), 0)
    };
    Ok(source::collect_in(
        &paths::logs_dir_no_create(),
        request,
        &runs,
        live,
        (&memory.0, memory.1),
        budget,
        clean,
        progress,
    ))
}

#[cfg(test)]
mod tests;
