//! Many runs over the library: how variants are gathered into its batches, and how long that takes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use moon_tape_model::threshold_search::SearchHandle;
use moon_tape_model::ticks::batch_search::{Changes, GROUP};

use super::Refused;
use super::pace::{self, Pace};
use crate::library::Library;
use crate::pool::{self, Job, Runner};
use crate::reply::Report;

/// The most threads that pay: past twelve the library's runs wait for memory, not for a core
/// (measured 2026-12-23 on 24 threads).
const MAX_THREADS: usize = 12;

/// What runs the jobs, how many of them go at once, and how fast they go here.
pub(super) struct Engine {
    runner: Arc<Runner>,
    threads: usize,
    pace: Pace,
}

impl Engine {
    pub(super) fn new(library: Library) -> Self {
        Self {
            runner: pool::here(library),
            threads: moon_tape_model::threshold_search::search_threads().min(MAX_THREADS),
            pace: Pace::default(),
        }
    }

    /// Over whoever has the library elsewhere, one run at a time.
    pub(super) fn by(runner: Arc<Runner>) -> Self {
        Self {
            runner,
            threads: 1,
            pace: Pace::default(),
        }
    }

    /// Run each item once with its events, for one variant.
    ///
    /// Args:
    ///     items: What to run.
    ///     control: Stop and progress of this pass alone; its `completed` counts the items.
    ///     job: Makes an item's run, and what its reader is to know of it.
    ///     read: Makes the answer of its report.
    pub(super) fn annotated<I: Sync, C, T: Send>(
        &self,
        items: &[I],
        control: &SearchHandle,
        job: impl Fn(&I) -> Result<(Job, C), Refused> + Sync,
        read: impl Fn(&I, C, &Report) -> T + Sync,
    ) -> Vec<Result<T, Refused>> {
        let answers = pool::run(
            &*self.runner,
            items.len(),
            self.threads,
            control,
            |at| job(&items[at]),
            |at, known, mut answers| {
                let report = answers.pop().ok_or(Refused::Cancelled)?;
                let report = report.map_err(|refusal| Refused::Library(refusal.to_string()))?;
                Ok(read(&items[at], known, &report))
            },
        );
        answers.into_iter().map(Result::flatten).collect()
    }

    /// Run every variant over every item, a batch of [`GROUP`] variants to a run.
    ///
    /// Args:
    ///     items: What to run.
    ///     kind: The strategy kind of an item, which its cost goes by.
    ///     variants: The variants.
    ///     cancelled: Asked before every run; the runs under way are finished first, up to a second
    ///         or two for a full batch.
    ///     job: Makes the run of an item for some of the variants, and what its reader is to know.
    ///     read: Makes the answer of one variant's report.
    ///
    /// Returns:
    ///     Per item, in their order, each variant's answer or reason; `None` when cancelled.
    pub(super) fn priced<I: Sync, C, T: Send>(
        &self,
        items: &[I],
        kind: impl Fn(&I) -> &str,
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
        job: impl Fn(&I, &[Changes]) -> Result<(Job, C), Refused> + Sync,
        read: impl Fn(&I, &C, &Report) -> T + Sync,
    ) -> Option<Vec<Vec<Result<T, Refused>>>> {
        if variants.is_empty() || items.is_empty() {
            return Some(items.iter().map(|_| Vec::new()).collect());
        }
        let groups: Vec<&[Changes]> = variants.chunks(GROUP).collect();
        // The pool counts its jobs on the handle it is given: never the search's own.
        let control = SearchHandle::new();
        let started = Instant::now();
        let answers = pool::run(
            &*self.runner,
            items.len() * groups.len(),
            self.threads,
            &control,
            |at| {
                if cancelled() {
                    control.cancel();
                    return Err(Refused::Cancelled);
                }
                job(&items[at / groups.len()], groups[at % groups.len()])
            },
            |at, known, answers| {
                let item = &items[at / groups.len()];
                let one = |answer: Result<Report, crate::reply::Refusal>| match answer {
                    Ok(report) => Ok(read(item, &known, &report)),
                    Err(refusal) => Err(Refused::Library(refusal.to_string())),
                };
                answers.into_iter().map(one).collect::<Vec<_>>()
            },
        );
        if control.is_cancelled() || cancelled() {
            return None;
        }
        // An item refused before it was run took no time, and must not be told as a fast one.
        let ran: Vec<&str> = (answers.iter().step_by(groups.len()).zip(items))
            .filter(|(answer, _)| answer.is_ok())
            .map(|(_, item)| kind(item))
            .collect();
        if !ran.is_empty() {
            let threads = self.busy(ran.len() * groups.len());
            let work = pace::expected(ran.into_iter(), variants.len());
            self.pace.learn(work, started.elapsed() * threads);
        }
        let mut answers = answers.into_iter();
        let of_item = |_| {
            (groups.iter().zip(&mut answers))
                .flat_map(|(group, answer)| match answer {
                    Ok(answers) => answers,
                    Err(cause) => group.iter().map(|_| Err(cause.clone())).collect(),
                })
                .collect()
        };
        Some(items.iter().map(of_item).collect())
    }

    /// How long [`Self::priced`] will take, from what runs of these kinds took on the reference
    /// machine and, once it has run something, on this one.
    ///
    /// Args:
    ///     kinds: The strategy kind of each item.
    ///     variants: How many variants each is run for.
    pub(super) fn estimate<'a>(
        &self,
        kinds: impl IntoIterator<Item = &'a str>,
        variants: usize,
    ) -> Duration {
        let mut items = 0;
        let work = pace::expected(kinds.into_iter().inspect(|_| items += 1), variants);
        self.pace.scale(work) / self.busy(items * variants.div_ceil(GROUP))
    }

    /// How many threads work at once on so many jobs.
    fn busy(&self, jobs: usize) -> u32 {
        self.threads.min(jobs).max(1) as u32
    }
}
