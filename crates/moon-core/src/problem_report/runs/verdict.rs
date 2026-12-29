//! Pure classification of earlier launches. A missing heartbeat alone proves nothing.

use super::{CrashRecord, DAY, HOUR, Incident, PreviousRun, RunRecord, State};

/// A freeze names the last UI progress. Its log window extends to the last watchdog tick.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    None,
    Crash {
        at: i64,
    },
    Frozen {
        since: i64,
        last_alive: i64,
        operation: Option<String>,
    },
}

/// Which hook supplied the fatal incident when both hooks left evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Panic,
    Native,
}

/// Evidence retained for a manual report, including incidents in the report window itself.
#[derive(Debug)]
pub struct Assessment {
    pub verdict: Verdict,
    /// The exact incident selected by the verdict, even if a caught panic followed it.
    pub fatal: Option<Incident>,
    pub kind: Option<Kind>,
    pub survived: Vec<Incident>,
    /// Unresolved panics in sequence order, including causes preceding a secondary abort.
    pub unresolved: Vec<Incident>,
    pub opening_report: bool,
}

/// An abort outranks recovery evidence and invalidates a clean shutdown mark.
pub fn verdict(run: Option<&RunRecord>, crash: Option<&CrashRecord>) -> Assessment {
    let panics = crash.map_or(&[][..], |c| c.panics.as_slice());
    let aborted = panics.iter().find(|p| p.aborted);
    let clean = aborted.is_none() && run.is_some_and(|r| r.state == State::Clean);
    let (survived, mut unresolved): (Vec<_>, Vec<_>) = panics.iter().cloned().partition(|p| {
        !p.aborted
            && (clean
                || p.returned
                || run
                    .and_then(|r| r.recovered)
                    .is_some_and(|n| n >= p.sequence))
    });
    unresolved.sort_by_key(|p| p.sequence);
    let incident = aborted
        .map(|event| (Kind::Panic, event))
        .or_else(|| Some((Kind::Native, crash?.native.as_ref()?)))
        .or_else(|| Some((Kind::Panic, unresolved.last()?)));
    let outcome = if let Some((_, event)) = incident {
        Verdict::Crash { at: event.at }
    } else if let Some((r, open)) = run
        .filter(|r| r.state == State::Running)
        .and_then(|r| Some((r, r.freeze.as_ref()?)))
    {
        Verdict::Frozen {
            since: open.since,
            last_alive: r.last_alive,
            operation: open.operation.clone(),
        }
    } else {
        Verdict::None
    };
    Assessment {
        verdict: outcome,
        fatal: incident.map(|(_, event)| event.clone()),
        kind: incident.map(|(kind, _)| kind),
        survived,
        unresolved,
        opening_report: run.is_some_and(|r| r.opening_report),
    }
}

/// Ignore future timestamps as well as expired evidence.
pub(super) fn recent(when: i64, now: i64, window: i64) -> bool {
    (0..window).contains(&now.saturating_sub(when))
}

impl PreviousRun {
    /// A panic alone cannot establish death when the recovery checkpoints are lost.
    pub fn assessment(&self) -> Assessment {
        let mut result = verdict(self.run.as_ref(), self.crash.as_ref());
        if self.run.is_none()
            && result.kind == Some(Kind::Panic)
            && !result.fatal.as_ref().is_some_and(|p| p.aborted)
        {
            result.verdict = Verdict::None;
            result.kind = None;
            result.fatal = None;
        }
        result
    }

    /// Orphans carry their launch time in the validated basename.
    pub(super) fn start(&self) -> Option<i64> {
        self.run
            .as_ref()
            .map(|r| r.start)
            .or_else(|| self.id.split_once('-')?.0.parse().ok())
    }
}

impl Verdict {
    /// A freeze is dated by the final watchdog tick, even across a long weekend.
    pub(super) fn end(&self) -> Option<i64> {
        match *self {
            Self::None => None,
            Self::Crash { at } => Some(at),
            Self::Frozen { last_alive, .. } => Some(last_alive),
        }
    }
}

/// Keep one fallback receipt alive even when old run files were read-only.
fn receipt(runs: &[PreviousRun], now: i64) -> Option<(i64, &RunRecord)> {
    runs.iter()
        .filter_map(|pair| {
            let run = pair.run.as_ref()?;
            let at = run.facts.acknowledged_through?;
            (run.start <= now && recent(at, now, DAY)).then_some((at, run))
        })
        .max_by_key(|(at, run)| (*at, run.start))
}

/// The same eligibility rule selects both the window and the earlier incidents it covers.
pub(super) fn unseen(
    runs: &[PreviousRun],
    now: i64,
) -> impl Iterator<Item = (i64, &PreviousRun, Assessment)> {
    let acknowledged = receipt(runs, now);
    runs.iter()
        .filter(|r| !r.run.as_ref().is_some_and(|r| r.seen))
        .filter_map(move |pair| {
            let result = pair.assessment();
            let at = result.verdict.end()?;
            if acknowledged.is_some_and(|(through, owner)| {
                at <= through && pair.start().is_some_and(|start| start < owner.start)
            }) {
                return None;
            }
            (!result.opening_report
                && !result.fatal.as_ref().is_some_and(|p| p.seen)
                && recent(at, now, DAY))
            .then_some((at, pair, result))
        })
}

/// Search all launches, skipping incidents that would re-open a crashing report.
pub fn newest_unseen(runs: &[PreviousRun], now: i64) -> Option<(&PreviousRun, Assessment)> {
    unseen(runs, now)
        .max_by_key(|(at, _, _)| *at)
        .map(|(_, pair, result)| (pair, result))
}

/// A killed process may leave only the guard. A clean quit before paint can retry.
pub(super) fn interrupted(runs: &[PreviousRun], now: i64) -> Option<&RunRecord> {
    runs.iter()
        .filter_map(|pair| {
            let run = pair.run.as_ref()?;
            (run.opening_report
                && run.start <= now
                && (recent(run.last_alive, now, DAY) || recent(run.start, now, DAY))
                && (run.state != State::Clean || pair.assessment().fatal.is_some()))
            .then_some(run)
        })
        .max_by_key(|run| run.start)
}

/// Keep the usual twenty launches and recent hour, then at most twenty extra
/// pending incidents, five acknowledged crashes, the last guard and the fallback receipt.
pub(super) fn expired(runs: &[PreviousRun], now: i64) -> Vec<&str> {
    let mut removed = Vec::new();
    let mut by_start = Vec::new();
    for pair in runs {
        if pair.start().is_some_and(|s| s.saturating_sub(now) > DAY) {
            removed.push(pair.id.as_str());
        } else {
            by_start.push(pair);
        }
    }
    by_start.sort_by_key(|r| std::cmp::Reverse(r.start()));
    let acknowledged = receipt(runs, now);
    let guard = interrupted(runs, now);
    let mut pending = Vec::new();
    let mut extra = 0;
    for pair in by_start.into_iter().skip(20) {
        let result = pair.assessment();
        let end = result.verdict.end();
        if acknowledged.is_some_and(|(_, owner)| owner.id == pair.id)
            || guard.is_some_and(|owner| owner.id == pair.id)
            || pair
                .run
                .as_ref()
                .map(|r| r.last_alive)
                .or_else(|| pair.start())
                .is_some_and(|at| recent(at, now, HOUR))
            || end.is_some_and(|at| recent(at, now, HOUR))
        {
            continue;
        }
        if let Some(at) = end.filter(|at| recent(*at, now, DAY)) {
            let seen = pair.run.as_ref().is_some_and(|r| r.seen)
                || result.fatal.as_ref().is_some_and(|p| p.seen)
                || acknowledged.is_some_and(|(through, owner)| {
                    at <= through && pair.start().is_some_and(|s| s < owner.start)
                });
            if !seen {
                pending.push((at, pair.id.as_str()));
                continue;
            }
            if matches!(result.verdict, Verdict::Crash { .. }) && extra < 5 {
                extra += 1;
                continue;
            }
        }
        removed.push(pair.id.as_str());
    }
    pending.sort_unstable_by_key(|(at, _)| std::cmp::Reverse(*at));
    removed.extend(pending.into_iter().skip(20).map(|(_, id)| id));
    removed
}

#[cfg(test)]
mod tests;
