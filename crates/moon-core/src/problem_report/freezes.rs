//! Recent interface freezes of the last half hour.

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

/// Completed intervals within the last half hour, limited to the newest 256.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub recent: VecDeque<Freeze>,
}

impl History {
    /// Do not leak later observations into a delayed read or discard them for a later report.
    fn through(&self, now: i64) -> Self {
        let mut snapshot = self.clone();
        snapshot.recent.retain(|f| f.end <= now);
        snapshot
    }

    /// Also expire idle periods when the caller reads the history.
    fn expire(&mut self, now: i64) {
        self.recent
            .retain(|f| f.end > now.saturating_sub(1_800_000));
    }

    /// Retain only the newest completed intervals.
    fn push(&mut self, freeze: Freeze) {
        self.expire(freeze.end);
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
