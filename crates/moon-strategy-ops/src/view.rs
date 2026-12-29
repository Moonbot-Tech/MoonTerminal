//! Borrowed access to one confirmed strategy snapshot.

use std::{collections::HashMap, sync::Arc};

use moonproto::state::StratsState;
use moonproto::{MoonTime, StrategyEditStatus, StrategySchema, StrategySnapshot};

/// Plain strategy state for callers implementing the wire over their own storage.
#[derive(Clone, Default)]
pub struct StrategyState {
    pub confirmed: Vec<StrategySnapshot>,
    /// Overrides for rows whose local checkbox differs from the last acknowledged value.
    pub acknowledged_checks: HashMap<u64, bool>,
    pub open_edits: HashMap<u64, OpenEdit>,
    pub folders: Vec<String>,
    pub last_modified: u64,
    pub folders_last_modified: i64,
    pub last_server_epoch: u64,
    pub schema: Option<StrategySchema>,
    pub active_strategy_ids: Option<Arc<[u64]>>,
    pub strategies_running: Option<bool>,
}

/// An unresolved edit indexed by strategy ID, including edits that have timed out.
#[derive(Clone)]
pub struct OpenEdit {
    /// The runtime's confirmation phase, independent of the local clock.
    pub status: StrategyEditStatus,
    pub submitted_at: MoonTime,
    pub desired: StrategySnapshot,
}

/// The parts of one published strategy snapshot used to plan a submission.
#[derive(Clone, Copy)]
pub struct StrategyView<'a> {
    source: Source<'a>,
}

/// Where the current strategy state is stored.
#[derive(Clone, Copy)]
enum Source<'a> {
    Live(&'a StratsState),
    Owned(&'a StrategyState),
}

impl<'a> StrategyView<'a> {
    /// Borrow the strategy state from a published MoonProto snapshot.
    pub fn from_strats(strats: &'a StratsState) -> Self {
        Self {
            source: Source::Live(strats),
        }
    }

    /// Borrow the strategy state from a caller-owned fixture or store.
    pub fn from_state(state: &'a StrategyState) -> Self {
        Self {
            source: Source::Owned(state),
        }
    }

    /// Find a confirmed strategy by the core-assigned ID.
    pub fn snapshot(self, id: u64) -> Option<&'a StrategySnapshot> {
        match self.source {
            Source::Live(strats) => strats.snapshot(id),
            Source::Owned(state) => state.confirmed.iter().find(|row| row.strategy_id == id),
        }
    }

    /// Read the core-acknowledged checkbox value, independent of any locally staged change.
    pub fn confirmed_checked(self, id: u64) -> Option<bool> {
        match self.source {
            Source::Live(strats) => strats.get(id).map(|row| row.prev_checked),
            Source::Owned(state) => self.snapshot(id).map(|row| {
                state
                    .acknowledged_checks
                    .get(&id)
                    .copied()
                    .unwrap_or(row.checked)
            }),
        }
    }

    /// Read confirmed rows in core order.
    pub fn confirmed(self) -> impl Iterator<Item = &'a StrategySnapshot> {
        let (live, owned) = match self.source {
            Source::Live(strats) => (Some(strats), None),
            Source::Owned(state) => (None, Some(state)),
        };
        live.into_iter()
            .flat_map(StratsState::snapshots)
            .chain(owned.into_iter().flat_map(|state| state.confirmed.iter()))
    }

    /// Look up the runtime phase of one unresolved edit without scanning the full set.
    pub fn edit_status(self, id: u64) -> Option<StrategyEditStatus> {
        match self.source {
            Source::Live(strats) => strats.strategy_edit(id).map(|edit| edit.status()),
            Source::Owned(state) => state.open_edits.get(&id).map(|edit| edit.status),
        }
    }

    /// Read desired rows and submission times for both pending and timed-out edits.
    pub fn open_edits(self) -> impl Iterator<Item = (u64, MoonTime, &'a StrategySnapshot)> {
        let (live, owned) = match self.source {
            Source::Live(strats) => (Some(strats), None),
            Source::Owned(state) => (None, Some(state)),
        };
        live.into_iter()
            .flat_map(StratsState::strategy_edits)
            .map(|(id, edit)| (id, edit.submitted_at(), edit.desired()))
            .chain(
                owned
                    .into_iter()
                    .flat_map(|state| &state.open_edits)
                    .map(|(&id, edit)| (id, edit.submitted_at, &edit.desired)),
            )
    }

    /// Read the confirmed folder tree. MoonProto iterates its folder map in unspecified order.
    pub fn folders(self) -> impl Iterator<Item = &'a str> {
        let (live, owned) = match self.source {
            Source::Live(strats) => (Some(strats), None),
            Source::Owned(state) => (None, Some(state)),
        };
        live.into_iter().flat_map(StratsState::folder_paths).chain(
            owned
                .into_iter()
                .flat_map(|state| state.folders.iter().map(String::as_str)),
        )
    }

    /// Return the confirmed strategy-list cursor.
    pub fn last_modified(self) -> u64 {
        match self.source {
            Source::Live(strats) => strats.last_modified(),
            Source::Owned(state) => state.last_modified,
        }
    }

    /// Return the independent confirmed folder-tree cursor.
    pub fn folders_last_modified(self) -> i64 {
        match self.source {
            Source::Live(strats) => strats.folders_last_modified(),
            Source::Owned(state) => state.folders_last_modified,
        }
    }

    /// Return the last published strategy server epoch.
    pub fn last_server_epoch(self) -> u64 {
        match self.source {
            Source::Live(strats) => strats.last_server_epoch,
            Source::Owned(state) => state.last_server_epoch,
        }
    }

    /// Borrow the schema for the same published state as the rows.
    pub fn schema(self) -> Option<&'a StrategySchema> {
        match self.source {
            Source::Live(strats) => strats.strategy_schema(),
            Source::Owned(state) => state.schema.as_ref(),
        }
    }

    /// Return the active strategy IDs if the core published a runtime report.
    pub fn active_strategy_ids(self) -> Option<Arc<[u64]>> {
        match self.source {
            Source::Live(strats) => strats.active_strategy_ids(),
            Source::Owned(state) => state.active_strategy_ids.clone(),
        }
    }

    /// Return the last reported strategy engine status.
    pub fn strategies_running(self) -> Option<bool> {
        match self.source {
            Source::Live(strats) => strats.strategies_running(),
            Source::Owned(state) => state.strategies_running,
        }
    }
}
