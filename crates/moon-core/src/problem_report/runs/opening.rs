//! The instance owner separates first paint from completion of the automatic draft.

use super::{
    Assessment, PreviousRun, RunOwner, State, Verdict, crash, newest_unseen, record, remove_pair,
    scan, verdict,
};
use crate::config::paths;
use crate::problem_report::{
    crash_text::Platform,
    input::{CrashFacts, Origin, PosixSystem},
};
use std::{
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
};

/// Retain the selected evidence across a password prompt or a delayed first window.
pub struct PendingReport {
    dir: PathBuf,
    incidents: Vec<(String, bool)>,
    through: i64,
    origin: Origin,
}

impl PreviousRun {
    /// Both automatic and manual reports interpret native fields on the recording platform.
    pub fn into_crash_facts(self) -> Option<CrashFacts> {
        // Use the same fatal incident as the composer. Another thread can panic later.
        let crash = self.crash?;
        let main_thread = verdict(self.run.as_ref().filter(|r| r.id == crash.id), Some(&crash))
            .fatal
            .and_then(|incident| incident.main_thread);
        Some(CrashFacts {
            crash,
            run: self.run,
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
            main_thread,
        })
    }
}

/// The verdict log must never interpolate the operation, panic text or any other private fact.
fn review_line(selected: Option<&Assessment>, interrupted: bool) -> String {
    let Some(result) = selected else {
        let reason = if interrupted {
            "suppressed_interrupted_opening"
        } else {
            "none"
        };
        return format!("run verdict={reason}");
    };
    let (kind, at) = match result.verdict {
        Verdict::Frozen { since, .. } => ("freeze", since),
        Verdict::Crash { at } if result.kind == Some(super::Kind::Panic) => ("panic", at),
        Verdict::Crash { at } => ("native", at),
        Verdict::None => return "run verdict=none".into(),
    };
    format!("run verdict={kind} utc_ms={at}")
}

impl RunOwner {
    /// Never classify the active process, even if it has already caught a panic.
    pub fn review_previous(&mut self, now: i64) -> io::Result<Option<PendingReport>> {
        self.review_in(&paths::runs_dir(), now)
    }

    /// An interrupted opening leaves BOTH the triggering run and the new crash on disk.
    /// A retry of anything preceding that failed opening would restart the same loop.
    fn review_in(&mut self, dir: &Path, now: i64) -> io::Result<Option<PendingReport>> {
        let current = &self.writer.run().id;
        let mut incomplete = std::collections::HashSet::new();
        let mut runs = scan(dir, now, |pair| {
            incomplete.insert(pair.id.clone());
        })?
        .entries;
        runs.retain(|pair| &pair.id != current);
        let mut expired = verdict::expired(&runs, now)
            .into_iter()
            .filter(|id| !incomplete.contains(*id))
            .map(str::to_owned)
            .collect::<std::collections::HashSet<_>>();
        // Sync the loss before deletion. Carry the watermark forward if its owner ages out.
        let pruned = runs
            .iter()
            .filter(|pair| expired.contains(&pair.id))
            .filter_map(|pair| {
                let previous = pair.run.as_ref().and_then(|r| r.facts.pruned_through);
                let removed = match pair.assessment().verdict {
                    Verdict::Crash { at } => Some(at),
                    _ => None,
                };
                previous
                    .max(removed)
                    .filter(|&at| verdict::recent(at, now, super::DAY))
            })
            .max();
        if let Some(at) = pruned {
            let facts = &mut self.writer.run().facts;
            let previous = facts.pruned_through;
            facts.pruned_through = previous.max(Some(at));
            if self.writer.save(None, true).is_err() {
                // Retention can wait for disk space. Reviewing the intact records cannot.
                self.writer.run().facts.pruned_through = previous;
                expired.clear();
            }
        }
        for id in &expired {
            remove_pair(dir, id);
        }
        runs.retain(|pair| !expired.contains(&pair.id));
        let interrupted = verdict::interrupted(&runs, now).map(|run| run.start);
        if let Some(start) = interrupted {
            runs.retain(|pair| pair.start().is_some_and(|s| s >= start));
        }
        let selection = newest_unseen(&runs, now);
        log::info!(target: "moon_core", "{}", review_line(selection.as_ref().map(|(_, r)| r), interrupted.is_some()));
        let Some((selected, result)) = selection else {
            return Ok(None);
        };
        let through = result.verdict.end().ok_or(io::ErrorKind::InvalidData)?;
        let incidents = verdict::unseen(&runs, now)
            .map(|(_, pair, _)| (pair.id.clone(), pair.run.is_none()))
            .collect();
        let origin = match result.verdict {
            Verdict::Crash { at } => Origin::AttachedCrash {
                at,
                facts: Box::new(
                    selected
                        .clone()
                        .into_crash_facts()
                        .ok_or(io::ErrorKind::InvalidData)?,
                ),
            },
            Verdict::Frozen { since, .. } => Origin::Frozen {
                since,
                run: Box::new(selected.run.clone().ok_or(io::ErrorKind::InvalidData)?),
            },
            Verdict::None => return Ok(None),
        };
        Ok(Some(PendingReport {
            dir: dir.into(),
            incidents,
            through,
            origin,
        }))
    }

    /// No permission to open leaves the watchdog until the loop guard is durable.
    pub fn begin_report(&mut self, report: &PendingReport) -> io::Result<Origin> {
        if self.writer.run().state >= State::Quitting || self.writer.run().opening_report {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.writer.run().opening_report = true;
        if let Err(error) = self.writer.save(None, true) {
            self.writer.run().opening_report = false;
            return Err(error);
        }
        Ok(report.origin.clone())
    }

    /// A hidden window can paint after the guard expires. Sync its receipt without rearming.
    pub fn paint_report(&mut self, report: &PendingReport) -> io::Result<()> {
        self.writer.run().facts.acknowledged_through = Some(report.through);
        let mut result = self.writer.save(None, true);
        for (id, orphan) in &report.incidents {
            result = result.and(mark_seen(&report.dir, id, *orphan));
        }
        result
    }

    /// Closing or completing after a timeout needs no second disk write.
    pub fn release_report(&mut self) -> io::Result<()> {
        if !self.writer.run().opening_report {
            return Ok(());
        }
        self.writer.run().opening_report = false;
        self.writer.save(None, true)
    }
}

/// Recheck the file type before reopening a reviewed path for writing.
fn mark_seen(dir: &Path, id: &str, orphan: bool) -> io::Result<()> {
    let path = dir
        .join(id)
        .with_extension(if orphan { "crash" } else { "run" });
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if orphan {
        crash::mark_seen(OpenOptions::new().append(true).open(path)?, id)
    } else {
        record::Writer::mark_seen(OpenOptions::new().read(true).write(true).open(path)?, id)
    }
}

#[cfg(test)]
mod tests;
