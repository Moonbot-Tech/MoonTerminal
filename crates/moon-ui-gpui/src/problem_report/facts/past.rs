//! Replica clocks and watchdog checkpoints are read only on the draft worker.
use moon_core::{
    config::paths,
    db::{self, ReportAxis, ReportAxisLoad},
    problem_report::{
        freezes,
        input::*,
        logs::LogRequest,
        runs::{self, Fact, Verdict},
    },
};
use std::collections::{BTreeMap, HashSet};

/// Enumerate measured cores from the replica itself, including deleted peers.
/// The first row group is unbounded, so ask the axis for its real first observation.
pub(super) fn offsets(request: &mut LogRequest) {
    let Ok(reader) = db::open_reader() else {
        return;
    };
    let Ok(axis) = ReportAxis::load(&reader, &jiff::tz::TimeZone::UTC) else {
        return;
    };
    drop(reader);
    apply_offsets(request, &axis);
}

/// Reuse the database's validated segments even for clocks no longer in settings.
fn apply_offsets(request: &mut LogRequest, axis: &ReportAxis) {
    let mut history = BTreeMap::<u64, Vec<_>>::new();
    for group in axis.measured_row_groups() {
        for uid in group.cores {
            if let Some(segment) = axis.segment_at(uid, group.local_from.unwrap_or(i64::MIN)) {
                history.entry(uid).or_default().push(segment);
            }
        }
    }
    for segments in history.values_mut() {
        segments.sort_by_key(|s| s.from_utc);
    }
    for source in &mut request.cores {
        source.offsets = history.remove(&source.uid).unwrap_or_default();
    }
    request.peers = history.into_iter().collect();
}

/// A previous incident must never borrow today's ring buffer or a later heartbeat.
pub(super) fn runs(i: &mut ReportInput, seen: &mut HashSet<u64>) {
    let now = i.pressed_at;
    let (id, live) = runs::current_facts().unzip();
    let old = matches!(
        i.origin,
        Origin::Crash { .. } | Origin::AttachedCrash { .. } | Origin::Frozen { .. }
    );
    if !old {
        let history = freezes::snapshot(now);
        i.system.omitted_freezes = history.omitted();
        i.freezes = history.recent.into_iter().collect();
    }
    let Ok(entries) = runs::scan_history(&paths::runs_dir(), now) else {
        i.system.crashes_in_day = CrashCount::Unknown;
        return;
    };
    apply_runs(i, seen, entries, id, live.as_ref(), old);
}

/// Acknowledgements affect opening alone. A running process cannot yet have died from a panic.
fn apply_runs(
    i: &mut ReportInput,
    seen: &mut HashSet<u64>,
    history: runs::RunHistory,
    id: Option<&str>,
    live: Option<&runs::Facts>,
    old: bool,
) {
    let now = i.pressed_at;
    let recent = |at| (0..86_400_000).contains(&now.saturating_sub(at));
    let mut latest = None;
    let pruned = history.pruned_in_day(now);
    let mut count = (!history.unreadable).then_some(0);
    for pair in history.entries {
        let result = pair.assessment();
        if pair.run.is_none()
            && result.verdict == Verdict::None
            && let Some(event) = result.unresolved.iter().rev().find(|p| recent(p.at))
        {
            count = None;
            if !old {
                i.unknown_panics.push(event.clone());
            }
        }
        let attached = match &i.origin {
            Origin::Frozen { run, .. } => run.id == pair.id,
            Origin::AttachedCrash { facts, .. } => facts.crash.id == pair.id,
            Origin::Crash { at } => result.verdict == Verdict::Crash { at: *at },
            _ => id == Some(pair.id.as_str()),
        };
        if attached || !old {
            i.survived_panics.extend(
                result
                    .survived
                    .into_iter()
                    .filter(|p| p.at <= i.logs.until_utc_ms && (attached || recent(p.at))),
            );
        }
        if attached {
            let facts = if old {
                pair.run.as_ref().map(|r| &r.facts)
            } else {
                live
            };
            for fact in facts.into_iter().flat_map(|f| &f.entries) {
                match *fact {
                    Fact::Memory { at, rss_mb } if at <= i.logs.until_utc_ms => {
                        i.memory.push(MemorySample { at, rss_mb })
                    }
                    Fact::LinkDrop { uid, from, .. } if from <= i.logs.until_utc_ms => {
                        seen.insert(uid);
                    }
                    _ => {}
                }
            }
        }
        if id != Some(pair.id.as_str())
            && let Verdict::Crash { at } = result.verdict
            && recent(at)
        {
            count = count.map(|n| n + 1);
            if latest.is_none_or(|t| t < at) {
                latest = Some(at);
                i.last_crash = pair.into_crash_facts();
            }
        }
    }
    i.system.crashes_in_day = match count {
        None => CrashCount::Unknown,
        Some(n) if pruned => CrashCount::AtLeast(n),
        Some(n) => CrashCount::Exact(n),
    };
}

#[cfg(test)]
mod tests;
