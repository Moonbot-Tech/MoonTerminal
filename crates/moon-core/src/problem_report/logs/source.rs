//! Read attributable daily files, matching the live tail on the writer's original clock.

use super::clock::{self, Period};
use super::limit::{self, Candidate, Pending, Priority, Timing};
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
struct Selection<'a, F> {
    clean: &'a mut F,
    cores: &'a [CoreSource],
    source: Source,
    evidence: &'a Evidence<'a>,
    marker: Option<&'a str>,
    attached: Option<u64>,
    budget: usize,
    last_position: Option<i64>,
    periods: Vec<Period>,
    memory: Vec<CopyLine>,
}

impl<F: FnMut(Source, &str) -> Option<String>> Selection<'_, F> {
    /// Unmeasured clocks use UTC receipts, retaining the wall stamp only for disk matching.
    fn memory(
        &mut self,
        core: Option<&CoreSource>,
        terminal: (&[LogLine], u64),
        notes: &mut Notes,
    ) {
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
                    row.recv_ms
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
            let (terminal, pushed) = terminal;
            let truncated = pushed > terminal.len().min(super::TERMINAL_TAIL) as u64;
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
                        truncated_start: index == 0 && truncated,
                    });
                }
            }
        }
    }

    /// Reject command fields before retaining text for cleaning or cuts.
    fn admit(
        &mut self,
        time: Timing,
        fields: &str,
        writer: Option<i64>,
        notes: &mut Notes,
        rows: &mut Pending<Candidate>,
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
        let attached = self
            .attached
            .is_some_and(|uid| self.source == Source::Core(uid));
        let marker = self.marker.is_some_and(|m| message.contains(m))
            && (attached
                || (self.source == Source::Terminal
                    && self.attached.is_some_and(|uid| names_core(message, uid))));
        let priority = if marker {
            Priority::Marker
        } else if attached && time.position >= self.evidence.window.to.saturating_sub(300_000) {
            Priority::Recent
        } else {
            Priority::Ordinary
        };
        let line = format!("{}\t{fields}", applog::split_unix_ms(time.display).1);
        if self.last_position.is_none_or(|last| time.position >= last) {
            self.last_position = Some(time.position);
            notes.last_ms = Some(time.display);
        }
        rows.retain(time, priority, writer, line, self.budget, notes, |line| {
            (self.clean)(self.source, line)
        });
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
            if self.evidence.later_launch(start, self.source) {
                block.notes.ownership_unproven = true;
                block.notes.skipped_days.push(Reason::UnknownWriter);
                return None;
            }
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
    fn disk(
        &mut self,
        dir: &Path,
        label: &str,
        block: &mut LogBlock,
        rows: &mut Pending<Candidate>,
    ) {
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
        for (name, allowed) in files {
            let conflicts = self.evidence.conflicts(self.source, &name, self.cores);
            let mut high = None;
            let window = self.evidence.window;
            for day in clock::days(&self.periods) {
                if !day.periods.iter().any(|period| {
                    allowed
                        .iter()
                        .any(|span| period.utc.intersect(*span).is_some())
                }) {
                    continue;
                }
                let file = path(dir, day.midnight, &name);
                let mut order = clock::Order::default();
                let mut index = 0;
                if day.repeats() {
                    let result = read::visit(
                        &file,
                        day.since(),
                        launch,
                        &mut Notes::default(),
                        |time, _, _| {
                            index += 1;
                            order.observe(index, day.midnight.saturating_add(time), &day.periods);
                        },
                    );
                    if let Err(e) = result {
                        read_error(e, block);
                        continue;
                    }
                    index = 0;
                }
                let result = read::visit(
                    &file,
                    day.since(),
                    launch,
                    &mut block.notes,
                    |time, line, notes| {
                        index += 1;
                        let stamp = day.midnight.saturating_add(time);
                        let fields = line.and_then(|line| line.get(13..));
                        let copy = || {
                            self.memory
                                .iter()
                                .position(|m| m.stamp == stamp && Some(m.fields.as_str()) == fields)
                        };
                        let matched = (launch.is_some() || day.periods.len() > 1).then(copy);
                        let joined = matched.flatten().map(|i| self.memory[i].at);
                        let Some((at, in_period)) =
                            clock::disk_time(&day.periods, stamp, joined, &order, index, window)
                        else {
                            if fields.is_some() {
                                notes.unresolved_near_window += 1;
                            }
                            return;
                        };
                        let Some(fields) = fields else {
                            if in_period || launch.is_some() {
                                notes.incomplete += 1;
                            }
                            return;
                        };
                        clock::observe(&mut high, at, window, notes);
                        if !in_period {
                            return;
                        }
                        let Some(writer) = allowed.iter().find(|span| span.contains(at)) else {
                            if self.source == Source::Terminal {
                                self.evidence.uncovered(at, notes);
                            } else {
                                notes.outside_writer += 1;
                            }
                            return;
                        };
                        if conflicts.iter().any(|span| span.contains(stamp)) {
                            let reason = if self.source == Source::Terminal {
                                Reason::TerminalCollision
                            } else {
                                Reason::Shared
                            };
                            if !notes.skipped_days.contains(&reason) {
                                notes.skipped_days.push(reason);
                            }
                            notes.outside_writer += 1;
                            return;
                        }
                        let matched = matched
                            .unwrap_or_else(copy)
                            .filter(|&i| self.memory[i].at == at);
                        if let Some(i) = matched {
                            self.memory.remove(i);
                        }
                        let relative = launch.is_some() && matched.is_none();
                        notes.ownership_unproven |= relative;
                        self.admit(
                            Timing {
                                display: if relative { stamp } else { at },
                                position: at,
                                receipt: launch.is_some() && matched.is_some(),
                            },
                            fields,
                            Some(writer.from),
                            notes,
                            rows,
                        );
                    },
                );
                if let Err(e) = result {
                    read_error(e, block);
                }
            }
        }
    }
}

/// Match the feed's numeric core label as a separate token, outside quoted private names.
fn names_core(message: &str, uid: u64) -> bool {
    let mut text = message;
    loop {
        let (part, rest) = text.split_once('«').unwrap_or((text, ""));
        for (index, _) in part.match_indices("core") {
            if part[..index].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let Some(number) = part[index + 4..].strip_prefix([' ', '=']) else {
                continue;
            };
            let digits = number.trim_start_matches(|c: char| c.is_ascii_digit());
            if !digits.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                && number[..number.len() - digits.len()].parse::<u64>() == Ok(uid)
            {
                return true;
            }
        }
        let Some((_, tail)) = rest.split_once('»') else {
            return false;
        };
        text = tail;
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
fn state(block: &LogBlock, live: bool, disk_off: bool) -> CoverageState {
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
        || n.join_unproven
        || n.between_launches.is_some()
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
    terminal_memory: (&[LogLine], u64),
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
        let mut periods = clock::for_window(core, evidence.window, evidence.history_start(source));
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
            attached: request.attached.map(|a| a.uid),
            cores: &request.cores,
            clean: &mut clean,
            last_position: None,
            budget,
        };
        let mut block = LogBlock {
            source,
            state: CoverageState::Whole,
            notes: Notes {
                offset_secs,
                clock_shifted: selection
                    .periods
                    .iter()
                    .filter(|p| p.utc.intersect(evidence.window).is_some())
                    .any(|p| {
                        selection
                            .periods
                            .last()
                            .is_some_and(|last| last.shift != p.shift)
                    }),
                ..Default::default()
            },
            records: Vec::new(),
        };
        let mut rows = Pending::default();
        let all_off = evidence.logging(&mut block.notes);
        selection.memory(core, terminal_memory, &mut block.notes);
        selection.disk(dir, label, &mut block, &mut rows);
        // Only a missing prefix can hide evictions before the first recovered occurrence.
        block.notes.join_unproven = selection
            .memory
            .first()
            .is_some_and(|row| row.truncated_start);
        let disk_off = block.notes.last_ms.is_none() && all_off;
        for line in std::mem::take(&mut selection.memory) {
            selection.admit(
                Timing {
                    display: line.at,
                    position: line.at,
                    receipt: offset_secs.is_none(),
                },
                &line.fields,
                None,
                &mut block.notes,
                &mut rows,
            );
        }
        block.state = state(&block, evidence.live.is_some(), disk_off);
        if core.is_some_and(|c| !c.stream_on) {
            if block.state == CoverageState::Whole {
                block.state = CoverageState::Cut;
            } else if evidence.never_opened(source)
                && block.notes.last_ms.is_none()
                && block.notes.skipped_days == [Reason::UnknownWriter]
            {
                block.state = CoverageState::StreamOff;
            }
        }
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
