//! Recent interface freezes of the last half hour.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use super::{
    history::WINDOW_MS,
    runs::{self, Fact},
};

static HISTORY: LazyLock<Mutex<History>> = LazyLock::new(Mutex::default);

/// One measured interval on the coordination clock.
#[derive(Clone, Debug)]
pub struct Freeze {
    pub since: i64,
    pub end: i64,
    pub operation: Option<String>,
}

/// Keep the 256 longest intervals and just the expiry times of discarded detail.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub recent: VecDeque<Freeze>,
    evicted: Vec<i64>,
}

impl History {
    /// Include evicted intervals in the total without exporting their private operations.
    pub fn omitted(&self) -> usize {
        self.evicted.len()
    }

    /// Do not leak later observations into a delayed read or discard them for a later report.
    fn through(&self, now: i64) -> Self {
        let mut snapshot = self.clone();
        snapshot.recent.retain(|f| f.end <= now);
        snapshot.evicted.retain(|&end| end <= now);
        snapshot
    }

    /// Also expire idle periods when the caller reads the history.
    fn expire(&mut self, now: i64) {
        let cutoff = now.saturating_sub(WINDOW_MS);
        self.recent.retain(|f| f.end > cutoff);
        self.evicted.retain(|&end| end > cutoff);
    }

    /// Compare the incoming interval too. Discard the oldest among equally short gaps.
    fn push(&mut self, freeze: Freeze) {
        self.expire(freeze.end);
        self.recent.push_back(freeze);
        if self.recent.len() <= 256 {
            return;
        }
        let shortest = self
            .recent
            .iter()
            .enumerate()
            .min_by_key(|(_, f)| f.end.saturating_sub(f.since))
            .map(|(index, _)| index);
        if let Some(lost) = shortest.and_then(|index| self.recent.remove(index)) {
            self.evicted.push(lost.end);
        }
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
