//! Read attributable daily files, matching the live tail on the writer's original clock.

use super::clock::{self, Period};
use super::limit::{self, Pending, Priority, Timing};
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
    request: &'a LogRequest,
    source: Source,
    evidence: &'a Evidence<'a>,
    marker: Option<&'a str>,
    attached: Option<u64>,
    budget: usize,
    last_position: Option<i64>,
    receipt_anchor: bool,
    periods: Vec<Period>,
    memory: Vec<CopyLine>,
}

impl Selection<'_> {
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
        if self.last_position.is_none_or(|last| time.position >= last) {
            self.last_position = Some(time.position);
            notes.last_ms = Some(time.display);
            if time.position > self.evidence.window.to {
                notes.ahead_ms = Some(time.position.saturating_sub(self.evidence.window.to));
            }
        }
        rows.retain(time, priority, writer, fields, message, self.budget, notes);
    }

    /// A matching receipt anchors even a quiet file. A ring-only row proves no disk offset.
    fn receipt_shift(
        &self,
        file: &Path,
        midnight: i64,
        allowed: &[Span],
        start: i64,
    ) -> io::Result<Option<i64>> {
        let mut stamps = std::collections::HashMap::<_, Vec<_>>::new();
        for row in &self.memory {
            if allowed.iter().any(|span| span.contains(row.at))
                && row.stamp.div_euclid(DAY) == midnight.div_euclid(DAY)
            {
                stamps.entry(row.stamp).or_default().push(row);
            }
        }
        let Some(first) = stamps.keys().min() else {
            return Ok(None);
        };
        let mut notes = Notes::default();
        let mut snapshot =
            read::Snapshot::open(file, first.rem_euclid(DAY), Some(start), &mut notes)?;
        let mut shift = None;
        snapshot.visit(&mut notes, |_, time, line, _| {
            let stamp = midnight.saturating_add(time);
            if let Some(rows) = stamps.get(&stamp) {
                if let Some(row) = rows
                    .iter()
                    .find(|row| line.and_then(|s| s.get(13..)) == Some(row.fields.as_str()))
                {
                    shift = Some(stamp.saturating_sub(row.at));
                }
            }
        })?;
        Ok(shift)
    }

    /// Relative time is anchored on the last complete pre-restart row. Its display
    /// stays on the core's raw clock and the collector still reports an unmeasured offset.
    fn latest_owned(
        &self,
        file: &Path,
        label: &str,
        start: i64,
        notes: &mut Notes,
    ) -> io::Result<Option<i64>> {
        // A feed publishes its boundary before appending. Check it after the tail
        // read so a feed started during that read cannot supply the old clock.
        let latest = read::latest(file, start, notes)?;
        if self.evidence.ended {
            let name = file
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(io::ErrorKind::InvalidData)?;
            let (from, prefix) = match self.evidence.bounds(name, label, Some(start)) {
                Ok(bounds) => bounds,
                Err(reason) => {
                    notes.ownership_unproven = true;
                    notes.skipped_days.push(reason);
                    return Ok(None);
                }
            };
            if from != 0 || prefix.is_some() {
                let end = prefix.unwrap_or(u64::MAX);
                if from >= end {
                    return Err(io::ErrorKind::NotFound.into());
                }
                let mut snapshot = read::Snapshot::open(file, 0, Some(start), notes)?;
                let mut last = None;
                snapshot.visit(&mut Notes::default(), |offset, time, line, _| {
                    if offset >= from
                        && line.is_some_and(|s| offset.saturating_add(s.len() as u64) < end)
                    {
                        last = Some(time);
                    }
                })?;
                return last.map(Some).ok_or_else(|| io::ErrorKind::NotFound.into());
            }
        }
        Ok(latest)
    }

    /// Prefer a joined receipt across all names and days of the same launch.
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
                Some((label, allowed, allowed.iter().max_by_key(|part| part.to)?))
            })
            .collect();
        writers.sort_by_key(|(_, _, span)| std::cmp::Reverse(span.to));
        let mut fallback: Option<(i64, Period)> = None;
        for (label, allowed, run) in writers {
            let Some(start) = self.evidence.launch_start(run.to) else {
                continue;
            };
            if fallback.is_some_and(|(anchor, _)| anchor != start) {
                break;
            }
            if self.evidence.later_launch(start, self.source, label) {
                block.notes.ownership_unproven = true;
                block.notes.skipped_days.push(Reason::UnknownWriter);
                return None;
            }
            let first = start
                .max(self.evidence.window.from)
                .saturating_add(i64::from(MIN_OFFSET_SECS) * 1000)
                .div_euclid(DAY);
            let last = run
                .to
                .saturating_add(i64::from(MAX_OFFSET_SECS) * 1000)
                .div_euclid(DAY);
            let utc = Span {
                from: start.max(self.evidence.window.from),
                to: run.to,
            };
            for day in (first..=last).rev() {
                let midnight = day.saturating_mul(DAY);
                let file = path(dir, midnight, label);
                match self.receipt_shift(&file, midnight, allowed, start) {
                    Ok(Some(shift)) => {
                        self.receipt_anchor = true;
                        let utc = Span {
                            to: self.evidence.window.to,
                            ..utc
                        };
                        self.periods.push(Period { utc, shift });
                        return Some(start);
                    }
                    Ok(None) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        read_error(e, block);
                        return None;
                    }
                }
                if fallback.is_some() {
                    continue;
                }
                match self.latest_owned(&file, label, start, &mut block.notes) {
                    Ok(Some(time)) => {
                        let shift = midnight.saturating_add(time).saturating_sub(run.to);
                        fallback = Some((start, Period { utc, shift }));
                        if self.memory.is_empty() {
                            break;
                        }
                    }
                    Ok(None) => found = true,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        read_error(e, block);
                        return None;
                    }
                }
            }
            if fallback.is_some() && self.memory.is_empty() {
                break;
            }
        }
        if let Some((start, period)) = fallback {
            self.periods.push(period);
            return Some(start);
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
        for (name, allowed) in files {
            let conflicts = self.evidence.conflicts(self.source, &name, self.request);
            let mut high = None;
            let window = self.evidence.window;
            let mut scan = window;
            let mut periods = self.periods.clone();
            let next = self.evidence.next_owner(&name);
            if self.evidence.ended
                && launch.is_none()
                && self.source != Source::Terminal
                && allowed.iter().any(|s| s.contains(window.to))
            {
                if let Some(last) = periods.last_mut() {
                    scan.to = window.to.saturating_add(clock::REMAINDER_MS);
                    last.utc.to = scan.to;
                }
            }
            for day in clock::days(&periods) {
                let required = day.periods.iter().any(|period| {
                    allowed
                        .iter()
                        .any(|span| period.utc.intersect(*span).is_some())
                });
                if !required && (self.source == Source::Terminal || launch.is_some()) {
                    continue;
                }
                let mut proven_from = None;
                let file = path(dir, day.midnight, &name);
                let mut order = clock::Order::default();
                let mut snapshot =
                    match read::Snapshot::open(&file, day.since(), launch, &mut block.notes) {
                        Ok(snapshot) => snapshot,
                        Err(e) if !required && e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => {
                            read_error(e, block);
                            continue;
                        }
                    };
                let (from, prefix) = if self.source != Source::Terminal && self.evidence.ended {
                    let Some(basename) = file.file_name().and_then(|n| n.to_str()) else {
                        block.notes.skipped_days.push(Reason::ReadError);
                        continue;
                    };
                    match self.evidence.bounds(basename, &name, launch) {
                        Ok(bounds) => bounds,
                        Err(reason) => {
                            block.notes.skipped_days.push(reason);
                            continue;
                        }
                    }
                } else {
                    (0, None)
                };
                if day.repeats() {
                    let result = snapshot.visit(&mut Notes::default(), |offset, time, _, _| {
                        if offset >= from && prefix.is_none_or(|end| offset < end) {
                            order.observe(offset, day.midnight.saturating_add(time), &day.periods);
                        }
                    });
                    if let Err(e) = result {
                        read_error(e, block);
                        continue;
                    }
                }
                let result = snapshot.visit(&mut block.notes, |offset, time, line, notes| {
                    if offset < from {
                        return;
                    }
                    if let Some(end) = prefix {
                        if offset >= end {
                            return;
                        }
                        // A torn final row may have acquired its newline from the next writer.
                        if line.is_some_and(|s| offset.saturating_add(s.len() as u64) >= end) {
                            notes.incomplete += 1;
                            return;
                        }
                    }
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
                        clock::disk_time(&day.periods, stamp, joined, &order, offset, scan)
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
                    if launch.is_none() {
                        clock::observe(&mut high, at, window, notes);
                    }
                    if !in_period {
                        return;
                    }
                    let tail = at > window.to;
                    if tail
                        && ((prefix.is_none() && next.is_some_and(|start| at >= start))
                            || conflicts.iter().any(|c| c.covers(stamp, None)))
                    {
                        notes.unresolved_near_window += 1;
                        return;
                    }
                    let Some(writer) = allowed.iter().find(|span| span.contains(at.min(window.to)))
                    else {
                        if self.source == Source::Terminal {
                            self.evidence.uncovered(at, notes);
                        } else {
                            notes.outside_writer += 1;
                        }
                        return;
                    };
                    let matched = matched
                        .unwrap_or_else(copy)
                        .filter(|&i| self.memory[i].at == at);
                    if matched.is_some() && !conflicts.is_empty() {
                        proven_from = self.evidence.opened(self.source, &name, at);
                    }
                    if conflicts.iter().any(|c| c.covers(stamp, proven_from)) {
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
                });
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
    if n.unresolved_near_window != 0 {
        return CoverageState::Cut;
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
        return if n.outside_writer > 0 {
            CoverageState::Cut
        } else {
            CoverageState::NoLines
        };
    }
    if n.incomplete + n.unlabelled + n.malformed + n.outside_writer != 0
        || n.join_unproven
        || n.between_launches.is_some()
        || n.ownership_unproven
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
    mut progress: impl FnMut(usize, usize, Option<Vec<LogBlock>>),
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
        let unresolved_near_window = core.map_or(0, |core| {
            clock::align(&mut periods, core, evidence.live, evidence.earlier_launch())
        });
        let mut selection = Selection {
            source,
            evidence: &evidence,
            periods,
            memory: Vec::new(),
            marker: marker.as_deref(),
            attached: request.attached.map(|a| a.uid),
            request,
            last_position: None,
            receipt_anchor: false,
            budget,
        };
        let mut block = LogBlock {
            source,
            state: CoverageState::Whole,
            notes: Notes {
                offset_secs,
                unresolved_near_window,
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
        if offset_secs.is_none() && !selection.receipt_anchor {
            // Start a separate comparison on the receipt scale if no disk join exists.
            selection.last_position = None;
        }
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
                block.notes.skipped_days.clear();
            }
        }
        // Keep source failures and disabled streams visible even if the log also hit the cap.
        if block.state == CoverageState::Whole && block.notes.read_limit {
            block.state = CoverageState::Cut;
            block.notes.size_only = true;
        }
        raw.push((block, rows));
        // Share the reserve too, so selecting many noisy cores does not multiply cleaner work.
        limit::fit(&mut raw, budget.saturating_mul(2));
        progress(raw.len(), 2 * total, None);
    }
    let mut blocks = Vec::new();
    let mut last_preview = None;
    for (mut block, rows) in raw {
        let rows = rows.clean(&mut block, budget, &mut clean);
        blocks.push((block, rows));
        limit::fit(&mut blocks, budget);
        // Later sources can change earlier cuts. Never publish the pre-fit records.
        let partial = (blocks.len() < total
            && prefix_due(&mut last_preview, std::time::Instant::now()))
        .then(|| limit::finish(blocks.clone()));
        progress(total + blocks.len(), 2 * total, partial);
    }
    limit::finish(blocks)
}

/// Keep polling commands at every boundary but copy large cleaned prefixes at most twice a second.
pub(super) fn prefix_due(last: &mut Option<std::time::Instant>, now: std::time::Instant) -> bool {
    if last.is_some_and(|then| now.duration_since(then) < std::time::Duration::from_millis(500)) {
        return false;
    }
    *last = Some(now);
    true
}
