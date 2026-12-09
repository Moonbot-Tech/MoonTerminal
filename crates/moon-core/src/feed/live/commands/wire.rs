//! Strategy state and command surface shared by the live drain and snapshot carry.

use std::{collections::HashMap, sync::Arc};

use moonproto::state::StratsState;
use moonproto::{MoonClient, MoonClientError, MoonTime, StrategySchema, StrategySnapshot};

/// The parts of one published strategy snapshot used to plan a submission.
#[derive(Clone, Default)]
pub(crate) struct StrategyView {
    pub(crate) confirmed: Vec<StrategySnapshot>,
    pub(crate) open_edits: HashMap<u64, OpenEdit>,
    pub(crate) folders: Vec<String>,
    pub(crate) last_modified: u64,
    pub(crate) folders_last_modified: i64,
    pub(crate) last_server_epoch: u64,
    pub(crate) schema: Option<StrategySchema>,
    pub(crate) active_strategy_ids: Option<Arc<[u64]>>,
    pub(crate) strategies_running: Option<bool>,
}

/// An unresolved edit indexed by strategy ID, including edits that have timed out.
#[derive(Clone)]
pub(crate) struct OpenEdit {
    pub(crate) submitted_at: MoonTime,
    pub(crate) desired: StrategySnapshot,
}

impl StrategyView {
    /// Capture the planning view without mixing revisions from different snapshots.
    pub(crate) fn from_strats(strats: &StratsState) -> Self {
        Self {
            confirmed: strats.snapshots().cloned().collect(),
            open_edits: strats
                .strategy_edits()
                .map(|(id, edit)| {
                    (
                        id,
                        OpenEdit {
                            submitted_at: edit.submitted_at(),
                            desired: edit.desired().clone(),
                        },
                    )
                })
                .collect(),
            folders: strats.folder_paths().map(str::to_owned).collect(),
            last_modified: strats.last_modified(),
            folders_last_modified: strats.folders_last_modified(),
            last_server_epoch: strats.last_server_epoch,
            schema: strats.strategy_schema().cloned(),
            active_strategy_ids: strats.active_strategy_ids(),
            strategies_running: strats.strategies_running(),
        }
    }

    /// Find a confirmed strategy by the core-assigned ID.
    pub(crate) fn snapshot(&self, id: u64) -> Option<&StrategySnapshot> {
        self.confirmed.iter().find(|row| row.strategy_id == id)
    }
}

/// Read strategy state and submit the same operations exposed by the MoonProto handle.
pub(crate) trait StrategyWire {
    /// Capture the current strategy state, if the client has published a snapshot.
    fn view(&self) -> Option<StrategyView>;

    /// Queue deletion of a strategy or folder.
    fn delete(
        &self,
        strategy_id: u64,
        folder_path: impl Into<String>,
    ) -> Result<(), MoonClientError>;

    /// Synchronize the complete strategy list in order.
    fn sync_local_strategies(&self, rows: Vec<StrategySnapshot>) -> Result<(), MoonClientError>;

    /// Synchronize with a one-shot standing BUY refresh.
    fn sync_local_strategies_and_apply_to_orders(
        &self,
        rows: Vec<StrategySnapshot>,
    ) -> Result<(), MoonClientError>;

    /// Submit the complete desired folder tree.
    fn sync_local_folders(&self, paths: Vec<String>) -> Result<(), MoonClientError>;

    /// Submit the ordered strategy list and folder tree together.
    fn sync_local_strategies_with_folders(
        &self,
        rows: Vec<StrategySnapshot>,
        paths: Vec<String>,
    ) -> Result<(), MoonClientError>;

    /// Stage a checkbox change in the runtime.
    fn set_checked(&self, strategy_id: u64, checked: bool) -> Result<(), MoonClientError>;

    /// Send staged checkbox changes.
    fn send_checked_delta(&self) -> Result<(), MoonClientError>;

    /// Start checked strategies.
    fn start(&self) -> Result<(), MoonClientError>;

    /// Stop checked strategies.
    fn stop(&self) -> Result<(), MoonClientError>;
}

impl StrategyWire for MoonClient {
    /// Capture the current strategy state from a single client snapshot.
    fn view(&self) -> Option<StrategyView> {
        Some(StrategyView::from_strats(self.snapshot()?.strats()))
    }

    /// Queue deletion of a strategy or folder.
    fn delete(
        &self,
        strategy_id: u64,
        folder_path: impl Into<String>,
    ) -> Result<(), MoonClientError> {
        self.strategies().delete(strategy_id, folder_path)
    }

    /// Synchronize the complete strategy list in order.
    fn sync_local_strategies(&self, rows: Vec<StrategySnapshot>) -> Result<(), MoonClientError> {
        self.strategies().sync_local_strategies(rows)
    }

    /// Synchronize with a one-shot standing BUY refresh.
    fn sync_local_strategies_and_apply_to_orders(
        &self,
        rows: Vec<StrategySnapshot>,
    ) -> Result<(), MoonClientError> {
        self.strategies()
            .sync_local_strategies_and_apply_to_orders(rows)
    }

    /// Submit the complete desired folder tree.
    fn sync_local_folders(&self, paths: Vec<String>) -> Result<(), MoonClientError> {
        self.strategies().sync_local_folders(paths)
    }

    /// Submit the ordered strategy list and folder tree together.
    fn sync_local_strategies_with_folders(
        &self,
        rows: Vec<StrategySnapshot>,
        paths: Vec<String>,
    ) -> Result<(), MoonClientError> {
        self.strategies()
            .sync_local_strategies_with_folders(rows, paths)
    }

    /// Stage a checkbox change in the runtime.
    fn set_checked(&self, strategy_id: u64, checked: bool) -> Result<(), MoonClientError> {
        self.strategies().set_checked(strategy_id, checked)
    }

    /// Send staged checkbox changes.
    fn send_checked_delta(&self) -> Result<(), MoonClientError> {
        self.strategies().send_checked_delta()
    }

    /// Start checked strategies.
    fn start(&self) -> Result<(), MoonClientError> {
        self.strategies().start()
    }

    /// Stop checked strategies.
    fn stop(&self) -> Result<(), MoonClientError> {
        self.strategies().stop()
    }
}
