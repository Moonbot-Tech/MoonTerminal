//! Intersect the requested interval with independent run and writer evidence.

use super::{LogRequest, Notes, Omission, Reason, Source, WINDOW_MS, clock};
use crate::applog::sanitize_label;
use crate::db::{MAX_OFFSET_SECS, MIN_OFFSET_SECS};
use crate::problem_report::runs::{self, Fact, PreviousRun, RunRecord, Verdict, WriterHistory};

pub(super) const DAY: i64 = 86_400_000;

/// Closed bounds keep the final crash record and the first line of a touching run.
#[derive(Clone, Copy)]
pub(super) struct Span {
    pub from: i64,
    pub to: i64,
}

impl Span {
    /// Clip to the report lookback even when a caller supplies a wider interval.
    pub fn window(request: &LogRequest) -> Self {
        let to = request.until_utc_ms;
        Self {
            from: to.saturating_sub(request.window_ms.clamp(0, WINDOW_MS)),
            to,
        }
    }

    /// Intersect without bridging a gap between launches.
    pub fn intersect(self, other: Self) -> Option<Self> {
        let from = self.from.max(other.from);
        let to = self.to.min(other.to);
        (from <= to).then_some(Self { from, to })
    }

    /// Both edges are part of the window.
    pub fn contains(self, at: i64) -> bool {
        (self.from..=self.to).contains(&at)
    }
}

/// A receipt can clear a past unmeasured writer, never an overlapping or measured one.
pub(super) struct Conflict {
    wall: Span,
    unknown_end: Option<i64>,
}

impl Conflict {
    /// Proof is local to this file and starts at the first matching ring occurrence.
    pub fn covers(&self, stamp: i64, proven_from: Option<i64>) -> bool {
        self.wall.contains(stamp)
            && !matches!((self.unknown_end, proven_from), (Some(end), Some(start)) if end < start)
    }
}

/// Missing writer pages cannot rule out a competing file.
fn complete(run: &RunRecord) -> bool {
    run.labels == 1 && (!run.facts.omitted || run.facts.writers == Some(WriterHistory::Complete))
}

/// Run intervals clipped to the requested window. The live id alone can extend a heartbeat.
pub(super) struct Evidence<'a> {
    pub window: Span,
    pub live: Option<Span>,
    next_launch: Option<i64>,
    later_live: Option<&'a str>,
    unreadable: Vec<i64>,
    pub ended: bool,
    incident: Option<&'a RunRecord>,
    history: Vec<(&'a RunRecord, i64)>,
    runs: Vec<(Span, &'a RunRecord)>,
}

impl<'a> Evidence<'a> {
    /// Use the watchdog's stamp for freezes and the fatal incident for crashes.
    pub fn new(window: Span, runs: &'a [PreviousRun], current: Option<&str>) -> Self {
        let mut live = None;
        let mut spans = Vec::new();
        let mut next_launch = None;
        let mut later_live = None;
        let mut unreadable = Vec::new();
        let mut ended = false;
        let mut incident = None;
        let mut history = Vec::new();
        for pair in runs {
            let start = pair
                .run
                .as_ref()
                .map(|r| r.start)
                .or_else(|| pair.id.split_once('-')?.0.parse().ok());
            if let Some(at) = start.filter(|at| *at > window.to) {
                next_launch = Some(next_launch.map_or(at, |old: i64| old.min(at)));
                if current == Some(pair.id.as_str()) {
                    later_live = Some(pair.id.as_str());
                }
            }
            let Some(run) = &pair.run else {
                let at = start.unwrap_or(i64::MAX);
                unreadable.push(at);
                continue;
            };
            let active = Some(pair.id.as_str()) == current;
            let to = if active {
                window.to
            } else {
                match runs::verdict(Some(run), pair.crash.as_ref()).verdict {
                    Verdict::Crash { at } | Verdict::Frozen { last_alive: at, .. } => {
                        if at == window.to {
                            incident = Some(run);
                        }
                        at
                    }
                    Verdict::None => run.last_alive,
                }
            };
            history.push((run, to.max(run.last_alive)));
            ended |= !active && run.labels == 1 && to == window.to && run.start <= to;
            if let Some(span) = window.intersect(Span {
                from: run.start,
                to,
            }) {
                if active && run.labels == 1 {
                    live = Some(span);
                }
                spans.push((span, run));
            }
        }
        spans.sort_by_key(|(span, _)| span.from);
        Self {
            window,
            live,
            next_launch,
            later_live,
            unreadable,
            ended: ended && live.is_none(),
            incident,
            history,
            runs: spans,
        }
    }

    /// Record the newest start of each logging state, including the state at the left edge.
    /// A legacy header without transitions still describes the whole launch.
    pub fn logging(&self, notes: &mut Notes) -> bool {
        let mut off = false;
        let mut on = false;
        for (span, run) in &self.runs {
            let changes = run.disk_changes.as_deref().unwrap_or_default();
            let mut enabled = changes
                .first()
                .map_or(run.disk_logging, |(_, value)| !value);
            let mut since = run.start;
            if enabled && off && run.start >= span.from {
                notes.disk_on_from = Some(run.start);
            }
            for &(at, value) in changes {
                if at > span.to {
                    break;
                }
                if at > span.from {
                    off |= !enabled;
                    on |= enabled;
                    if !enabled {
                        notes.disk_off_from = Some(since);
                    }
                }
                enabled = value;
                since = at;
                if enabled && span.contains(at) {
                    notes.disk_on_from = Some(at);
                }
            }
            on |= enabled;
            off |= !enabled;
            if !enabled {
                notes.disk_off_from = Some(since);
            }
            if changes.len() == 16 && changes.first().is_some_and(|(at, _)| *at > span.from) {
                // Older switches are no longer known.
                off = true;
                on = true;
                notes.read_limit = true;
            }
        }
        off && !on
    }

    /// The current label can differ from every file written before a crash.
    pub fn labels(&self, source: Source, fallback: &str) -> Vec<String> {
        let Source::Core(id) = source else {
            return vec!["app".into()];
        };
        let mut files = Vec::new();
        for (span, run) in &self.runs {
            for fact in &run.facts.entries {
                if let Fact::LogFile {
                    uid,
                    file,
                    from,
                    to,
                } = fact
                {
                    if *uid == id && *from <= span.to && to.is_none_or(|end| end >= span.from) {
                        files.push((*from, file));
                    }
                }
            }
        }
        files.sort_by_key(|(from, _)| *from);
        let mut labels = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (_, label) in files {
            if seen.insert(key(label)) {
                labels.push(label.clone());
            }
        }
        if labels.is_empty() {
            labels.push(fallback.to_owned());
        }
        labels
    }

    /// Short launches and crashes still describe the streams they actually opened.
    pub fn never_opened(&self, source: Source) -> bool {
        !self.runs.is_empty()
            && !self.unreadable.iter().any(|&at| self.window.contains(at))
            && self.runs.iter().all(|(_, r)| {
                complete(r)
                    && !r.facts.entries.iter().any(|f| {
                        matches!(f, Fact::LogFile { uid, from, to, .. }
                        if source == Source::Core(*uid) && *from <= self.window.to
                            && to.is_none_or(|end| end >= self.window.from))
                    })
            })
    }

    /// An uncovered stamp proves a downgrade only inside a known unlabelled launch.
    pub fn uncovered(&self, at: i64, notes: &mut Notes) {
        if self
            .runs
            .iter()
            .any(|(s, r)| r.labels == 0 && s.contains(at))
        {
            notes.unlabelled += 1;
            notes.labelled_from = self
                .runs
                .iter()
                .find_map(|(_, r)| (r.labels == 1 && r.start > at).then_some(r.start));
        } else if self.history.iter().any(|(_, end)| *end < at)
            && (self.history.iter().any(|(run, _)| run.start > at) || self.next_launch.is_some())
        {
            Omission::count(&mut notes.between_launches, at);
        } else {
            notes.outside_writer += 1;
        }
    }

    /// Retain the whole window so rows predating the first known writer are counted.
    pub fn history_start(&self, source: Source) -> i64 {
        let earliest = self
            .window
            .from
            .saturating_sub(i64::from(MAX_OFFSET_SECS - MIN_OFFSET_SECS) * 1000);
        self.history
            .iter()
            .flat_map(|(r, _)| &r.facts.entries)
            .filter_map(|fact| match fact {
                Fact::LogFile { uid, from, .. } if source == Source::Core(*uid) => Some(*from),
                _ => None,
            })
            .min()
            .unwrap_or(self.window.from)
            .clamp(earliest, self.window.from)
    }

    /// An initial live correction must leave earlier launches on their own clock.
    pub fn earlier_launch(&self) -> bool {
        self.runs.len() > 1
    }

    /// Relative wall-clock history cannot establish a second launch's UTC boundaries.
    pub fn launch_start(&self, end: i64) -> Option<i64> {
        self.runs
            .iter()
            .rev()
            .find_map(|(span, run)| (run.labels == 1 && span.contains(end)).then_some(run.start))
    }

    /// A later writer with no byte evidence can refresh the very file used as a clock anchor.
    pub fn later_launch(&self, start: i64, source: Source, name: &str) -> bool {
        let name = key(name);
        self.unreadable.iter().any(|&at| at > start)
            || self.history.iter().any(|(run, _)| {
                if self.ended && run.start > self.window.to && has_label(run, &name) {
                    return false;
                }
                (run.start > start && !complete(run))
                    || run.facts.entries.iter().any(|f| {
                        matches!(f,
                Fact::LogFile { uid, file, from, .. }
                if (run.start > start && (source == Source::Core(*uid) || key(file) == name))
                    || (source == Source::Core(*uid) && *from > self.window.to))
                    })
            })
    }

    /// A relative clock cannot exclude earlier launches. Require the incident's first
    /// byte as well as respecting the next writer's first byte on either clock.
    pub fn bounds(
        &self,
        name: &str,
        label: &str,
        relative_start: Option<i64>,
    ) -> Result<(u64, Option<u64>), Reason> {
        let name = runs::prefix_key(name);
        let label = key(label);
        let from = match (self.incident, relative_start) {
            (Some(run), Some(start)) => *run
                .facts
                .prefixes
                .get(&name)
                .filter(|_| run.start == start)
                .ok_or(Reason::UnknownWriter)?,
            _ => 0,
        };
        let live_end = self.later_live.and_then(|id| runs::live_prefix(id, &name));
        let mut end = live_end;
        for (run, _) in self
            .history
            .iter()
            .filter(|(r, _)| r.start > self.window.to)
        {
            if let Some(&bytes) = run.facts.prefixes.get(&name) {
                end = Some(end.map_or(bytes, |old| old.min(bytes)));
            } else if self.later_live.is_some()
                && !(self.later_live == Some(run.id.as_str()) && live_end.is_some())
                && !has_label(run, &label)
                && (!complete(run)
                    || run
                        .facts
                        .entries
                        .iter()
                        .any(|f| matches!(f, Fact::LogFile { file, .. } if key(file) == label)))
            {
                // A missing boundary on an intervening writer cannot be repaired by
                // the later live writer's length, which already includes those rows.
                return Err(Reason::UnknownWriter);
            }
        }
        Ok((from, end))
    }

    /// An ended launch may own a fast stamp only before the next possible owner.
    pub fn next_owner(&self, name: &str) -> Option<i64> {
        let name = key(name);
        self.history
            .iter()
            .flat_map(|(run, _)| &run.facts.entries)
            .filter_map(|fact| match fact {
                Fact::LogFile { file, from, .. } if *from > self.window.to && key(file) == name => {
                    Some(*from)
                }
                _ => None,
            })
            .chain(self.next_launch)
            .min()
    }

    /// Use the real opening time, even when the report clips the writer's prefix.
    pub fn opened(&self, source: Source, name: &str, at: i64) -> Option<i64> {
        let name = key(name);
        self.runs
            .iter()
            .filter(|(span, _)| span.contains(at))
            .flat_map(|(_, run)| &run.facts.entries)
            .filter_map(|fact| match fact {
                Fact::LogFile {
                    uid,
                    file,
                    from,
                    to,
                } if source == Source::Core(*uid)
                    && *from <= at
                    && to.is_none_or(|end| end >= at)
                    && key(file) == name =>
                {
                    Some(*from)
                }
                _ => None,
            })
            .min()
    }

    /// Compare competing writers in the dated file's clock, including facts outside the UTC window.
    pub fn conflicts(&self, source: Source, name: &str, request: &LogRequest) -> Vec<Conflict> {
        let name = key(name);
        let mut conflicts = Vec::new();
        for &(run, end) in &self.history {
            for fact in &run.facts.entries {
                let Fact::LogFile {
                    uid,
                    file,
                    from,
                    to,
                } = fact
                else {
                    continue;
                };
                if source == Source::Core(*uid) || key(file) != name {
                    continue;
                }
                let span = Span {
                    from: *from,
                    to: to.unwrap_or(end.max(*from)),
                };
                let selected = request.cores.iter().find(|c| c.uid == *uid);
                let offsets = selected
                    .filter(|c| !c.offsets.is_empty())
                    .map(|c| c.offsets.as_slice())
                    .or_else(|| {
                        request
                            .peers
                            .iter()
                            .find(|(id, _)| id == uid)
                            .map(|(_, offsets)| offsets.as_slice())
                    })
                    .unwrap_or_default();
                let periods = clock::measured(*uid, offsets, selected.map(|c| c.clock), span);
                if periods.is_empty() {
                    conflicts.push(Conflict {
                        unknown_end: Some(span.to),
                        wall: Span {
                            from: span.from.saturating_add(i64::from(MIN_OFFSET_SECS) * 1000),
                            to: span.to.saturating_add(i64::from(MAX_OFFSET_SECS) * 1000),
                        },
                    });
                } else {
                    conflicts.extend(periods.iter().map(|p| Conflict {
                        unknown_end: None,
                        wall: Span {
                            from: p.utc.from.saturating_add(p.shift),
                            to: p.utc.to.saturating_add(p.shift),
                        },
                    }));
                }
            }
        }
        conflicts
    }

    /// Check every owner, including unrequested cores. Only the proven suffix of a
    /// checkpoint with missing closed writers is usable.
    pub fn allowed(
        &self,
        source: Source,
        label: &str,
        notes: &mut Notes,
    ) -> Result<Vec<Span>, Reason> {
        let label = key(label);
        if source != Source::Terminal && label == "app" {
            return Err(Reason::TerminalCollision);
        }
        let mut allowed = Vec::new();
        let mut lost = false;
        for &(mut span, run) in &self.runs {
            if run.facts.omitted {
                match run.facts.writers {
                    Some(WriterHistory::Complete) => {}
                    Some(WriterHistory::LostThrough(end)) => {
                        lost |= span.from <= end;
                        if end >= span.to {
                            continue;
                        }
                        span.from = span.from.max(end + 1);
                    }
                    Some(WriterHistory::OpenLost) | None => {
                        lost = true;
                        continue;
                    }
                }
            }
            if source == Source::Terminal && run.labels == 1 {
                allowed.push(span);
            }
            for fact in &run.facts.entries {
                let Fact::LogFile {
                    uid,
                    file,
                    from,
                    to,
                } = fact
                else {
                    continue;
                };
                if key(file) != label || *from > span.to || to.is_some_and(|t| t < span.from) {
                    continue;
                }
                if source == Source::Core(*uid) && run.labels == 1 {
                    // Buffered lines may land after close, but never borrow the next
                    // writer's interval or cross the boundary of this launch.
                    let next = run
                        .facts
                        .entries
                        .iter()
                        .filter_map(|f| match f {
                            Fact::LogFile {
                                uid: other,
                                from: start,
                                ..
                            } if other == uid && start > from => Some(*start),
                            _ => None,
                        })
                        .min();
                    let end = match (to, next) {
                        (Some(end), Some(next)) => (*end).max(next.saturating_sub(1)),
                        _ => span.to,
                    };
                    if let Some(writer) = span.intersect(Span {
                        from: *from,
                        to: end,
                    }) {
                        allowed.push(writer);
                    }
                }
            }
        }
        if allowed.is_empty() {
            if lost || source != Source::Terminal {
                return Err(Reason::UnknownWriter);
            }
            if !self.runs.is_empty() {
                return Err(Reason::Unlabelled);
            }
        }
        if lost && !notes.skipped_days.contains(&Reason::UnknownWriter) {
            notes.skipped_days.push(Reason::UnknownWriter);
        }
        Ok(allowed)
    }
}

/// A feed records the dates it can append to. A different date of that exact
/// label lies outside its calendar, even when both launches are less than a day apart.
fn has_label(run: &RunRecord, label: &str) -> bool {
    run.facts.prefixes.keys().any(|name| {
        name.split_once('_')
            .and_then(|(_, file)| file.strip_suffix(".log"))
            == Some(label)
    })
}

/// Apply the same filename transformation as the writer before filesystem case folding.
pub(super) fn key(label: &str) -> String {
    runs::prefix_key(&sanitize_label(label))
}
