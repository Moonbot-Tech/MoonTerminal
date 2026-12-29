//! Independent, incremental crash evidence. Native writes never wait on a panic hook.

use std::cell::{Cell, RefCell};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

const PANIC_BYTES: usize = 8192;
const FIRST: usize = 8;
const ABORT_SLOT: usize = FIRST + 2;
const SLOTS: usize = ABORT_SLOT + 1;
const ABORT: &[u8] = b"\naborted=1\n";
const RETURN_BYTES: usize = b"\nreturned=00000000000000000000\n".len();
const DETAIL_END: usize = PANIC_BYTES - ABORT.len() - RETURN_BYTES;

/// Keep the writer alive until this particular recovery boundary returns.
struct Pending {
    writer: Arc<Mutex<PanicWriter>>,
    sequence: u64,
}

thread_local! {
    static CATCHING: Cell<bool> = const { Cell::new(false) };
    static PENDING: Cell<Option<Pending>> = const { Cell::new(None) };
    // Retain the already allocated header if another thread reuses the trailing slot.
    static LAST: RefCell<Option<(u64, Vec<u8>)>> = const { RefCell::new(None) };
}

/// Record the return independently of the watchdog, falling back to its next recovery check.
pub fn catch_unwind<T>(
    work: impl FnOnce() -> T + std::panic::UnwindSafe,
) -> std::thread::Result<T> {
    let outer = CATCHING.replace(true);
    let previous = PENDING.try_with(Cell::take).ok().flatten();
    let result = std::panic::catch_unwind(work);
    CATCHING.set(outer);
    let pending = PENDING.try_with(|slot| slot.replace(previous));
    if let (Ok(Some(pending)), Err(_)) = (pending, &result) {
        // The private writer lock is never held across the guarded work or unwinding.
        let mut writer = pending.writer.lock().unwrap_or_else(|e| e.into_inner());
        if writer.returned(pending.sequence).is_err() {
            writer.unmarked = writer.unmarked.max(pending.sequence);
        }
    }
    result
}

/// A second panic during unwinding is outside the recovery boundary.
pub fn catching() -> bool {
    CATCHING.get()
}

/// Only fields reached before termination are present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Incident {
    pub at: i64,
    /// Acknowledgement in the independent crash file when both run slots were lost.
    pub seen: bool,
    pub caught: bool,
    pub returned: bool,
    pub aborted: bool,
    pub sequence: u64,
    pub thread: Option<String>,
    /// Independent of thread names, absent on old or incomplete records.
    pub main_thread: Option<bool>,
    pub code: Option<String>,
    pub address: Option<String>,
    pub location: Option<String>,
    pub text: Option<String>,
    pub frames: Vec<String>,
    pub process: Option<String>,
    pub dump: Option<String>,
}

/// The native fault and the retained panic samples for one launch.
#[derive(Clone, Debug, Default)]
pub struct CrashRecord {
    pub id: String,
    pub native: Option<Incident>,
    pub panics: Vec<Incident>,
    pub count: u64,
}

/// Separate descriptors keep the native append independent of panic seek positions.
pub struct CrashLog {
    id: String,
    native: File,
    panics: Arc<Mutex<PanicWriter>>,
}

/// Hooks and returned catches serialize slot reuse independently of the native descriptor.
struct PanicWriter {
    file: File,
    count: u64,
    unmarked: u64,
    slots: [(u64, usize); SLOTS],
    aborted: bool,
}

/// Never let a multiline panic forge another record.
fn field(key: &str, value: &str, max: usize) -> String {
    let end = value.floor_char_boundary(max);
    let value = value[..end].replace(['\r', '\n'], " ");
    format!("{key}={value}\n")
}

impl CrashLog {
    /// Open both descriptors at launch, before any handler can run.
    pub(super) fn create(path: &Path, id: &str) -> io::Result<Self> {
        let file = File::create_new(path)?;
        file.set_len((SLOTS * PANIC_BYTES) as u64)?;
        let native = OpenOptions::new().append(true).open(path)?;
        Ok(Self {
            id: id.to_owned(),
            native,
            panics: Arc::new(Mutex::new(PanicWriter {
                file,
                count: 0,
                unmarked: 0,
                slots: [(0, 0); SLOTS],
                aborted: false,
            })),
        })
    }

    /// The POSIX handler borrows this append descriptor for the lifetime of the process.
    pub fn native_file(&self) -> (&str, &File) {
        (&self.id, &self.native)
    }

    /// Hand a failed return receipt to the watchdog without waiting for another hook.
    pub fn take_unmarked_return(&self) -> Option<u64> {
        let mut writer = self.panics.try_lock().ok()?;
        let sequence = std::mem::take(&mut writer.unmarked);
        (sequence != 0).then_some(sequence)
    }

    /// Flush after recovery only. No panic lock is needed to flush an inode.
    pub(super) fn sync(&self) -> io::Result<()> {
        self.native.sync_data()
    }

    /// Record the fault before asking any system library for details.
    pub fn native(
        &self,
        at: i64,
        thread: u32,
        main_thread: Option<bool>,
        fault: Option<(u32, usize)>,
    ) -> bool {
        let mut bytes = [0u8; 256];
        let mut line = &mut bytes[..];
        if write!(
            line,
            "\nrun={} utc={at} kind=native count=0\nthread={thread}\n",
            self.id
        )
        .is_err()
        {
            return false;
        }
        if main_thread.is_some_and(|main| writeln!(line, "main_thread={}", u8::from(main)).is_err())
        {
            return false;
        }
        if fault.is_some_and(|(code, address)| {
            write!(line, "code={code}\naddress={address}\n").is_err()
        }) {
            return false;
        }
        let left = line.len();
        (&self.native)
            .write_all(&bytes[..bytes.len() - left])
            .is_ok()
    }

    /// Append each native detail as it becomes available, without waiting for the dump.
    pub fn native_field(&self, key: &str, value: &str) {
        let _ = (&self.native).write_all(field(key, value, 2048).as_bytes());
    }

    /// Reserve space for details. An abort notice returns zero so its frames cannot replace the cause.
    pub fn panic(
        &self,
        at: i64,
        thread: &str,
        main_thread: Option<bool>,
        location: &str,
        text: &str,
    ) -> io::Result<u64> {
        let mut writer = self.panics.lock().unwrap_or_else(|e| e.into_inner());
        if writer.aborted {
            return Ok(0);
        }
        let aborted = matches!(
            text,
            "panic in a function that cannot unwind" | "panic in a destructor during cleanup"
        );
        if aborted {
            if let Some(result) = LAST
                .try_with(|last| {
                    let last = last.try_borrow().ok()?;
                    let (sequence, bytes) = last.as_ref()?;
                    let id = bytes
                        .strip_prefix(b"\nrun=")?
                        .split(|&b| b == b' ')
                        .next()?;
                    if id != self.id.as_bytes() {
                        return None;
                    }
                    Some(writer.abort(*sequence, bytes))
                })
                .ok()
                .flatten()
            {
                result?;
                writer.aborted = true;
                return Ok(0);
            }
        }
        writer.count = writer.count.saturating_add(1);
        let count = writer.count;
        let caught = !aborted && catching();
        if caught {
            CATCHING.set(false);
            let _ = PENDING.try_with(|slot| {
                slot.set(Some(Pending {
                    writer: self.panics.clone(),
                    sequence: count,
                }))
            });
        }
        let index = if aborted {
            ABORT_SLOT
        } else if count <= FIRST as u64 {
            (count - 1) as usize
        } else {
            FIRST + usize::from(caught)
        };
        let mut line = format!(
            "\nrun={} utc={at} kind=panic count={count} caught={}\n",
            self.id,
            u8::from(caught)
        );
        if aborted {
            line.push_str("aborted=1\n");
        }
        if let Some(main) = main_thread {
            line.push_str(if main {
                "main_thread=1\n"
            } else {
                "main_thread=0\n"
            });
        }
        line.push_str(&field("thread", thread, 256));
        line.push_str(&field("location", location, 1024));
        line.push_str(&field(
            "text",
            &crate::applog::redact::addresses(text),
            2048,
        ));
        line.truncate(line.floor_char_boundary(DETAIL_END));
        writer.slots[index] = (count, line.len());
        let mut bytes = line.into_bytes();
        bytes.resize(PANIC_BYTES, b'\n');
        writer
            .file
            .seek(SeekFrom::Start((index * PANIC_BYTES) as u64))?;
        writer.file.write_all(&bytes)?;
        writer.aborted = aborted;
        let _ = LAST.try_with(|last| {
            if let Ok(mut last) = last.try_borrow_mut() {
                *last = Some((count, bytes));
            }
        });
        Ok(if aborted { 0 } else { count })
    }

    /// A slow symbolizer may finish after a later panic replaced its slot.
    pub fn panic_details(&self, count: u64, process: Option<&str>, frames: &[String]) {
        let mut writer = self.panics.lock().unwrap_or_else(|e| e.into_inner());
        let Some(index) = writer
            .slots
            .iter()
            .position(|&(id, _)| id == count && id != 0)
        else {
            return;
        };
        let used = writer.slots[index].1;
        if used >= DETAIL_END {
            return;
        }
        let mut details = process
            .map(|s| field("process", s, 512))
            .unwrap_or_default();
        if used + details.len() > DETAIL_END {
            return;
        }
        for frame in frames {
            let line = field("frame", frame, 512);
            if used + details.len() + line.len() > DETAIL_END {
                break;
            }
            details.push_str(&line);
        }
        if writer
            .file
            .seek(SeekFrom::Start((index * PANIC_BYTES + used) as u64))
            .is_ok()
        {
            let _ = writer.file.write_all(details.as_bytes());
        }
    }
}

impl PanicWriter {
    /// A delayed catch cannot retire a reused slot, even if its next header write tears.
    fn returned(&mut self, sequence: u64) -> io::Result<()> {
        let Some(slot) = self.slots.iter().position(|&(id, _)| id == sequence) else {
            return Ok(());
        };
        let mut mark = [0; RETURN_BYTES];
        write!(&mut mark[..], "\nreturned={sequence:020}\n")?;
        self.file
            .seek(SeekFrom::Start((slot * PANIC_BYTES + DETAIL_END) as u64))?;
        self.file.write_all(&mark)
    }

    /// Mark this thread's cause in place, or recover its displaced header into a permanent slot.
    fn abort(&mut self, sequence: u64, bytes: &[u8]) -> io::Result<()> {
        let index = self.slots.iter().position(|&(id, _)| id == sequence);
        let slot = index.unwrap_or(ABORT_SLOT);
        if index.is_none() {
            self.file
                .seek(SeekFrom::Start((slot * PANIC_BYTES) as u64))?;
            self.file.write_all(bytes)?;
        }
        self.file.seek(SeekFrom::Start(
            ((slot + 1) * PANIC_BYTES - ABORT.len()) as u64,
        ))?;
        self.file.write_all(ABORT)?;
        // Never allow another panic to replace the cause while the process aborts.
        self.slots[slot] = (sequence, PANIC_BYTES);
        Ok(())
    }
}

/// Append a complete, run-bound receipt without inventing heartbeat or logging facts.
pub(super) fn mark_seen(mut file: File, id: &str) -> io::Result<()> {
    writeln!(file, "\nseen={id}")?;
    file.sync_data()
}

/// Read complete lines only. A torn last field cannot consume the earlier evidence.
pub(super) fn read(file: File, id: &str) -> io::Result<CrashRecord> {
    let mut bytes = Vec::new();
    file.take((SLOTS * PANIC_BYTES + 128 * 1024) as u64)
        .read_to_end(&mut bytes)?;
    let mut record = CrashRecord {
        id: id.to_owned(),
        ..Default::default()
    };
    let mut current = None;
    for raw in bytes.split_inclusive(|b| *b == b'\n') {
        let Some(line) = raw
            .strip_suffix(b"\n")
            .and_then(|b| std::str::from_utf8(b).ok())
        else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "run" {
            current = None;
            let mut parts = value.split_ascii_whitespace();
            if parts.next() != Some(id) {
                continue;
            }
            let Some(at) = parts
                .next()
                .and_then(|s| s.strip_prefix("utc="))
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|t| *t > 0)
            else {
                continue;
            };
            let event = Incident {
                at,
                ..Default::default()
            };
            match parts.next() {
                Some("kind=native") if record.native.is_none() => {
                    current = Some(record.native.insert(event))
                }
                Some("kind=panic") if record.panics.len() < SLOTS => {
                    let Some(count) = parts
                        .next()
                        .and_then(|s| s.strip_prefix("count="))
                        .and_then(|s| s.parse().ok())
                        .filter(|n| *n > 0)
                    else {
                        continue;
                    };
                    record.count = record.count.max(count);
                    record.panics.push(Incident {
                        caught: parts.next() == Some("caught=1"),
                        sequence: count,
                        ..event
                    });
                    current = record.panics.last_mut();
                }
                _ => {}
            }
        } else if let Some(event) = current.as_deref_mut() {
            match key {
                "aborted" => event.aborted = value == "1",
                "returned" => event.returned = event.caught && value.parse() == Ok(event.sequence),
                "code" => event.code = Some(value.into()),
                "address" => event.address = Some(value.into()),
                "main_thread" => {
                    event.main_thread = match value {
                        "0" => Some(false),
                        "1" => Some(true),
                        _ => None,
                    }
                }
                "thread" => event.thread = Some(value.into()),
                "location" => event.location = Some(value.into()),
                "text" => event.text = Some(value.into()),
                "process" => event.process = Some(value.into()),
                "dump" => event.dump = Some(value.into()),
                "frame" if event.frames.len() < 64 => event.frames.push(value.into()),
                _ => {}
            }
        }
    }
    if bytes.ends_with(format!("\nseen={id}\n").as_bytes()) {
        for event in record.native.iter_mut().chain(&mut record.panics) {
            event.seen = true;
        }
    }
    record.panics.sort_by_key(|event| event.sequence);
    // A fresh file is preallocated with zeroes. A torn header is not a clean launch.
    if record.native.is_none()
        && record.panics.is_empty()
        && (bytes.len() != SLOTS * PANIC_BYTES || bytes.iter().any(|&b| b != 0))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(record)
}

#[cfg(test)]
mod tests;
