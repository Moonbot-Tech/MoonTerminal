//! Where the time of one Mini App report read goes, said in one log line when the read is slow.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// A read that takes longer than this, from its request to its answer, is worth a line.
const SLOW_READ: Duration = Duration::from_millis(500);

/// Step times of one read, from the request on the owner thread to the answer built back on it.
///
/// Travels with the job, so the waits on both sides of the read — for a free reader, and for the
/// owner to accept the result — are steps like the queries themselves.
#[derive(Debug)]
pub(crate) struct ReadClock {
    route: &'static str,
    last: Instant,
    steps: Vec<(&'static str, Duration)>,
}

impl ReadClock {
    /// Start timing a read of `route`.
    pub(crate) fn start(route: &'static str) -> Self {
        Self {
            route,
            last: Instant::now(),
            steps: Vec::new(),
        }
    }

    /// End the step `name`: everything since the previous step's end.
    pub(crate) fn step(&mut self, name: &'static str) {
        let now = Instant::now();
        self.steps.push((name, now.duration_since(self.last)));
        self.last = now;
    }

    /// Log the steps when together they passed [`SLOW_READ`].
    pub(crate) fn finish(self) {
        if let Some(line) = self.slow_line() {
            log::warn!("{line}");
        }
    }

    /// The line of a slow read, `None` for one that was quick enough.
    fn slow_line(&self) -> Option<String> {
        let total: Duration = self.steps.iter().map(|(_, took)| *took).sum();
        if total <= SLOW_READ {
            return None;
        }
        let mut line = format!(
            "[mini-api] slow read route={} total_ms={}",
            self.route,
            total.as_millis()
        );
        for (name, took) in &self.steps {
            let _ = write!(line, " {name}_ms={}", took.as_millis());
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests;
