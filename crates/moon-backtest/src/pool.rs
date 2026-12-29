//! Many tapes over a bounded number of threads.
//!
//! One [`Job`] is one tape and the variants to run over it. The library computes a context in one
//! thread, so a pool of `n` keeps `n` runs going and `n` cores busy.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use moon_tape_model::threshold_search::SearchHandle;

use crate::library::Library;
use crate::reply::{Refusal, Report};
use crate::request::{Setup, Source, Variant};
use crate::session::{History, RunError, Session};

/// One tape and what to run over it.
#[derive(Clone, Debug)]
pub struct Job {
    /// The rows.
    pub sources: Vec<Source>,
    /// What the variants share.
    pub setup: Setup,
    /// The variants: settings of one strategy, so that the library walks the market once for all.
    pub variants: Arc<[Variant]>,
}

/// What makes one run: the library in this process, or whoever has it elsewhere. Asked from many
/// threads at once; the second argument says whether to go on.
pub type Runner = dyn Fn(&Job, &mut dyn FnMut() -> bool) -> Result<Answers, RunError> + Send + Sync;

/// What one job answers: a report or a refusal of its own for each variant, in their order.
pub type Answers = Vec<Result<Report, Refusal>>;

/// Run every job, `threads` at a time.
///
/// A job is built by the thread that runs it, just before: the rows of a tape take megabytes, and
/// the tapes of a report do not fit in memory at once.
///
/// Args:
///     runner: Makes the runs.
///     jobs: How many jobs there are.
///     threads: How many run at once; at least one does.
///     control: Its [`SearchHandle::cancel`] or [`SearchHandle::finish`] stops the pool: jobs
///         already done keep their answers, the rest answer [`RunError::Cancelled`] and the handle
///         is marked abandoned. Its [`SearchHandle::completed`] counts the jobs the pool is through
///         with, whatever they answered.
///     build: Makes the job of a number below `jobs`, and what its reader is to know of it.
///     read: Makes of a job's answers what is kept of them, on the thread that ran it: the answers
///         of thousands of runs are far more than what is asked of them.
///
/// Returns:
///     What was read of each job, in the order of their numbers. A job that could not be built or
///     run fails alone.
pub fn run<E, C, T>(
    runner: &Runner,
    jobs: usize,
    threads: usize,
    control: &SearchHandle,
    build: impl Fn(usize) -> Result<(Job, C), E> + Sync,
    read: impl Fn(usize, C, Answers) -> T + Sync,
) -> Vec<Result<T, E>>
where
    E: From<RunError> + Send,
    T: Send,
{
    spread(jobs, threads, control, |index| {
        let (job, known) = build(index)?;
        match runner(&job, &mut || !control.is_cancelled()) {
            Ok(answers) => Ok(read(index, known, answers)),
            Err(cause) => {
                if matches!(cause, RunError::Cancelled) {
                    control.note_abandoned();
                }
                Err(E::from(cause))
            }
        }
    })
}

/// Hand out numbers below `jobs` to threads and put what they answer back in order.
fn spread<T, E>(
    jobs: usize,
    threads: usize,
    control: &SearchHandle,
    work: impl Fn(usize) -> Result<T, E> + Sync,
) -> Vec<Result<T, E>>
where
    T: Send,
    E: From<RunError> + Send,
{
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut done = Vec::new();
        while !control.is_cancelled() {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= jobs {
                break;
            }
            done.push((index, work(index)));
            control.record_restart();
        }
        done
    };
    let mut answers: Vec<Option<Result<T, E>>> = (0..jobs).map(|_| None).collect();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.clamp(1, jobs.max(1)))
            .map(|_| scope.spawn(worker))
            .collect();
        for worker in workers {
            match worker.join() {
                Ok(done) => {
                    for (index, answer) in done {
                        answers[index] = Some(answer);
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    answers
        .into_iter()
        .map(|answer| {
            answer.unwrap_or_else(|| {
                control.note_abandoned();
                Err(E::from(RunError::Cancelled))
            })
        })
        .collect()
}

/// The library in this process, each job in a context of its own.
pub fn here(library: Library) -> Arc<Runner> {
    Arc::new(move |job, go_on| {
        Session::new(library).run_batch(
            History::Sources(&job.sources),
            &job.setup,
            &job.variants.iter().collect::<Vec<_>>(),
            &mut |_| go_on(),
        )
    })
}

#[cfg(test)]
mod tests;
