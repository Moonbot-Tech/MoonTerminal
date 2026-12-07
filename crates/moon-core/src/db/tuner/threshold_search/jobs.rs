//! Search jobs that carry the database read-cancellation context onto the pool.

use super::install;
use rayon::prelude::*;

/// Run a whole background job — a replay of the table, a readiness pass, a coin pick — inside
/// the tuner's search pool, so its CPU counts against the tuner's budget rather than adding a
/// thread on top of a running search.
///
/// The caller's read-cancellation token ([`crate::db::current_read_cancellation`]) is a
/// thread-local, so it is carried onto the pool thread: without it the job's own
/// `current_is_cancelled` checks would read `false` and an abandoned job would run to its end.
///
/// Args:
///     f: The job.
///
/// Returns:
///     Whatever `f` returns.
pub fn install_job<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    let cancellation = crate::db::current_read_cancellation();
    install(move || match cancellation {
        Some(cancellation) => crate::db::with_read_cancellation(cancellation, f),
        None => f(),
    })
}

/// Map `items` in parallel inside the tuner's search pool, each task under the caller's
/// read-cancellation token — for a crate that has no rayon of its own (the readiness pass).
///
/// The token is a thread-local ([`crate::db::current_read_cancellation`]), so it is carried
/// into every task: a task's own `current_is_cancelled` checks would otherwise read `false`.
///
/// Args:
///     items: The work, one task each.
///     f: The task; must not block on another thread's answer (it runs on a pool worker).
///
/// Returns:
///     Each item's result, in the order of `items`.
pub fn par_map_job<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let cancellation = crate::db::current_read_cancellation();
    install(|| {
        items
            .into_par_iter()
            .map(|item| match &cancellation {
                Some(cancellation) => {
                    crate::db::with_read_cancellation(cancellation.clone(), || f(item))
                }
                None => f(item),
            })
            .collect()
    })
}

#[cfg(test)]
mod tests;
