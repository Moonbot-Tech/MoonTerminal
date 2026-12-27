//! Independent, incremental crash evidence. Native writes never wait on a panic hook.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

const PANIC_BYTES: usize = 8192;
const FIRST: u64 = 8;

/// Only fields reached before termination are present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Incident {
    pub at: i64,
    pub thread: Option<String>,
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
    panics: Mutex<PanicWriter>,
}

/// Only panic hooks use this lock. The fixed final region replaces a panic flood in place.
struct PanicWriter {
    file: File,
    count: u64,
    used: [usize; 9],
}

/// The header is self-contained even if symbolization never finishes.
fn heading(id: &str, at: i64, kind: &str, count: u64) -> String {
    format!("\nrun={id} utc={at} kind={kind} count={count}\n")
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
        let native = OpenOptions::new().append(true).open(path)?;
        Ok(Self {
            id: id.to_owned(),
            native,
            panics: Mutex::new(PanicWriter {
                file,
                count: 0,
                used: [0; 9],
            }),
        })
    }

    /// The POSIX handler borrows this append descriptor for the lifetime of the process.
    pub fn native_file(&self) -> (&str, &File) {
        (&self.id, &self.native)
    }

    /// Flush after recovery only. No panic lock is needed to flush an inode.
    pub(super) fn sync(&self) -> io::Result<()> {
        self.native.sync_data()
    }

    /// Record the fault before asking any system library for details.
    pub fn native(&self, at: i64, thread: u32, fault: Option<(u32, usize)>) {
        let mut line = heading(&self.id, at, "native", 0);
        line.push_str(&format!("thread={thread}\n"));
        if let Some((code, address)) = fault {
            line.push_str(&format!("code={code}\naddress={address}\n"));
        }
        let _ = (&self.native).write_all(line.as_bytes());
    }

    /// Append each native detail as it becomes available, without waiting for the dump.
    pub fn native_field(&self, key: &str, value: &str) {
        let _ = (&self.native).write_all(field(key, value, 2048).as_bytes());
    }

    /// Reserve a bounded region for later frames, keeping the first eight samples intact.
    pub fn panic(&self, at: i64, thread: &str, location: &str, text: &str) -> io::Result<u64> {
        let mut writer = self.panics.lock().unwrap_or_else(|e| e.into_inner());
        writer.count = writer.count.saturating_add(1);
        let count = writer.count;
        let index = (count - 1).min(FIRST) as usize;
        let mut line = heading(&self.id, at, "panic", count);
        line.push_str(&field("thread", thread, 256));
        line.push_str(&field("location", location, 1024));
        line.push_str(&field(
            "text",
            &crate::applog::redact::addresses(text),
            2048,
        ));
        writer.used[index] = line.len();
        let mut bytes = line.into_bytes();
        bytes.resize(PANIC_BYTES, b'\n');
        writer
            .file
            .seek(SeekFrom::Start((index * PANIC_BYTES) as u64))?;
        writer.file.write_all(&bytes)?;
        Ok(count)
    }

    /// A slow symbolizer may finish after a later panic replaced its slot.
    pub fn panic_details(&self, count: u64, process: Option<&str>, frames: &[String]) {
        let mut writer = self.panics.lock().unwrap_or_else(|e| e.into_inner());
        if count == 0 || count > FIRST && writer.count != count {
            return;
        }
        let index = (count - 1).min(FIRST) as usize;
        let used = writer.used[index];
        let mut details = process
            .map(|s| field("process", s, 512))
            .unwrap_or_default();
        for frame in frames {
            let line = field("frame", frame, 512);
            if used + details.len() + line.len() > PANIC_BYTES {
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

/// Read complete lines only. A torn last field cannot consume the earlier evidence.
pub(super) fn read(file: File, id: &str) -> Option<CrashRecord> {
    let mut bytes = Vec::new();
    file.take(128 * 1024).read_to_end(&mut bytes).ok()?;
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
                Some("kind=panic") if record.panics.len() <= FIRST as usize => {
                    let Some(count) = parts
                        .next()
                        .and_then(|s| s.strip_prefix("count="))
                        .and_then(|s| s.parse().ok())
                        .filter(|n| *n > record.count)
                    else {
                        continue;
                    };
                    record.count = count;
                    record.panics.push(event);
                    current = record.panics.last_mut();
                }
                _ => {}
            }
        } else if let Some(event) = current.as_deref_mut() {
            match key {
                "code" => event.code = Some(value.into()),
                "address" => event.address = Some(value.into()),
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
    (record.native.is_some() || !record.panics.is_empty()).then_some(record)
}
