//! Locate a bounded suffix backwards, then stream it in writer order to the cleaner.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use super::Notes;

const BLOCK: usize = 64 * 1024;
const MAX_SCAN: u64 = 128 * 1024 * 1024;
const MAX_LINE: u64 = 8 * 1024 * 1024;

/// Require a tab immediately after the dated writer's clock.
fn millis(line: &[u8]) -> Option<i64> {
    (line.get(12) == Some(&b'\t')).then(|| clock_ms(&line[..12]))?
}

/// Milliseconds since midnight for either a dated writer stamp or a core message stamp.
pub(in crate::problem_report) fn clock_ms(clock: &[u8]) -> Option<i64> {
    let [a, b, b':', c, d, b':', e, f, b'.', g, h, i] = clock else {
        return None;
    };
    let digit = |v: &u8| v.is_ascii_digit().then(|| i64::from(*v - b'0'));
    let hour = digit(a)? * 10 + digit(b)?;
    let minute = digit(c)? * 10 + digit(d)?;
    let second = digit(e)? * 10 + digit(f)?;
    let fraction = digit(g)? * 100 + digit(h)? * 10 + digit(i)?;
    (hour < 24 && minute < 60 && second < 60)
        .then_some(((hour * 60 + minute) * 60 + second) * 1000 + fraction)
}

/// A late old row is not a boundary. Require four consecutive wholly older blocks.
fn start(file: &mut File, end: u64, since: i64, notes: &mut Notes) -> io::Result<u64> {
    let mut buffer = vec![0; BLOCK + 13];
    let floor = end.saturating_sub(MAX_SCAN);
    let mut pos = end;
    let mut older = 0;
    while pos > floor {
        let count = (pos - floor).min(BLOCK as u64) as usize;
        pos -= count as u64;
        // Include the byte before this block and any timestamp crossing its right edge.
        let before = usize::from(pos != 0);
        let after = (end - pos - count as u64).min(12) as usize;
        file.seek(SeekFrom::Start(pos - before as u64))?;
        let chunk = &mut buffer[..before + count + after];
        file.read_exact(chunk)?;
        let newest = chunk
            .split(|b| *b == b'\n')
            .skip(before)
            .filter_map(millis)
            .max();
        if newest.is_some_and(|t| t.div_euclid(1000) < since.div_euclid(1000)) {
            older += 1;
            if older == 4 {
                return Ok(pos);
            }
        } else {
            older = 0;
        }
    }
    notes.read_limit |= floor > 0;
    Ok(floor)
}

/// Check freshness on the opened file for both the anchor and subsequent unmeasured reads.
fn open(path: &Path, launch: Option<i64>) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::open(path)?;
    if let Some(start) = launch {
        let modified = file.metadata()?.modified()?;
        let age = modified
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        if age.as_millis() < start.max(0) as u128 {
            return Err(io::ErrorKind::NotFound.into());
        }
    }
    Ok(file)
}

/// Find the newest complete clock without assuming anything about the core's time zone.
pub(super) fn latest(path: &Path, launch: i64, notes: &mut Notes) -> io::Result<Option<i64>> {
    let mut file = open(path, Some(launch))?;
    let end = file.metadata()?.len();
    let floor = end.saturating_sub(MAX_SCAN);
    let mut pos = end;
    let mut buffer = vec![0; BLOCK];
    let mut newline = None;
    while pos > floor {
        let count = (pos - floor).min(BLOCK as u64) as usize;
        pos -= count as u64;
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buffer[..count])?;
        let starts = buffer[..count]
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, b)| **b == b'\n')
            .map(|(i, _)| pos + i as u64 + 1)
            .chain((pos == 0).then_some(0));
        for start in starts {
            if newline.is_some_and(|stop| stop >= start + 13) {
                let offset = (start - pos) as usize;
                let mut header = [0; 13];
                let bytes = if let Some(bytes) = buffer[..count].get(offset..offset + 13) {
                    bytes
                } else {
                    file.seek(SeekFrom::Start(start))?;
                    file.read_exact(&mut header)?;
                    &header
                };
                if let Some(time) = millis(bytes) {
                    // Milliseconds can invert within a second across producers.
                    return Ok(Some(
                        buffer[..offset]
                            .rsplit(|b| *b == b'\n')
                            .filter_map(millis)
                            .take_while(|t| t / 1000 == time / 1000)
                            .fold(time, i64::max),
                    ));
                }
            }
            newline = Some(start.saturating_sub(1));
        }
    }
    notes.read_limit |= floor > 0;
    Ok(None)
}

/// Both passes must read the same bytes even while the logger is appending.
pub(super) struct Snapshot {
    file: File,
    pos: u64,
    end: u64,
}

impl Snapshot {
    /// Locate the suffix once on the same handle used to read it.
    pub fn open(
        path: &Path,
        since: i64,
        launch: Option<i64>,
        notes: &mut Notes,
    ) -> io::Result<Self> {
        let mut file = open(path, launch)?;
        let end = file.metadata()?.len();
        let pos = start(&mut file, end, since, notes)?;
        Ok(Self { file, pos, end })
    }

    /// Pass the row's absolute byte offset to the visitor. A short read means truncation.
    pub fn visit(
        &mut self,
        notes: &mut Notes,
        mut take: impl FnMut(u64, i64, Option<&str>, &mut Notes),
    ) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(self.pos))?;
        let mut input = BufReader::with_capacity(BLOCK, (&mut self.file).take(self.end - self.pos));
        let mut pos = self.pos;
        if pos != 0 {
            pos += input.skip_until(b'\n')? as u64;
        }
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
            let offset = pos;
            pos += n as u64;
            if n == 0 {
                break;
            }
            let Some(raw) = line.strip_suffix(b"\n") else {
                if n as u64 == MAX_LINE {
                    notes.read_limit = true;
                    notes.malformed += 1;
                    pos += input.skip_until(b'\n')? as u64;
                    continue;
                }
                if line.len() == 12 {
                    line.push(b'\t');
                }
                if let Some(time) = millis(&line) {
                    take(offset, time, None, notes);
                } else {
                    notes.incomplete += 1;
                }
                break;
            };
            let Some(at) = millis(raw) else {
                notes.malformed += 1;
                continue;
            };
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            take(offset, at, Some(&String::from_utf8_lossy(raw)), notes);
        }
        if input.get_ref().limit() != 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}
