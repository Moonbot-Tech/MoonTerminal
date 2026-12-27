//! Alternating checkpoints. Small heartbeat slots reference independently rotated fact pages.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use serde::{Deserialize, Serialize};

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
    },
    LogFile {
        uid: u64,
        file: String,
        from: i64,
        to: Option<i64>,
    },
}

impl Fact {
    /// Keep the most recent observations even when feeds publish out of order.
    fn time(&self) -> i64 {
        match self {
            Self::Memory { at, .. } => *at,
            Self::Freeze { end, .. } => *end,
            Self::LogFile { from, .. } | Self::LinkDrop { from, .. } => *from,
        }
    }
}

/// The bounded, infrequently written portion of a checkpoint.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Facts {
    pub omitted: bool,
    pub entries: Vec<Fact>,
}

impl Facts {
    /// Bound memory between flushes as well as serialized bytes at flush time.
    pub(super) fn push(&mut self, fact: Fact) {
        if let Fact::Memory { at, .. } = &fact {
            self.entries.retain(|f| !matches!(f, Fact::Memory { at: old, .. } if at.saturating_sub(*old) >= 1_800_000));
        }
        let index = self
            .entries
            .partition_point(|old| old.time() <= fact.time());
        self.entries.insert(index, fact);
        if self.entries.len() > 1024 {
            self.entries.remove(0);
            self.omitted = true;
        }
    }

    /// Discard just enough of the oldest entries to fit, accounting for JSON escaping.
    fn encode(&mut self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() <= LIMIT {
            return Ok(bytes);
        }
        let mut size = bytes.len();
        let mut count = 0;
        for fact in &self.entries {
            size -= serde_json::to_vec(fact)?.len() + 1;
            count += 1;
            if size <= LIMIT {
                break;
            }
        }
        self.entries.drain(..count);
        self.omitted = true;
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
    pub last_alive: i64,
    pub quitting_at: Option<i64>,
    pub freeze: Option<OpenFreeze>,
    pub opening_report: bool,
    pub seen: bool,
    pub disk_logging: bool,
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
            last_alive: start,
            quitting_at: None,
            freeze: None,
            opening_report: false,
            seen: false,
            disk_logging: crate::applog::file_logging_enabled(),
            facts: Facts::default(),
        }
    }
}

/// The checksum covers the sequence and the reference to the fact page too.
#[derive(Serialize, Deserialize)]
struct Slot {
    sequence: u64,
    page: u8,
    length: u32,
    checksum: u32,
    run: RunRecord,
}

/// Only the watchdog writes after the initial checkpoint.
pub(super) struct Writer {
    file: File,
    slot: Slot,
}

impl Writer {
    /// Create a committed starting mark before installing crash hooks.
    pub(super) fn create(file: File, run: RunRecord) -> io::Result<Self> {
        let mut writer = Self {
            file,
            slot: Slot {
                sequence: 0,
                page: 1,
                length: 0,
                checksum: 0,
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

    /// Write changed facts before publishing their reference, preserving the previous slot on failure.
    pub(super) fn save(&mut self, facts: Option<Facts>, sync: bool) -> io::Result<()> {
        let mut next = Slot {
            sequence: self.slot.sequence + 1,
            page: self.slot.page,
            length: self.slot.length,
            checksum: self.slot.checksum,
            run: self.slot.run.clone(),
        };
        if let Some(mut facts) = facts {
            let bytes = facts.encode()?;
            let checksum = crc32fast::hash(&bytes);
            if checksum != next.checksum || bytes.len() != next.length as usize {
                next.page ^= 1;
                next.length = bytes.len() as u32;
                next.checksum = checksum;
                self.file.seek(SeekFrom::Start(page_offset(next.page)))?;
                self.file.write_all(&bytes)?;
            }
        }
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
        self.slot = next;
        if sync {
            self.file.sync_data()?;
        }
        Ok(())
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
    Some(slot)
}

/// Both slots stand alone, even when the last write was interrupted.
pub(super) fn read(mut file: File, id: &str) -> Option<RunRecord> {
    (0..2)
        .filter_map(|index| read_slot(&mut file, index, id))
        .max_by_key(|s| s.sequence)
        .map(|s| s.run)
}
