//! Intersect the requested interval with independent run and writer evidence.

use super::{LogRequest, Reason, Source, WINDOW_MS};
use crate::applog::sanitize_label;
use crate::problem_report::runs::{self, Fact, PreviousRun, RunRecord, Verdict};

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

/// Run intervals clipped to the requested window. The live id alone can extend a heartbeat.
pub(super) struct Evidence<'a> {
    pub window: Span,
    pub live: Option<Span>,
    runs: Vec<(Span, &'a RunRecord)>,
}

impl<'a> Evidence<'a> {
    /// Use the watchdog's stamp for freezes and the fatal incident for crashes.
    pub fn new(window: Span, runs: &'a [PreviousRun], current: Option<&str>) -> Self {
        let mut live = None;
        let mut spans = Vec::new();
        for pair in runs {
            let Some(run) = &pair.run else { continue };
            let active = Some(pair.id.as_str()) == current;
            let to = if active {
                window.to
            } else {
                match runs::verdict(Some(run), pair.crash.as_ref()).verdict {
                    Verdict::Crash { at } => at,
                    Verdict::Frozen { last_alive, .. } => last_alive,
                    Verdict::None => run.last_alive,
                }
            };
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
        Self {
            window,
            live,
            runs: spans,
        }
    }

    /// An absent record proves neither a disabled setting nor a labelled build.
    pub fn disk_off(&self) -> bool {
        self.runs
            .iter()
            .any(|(s, r)| s.contains(self.window.to) && !r.disk_logging)
    }

    /// The start named when older records had to be excluded.
    pub fn first_labelled(&self) -> Option<i64> {
        self.runs
            .iter()
            .filter(|(_, r)| r.labels == 1)
            .map(|(s, _)| s.from)
            .min()
    }

    /// A file is safe only when every known writer during this day agrees with the request.
    pub fn allowed(&self, source: Source, label: &str, day: Span) -> Result<Vec<Span>, Reason> {
        let label = key(label);
        if source != Source::Terminal && label == "app" {
            return Err(Reason::TerminalCollision);
        }
        let mut allowed = Vec::new();
        for (span, run) in &self.runs {
            let Some(part) = span.intersect(day) else {
                continue;
            };
            // A discarded interval could name a second writer, including one named "app".
            if run.facts.omitted {
                return Err(Reason::UnknownWriter);
            }
            if source == Source::Terminal && run.labels == 1 {
                allowed.push(part);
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
                if key(file) != label {
                    continue;
                }
                let Some(writer) = part.intersect(Span {
                    from: *from,
                    to: to.unwrap_or(span.to),
                }) else {
                    continue;
                };
                match source {
                    Source::Terminal => return Err(Reason::TerminalCollision),
                    Source::Core(id) if id != *uid => return Err(Reason::Shared),
                    Source::Core(_) if run.labels == 1 => allowed.push(writer),
                    Source::Core(_) => {}
                }
            }
        }
        if allowed.is_empty() && source != Source::Terminal {
            return Err(Reason::UnknownWriter);
        }
        Ok(allowed)
    }
}

/// Apply the same filename transformation as the writer before filesystem case folding.
pub(super) fn key(label: &str) -> String {
    let label = sanitize_label(label);
    if cfg!(any(windows, target_os = "macos")) {
        label.to_lowercase()
    } else {
        label
    }
}
