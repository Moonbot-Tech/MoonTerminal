//! Deletion requests with confirmed activity and placement guards.

use moonproto::{MoonClientError, StrategySnapshot};

use crate::{
    fields::{strat_display_name, strat_id_name},
    placement::{PlacementGuard, iter_strategy_placements},
    view::StrategyView,
    wire::StrategyWire,
};

/// A strategy deletion refused locally or by the client queue.
#[derive(Debug)]
pub struct DeleteRefused {
    /// Display name, or the ID when no confirmed row was present.
    pub name: String,
    /// Whether the strategy first needs to be stopped and unchecked.
    pub stop_first: bool,
    /// The reason the request did not leave.
    pub error: String,
}

impl std::fmt::Display for DeleteRefused {
    /// Present the reason without repeating the strategy identity.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for DeleteRefused {}

/// The evidence used to resolve strategy activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivitySource {
    Members,
    EngineStopped,
    Unknown,
}

/// Resolve activity and identify its evidence.
pub fn strategy_is_active(
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
) -> (Option<bool>, ActivitySource) {
    match members {
        Some(ids) => (Some(ids.contains(&id)), ActivitySource::Members),
        None if engine == Some(false) => (Some(false), ActivitySource::EngineStopped),
        None => (None, ActivitySource::Unknown),
    }
}

/// The core has yet to confirm both deletion preconditions.
#[derive(Debug)]
pub struct NotDeletable;

impl std::fmt::Display for NotDeletable {
    /// State what the core must confirm before a deletion can be sent.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the core must confirm the strategy is stopped and unchecked before deletion")
    }
}

impl std::error::Error for NotDeletable {}

/// Require a confirmed unchecked row and proof that it is stopped.
pub fn require_deletable(
    row: Option<&StrategySnapshot>,
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
) -> Result<(), NotDeletable> {
    (row.is_some_and(|s| !s.checked) && strategy_is_active(members, engine, id).0 == Some(false))
        .then_some(())
        .ok_or(NotDeletable)
}

/// Check a confirmed row and return its name for any subsequent submission error.
fn stopped_name(view: StrategyView<'_>, id: u64) -> Result<String, DeleteRefused> {
    let row = view.snapshot(id).ok_or_else(|| DeleteRefused {
        name: strat_id_name(id),
        stop_first: false,
        error: "the core no longer has this strategy".into(),
    })?;
    let name = strat_display_name(row);
    match require_deletable(
        Some(row),
        view.active_strategy_ids().as_deref(),
        view.strategies_running(),
        id,
    ) {
        Ok(()) => Ok(name),
        Err(error) => Err(DeleteRefused {
            name,
            stop_first: true,
            error: error.to_string(),
        }),
    }
}

/// Submit a checked deletion after the caller has released its snapshot read.
fn send_delete(
    wire: &impl StrategyWire,
    id: u64,
    name: Result<String, DeleteRefused>,
) -> Result<(), DeleteRefused> {
    let name = name?;
    wire.delete(id, "").map_err(|error| DeleteRefused {
        name,
        stop_first: false,
        error: error.to_string(),
    })
}

/// Queue deletion only if the latest snapshot confirms the strategy is stopped and unchecked.
pub fn delete_stopped(wire: &impl StrategyWire, id: u64) -> Result<(), DeleteRefused> {
    let name = wire
        .with_view(|view| stopped_name(view, id))
        .unwrap_or_else(|| {
            Err(DeleteRefused {
                name: strat_id_name(id),
                stop_first: false,
                error: "no live strategy snapshot".into(),
            })
        });
    send_delete(wire, id, name)
}

/// Guard the expected placement and the strategy's activity against the same published view.
pub fn delete_if_unchanged(
    wire: &impl StrategyWire,
    placements: &mut PlacementGuard,
    id: u64,
    expected: Vec<(u64, String)>,
) -> Option<Result<(), DeleteRefused>> {
    let name = wire
        .with_view(|view| {
            placements
                .allows_snapshot(Some(iter_strategy_placements(view.confirmed())), expected)
                .then(|| stopped_name(view, id))
        })
        .flatten()?;
    Some(send_delete(wire, id, name))
}

/// Queue deletion of an empty folder using MoonProto's zero strategy ID.
pub fn delete_folder(wire: &impl StrategyWire, path: &str) -> Result<(), MoonClientError> {
    wire.delete(0, path)
}

/// Queue folder deletion only while both placement views match.
pub fn delete_empty_folder(
    wire: &impl StrategyWire,
    placements: &mut PlacementGuard,
    path: &str,
    expected: Vec<(u64, String)>,
) -> Option<Result<(), MoonClientError>> {
    let live = wire.with_view(|view| iter_strategy_placements(view.confirmed()));
    // MoonProto has no atomic delete-if-empty precondition.
    placements
        .allows_snapshot(live, expected)
        .then(|| delete_folder(wire, path))
}

#[cfg(test)]
mod tests;
