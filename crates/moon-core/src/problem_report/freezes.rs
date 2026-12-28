//! The worst interface freezes of the last half hour.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use super::runs::{self, Fact};

static HISTORY: LazyLock<Mutex<History>> = LazyLock::new(Mutex::default);

/// One measured interval on the coordination clock.
#[derive(Clone, Debug)]
pub struct Freeze {
    pub since: i64,
    pub end: i64,
    pub operation: Option<String>,
}

/// Counts and extremes survive eviction of individual intervals.
#[derive(Clone, Debug)]
pub struct Minute {
    pub minute: i64,
    pub count: usize,
    pub last_end: i64,
    pub worst: Freeze,
}

/// Recent detail and a separate half-hour summary.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub recent: VecDeque<Freeze>,
    pub minutes: VecDeque<Minute>,
}

impl History {
    /// Do not leak later observations into a delayed read or discard them for a later report.
    fn through(&self, now: i64) -> Self {
        let mut snapshot = self.clone();
        snapshot.recent.retain(|f| f.end <= now);
        snapshot.minutes.retain(|m| m.last_end <= now);
        snapshot
    }

    /// Also expire idle periods when the caller reads the history.
    fn expire(&mut self, now: i64) {
        self.recent
            .retain(|f| f.end > now.saturating_sub(1_800_000));
        self.minutes
            .retain(|m| m.last_end > now.saturating_sub(1_800_000));
    }

    /// Bucket by completion so the final duration is known.
    fn push(&mut self, freeze: Freeze) {
        self.expire(freeze.end);
        let minute = freeze.end / 60_000;
        if let Some(bucket) = self.minutes.back_mut().filter(|m| m.minute == minute) {
            bucket.count += 1;
            bucket.last_end = bucket.last_end.max(freeze.end);
            if freeze.end - freeze.since > bucket.worst.end - bucket.worst.since {
                bucket.worst = freeze.clone();
            }
        } else {
            self.minutes.push_back(Minute {
                minute,
                last_end: freeze.end,
                count: 1,
                worst: freeze.clone(),
            });
            if self.minutes.len() > 31 {
                self.minutes.pop_front();
            }
        }
        if self.recent.len() == 256 {
            self.recent.pop_front();
        }
        self.recent.push_back(freeze);
    }
}

/// Publish the same completed interval to this run and the next.
pub fn finish(freeze: Freeze) {
    if freeze.end.saturating_sub(freeze.since) < 1000 {
        return;
    }
    runs::note(Fact::Freeze {
        since: freeze.since,
        end: freeze.end,
        operation: freeze.operation.clone(),
    });
    HISTORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(freeze);
}

/// Read from a report worker without consulting the UI.
pub fn snapshot(now: i64) -> History {
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    history.expire(now);
    history.through(now)
}

#[cfg(test)]
mod tests;
