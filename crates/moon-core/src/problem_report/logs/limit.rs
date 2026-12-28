//! Bound retained text while the file streams in. Only the cleaner can admit a record.

use super::{CoverageState, LogBlock, Notes};
use std::collections::VecDeque;

const MESSAGE_BYTES: usize = 2048;

/// A complete cleaner result before any byte cuts. No raw record enters the trimming queues.
pub struct CleanRecord {
    pub at_ms: i64,
    pub text: String,
    pub dropped_bytes: usize,
    order: usize,
    protected: bool,
}

impl CleanRecord {
    /// Only a whole-record cleaner result can enter the byte limiter.
    pub(super) fn cleaned(
        at_ms: i64,
        protected: bool,
        clean: impl FnOnce() -> Option<String>,
    ) -> Option<Self> {
        Some(Self {
            at_ms,
            protected,
            text: clean()?,
            dropped_bytes: 0,
            order: 0,
        })
    }

    /// Count the separator as well as the UTF-8 bytes.
    pub(super) fn bytes(&self) -> usize {
        self.text.len() + 1
    }

    /// Keep both ends of a long message, including the TSV prefix outside the message cap.
    fn shorten(&mut self) {
        let start = self
            .text
            .splitn(4, '\t')
            .nth(3)
            .map_or(0, |m| self.text.len() - m.len());
        let len = self.text.len() - start;
        if len <= MESSAGE_BYTES {
            return;
        }
        let edge = (MESSAGE_BYTES - 32) / 2;
        let left = self.text.floor_char_boundary(start + edge);
        let right = self.text.ceil_char_boundary(self.text.len() - edge);
        self.dropped_bytes = right - left;
        self.text
            .replace_range(left..right, &format!("...[-{} B]...", self.dropped_bytes));
        self.text.shrink_to_fit();
    }
}

/// The removed interval may contain retained task lines.
#[derive(Debug)]
pub struct Omission {
    pub lines: usize,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Preserve both edges of ordinary activity independently of the protected rows.
#[derive(Default)]
pub(super) struct Pending {
    head: Vec<CleanRecord>,
    tail: VecDeque<CleanRecord>,
    protected: VecDeque<CleanRecord>,
    head_bytes: usize,
    tail_bytes: usize,
    bytes: usize,
    order: usize,
    memory_start: Option<usize>,
}

impl Pending {
    /// Only retained rows beyond this boundary count as memory coverage.
    pub fn begin_memory(&mut self) {
        self.memory_start = Some(self.order);
    }

    /// Bound a source while it streams in, before competing with other sources.
    pub fn push(&mut self, mut row: CleanRecord, cap: usize, notes: &mut Notes) {
        row.order = self.order;
        self.order += 1;
        row.shorten();
        self.bytes += row.bytes();
        if row.protected {
            self.protected.push_back(row);
        } else {
            self.tail_bytes += row.bytes();
            self.tail.push_back(row);
            // Once a gap exists, keep it contiguous instead of moving a later row across it.
            while notes.middle.is_none()
                && self
                    .tail
                    .front()
                    .is_some_and(|r| self.tail_bytes >= self.head_bytes + r.bytes())
            {
                let Some(first) = self.tail.pop_front() else {
                    break;
                };
                self.head_bytes += first.bytes();
                self.tail_bytes -= first.bytes();
                self.head.push(first);
            }
        }
        while self.bytes > cap {
            self.remove(notes);
        }
    }

    /// Cut at the inner edge of the larger half, then at the oldest protected edge.
    fn remove(&mut self, notes: &mut Notes) {
        let row = if self.head_bytes > self.tail_bytes {
            self.head.pop().inspect(|r| self.head_bytes -= r.bytes())
        } else if self.tail_bytes > 0 {
            self.tail
                .pop_front()
                .inspect(|r| self.tail_bytes -= r.bytes())
        } else {
            self.protected.pop_front()
        };
        if let Some(row) = row {
            self.bytes -= row.bytes();
            let gap = if row.protected {
                &mut notes.protected
            } else {
                &mut notes.middle
            };
            let lost = gap.get_or_insert(Omission {
                lines: 0,
                from_ms: row.at_ms,
                to_ms: row.at_ms,
            });
            lost.lines += 1;
            lost.from_ms = lost.from_ms.min(row.at_ms);
            lost.to_ms = lost.to_ms.max(row.at_ms);
        }
    }

    /// Restore file order even when two producers wrote within the same second.
    fn finish(mut self, mut block: LogBlock) -> LogBlock {
        self.head.extend(self.tail);
        self.head.extend(self.protected);
        self.head.sort_unstable_by_key(|r| r.order);
        block.notes.memory_lines = self.memory_start.map_or(0, |start| {
            self.head.iter().filter(|r| r.order >= start).count()
        });
        block.notes.shortened = self.head.iter().filter(|r| r.dropped_bytes != 0).count();
        if block.state == CoverageState::Whole
            && (block.notes.memory_lines != 0
                || block.notes.shortened != 0
                || block.notes.middle.is_some()
                || block.notes.protected.is_some())
        {
            block.state = CoverageState::Cut;
        }
        block.records = self.head;
        block
    }
}

/// Resolve competition between logs before the next file is opened. Reducing the largest
/// ordinary block first keeps a noisy source from evicting every quiet source.
pub(super) fn fit(blocks: &mut [(LogBlock, Pending)], cap: usize) {
    let mut total: usize = blocks.iter().map(|(_, rows)| rows.bytes).sum();
    while total > cap {
        let Some((block, rows)) =
            blocks
                .iter_mut()
                .filter(|(_, r)| r.bytes > 0)
                .max_by_key(|(_, r)| {
                    let ordinary = r.head_bytes + r.tail_bytes > 0;
                    (
                        ordinary,
                        if ordinary { r.bytes } else { 0 },
                        std::cmp::Reverse(r.protected.front().map(|line| line.at_ms)),
                    )
                })
        else {
            break;
        };
        let before = rows.bytes;
        rows.remove(&mut block.notes);
        total -= before - rows.bytes;
    }
    // A long list of noisy sources must not retain one full allocation per source.
    for (_, rows) in blocks {
        if rows.head.capacity() > 2 * rows.head.len() {
            rows.head.shrink_to_fit();
        }
        if rows.tail.capacity() > 2 * rows.tail.len() {
            rows.tail.shrink_to_fit();
        }
        if rows.protected.capacity() > 2 * rows.protected.len() {
            rows.protected.shrink_to_fit();
        }
    }
}

/// Finalize states only after the last source has claimed its share.
pub(super) fn finish(blocks: Vec<(LogBlock, Pending)>) -> Vec<LogBlock> {
    blocks
        .into_iter()
        .map(|(block, rows)| rows.finish(block))
        .collect()
}
