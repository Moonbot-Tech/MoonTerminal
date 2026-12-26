//! The lines of a compressed file, unpacked as it comes. Its checksum is looked at when the last
//! line has gone by.

use std::io::{BufRead, BufReader, Read, copy, sink};

use flate2::CrcReader;
use flate2::bufread::{DeflateDecoder, MultiGzDecoder};

use super::web::Halt;
use crate::fetch::venue_caps::ArchiveFormat;

/// Where a member's entry of the ZIP directory has its checksum, and how long the entry is at least.
const ENTRY_CRC: std::ops::Range<usize> = 16..20;
const ENTRY: usize = 46;
/// More than any archive's directory of one file.
const TAIL: u64 = 1 << 16;

/// Hand every line to `line`, without its end and with no empty ones; then check the file.
pub(super) fn each_line(
    format: ArchiveFormat,
    source: impl Read,
    line: impl FnMut(&str) -> Result<(), Halt>,
) -> Result<(), Halt> {
    let source = BufReader::with_capacity(1 << 18, source);
    match format {
        // Checks itself, member by member.
        ArchiveFormat::GzCsv => lines(MultiGzDecoder::new(source), line).map(drop),
        ArchiveFormat::ZipCsv => zipped(source, line),
    }
}

/// The one member of a ZIP. The archives are read front to back, so its directory, which has the
/// checksum, comes last; the header before the data may leave it out.
fn zipped(
    mut source: impl BufRead,
    line: impl FnMut(&str) -> Result<(), Halt>,
) -> Result<(), Halt> {
    let wrong = |what: &str| Halt::Damaged(what.into());
    let mut head = [0u8; 30];
    source.read_exact(&mut head)?;
    let word = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
    if head[..4] != *b"PK\x03\x04" || word(8) != 8 {
        return Err(wrong("not a deflated ZIP"));
    }
    let names = u64::from(word(26)) + u64::from(word(28));
    copy(&mut source.by_ref().take(names), &mut sink())?;
    let done = lines(CrcReader::new(DeflateDecoder::new(source)), line)?;
    let got = done.crc().sum();
    let mut tail = Vec::new();
    let rest = done.into_inner().into_inner();
    rest.take(TAIL).read_to_end(&mut tail)?;
    let is_entry = |bytes: &[u8]| bytes == b"PK\x01\x02";
    let at = tail.windows(4).position(is_entry);
    let entry = at.and_then(|at| tail.get(at..at + ENTRY));
    let entry = entry.ok_or_else(|| wrong("the ZIP has no directory"))?;
    let told = entry[ENTRY_CRC].iter().rev();
    if told.fold(0, |sum, &byte| sum << 8 | u32::from(byte)) != got {
        return Err(wrong("the checksum does not match"));
    }
    if tail.windows(4).filter(|bytes| is_entry(bytes)).count() != 1 {
        return Err(wrong("the ZIP has more than one file"));
    }
    Ok(())
}

/// Read a text to its end and give the reader back.
fn lines<R: Read>(text: R, mut line: impl FnMut(&str) -> Result<(), Halt>) -> Result<R, Halt> {
    let mut text = BufReader::with_capacity(1 << 18, text);
    let mut row = Vec::with_capacity(256);
    while text.read_until(b'\n', &mut row)? > 0 {
        let whole = std::str::from_utf8(&row).map_err(|_| Halt::Damaged("not a text".into()))?;
        let whole = whole.trim_start_matches('\u{feff}').trim();
        if !whole.is_empty() {
            line(whole)?;
        }
        row.clear();
    }
    Ok(text.into_inner())
}

#[cfg(test)]
mod tests;
