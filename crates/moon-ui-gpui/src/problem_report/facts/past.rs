//! Replica clocks and watchdog checkpoints are read only on the draft worker.
use moon_core::{
    config::paths,
    db::{self, ReportAxis, ReportAxisLoad},
    problem_report::{
        crash_text::Platform,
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
        i.freezes = freezes::snapshot(now).recent.into_iter().collect();
    }
    let Ok(entries) = runs::previous_runs(&paths::runs_dir()) else {
        return;
    };
    let mut latest = None;
    let mut count = 0;
    for pair in entries {
        let result = runs::verdict(pair.run.as_ref(), pair.crash.as_ref());
        let attached = match &i.origin {
            Origin::Frozen { run, .. } => run.id == pair.id,
            Origin::AttachedCrash { facts, .. } => facts.crash.id == pair.id,
            Origin::Crash { at } => result.verdict == Verdict::Crash { at: *at },
            _ => id == Some(pair.id.as_str()),
        };
        if attached {
            i.survived_panics = result
                .survived
                .into_iter()
                .filter(|p| p.at <= i.logs.until_utc_ms)
                .collect();
            let facts = if old {
                pair.run.as_ref().map(|r| &r.facts)
            } else {
                live.as_ref()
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
        if let Verdict::Crash { at } = result.verdict
            && (0..86_400_000).contains(&now.saturating_sub(at))
            && let Some(crash) = pair.crash
        {
            count += 1;
            if latest.is_none_or(|t| t < at) {
                latest = Some(at);
                i.last_crash = Some(CrashFacts {
                    crash,
                    run: pair.run,
                    platform: if cfg!(windows) {
                        Platform::Windows
                    } else {
                        Platform::Posix
                    },
                    posix_system: if cfg!(target_os = "macos") {
                        Some(PosixSystem::MacOs)
                    } else if cfg!(target_os = "linux") {
                        Some(PosixSystem::Linux)
                    } else {
                        None
                    },
                    main_thread: None,
                });
            }
        }
    }
    i.system.crashes_in_day = Some(count);
}

#[cfg(test)]
mod tests;
