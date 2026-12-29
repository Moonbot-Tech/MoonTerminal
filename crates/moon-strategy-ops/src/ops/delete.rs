//! Delete only the confirmed, stopped strategy the caller selected.

use moonproto::{MoonClientError, StrategyEditStatus};

use crate::{
    fields::{strat_display_name, strat_id_name},
    folders::sendable,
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

/// Require a stopped row with neither a staged check nor a pending uncheck.
pub fn require_deletable(view: StrategyView<'_>, id: u64) -> Result<(), NotDeletable> {
    (view.snapshot(id).is_some_and(|s| !s.checked)
        && view.confirmed_checked(id) == Some(false)
        && strategy_is_active(
            view.active_strategy_ids().as_deref(),
            view.strategies_running(),
            id,
        )
        .0 == Some(false))
    .then_some(())
    .ok_or(NotDeletable)
}

/// The row selected for deletion. A concurrent change elsewhere on the core is harmless.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteTarget {
    pub id: u64,
    pub name: String,
    pub folder_path: String,
    pub last_edit_ms: i64,
}

impl DeleteTarget {
    /// The optional folder travels with each ID. The core removes it only when empty.
    pub fn submit(
        &self,
        wire: &impl StrategyWire,
        placements: &crate::placement::PlacementGuard,
        folder: &str,
    ) -> Result<(), DeleteRefused> {
        if placements.edited_after(self.id, self.last_edit_ms) {
            return Err(DeleteRefused {
                name: self.name.clone(),
                stop_first: false,
                error: "a newer strategy edit is queued".into(),
            });
        }
        delete(wire, self.id, Some(self), folder)
    }
}

/// Queue a delete by ID after checking only that the row is stopped and unchecked.
/// Use [`DeleteTarget::submit`] to guard a prior selection against edits and moves.
pub fn delete_stopped(wire: &impl StrategyWire, id: u64) -> Result<(), DeleteRefused> {
    delete(wire, id, None, "")
}

/// Recheck the selected row and its activity in one snapshot before queuing the delete.
fn delete(
    wire: &impl StrategyWire,
    id: u64,
    expected: Option<&DeleteTarget>,
    folder: &str,
) -> Result<(), DeleteRefused> {
    let name = wire
        .with_view(|view| {
            let row = view.snapshot(id).ok_or_else(|| DeleteRefused {
                name: strat_id_name(id),
                stop_first: false,
                error: "the core no longer has this strategy".into(),
            })?;
            let name = strat_display_name(row);
            if let Some(target) = expected {
                if target.name != name
                    || target.folder_path != row.path.as_ref()
                    || target.last_edit_ms != row.last_edit_time().unix_millis()
                {
                    return Err(DeleteRefused {
                        name,
                        stop_first: false,
                        error: "the strategy changed before deletion".into(),
                    });
                }
                if view.edit_status(id) == Some(StrategyEditStatus::Pending) {
                    return Err(DeleteRefused {
                        name,
                        stop_first: false,
                        error: "a strategy edit is awaiting core confirmation".into(),
                    });
                }
            }
            match require_deletable(view, id) {
                Ok(()) => Ok(name),
                Err(error) => Err(DeleteRefused {
                    name,
                    stop_first: true,
                    error: error.to_string(),
                }),
            }
        })
        .ok_or_else(|| DeleteRefused {
            name: strat_id_name(id),
            stop_first: false,
            error: "no live strategy snapshot".into(),
        })??;
    let path = if sendable(std::iter::once(folder)) {
        folder
    } else {
        ""
    };
    wire.delete(id, path).map_err(|error| DeleteRefused {
        name,
        stop_first: false,
        error: error.to_string(),
    })
}

/// Queue deletion of an empty folder using MoonProto's zero strategy ID.
pub fn delete_folder(wire: &impl StrategyWire, path: &str) -> Result<(), MoonClientError> {
    wire.delete(0, path)
}

#[cfg(test)]
mod tests;
