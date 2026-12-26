//! Trades of one file put in the order of time.
//!
//! Most files are in that order already, and then nothing is done but to look. Three things break
//! it. Older files of Gate (up to November 2022) and Bybit (up to 2021) run backwards from their
//! last trade to their first. Where Gate moved its spot trades to another system, on 5 June 2025,
//! every coin's file steps back an hour once and goes over it again with the trades of the other.
//! And a backwards file of Gate may have a few thousand trades of another day in its middle, a
//! million rows from their place (BTC_USDT futures, August 2022).
//!
//! So a file goes through a buffer that is sorted when it is full, and the half that can no longer
//! change is let out: a trade may be out of its place by [`WINDOW`] others. A backwards file cannot
//! be let out before its end; it goes to a temporary file in sorted blocks, which are then merged,
//! wherever its trades were.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use moon_tape_model::tape::{Side, Tick};

use super::BulkError;
use super::rows::Row;
use super::web::Halt;

/// How many others a trade may be out of its place by in a file that runs forwards. The hour of
/// June 2025 was 20 000 trades of BTC_USDT; the buffer takes 10 MB.
pub(super) const WINDOW: usize = 1 << 17;

/// Rows of a block held in memory while the blocks are merged.
const MERGED: usize = 1 << 12;

/// Takes the trades in order: a part of them and the last millisecond that is whole with it.
pub(super) type Out<'a> = dyn FnMut(&[Row], i64) -> Result<(), Halt> + 'a;

/// The buffer of one file.
pub(super) struct Order<'a> {
    temp: &'a Path,
    window: usize,
    buffer: Vec<Row>,
    /// The size of the buffer at which it is looked at next.
    full: usize,
    /// Whether the file runs backwards, once it has been seen.
    backwards: Option<bool>,
    /// The last millisecond let out.
    through_ms: i64,
    spill: Option<Spill>,
}

/// The millisecond a trade is of.
fn ms(row: &Row) -> i64 {
    row.tick.time_ms as i64
}

/// The place of a trade: by time, and by the exchange's number within a millisecond.
fn place(row: &Row) -> (i64, u64) {
    (ms(row), row.id.unwrap_or(0))
}

/// The first place from `from` on where one millisecond ends and another begins.
fn edge(rows: &[Row], from: usize) -> Option<usize> {
    (from.max(1)..rows.len()).find(|&at| ms(&rows[at - 1]) != ms(&rows[at]))
}

impl<'a> Order<'a> {
    /// Args:
    ///     temp: Where the temporary file of a backwards one goes.
    ///     window: [`WINDOW`]; tests take less.
    pub fn new(temp: &'a Path, window: usize) -> Self {
        Self {
            temp,
            window,
            buffer: Vec::new(),
            full: 2 * window,
            backwards: None,
            through_ms: i64::MIN,
            spill: None,
        }
    }

    /// Take the file's next trade and let out what is settled by it.
    pub fn push(&mut self, row: Row, out: &mut Out<'_>) -> Result<(), Halt> {
        self.buffer.push(row);
        if self.buffer.len() < self.full {
            return Ok(());
        }
        if self.sort()? {
            let spill = match &mut self.spill {
                Some(spill) => spill,
                none => none.insert(Spill::new(self.temp).map_err(disk)?),
            };
            spill.write(&self.buffer).map_err(disk)?;
            self.buffer.clear();
        } else if let Some(cut) = edge(&self.buffer, self.window) {
            // A millisecond is never cut in two: one that fills the buffer waits for more room.
            self.through_ms = ms(&self.buffer[cut]) - 1;
            out(&self.buffer[..cut], self.through_ms)?;
            self.buffer.drain(..cut);
        }
        self.full = (self.buffer.len() + self.window).max(2 * self.window);
        Ok(())
    }

    /// Put the buffer in order, trades of one millisecond as the exchange had them.
    ///
    /// Returns:
    ///     Whether the file runs backwards.
    fn sort(&mut self) -> Result<bool, Halt> {
        let (first, last) = match &self.buffer[..] {
            [first, .., last] => (ms(first), ms(last)),
            _ => (0, 0),
        };
        let backwards = *self.backwards.get_or_insert(first > last);
        if backwards {
            self.buffer.reverse();
        }
        // Stable, and one pass over what is in order already.
        self.buffer.sort_by_key(place);
        let late = |row: &Row| ms(row) <= self.through_ms;
        if self.buffer.first().is_some_and(late) {
            return Err(Halt::Damaged("its trades are out of order".into()));
        }
        Ok(backwards)
    }

    /// The file has ended: let out the rest, the last of it whole up to `end_ms`.
    pub fn finish(mut self, end_ms: i64, out: &mut Out<'_>) -> Result<(), Halt> {
        self.sort()?;
        let Some(mut spill) = self.spill else {
            return out(&self.buffer, end_ms);
        };
        if !self.buffer.is_empty() {
            spill.write(&self.buffer).map_err(disk)?;
        }
        let (mut part, mut full) = (self.buffer, 2 * self.window);
        part.clear();
        // The next row of every block; of the same place the later block comes first, as the file
        // runs backwards.
        let mut next = BinaryHeap::new();
        for block in 0..spill.blocks.len() {
            let row = spill.next(block).map_err(disk)?;
            next.extend(row.map(|row| (Reverse((place(&row), Reverse(block))), Held(row))));
        }
        while let Some((Reverse((_, Reverse(block))), Held(row))) = next.pop() {
            part.push(row);
            let row = spill.next(block).map_err(disk)?;
            next.extend(row.map(|row| (Reverse((place(&row), Reverse(block))), Held(row))));
            if part.len() >= full {
                if let Some(cut) = edge(&part, self.window) {
                    out(&part[..cut], ms(&part[cut]) - 1)?;
                    part.drain(..cut);
                }
                full = (part.len() + self.window).max(2 * self.window);
            }
        }
        out(&part, end_ms)
    }
}

/// A row carried along in the heap, which goes by its place alone.
struct Held(Row);

impl PartialEq for Held {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Held {}

impl PartialOrd for Held {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Held {
    fn cmp(&self, _: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

/// A failure of the temporary file ends the work: the next file would meet the same.
fn disk(error: std::io::Error) -> Halt {
    Halt::End(BulkError::Disk(error.to_string()))
}

/// Bytes of a row in the temporary file.
const BYTES: usize = 25;

/// A temporary file of sorted blocks, each read back from its beginning. The system deletes it with
/// its last handle, so it is gone even if the process is killed.
struct Spill {
    file: File,
    end: u64,
    blocks: Vec<Block>,
    bytes: Vec<u8>,
}

/// What is left of a block: a part in memory, the rest in the file.
struct Block {
    at: u64,
    rows: usize,
    held: VecDeque<Row>,
}

impl Spill {
    fn new(temp: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(temp)?;
        Ok(Self {
            file: tempfile::tempfile_in(temp)?,
            end: 0,
            blocks: Vec::new(),
            bytes: Vec::new(),
        })
    }

    /// Add a block. All of them are written before the first is read.
    fn write(&mut self, rows: &[Row]) -> std::io::Result<()> {
        self.bytes.clear();
        for Row { id, tick } in rows {
            // No exchange numbers a trade zero.
            self.bytes.extend_from_slice(&id.unwrap_or(0).to_le_bytes());
            self.bytes.extend_from_slice(&tick.time_ms.to_le_bytes());
            self.bytes.extend_from_slice(&tick.price.to_le_bytes());
            self.bytes.extend_from_slice(&tick.qty.to_le_bytes());
            self.bytes.push(u8::from(tick.side == Side::Sell));
        }
        self.file.write_all(&self.bytes)?;
        self.blocks.push(Block {
            at: self.end,
            rows: rows.len(),
            held: VecDeque::new(),
        });
        self.end += self.bytes.len() as u64;
        Ok(())
    }

    /// Take the next row of a block; `None` when it has no more.
    fn next(&mut self, block: usize) -> std::io::Result<Option<Row>> {
        let block = &mut self.blocks[block];
        if block.held.is_empty() && block.rows > 0 {
            let count = block.rows.min(MERGED);
            self.bytes.resize(count * BYTES, 0);
            self.file.seek(SeekFrom::Start(block.at))?;
            self.file.read_exact(&mut self.bytes)?;
            block.at += self.bytes.len() as u64;
            block.rows -= count;
            block.held.extend(self.bytes.chunks_exact(BYTES).map(row));
        }
        Ok(block.held.pop_front())
    }
}

/// A row out of its [`BYTES`].
fn row(bytes: &[u8]) -> Row {
    let eight = |at: usize| bytes[at..at + 8].try_into().expect("eight bytes");
    let four = |at: usize| bytes[at..at + 4].try_into().expect("four bytes");
    Row {
        id: Some(u64::from_le_bytes(eight(0))).filter(|&id| id > 0),
        tick: Tick {
            time_ms: f64::from_le_bytes(eight(8)),
            price: f32::from_le_bytes(four(16)),
            qty: f32::from_le_bytes(four(20)),
            side: match bytes[24] {
                0 => Side::Buy,
                _ => Side::Sell,
            },
        },
    }
}

#[cfg(test)]
mod tests;
