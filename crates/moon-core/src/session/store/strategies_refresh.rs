//! A request for the core's whole strategy list, from the press until its answer.
//!
//! moonproto `strategies().request_snapshot()` (MoonBot 7.72 L7+) replaces this client's list with
//! the core's. The feed lets through only the answer to this terminal's own latest request, as an
//! Engine action result, so that result is what ends the wait here.

use std::collections::VecDeque;

use crate::feed::{
    ConnStatus, EngineActionKind, EngineActionResult, strategies_snapshot_supported,
};

use super::CoreData;

/// Why a core cannot be asked for its strategy list now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrategiesRefreshBlock {
    /// The core is not connected, so nothing would answer.
    NotConnected,
    /// The reported build does not take the request. Some older Linux builds crash on it.
    OldBuild,
    /// An earlier request is still unanswered.
    Running,
}

impl CoreData {
    /// Why this core cannot be asked for its strategy list now, or `None` when it can.
    pub fn strategies_refresh_block(&self) -> Option<StrategiesRefreshBlock> {
        if !matches!(self.status, ConnStatus::Ready) {
            return Some(StrategiesRefreshBlock::NotConnected);
        }
        if !strategies_snapshot_supported(
            self.server_version,
            self.server_version_suffix.as_deref(),
        ) {
            return Some(StrategiesRefreshBlock::OldBuild);
        }
        self.strategies_refreshing
            .then_some(StrategiesRefreshBlock::Running)
    }

    /// End the wait on an answer among `results`, counting an adopted list.
    pub(super) fn settle_strategies_refresh(&mut self, results: &[EngineActionResult]) {
        for result in results {
            if result.kind == EngineActionKind::RequestStrategiesSnapshot {
                self.strategies_refreshing = false;
                self.strategies_refreshed_rev = self
                    .strategies_refreshed_rev
                    .wrapping_add(u64::from(result.success));
            }
        }
    }

    /// Take the unshown answers to a strategy list request, leaving every other toast queued.
    pub(crate) fn take_strategies_refresh_results(&mut self) -> Vec<EngineActionResult> {
        let (mine, rest): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.engine_actions)
            .into_iter()
            .partition(|r| r.kind == EngineActionKind::RequestStrategiesSnapshot);
        self.engine_actions = rest;
        mine.into()
    }
}

#[cfg(test)]
mod tests;
