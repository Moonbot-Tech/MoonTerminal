//! Resolve daily files from trusted labels, then admit only records with matching evidence.

use super::limit::{self, CleanRecord, Pending};
use super::span::{self, DAY, Evidence, Span};
use super::{CoverageState, LogBlock, LogRequest, Notes, Reason, Source, clock, read};
use crate::applog::{self, LogLine};
use crate::db::ReportAxis;
use crate::problem_report::runs::PreviousRun;
use std::io;
use std::path::Path;

/// Inputs shared by every file of one source.
struct Selection<'a> {
    source: Source,
    label: &'a str,
    memory: &'a [LogLine],
    evidence: &'a Evidence<'a>,
    axis: ReportAxis,
    marker: Option<&'a str>,
    attached: bool,
    budget: usize,
}

impl Selection<'_> {
    /// Input traces and commands are outside the cleaner's remit.
    fn admit(
        &self,
        at: i64,
        line: &str,
        notes: &mut Notes,
        rows: &mut Pending,
        clean: &mut impl FnMut(Source, &str) -> Option<String>,
    ) {
        let mut fields = line.splitn(4, '\t').skip(2);
        let (Some(target), Some(message)) = (fields.next(), fields.next()) else {
            notes.malformed += 1;
            return;
        };
        if target == "core.cmd" || message.trim_start().starts_with("input-trace:") {
            notes.excluded += 1;
            return;
        }
        let protected = (self.attached && at >= self.evidence.window.to.saturating_sub(300_000))
            || self.marker.is_some_and(|m| line.contains(m));
        notes.last_ms = Some(notes.last_ms.map_or(at, |last| last.max(at)));
        if let Some(record) = CleanRecord::cleaned(at, protected, || clean(self.source, line)) {
            rows.push(record, self.budget, notes);
        } else {
            notes.cleaner_drops += 1;
        }
    }

    /// The daily prefix follows the writer's calendar. The bounds and writer facts are UTC.
    fn disk(
        &self,
        dir: &Path,
        block: &mut LogBlock,
        rows: &mut Pending,
        clean: &mut impl FnMut(Source, &str) -> Option<String>,
    ) {
        let window = self.evidence.window;
        let notes = &mut block.notes;
        let offset = i64::from(notes.offset_secs.unwrap_or_default()) * 1000;
        let first = window.from.saturating_add(offset).div_euclid(DAY);
        let last = window.to.saturating_add(offset).div_euclid(DAY);
        for day in first..=last {
            let midnight = day.saturating_mul(DAY);
            let from = midnight.saturating_sub(offset);
            let day = Span {
                from,
                to: from.saturating_add(DAY - 1),
            };
            let allowed = match self.evidence.allowed(self.source, self.label, day) {
                Ok(spans) => spans,
                Err(reason) => {
                    notes.skipped_days.push(reason);
                    continue;
                }
            };
            let date = applog::split_unix_ms(midnight).0;
            let file = dir.join(applog::file_name(&date, self.label));
            let result = read::visit(
                &file,
                window.from.saturating_sub(from),
                notes,
                |time, line, notes| {
                    let stamp = midnight.saturating_add(time);
                    let at = match self.source {
                        Source::Terminal => stamp,
                        Source::Core(uid) => self.axis.to_utc_ms(stamp, uid),
                    };
                    if !window.contains(at) {
                        return;
                    }
                    if !allowed.iter().any(|span| span.contains(at)) {
                        if self.source == Source::Terminal {
                            notes.unlabelled += 1;
                            notes.labelled_from = self.evidence.first_labelled();
                        } else {
                            notes.excluded += 1;
                        }
                        return;
                    }
                    if offset != 0 {
                        let mut corrected = applog::split_unix_ms(at).1;
                        if let Some(fields) = line.get(12..) {
                            corrected.push_str(fields);
                            self.admit(at, &corrected, notes, rows, clean);
                        }
                    } else {
                        self.admit(at, line, notes, rows, clean);
                    }
                },
            );
            if let Err(e) = result {
                if e.kind() == io::ErrorKind::WouldBlock
                    || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
                {
                    block.state = CoverageState::Busy;
                } else {
                    notes.skipped_days.push(match e.kind() {
                        io::ErrorKind::NotFound => Reason::Missing,
                        io::ErrorKind::PermissionDenied => Reason::Permission,
                        _ => Reason::ReadError,
                    });
                }
            }
        }
    }

    /// Both writers flush before publishing to their rings. Only append a strictly newer tail
    /// after a partial read. An unknown disk clock cannot be compared to the UTC ring.
    fn fallback(
        &self,
        notes: &mut Notes,
        rows: &mut Pending,
        clean: &mut impl FnMut(Source, &str) -> Option<String>,
    ) {
        let Some(live) = self.evidence.live else {
            return;
        };
        let last = notes.last_ms;
        if last.is_some() && notes.offset_secs.is_none() {
            return;
        }
        rows.begin_memory();
        let cap = if self.source == Source::Terminal {
            400
        } else {
            200
        };
        for row in self
            .memory
            .iter()
            .skip(self.memory.len().saturating_sub(cap))
        {
            let Some(at) = clock::parse(&row.ts) else {
                continue;
            };
            if !live.contains(at) || last.is_some_and(|t| at <= t) {
                continue;
            }
            let Some(time) = row.ts.get(11..) else {
                continue;
            };
            let text = row.msg.replace(['\r', '\n'], " ");
            let line = format!("{time}\t{}\t{}\t{text}", row.level, row.target);
            self.admit(at, &line, notes, rows, clean);
        }
    }
}

/// Prefer a known failure to a generic lack of rows. A partial day cannot claim full coverage.
fn state(block: &LogBlock, live: bool) -> CoverageState {
    if block.state != CoverageState::Whole {
        return block.state;
    }
    let n = &block.notes;
    if n.last_ms.is_none() {
        if n.unlabelled != 0 {
            return CoverageState::NotTaken(Reason::Unlabelled);
        }
        if let Some(reason) = n.skipped_days.iter().find(|r| **r != Reason::Missing) {
            return CoverageState::NotTaken(*reason);
        }
        if n.skipped_days.contains(&Reason::Missing) {
            return CoverageState::NotTaken(if live {
                Reason::Missing
            } else {
                Reason::NoRunLog
            });
        }
        return CoverageState::NoLines;
    }
    if n.incomplete + n.unlabelled + n.malformed + n.cleaner_drops + n.excluded != 0
        || n.read_limit
        || !n.skipped_days.is_empty()
    {
        CoverageState::Cut
    } else {
        CoverageState::Whole
    }
}

/// Collect in the requested order without consulting process state in fixture runs.
pub(super) fn collect_in(
    dir: &Path,
    request: &LogRequest,
    runs: &[PreviousRun],
    live: Option<&str>,
    terminal_memory: &[LogLine],
    budget: usize,
    mut clean: impl FnMut(Source, &str) -> Option<String>,
) -> Vec<LogBlock> {
    let evidence = Evidence::new(Span::window(request), runs, live);
    let marker = request.attached.map(|a| applog::task_marker(a.task));
    let mut blocks = Vec::new();
    for core in request
        .terminal
        .then_some(None)
        .into_iter()
        .chain(request.cores.iter().map(Some))
    {
        let source = core.map_or(Source::Terminal, |c| Source::Core(c.uid));
        let label = core.map_or("app", |c| c.label.as_str());
        let mut axis = ReportAxis::default();
        let offset_secs = if let Some(c) = core {
            clock::observe(&mut axis, c.uid, c.clock);
            axis.offset_secs(c.uid, request.until_utc_ms.div_euclid(1000))
        } else {
            Some(0)
        };
        let selection = Selection {
            source,
            label,
            evidence: &evidence,
            axis,
            memory: core.map_or(terminal_memory, |c| c.memory.as_slice()),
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
        let collision = evidence.live.is_some()
            && request.cores.iter().any(|other| {
                Source::Core(other.uid) != source && span::key(&other.label) == span::key(label)
            });
        if core.is_some_and(|c| !c.stream_on) {
            block.state = CoverageState::StreamOff;
        } else if evidence.disk_off() {
            block.state = CoverageState::DiskOff;
        } else if collision {
            block
                .notes
                .skipped_days
                .push(if source == Source::Terminal {
                    Reason::TerminalCollision
                } else {
                    Reason::Shared
                });
        } else {
            selection.disk(dir, &mut block, &mut rows, &mut clean);
        }
        if block.state != CoverageState::StreamOff {
            selection.fallback(&mut block.notes, &mut rows, &mut clean);
        }
        block.state = state(&block, evidence.live.is_some());
        blocks.push((block, rows));
        limit::fit(&mut blocks, budget);
    }
    limit::finish(blocks)
}
