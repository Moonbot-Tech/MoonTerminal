//! Locate a bounded suffix backwards, then stream it in writer order to the cleaner.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use super::Notes;

const BLOCK: usize = 64 * 1024;
const MAX_SCAN: u64 = 128 * 1024 * 1024;
const MAX_LINE: u64 = 8 * 1024 * 1024;

/// Milliseconds since midnight in the dated writer's fixed-width clock.
fn millis(line: &[u8]) -> Option<i64> {
    let [a, b, b':', c, d, b':', e, f, b'.', g, h, i, b'\t', ..] = line else {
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

/// Stop at an earlier second, since simultaneous producers can invert millisecond order.
fn start(file: &mut File, end: u64, since: i64, notes: &mut Notes) -> io::Result<u64> {
    let mut buffer = vec![0; BLOCK];
    let floor = end.saturating_sub(MAX_SCAN);
    let mut pos = end;
    while pos > floor {
        let count = (pos - floor).min(BLOCK as u64) as usize;
        pos -= count as u64;
        file.seek(SeekFrom::Start(pos))?;
        let chunk = &mut buffer[..count];
        file.read_exact(chunk)?;
        if let Some(first) = chunk.split(|b| *b == b'\n').skip(1).find_map(millis) {
            if first.div_euclid(1000) < since.div_euclid(1000) {
                return Ok(pos);
            }
        }
    }
    notes.read_limit |= floor > 0;
    Ok(floor)
}

/// Ignore growth past the initial EOF. A truncation during either pass is an I/O failure.
pub(super) fn visit(
    path: &Path,
    since: i64,
    notes: &mut Notes,
    mut take: impl FnMut(i64, &str, &mut Notes),
) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    let pos = start(&mut file, end, since, notes)?;
    file.seek(SeekFrom::Start(pos))?;
    let mut input = BufReader::with_capacity(BLOCK, file.take(end - pos));
    if pos != 0 {
        input.skip_until(b'\n')?;
    }
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let Some(raw) = line.strip_suffix(b"\n") else {
            if n as u64 == MAX_LINE {
                notes.read_limit = true;
                notes.malformed += 1;
                input.skip_until(b'\n')?;
                continue;
            }
            notes.incomplete += 1;
            break;
        };
        let Some(at) = millis(raw) else {
            notes.malformed += 1;
            continue;
        };
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        take(at, &String::from_utf8_lossy(raw), notes);
    }
    if input.get_ref().limit() != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}
