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
                || if p.caught {
                    p.returned
                } else {
                    run.and_then(|r| r.recovered)
                        .is_some_and(|n| n >= p.sequence)
                })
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
fn recent(when: i64, now: i64, window: i64) -> bool {
    (0..window).contains(&now.saturating_sub(when))
}

/// Search all launches, skipping incidents that would re-open a crashing report.
pub fn newest_unseen(runs: &[PreviousRun], now: i64) -> Option<(&PreviousRun, Assessment)> {
    runs.iter()
        .filter(|r| !r.run.as_ref().is_some_and(|r| r.seen))
        .filter_map(|pair| {
            let result = verdict(pair.run.as_ref(), pair.crash.as_ref());
            let at = match result.verdict {
                Verdict::None => return None,
                Verdict::Crash { at } => at,
                Verdict::Frozen { last_alive, .. } => last_alive,
            };
            (!result.opening_report && recent(at, now, DAY)).then_some((at, pair, result))
        })
        .max_by_key(|(at, _, _)| *at)
        .map(|(_, pair, result)| (pair, result))
}

/// Keep all activity in the last hour, plus up to five extra recent crashes beyond the newest twenty.
pub(super) fn expired(runs: &[PreviousRun], now: i64) -> Vec<&str> {
    let mut by_start = runs.iter().collect::<Vec<_>>();
    by_start.sort_by_key(|r| {
        std::cmp::Reverse(
            r.run
                .as_ref()
                .map(|r| r.start)
                .or_else(|| r.id.split_once('-')?.0.parse().ok()),
        )
    });
    let mut extra = 0;
    by_start
        .into_iter()
        .skip(20)
        .filter_map(|pair| {
            let result = verdict(pair.run.as_ref(), pair.crash.as_ref());
            if pair
                .run
                .as_ref()
                .map(|r| r.last_alive)
                .or_else(|| pair.id.split_once('-')?.0.parse().ok())
                .is_some_and(|at| recent(at, now, HOUR))
            {
                return None;
            }
            if let Verdict::Crash { at } = result.verdict {
                if recent(at, now, HOUR) {
                    return None;
                }
                if recent(at, now, DAY) && extra < 5 {
                    extra += 1;
                    return None;
                }
            }
            Some(pair.id.as_str())
        })
        .collect()
}

#[cfg(test)]
mod tests;
