//! What has come of one file of an archive and is not proved whole yet.
//!
//! A file's checksum is known only at its end, and a print of a damaged one must not be stored, so
//! until then its prints wait here: a month of a busy market on the disk, one of a quiet market in
//! memory. The system deletes the file with its last handle, however the process ends.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use moon_market_record::fetch::bulk::Gap;
use moon_market_record::store::trade::{decode_prints, encode_prints};
use moon_tape_model::tape::Tick;
use tempfile::{SpooledTempFile, spooled_tempfile_in};

/// Bytes that are kept in memory: about six million prints.
const IN_MEMORY: usize = 32 << 20;

/// What was put in, in its order.
#[derive(Debug)]
pub(super) enum Entry {
    /// All the prints after the entry before, up to and with a millisecond.
    Prints { ticks: Vec<Tick>, through_ms: i64 },
    /// No prints to be had.
    Gap(Gap),
}

enum Mark {
    Prints { bytes: usize, through_ms: i64 },
    Gap(Gap),
}

pub(super) struct Spool {
    file: SpooledTempFile,
    marks: Vec<Mark>,
}

impl Spool {
    /// Args:
    ///     dir: Where its file goes once it is large.
    pub fn new(dir: &Path) -> Self {
        Self {
            file: spooled_tempfile_in(IN_MEMORY, dir),
            marks: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Add prints, ascending.
    pub fn push(&mut self, ticks: &[Tick], through_ms: i64) -> std::io::Result<()> {
        let packed = match ticks.is_empty() {
            true => String::new(),
            false => encode_prints(ticks),
        };
        self.file.write_all(packed.as_bytes())?;
        let bytes = packed.len();
        self.marks.push(Mark::Prints { bytes, through_ms });
        Ok(())
    }

    pub fn push_gap(&mut self, gap: Gap) {
        self.marks.push(Mark::Gap(gap));
    }

    /// Forget all of it.
    pub fn clear(&mut self) -> std::io::Result<()> {
        self.marks.clear();
        self.file.seek(SeekFrom::Start(0))?;
        self.file.set_len(0)
    }

    /// Hand all of it over in its order, and be empty after.
    pub fn drain<E>(
        &mut self,
        mut take: impl FnMut(Entry) -> Result<(), E>,
        broken: impl Fn(std::io::Error) -> E,
    ) -> Result<(), E> {
        self.file.seek(SeekFrom::Start(0)).map_err(&broken)?;
        let mut packed = String::new();
        for mark in std::mem::take(&mut self.marks) {
            take(match mark {
                Mark::Gap(gap) => Entry::Gap(gap),
                Mark::Prints { bytes, through_ms } => {
                    packed.clear();
                    let mut part = (&mut self.file).take(bytes as u64);
                    part.read_to_string(&mut packed).map_err(&broken)?;
                    let ticks = match packed.len() == bytes {
                        true if bytes == 0 => Some(Vec::new()),
                        true => decode_prints(&packed),
                        false => None,
                    };
                    let lost = || std::io::Error::other("the temporary file lost prints");
                    let ticks = ticks.ok_or_else(|| broken(lost()))?;
                    Entry::Prints { ticks, through_ms }
                }
            })?;
        }
        self.clear().map_err(&broken)
    }
}

#[cfg(test)]
mod tests;
