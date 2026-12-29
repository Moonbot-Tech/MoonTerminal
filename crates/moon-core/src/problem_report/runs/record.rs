//! Alternating checkpoints. Small heartbeat slots reference independently rotated fact pages.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use serde::{Deserialize, Serialize};

use super::super::history::WINDOW_MS;
use super::DAY;

const HEADER: u64 = 2048;
const LIMIT: usize = 32 * 1024;

/// Durable life cycle, ordered so that a late heartbeat cannot undo shutdown.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Starting,
    Running,
    Quitting,
    Clean,
}

/// Operation still on the UI stack when progress stopped.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OpenFreeze {
    pub since: i64,
    pub operation: Option<String>,
}

/// Observations in UTC milliseconds. An open file interval ends at the run's last sign of life.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Fact {
    Freeze {
        since: i64,
        end: i64,
        operation: Option<String>,
    },
    Memory {
        at: i64,
        rss_mb: u32,
    },
    LinkDrop {
        uid: u64,
        from: i64,
        to: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observation_ended: Option<bool>,
    },
    LogFile {
        uid: u64,
        file: String,
        from: i64,
        to: Option<i64>,
    },
}

impl Fact {
    /// Open intervals remain evidence regardless of when they began.
    fn end(&self) -> Option<i64> {
        match self {
            Self::Memory { at, .. } => Some(*at),
            Self::Freeze { end, .. } => Some(*end),
            Self::LogFile { to, .. } | Self::LinkDrop { to, .. } => *to,
        }
    }

    /// Keep the most recent observations even when feeds publish out of order.
    fn time(&self) -> i64 {
        match self {
            Self::Memory { at, .. } => *at,
            Self::Freeze { end, .. } => *end,
            Self::LogFile { from, .. } | Self::LinkDrop { from, .. } => *from,
        }
    }
}

/// Only discarded writers can make a labelled line ambiguous.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum WriterHistory {
    Complete,
    LostThrough(i64),
    OpenLost,
}

/// The bounded, infrequently written portion of a checkpoint.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Facts {
    /// Read from the heartbeat header so rotating or trimming a facts page cannot erase it.
    #[serde(skip)]
    pub(super) acknowledged_through: Option<i64>,
    /// Latest crash removed by retention, carried in the same header as the receipt.
    #[serde(skip)]
    pub(super) pruned_through: Option<i64>,
    pub omitted: bool,
    /// Old pages with only an omission flag cannot prove which facts were discarded.
    #[serde(default)]
    pub writers: Option<WriterHistory>,
    /// Byte lengths before the first append of this launch, keyed by dated basename.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) prefixes: BTreeMap<String, u64>,
    pub entries: Vec<Fact>,
}

impl Facts {
    /// Trim by completion time, including on an otherwise idle run.
    pub(super) fn expire(&mut self, now: i64) {
        self.entries.retain(|fact| {
            let Some(end) = fact.end() else { return true };
            let age = now.saturating_sub(end);
            match fact {
                Fact::LogFile { .. } => age <= DAY,
                _ => age < WINDOW_MS,
            }
        });
    }

    /// Keep independent count limits so link churn cannot displace a writer.
    pub(super) fn push(&mut self, fact: Fact) {
        self.expire(fact.time());
        let writer = matches!(fact, Fact::LogFile { .. });
        let index = self
            .entries
            .partition_point(|old| old.time() <= fact.time());
        self.entries.insert(index, fact);
        if self.entries.len() <= 1024 {
            return;
        }
        let group = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, f)| matches!(f, Fact::LogFile { .. }) == writer);
        if group.clone().count() <= 1024 {
            return;
        }
        if let Some((index, _)) = group
            .filter(|(_, f)| !writer || f.end().is_some())
            .min_by_key(|(_, f)| (f.end().is_none(), f.end()))
        {
            let lost = self.entries.remove(index);
            self.note_loss(&lost);
        }
    }

    /// An older reader sees the conservative aggregate flag even on a writer-only loss.
    fn note_loss(&mut self, fact: &Fact) {
        let history = if self.omitted {
            self.writers.unwrap_or(WriterHistory::OpenLost)
        } else {
            WriterHistory::Complete
        };
        self.omitted = true;
        self.writers = Some(match (fact, history) {
            (Fact::LogFile { to: None, .. }, _) => WriterHistory::OpenLost,
            (Fact::LogFile { to: Some(end), .. }, WriterHistory::Complete) => {
                WriterHistory::LostThrough(*end)
            }
            (Fact::LogFile { to: Some(end), .. }, WriterHistory::LostThrough(old)) => {
                WriterHistory::LostThrough(old.max(*end))
            }
            _ => history,
        });
    }

    /// A retry can bridge an idle gap only while it belongs to a single core.
    pub(super) fn open_log(&mut self, uid: u64, file: String, now: i64) -> i64 {
        self.expire(now);
        let last = self.entries.iter().rposition(|f| {
            matches!(f, Fact::LogFile { uid: id, file: name, .. } if *id == uid && *name == file)
        });
        let reusable = last.filter(|&index| {
            let Fact::LogFile { to: Some(end), .. } = self.entries[index] else {
                return false;
            };
            end <= now
                && !self.entries.iter().any(|f| {
                    matches!(f,
                Fact::LogFile { uid: other, file: name, from, to }
                if ((*other != uid && *name == file) || (*other == uid && *name != file))
                    && *from <= now && to.is_none_or(|t| t >= end))
                })
        });
        if let Some(Fact::LogFile { from, to, .. }) = reusable.and_then(|i| self.entries.get_mut(i))
        {
            *to = None;
            return *from;
        }
        self.push(Fact::LogFile {
            uid,
            file,
            from: now,
            to: None,
        });
        now
    }

    /// A replaced feed may still be dropping its own writer.
    pub(super) fn close_log(&mut self, uid: u64, from: i64, now: i64) {
        if let Some(Fact::LogFile { to, .. }) = self.entries.iter_mut().find(|f|
            matches!(f, Fact::LogFile { uid: id, from: start, to: None, .. } if *id == uid && *start == from))
        {
            *to = Some(now);
        }
    }

    /// Shrink only the checkpoint copy. Even an oversized set of open writers must fit.
    fn encode(&mut self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() <= LIMIT {
            return Ok(bytes);
        }
        // The writer list is essential. Boundaries only refine clock-based attribution.
        if !self.prefixes.is_empty() {
            self.prefixes.clear();
            return self.encode();
        }
        self.entries.sort_by_key(|fact| {
            (
                matches!(fact, Fact::LogFile { .. }),
                fact.end().is_none(),
                fact.end(),
            )
        });
        let mut size = bytes.len();
        let mut entries = std::mem::take(&mut self.entries).into_iter();
        // Reserve room for the omission flag and the longest serialized loss timestamp.
        while size.saturating_add(64) > LIMIT {
            let Some(fact) = entries.next() else { break };
            size = size.saturating_sub(serde_json::to_vec(&fact)?.len() + 1);
            self.note_loss(&fact);
        }
        self.entries = entries.collect();
        self.entries.sort_by_key(Fact::time);
        Ok(serde_json::to_vec(self)?)
    }
}

/// The two clocks distinguish a dead UI from a dead process.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunRecord {
    pub version: u8,
    pub id: String,
    pub pid: u32,
    pub build: String,
    pub labels: u8,
    pub start: i64,
    pub state: State,
    pub ui: Option<i64>,
    /// Last panic sequence observed by a later UI tick, independent of UTC corrections.
    #[serde(default)]
    pub recovered: Option<u64>,
    pub last_alive: i64,
    pub quitting_at: Option<i64>,
    pub freeze: Option<OpenFreeze>,
    pub opening_report: bool,
    pub seen: bool,
    pub disk_logging: bool,
    /// Last sixteen observed changes, in UTC milliseconds, with the new setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_changes: Option<Vec<(i64, bool)>>,
    #[serde(skip)]
    pub facts: Facts,
}

impl RunRecord {
    /// PID disambiguates quick restarts. Creation also refuses to overwrite an existing id.
    pub(super) fn new(start: i64, build: &str) -> Self {
        let pid = std::process::id();
        Self {
            version: 1,
            id: format!("{start}-{pid}"),
            pid,
            build: build.to_owned(),
            labels: 1,
            start,
            state: State::Starting,
            ui: None,
            recovered: Some(0),
            last_alive: start,
            quitting_at: None,
            freeze: None,
            opening_report: false,
            seen: false,
            disk_logging: crate::applog::file_logging_enabled(),
            disk_changes: Some(Vec::new()),
            facts: Facts::default(),
        }
    }
}

/// Launch-local transitions shared by reports and heartbeat headers.
#[derive(Default)]
pub(super) struct Logging {
    changes: Vec<(i64, bool)>,
}

impl Logging {
    /// Only actual transitions reach this point. Bound the serialized header.
    pub(super) fn changed(&mut self, now: i64, enabled: bool) {
        self.changes.push((now, enabled));
        self.changes.drain(..self.changes.len().saturating_sub(16));
    }

    /// Replace the previous snapshot, preserving the initial setting until the first switch.
    pub(super) fn copy_to(&self, run: &mut RunRecord) {
        if let Some(&(_, enabled)) = self.changes.last() {
            run.disk_logging = enabled;
            run.disk_changes
                .get_or_insert_default()
                .clone_from(&self.changes);
        }
    }
}

/// The checksum covers the sequence and the reference to the fact page too.
#[derive(Serialize, Deserialize)]
struct Slot {
    /// The newest incident painted by this launch covers earlier unseen incidents too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    acknowledged_through: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pruned_through: Option<i64>,
    sequence: u64,
    page: u8,
    length: u32,
    checksum: u32,
    /// An older page remains readable after an I/O failure but cannot prove ownership.
    #[serde(default)]
    stale: bool,
    run: RunRecord,
}

/// The watchdog owns both its live file and any acknowledgements of closed files.
pub(super) struct Writer {
    file: File,
    slot: Slot,
}

impl Writer {
    /// Resume the actual committed sequence and page when acknowledging a closed run.
    pub(super) fn mark_seen(mut file: File, id: &str) -> io::Result<()> {
        let mut slot = latest(&mut file, id).ok_or(io::ErrorKind::InvalidData)?;
        slot.run.seen = true;
        Self { file, slot }.save(None, true)
    }

    /// Create a committed starting mark before installing crash hooks.
    pub(super) fn create(file: File, run: RunRecord) -> io::Result<Self> {
        let mut writer = Self {
            file,
            slot: Slot {
                acknowledged_through: None,
                pruned_through: None,
                sequence: 0,
                page: 1,
                length: 0,
                checksum: 0,
                stale: false,
                run,
            },
        };
        writer.save(Some(Facts::default()), true)?;
        Ok(writer)
    }

    /// Update the next heartbeat without exposing the file handle.
    pub(super) fn run(&mut self) -> &mut RunRecord {
        &mut self.slot.run
    }

    /// Keep publishing liveness even when a new fact page would exceed the disk quota.
    pub(super) fn save(&mut self, facts: Option<Facts>, sync: bool) -> io::Result<()> {
        self.save_with(facts, sync, |file, bytes| file.write_all(bytes))
    }

    /// Publish the new reference only after the entire page is written. A failed page
    /// leaves the last committed checksum intact so an identical retry still writes.
    pub(super) fn save_with(
        &mut self,
        facts: Option<Facts>,
        sync: bool,
        write_page: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut next = Slot {
            acknowledged_through: self.slot.run.facts.acknowledged_through,
            pruned_through: self.slot.run.facts.pruned_through,
            sequence: self
                .slot
                .sequence
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidData)?,
            page: self.slot.page,
            length: self.slot.length,
            checksum: self.slot.checksum,
            stale: self.slot.stale,
            run: self.slot.run.clone(),
        };
        let page_result = (|| -> io::Result<()> {
            let Some(mut facts) = facts else {
                return Ok(());
            };
            next.stale = true;
            let bytes = facts.encode()?;
            let checksum = crc32fast::hash(&bytes);
            if checksum != next.checksum || bytes.len() != next.length as usize {
                let page = next.page ^ 1;
                self.file.seek(SeekFrom::Start(page_offset(page)))?;
                write_page(&mut self.file, &bytes)?;
                next.page = page;
                next.length = bytes.len() as u32;
                next.checksum = checksum;
            }
            next.stale = false;
            Ok(())
        })();
        let bytes = serde_json::to_vec(&next)?;
        if bytes.len() + 8 > HEADER as usize {
            return Err(io::Error::other("run header too large"));
        }
        self.file
            .seek(SeekFrom::Start((next.sequence % 2) * HEADER))?;
        self.file.write_all(&(bytes.len() as u32).to_le_bytes())?;
        self.file
            .write_all(&crc32fast::hash(&bytes).to_le_bytes())?;
        self.file.write_all(&bytes)?;
        if sync {
            self.file.sync_data()?;
        }
        self.slot = next;
        page_result
    }
}

/// Two header slots followed by two fact pages.
fn page_offset(page: u8) -> u64 {
    2 * HEADER + u64::from(page) * LIMIT as u64
}

/// Reject a torn or foreign slot before trusting any offsets, labels or timestamps.
fn read_slot(file: &mut File, index: u64, id: &str) -> Option<Slot> {
    file.seek(SeekFrom::Start(index * HEADER)).ok()?;
    let mut word = [0; 4];
    file.read_exact(&mut word).ok()?;
    let length = u32::from_le_bytes(word);
    if u64::from(length) > HEADER - 8 {
        return None;
    }
    file.read_exact(&mut word).ok()?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes).ok()?;
    if crc32fast::hash(&bytes) != u32::from_le_bytes(word) {
        return None;
    }
    let mut slot: Slot = serde_json::from_slice(&bytes).ok()?;
    if slot.run.version != 1 || slot.run.id != id || slot.page > 1 || slot.length as usize > LIMIT {
        return None;
    }
    file.seek(SeekFrom::Start(page_offset(slot.page))).ok()?;
    bytes.resize(slot.length as usize, 0);
    file.read_exact(&mut bytes).ok()?;
    if crc32fast::hash(&bytes) != slot.checksum {
        return None;
    }
    slot.run.facts = serde_json::from_slice(&bytes).ok()?;
    slot.run.facts.acknowledged_through = slot.acknowledged_through;
    slot.run.facts.pruned_through = slot.pruned_through;
    if slot.stale {
        slot.run.facts.omitted = true;
        slot.run.facts.writers = Some(WriterHistory::OpenLost);
    }
    Some(slot)
}

/// Both slots stand alone, even when the last write was interrupted.
fn latest(file: &mut File, id: &str) -> Option<Slot> {
    (0..2)
        .filter_map(|index| read_slot(file, index, id))
        .max_by_key(|s| s.sequence)
}

/// Expose only the evidence to readers that do not own the writer.
pub(super) fn read(mut file: File, id: &str) -> Option<RunRecord> {
    latest(&mut file, id).map(|s| s.run)
}
