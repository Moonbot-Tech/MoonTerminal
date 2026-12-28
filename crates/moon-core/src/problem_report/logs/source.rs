//! Read attributable daily files, matching the live tail on the writer's original clock.

use super::clock::{self, Period};
use super::limit::{self, Pending, Priority};
use super::span::{DAY, Evidence, Span};
use super::{CoreSource, CoverageState, LogBlock, LogRequest, Notes, Reason, Source, read};
use crate::applog::{self, LogLine};
use crate::db::{MAX_OFFSET_SECS, MIN_OFFSET_SECS};
use crate::problem_report::runs::PreviousRun;
use std::io;
use std::path::{Path, PathBuf};

/// A ring occurrence is consumed by at most one disk row, even at equal milliseconds.
struct CopyLine {
    stamp: i64,
    at: i64,
    fields: String,
    /// Only the oldest row of a full copy can have a missing predecessor.
    truncated_start: bool,
}

/// Inputs shared by every file of one source.
struct Selection<'a> {
    source: Source,
    evidence: &'a Evidence<'a>,
    marker: Option<&'a str>,
    attached: bool,
    budget: usize,
    periods: Vec<Period>,
    memory: Vec<CopyLine>,
}

impl Selection<'_> {
    /// Select only this launch's ring. Without a clock measurement, receipt proves freshness
    /// but the original wall stamp is still the only clock that can be printed.
    fn memory(&mut self, core: Option<&CoreSource>, terminal: &[LogLine], notes: &mut Notes) {
        let Some(live) = self.evidence.live else {
            return;
        };
        if let Some(core) = core {
            for (index, row) in core
                .memory
                .iter()
                .skip(core.memory.len().saturating_sub(super::CORE_TAIL))
                .enumerate()
            {
                if !live.contains(row.recv_ms) {
                    continue;
                }
                let stamp = row.time_ms;
                let at = if self.periods.is_empty() {
                    stamp
                } else {
                    let Some(at) = clock::received(&self.periods, stamp, row.recv_ms, live) else {
                        notes.unresolved_near_window += 1;
                        continue;
                    };
                    at
                };
                let fields = applog::clock::core_fields(&row.msg);
                self.memory.push(CopyLine {
                    stamp,
                    at,
                    fields,
                    truncated_start: index == 0 && core.memory.len() >= super::CORE_TAIL,
                });
            }
        } else {
            for (index, line) in terminal
                .iter()
                .skip(terminal.len().saturating_sub(super::TERMINAL_TAIL))
                .enumerate()
            {
                let Some(at) = applog::clock::parse(&line.ts) else {
                    notes.malformed += 1;
                    continue;
                };
                if live.contains(at) {
                    self.memory.push(CopyLine {
                        stamp: at,
                        at,
                        fields: applog::clock::fields(line),
                        truncated_start: index == 0 && terminal.len() >= super::TERMINAL_TAIL,
                    });
                }
            }
        }
    }

    /// Reject command fields before retaining text for cleaning or cuts.
    fn admit(
        &mut self,
        at: i64,
        fields: &str,
        writer: Option<i64>,
        notes: &mut Notes,
        rows: &mut Pending<String>,
    ) {
        let mut parts = fields.splitn(3, '\t').skip(1);
        let (Some(target), Some(message)) = (parts.next(), parts.next()) else {
            notes.malformed += 1;
            return;
        };
        if target == "core.cmd" || message.trim_start().starts_with("input-trace:") {
            notes.commands += 1;
            return;
        }
        let end = self.periods.last().map_or(self.evidence.window.to, |p| {
            if notes.offset_secs.is_none() {
                p.utc.to.saturating_add(p.shift)
            } else {
                self.evidence.window.to
            }
        });
        let priority = if self.marker.is_some_and(|m| fields.contains(m)) {
            Priority::Marker
        } else if self.attached && at >= end.saturating_sub(300_000) {
            Priority::Recent
        } else {
            Priority::Ordinary
        };
        notes.last_ms = Some(notes.last_ms.map_or(at, |last| last.max(at)));
        let line = format!("{}\t{fields}", applog::split_unix_ms(at).1);
        rows.retain(at, priority, writer, line, self.budget, notes);
    }

    /// Search only the dated days a real core clock can reach. The newest complete stamp
    /// anchors a relative lookback, never a measured offset or a claim of full coverage.
    fn unmeasured(
        &mut self,
        dir: &Path,
        files: &[(String, Vec<Span>)],
        block: &mut LogBlock,
    ) -> Option<i64> {
        let mut found = false;
        let mut writers: Vec<_> = files
            .iter()
            .filter_map(|(label, allowed)| {
                Some((label, allowed.iter().max_by_key(|part| part.to)?))
            })
            .collect();
        writers.sort_by_key(|(_, span)| std::cmp::Reverse(span.to));
        for (label, run) in writers {
            let Some(start) = self.evidence.launch_start(run.to) else {
                continue;
            };
            let first = run
                .from
                .saturating_add(i64::from(MIN_OFFSET_SECS) * 1000)
                .div_euclid(DAY);
            let last = run
                .to
                .saturating_add(i64::from(MAX_OFFSET_SECS) * 1000)
                .div_euclid(DAY);
            for day in (first..=last).rev() {
                let midnight = day.saturating_mul(DAY);
                match read::latest(&path(dir, midnight, label), start, &mut block.notes) {
                    Ok(Some(time)) => {
                        let stamp = midnight.saturating_add(time);
                        let shift = stamp.saturating_sub(run.to);
                        let utc = Span {
                            from: start.max(self.evidence.window.from),
                            to: run.to,
                        };
                        self.periods.push(Period { utc, shift });
                        return Some(start);
                    }
                    Ok(None) => found = true,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        read_error(e, block);
                        return None;
                    }
                }
            }
        }
        if !found && !files.is_empty() {
            block.notes.skipped_days.push(Reason::Missing);
        }
        None
    }

    /// Resolve owners before opening any candidate. Labels from a request alone prove nothing.
    fn disk(&mut self, dir: &Path, label: &str, block: &mut LogBlock, rows: &mut Pending<String>) {
        let mut files = Vec::new();
        for name in self.evidence.labels(self.source, label) {
            match self.evidence.allowed(self.source, &name, &mut block.notes) {
                Ok(spans) => files.push((name, spans)),
                Err(reason) => block.notes.skipped_days.push(reason),
            }
        }
        let launch = if self.periods.is_empty() {
            self.unmeasured(dir, &files, block)
        } else {
            None
        };
        for (name, mut allowed) in files {
            // A new launch or a different writer can end the allowance inside a day.
            let mut periods = self.periods.clone();
            let mut cutoff = None;
            if let (Source::Core(uid), Some(last)) = (self.source, periods.last_mut()) {
                if last.utc.to > self.evidence.window.to {
                    let end = self.evidence.tail_end(uid, &name, last.utc.to);
                    cutoff = Some(end);
                    last.utc.to = end;
                    for writer in &mut allowed {
                        if writer.to == self.evidence.window.to {
                            writer.to = end;
                        }
                    }
                }
            }
            let mut high = None;
            for day in clock::days(&periods) {
                if !day.periods.iter().any(|period| {
                    allowed
                        .iter()
                        .any(|span| period.utc.intersect(*span).is_some())
                }) {
                    continue;
                }
                let file = path(dir, day.midnight, &name);
                let result = read::visit(
                    &file,
                    day.since(),
                    launch,
                    &mut block.notes,
                    |time, line, notes| {
                        let stamp = day.midnight.saturating_add(time);
                        let Some(fields) = line.get(13..) else { return };
                        // Only repeated wall times need a ring lookup before window filtering.
                        let copy = || {
                            self.memory
                                .iter()
                                .position(|m| m.stamp == stamp && m.fields == fields)
                        };
                        let matched = (day.periods.len() > 1).then(copy);
                        let joined = matched.flatten().map(|index| self.memory[index].at);
                        let (at, in_period) = clock::disk_time(
                            &day.periods,
                            stamp,
                            self.evidence.live,
                            &allowed,
                            joined,
                        );
                        if cutoff.is_some_and(|end| at > end) {
                            return;
                        }
                        clock::observe(&mut high, at, self.evidence.window, notes);
                        if !in_period {
                            return;
                        }
                        let Some(writer) = allowed.iter().find(|span| span.contains(at)) else {
                            if self.source == Source::Terminal {
                                notes.unlabelled += 1;
                                notes.labelled_from = self.evidence.first_labelled();
                            } else {
                                notes.outside_writer += 1;
                            }
                            return;
                        };
                        notes.ownership_unproven |= launch.is_some();
                        if let Some(index) = matched.unwrap_or_else(copy) {
                            self.memory.remove(index);
                        }
                        self.admit(
                            if launch.is_some() { stamp } else { at },
                            fields,
                            Some(writer.from),
                            notes,
                            rows,
                        );
                    },
                );
                if let Err(e) = result {
                    // A speculative fast-clock tail alone does not require tomorrow's file.
                    if e.kind() == io::ErrorKind::NotFound
                        && day
                            .periods
                            .iter()
                            .all(|p| p.utc.from > self.evidence.window.to)
                    {
                        continue;
                    }
                    read_error(e, block);
                }
            }
        }
    }
}

/// Construct only the same safe daily basename as the feed.
fn path(dir: &Path, midnight: i64, label: &str) -> PathBuf {
    dir.join(applog::file_name(&applog::split_unix_ms(midnight).0, label))
}

/// Busy files have a distinct retry state. Other failures still leave sibling days readable.
fn read_error(error: io::Error, block: &mut LogBlock) {
    if error.kind() == io::ErrorKind::WouldBlock
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
    {
        block.state = CoverageState::Busy;
    } else {
        block.notes.skipped_days.push(match error.kind() {
            io::ErrorKind::NotFound => Reason::Missing,
            io::ErrorKind::PermissionDenied => Reason::Permission,
            _ => Reason::ReadError,
        });
    }
}

/// A matched ring prefix connects recovered rows to disk. A full, unmatched
/// prefix cannot rule out eviction between the two sources.
fn state(block: &LogBlock, live: bool, disk_off: bool, memory_gap: bool) -> CoverageState {
    if block.state != CoverageState::Whole {
        return block.state;
    }
    let n = &block.notes;
    if disk_off {
        return CoverageState::DiskOff;
    }
    if n.last_ms.is_none() {
        if n.unlabelled != 0 {
            return CoverageState::NotTaken(Reason::Unlabelled);
        }
        if let Some(reason) = n.skipped_days.iter().find(|r| **r != Reason::Missing) {
            return CoverageState::NotTaken(*reason);
        }
        if n.skipped_days.contains(&Reason::Missing) && !live {
            return CoverageState::NotTaken(Reason::NoRunLog);
        }
        return CoverageState::NoLines;
    }
    if n.incomplete + n.unlabelled + n.malformed + n.outside_writer + n.unresolved_near_window != 0
        || memory_gap
        || n.ownership_unproven
        || n.read_limit
        || n.clock_ran_back
        || n.offset_secs.is_none()
        || n.disk_off_from.is_some()
        || !n.skipped_days.is_empty()
    {
        CoverageState::Cut
    } else {
        CoverageState::Whole
    }
}

/// Collect in the requested order without consulting process state in fixture runs.
pub(in crate::problem_report) fn collect_in(
    dir: &Path,
    request: &LogRequest,
    runs: &[PreviousRun],
    live: Option<&str>,
    terminal_memory: &[LogLine],
    budget: usize,
    mut clean: impl FnMut(Source, &str) -> Option<String>,
    mut progress: impl FnMut(usize, usize),
) -> Vec<LogBlock> {
    let evidence = Evidence::new(Span::window(request), runs, live);
    let marker = request.attached.map(|a| applog::task_marker(a.task));
    let mut raw = Vec::new();
    let total = request.cores.len() + usize::from(request.terminal);
    for core in request
        .terminal
        .then_some(None)
        .into_iter()
        .chain(request.cores.iter().map(Some))
    {
        let source = core.map_or(Source::Terminal, |c| Source::Core(c.uid));
        let label = core.map_or("app", |c| c.label.as_str());
        let mut periods = clock::periods(core, evidence.window);
        let offset_secs = periods.last().map(|p| (p.shift / 1000) as i32);
        if let Some(core) = core {
            clock::align(&mut periods, core, evidence.live);
        }
        let mut selection = Selection {
            source,
            evidence: &evidence,
            periods,
            memory: Vec::new(),
            marker: marker.as_deref(),
            attached: request
                .attached
                .is_some_and(|a| source == Source::Core(a.uid)),
            budget,
        };
        let mut block = LogBlock {
            source,
            state: CoverageState::Whole,
            notes: Notes {
                offset_secs,
                ..Default::default()
            },
            records: Vec::new(),
        };
        let mut rows = Pending::default();
        let all_off = evidence.logging(&mut block.notes);
        let mut disk_off = false;
        let mut memory_gap = false;
        if core.is_some_and(|c| !c.stream_on) {
            block.state = CoverageState::StreamOff;
        } else {
            selection.memory(core, terminal_memory, &mut block.notes);
            selection.disk(dir, label, &mut block, &mut rows);
            // Disk matching removes individual occurrences without reordering the rest.
            memory_gap = selection
                .memory
                .first()
                .is_some_and(|row| row.truncated_start);
            disk_off =
                block.notes.last_ms.is_none() && (all_off || block.notes.disk_off_from.is_some());
            for line in std::mem::take(&mut selection.memory) {
                selection.admit(line.at, &line.fields, None, &mut block.notes, &mut rows);
            }
        }
        block.state = state(&block, evidence.live.is_some(), disk_off, memory_gap);
        raw.push((block, rows));
        // Share the reserve too, so selecting many noisy cores does not multiply cleaner work.
        limit::fit(&mut raw, budget.saturating_mul(2));
        progress(raw.len(), 2 * total);
    }
    let mut blocks = Vec::new();
    for (mut block, rows) in raw {
        let rows = rows.clean(&mut block, budget, &mut clean);
        if block.state == CoverageState::Whole && block.notes.cleaner_drops != 0 {
            block.state = CoverageState::Cut;
        }
        blocks.push((block, rows));
        limit::fit(&mut blocks, budget);
        progress(total + blocks.len(), 2 * total);
    }
    limit::finish(blocks)
}
