//! Discard whole raw rows under pressure, then apply exact byte cuts only to cleaned text.

use super::{CoverageState, LogBlock, Notes};
use std::collections::VecDeque;

const MESSAGE_BYTES: usize = 2048;

/// A report row can only come from the cleaner, never the raw retention queue.
pub struct CleanRecord {
    pub at_ms: i64,
    pub text: String,
    pub dropped_bytes: usize,
}

impl CleanRecord {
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

/// Recent context yields to the attached order's own evidence under either byte cap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Priority {
    Ordinary,
    Recent,
    Marker,
}

/// Metadata stays attached across both passes, including a merge with older ring rows.
struct Row<T> {
    at_ms: i64,
    writer_start: i64,
    priority: Priority,
    memory: bool,
    payload: T,
    order: usize,
    bytes: usize,
}

/// Preserve both edges of ordinary activity independently of the protected rows.
pub(super) struct Pending<T = CleanRecord> {
    head: Vec<Row<T>>,
    tail: VecDeque<Row<T>>,
    recent: VecDeque<Row<T>>,
    markers: VecDeque<Row<T>>,
    head_bytes: usize,
    tail_bytes: usize,
    bytes: usize,
    order: usize,
    cut: bool,
}

impl<T> Default for Pending<T> {
    /// Each pass balances its own head and tail, even after an earlier omission.
    fn default() -> Self {
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            recent: VecDeque::new(),
            markers: VecDeque::new(),
            head_bytes: 0,
            tail_bytes: 0,
            bytes: 0,
            order: 0,
            cut: false,
        }
    }
}

impl<T> Pending<T> {
    /// Bound a source while it streams in, before competing with other sources.
    fn push(&mut self, mut row: Row<T>, cap: usize, notes: &mut Notes) {
        row.order = self.order;
        self.order += 1;
        self.bytes += row.bytes;
        if row.priority == Priority::Marker {
            self.markers.push_back(row);
        } else if row.priority == Priority::Recent {
            self.recent.push_back(row);
        } else {
            self.tail_bytes += row.bytes;
            self.tail.push_back(row);
            while !self.cut
                && self
                    .tail
                    .front()
                    .is_some_and(|r| self.tail_bytes >= self.head_bytes + r.bytes)
            {
                let Some(first) = self.tail.pop_front() else {
                    break;
                };
                self.head_bytes += first.bytes;
                self.tail_bytes -= first.bytes;
                self.head.push(first);
            }
        }
        while self.bytes > cap {
            self.remove(notes);
        }
    }

    /// Cut the ordinary middle, then oldest context, then oldest task markers.
    fn remove(&mut self, notes: &mut Notes) {
        let row = if self.head_bytes > self.tail_bytes {
            self.head.pop().inspect(|r| self.head_bytes -= r.bytes)
        } else if self.tail_bytes > 0 {
            self.tail
                .pop_front()
                .inspect(|r| self.tail_bytes -= r.bytes)
        } else {
            self.recent.pop_front().or_else(|| self.markers.pop_front())
        };
        if let Some(row) = row {
            self.bytes -= row.bytes;
            let gap = if row.priority == Priority::Ordinary {
                self.cut = true;
                &mut notes.middle
            } else {
                &mut notes.protected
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

    /// Restore writer order after keeping protected rows separately.
    fn ordered(mut self) -> Vec<Row<T>> {
        self.head.extend(self.tail);
        self.head.extend(self.recent);
        self.head.extend(self.markers);
        self.head
            .sort_unstable_by_key(|r| (r.writer_start, r.order));
        self.head
    }
}

impl Pending<String> {
    /// Raw text is never shortened or exposed, only discarded as a whole counted row.
    pub fn retain(
        &mut self,
        at_ms: i64,
        priority: Priority,
        writer: Option<i64>,
        line: String,
        budget: usize,
        notes: &mut Notes,
    ) {
        self.push(
            Row {
                at_ms,
                priority,
                writer_start: writer.unwrap_or_default(),
                memory: writer.is_none(),
                bytes: line.len() + 1,
                payload: line,
                order: 0,
            },
            budget.saturating_mul(2),
            notes,
        );
    }

    /// Interleave memory and disk without reordering simultaneous disk producers.
    pub fn clean(
        self,
        block: &mut LogBlock,
        cap: usize,
        clean: &mut impl FnMut(super::Source, &str) -> Option<String>,
    ) -> Pending {
        let mut rows = self.ordered();
        if rows.iter().any(|r| r.memory) {
            // Insert only missing ring rows. The relative order of disk lines is authoritative.
            let (mut disk, memory): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| !r.memory);
            for row in memory {
                let index = disk
                    .iter()
                    .rposition(|r| r.at_ms <= row.at_ms)
                    .map_or(0, |i| i + 1);
                disk.insert(index, row);
            }
            rows = disk;
        }
        let mut result = Pending::default();
        for row in rows {
            let Some(text) = clean(block.source, &row.payload) else {
                block.notes.cleaner_drops += 1;
                continue;
            };
            let mut record = CleanRecord {
                at_ms: row.at_ms,
                text,
                dropped_bytes: 0,
            };
            record.shorten();
            result.push(
                Row {
                    at_ms: row.at_ms,
                    writer_start: 0,
                    priority: row.priority,
                    memory: row.memory,
                    bytes: record.bytes(),
                    payload: record,
                    order: 0,
                },
                cap,
                &mut block.notes,
            );
        }
        result
    }
}

impl Pending {
    /// Only memory rows that survived both budgets count toward coverage.
    fn finish(self, mut block: LogBlock) -> LogBlock {
        let rows = self.ordered();
        block.notes.memory_lines = rows.iter().filter(|r| r.memory).count();
        block.records = rows.into_iter().map(|r| r.payload).collect();
        block.notes.shortened = block
            .records
            .iter()
            .filter(|r| r.dropped_bytes != 0)
            .count();
        if block.state == CoverageState::Whole
            && (block.notes.memory_lines != 0
                || block.notes.shortened != 0
                || block.notes.middle.is_some()
                || block.notes.protected.is_some())
        {
            block.state = CoverageState::Cut;
        }
        block
    }
}

/// Resolve competition between logs before the next file is opened. Reducing the largest
/// ordinary block first keeps a noisy source from evicting every quiet source.
pub(super) fn fit<T>(blocks: &mut [(LogBlock, Pending<T>)], cap: usize) {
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
                        !r.recent.is_empty(),
                        std::cmp::Reverse(
                            r.recent
                                .front()
                                .or_else(|| r.markers.front())
                                .map(|line| line.at_ms),
                        ),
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
        for queue in [&mut rows.recent, &mut rows.markers] {
            if queue.capacity() > 2 * queue.len() {
                queue.shrink_to_fit();
            }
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
