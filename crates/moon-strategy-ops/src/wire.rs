//! Strategy state access and the MoonProto submission surface.

use moonproto::{MoonClient, MoonClientError, StrategySnapshot};

use crate::view::StrategyView;

/// Read strategy state and submit the same operations exposed by the MoonProto handle.
pub trait StrategyWire {
    /// Read one published strategy view without copying rows, pending edits, folders, or schema.
    ///
    /// The callback must not call back into this wire while the view is borrowed.
    fn with_view<T>(&self, read: impl FnOnce(StrategyView<'_>) -> T) -> Option<T>;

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

    /// Start checked strategies; returns the request UID the core's Start/Stop receipt carries
    /// (MoonBot 7.74 F6+; an older core executes without a receipt).
    fn start(&self) -> Result<u64, MoonClientError>;

    /// Stop checked strategies; returns the request UID, as [`Self::start`].
    fn stop(&self) -> Result<u64, MoonClientError>;
}

impl StrategyWire for MoonClient {
    /// Keep the published snapshot alive for the duration of the read.
    fn with_view<T>(&self, read: impl FnOnce(StrategyView<'_>) -> T) -> Option<T> {
        self.snapshot()
            .map(|snap| read(StrategyView::from_strats(snap.strats())))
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
    fn start(&self) -> Result<u64, MoonClientError> {
        self.strategies().start()
    }

    /// Stop checked strategies.
    fn stop(&self) -> Result<u64, MoonClientError> {
        self.strategies().stop()
    }
}
