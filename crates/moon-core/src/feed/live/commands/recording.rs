//! In-memory recorder for the strategy command goldens.

use std::cell::RefCell;

use moonproto::{MoonClientError, StrategySnapshot};

use super::{StrategyView, StrategyWire};

/// One wire invocation and its complete payload, in golden output order.
#[derive(Debug)]
#[expect(
    dead_code,
    reason = "Golden comparisons consume payloads through derived Debug."
)]
pub(super) enum WireCall {
    Delete {
        strategy_id: u64,
        folder_path: String,
    },
    Sync {
        rows: Vec<StrategySnapshot>,
    },
    SyncApplyToOrders {
        rows: Vec<StrategySnapshot>,
    },
    SyncFolders {
        paths: Vec<String>,
    },
    SyncWithFolders {
        rows: Vec<StrategySnapshot>,
        paths: Vec<String>,
    },
    SetChecked {
        strategy_id: u64,
        checked: bool,
    },
    SendCheckedDelta,
    Start,
    Stop,
}

/// Records submissions against a fixture rather than a live core.
pub(super) struct RecordingCore {
    view: RefCell<StrategyView>,
    calls: RefCell<Vec<WireCall>>,
    echo_deletes: bool,
    fail_sync: bool,
}

impl RecordingCore {
    /// Start with confirmed fixture state and no submissions.
    pub(super) fn new(view: StrategyView) -> Self {
        Self {
            view: RefCell::new(view),
            calls: RefCell::new(Vec::new()),
            echo_deletes: false,
            fail_sync: false,
        }
    }

    /// Have strategy deletes update the next view for the snapshot carry confirmation.
    pub(super) fn with_delete_echo(mut self) -> Self {
        self.echo_deletes = true;
        self
    }

    /// Record synchronization attempts but refuse them before they reach the queue.
    pub(super) fn rejecting_sync(mut self) -> Self {
        self.fail_sync = true;
        self
    }

    /// Report whether the fixture accepted a synchronization attempt.
    fn sync_result(&self) -> Result<(), MoonClientError> {
        if self.fail_sync {
            return Err(MoonClientError::StateUnavailable("fixture rejected sync"));
        }
        Ok(())
    }

    /// Return the recorded submissions in call order.
    pub(super) fn into_calls(self) -> Vec<WireCall> {
        self.calls.into_inner()
    }
}

impl StrategyWire for RecordingCore {
    /// Read the fixture's current confirmed state.
    fn view(&self) -> Option<StrategyView> {
        Some(self.view.borrow().clone())
    }

    /// Queue deletion of a strategy or folder.
    fn delete(
        &self,
        strategy_id: u64,
        folder_path: impl Into<String>,
    ) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Delete {
            strategy_id,
            folder_path: folder_path.into(),
        });
        if self.echo_deletes && strategy_id != 0 {
            self.view
                .borrow_mut()
                .confirmed
                .retain(|row| row.strategy_id != strategy_id);
        }
        Ok(())
    }

    /// Synchronize the complete strategy list in order.
    fn sync_local_strategies(&self, rows: Vec<StrategySnapshot>) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Sync { rows });
        self.sync_result()
    }

    /// Synchronize with a one-shot standing BUY refresh.
    fn sync_local_strategies_and_apply_to_orders(
        &self,
        rows: Vec<StrategySnapshot>,
    ) -> Result<(), MoonClientError> {
        self.calls
            .borrow_mut()
            .push(WireCall::SyncApplyToOrders { rows });
        self.sync_result()
    }

    /// Submit the complete desired folder tree.
    fn sync_local_folders(&self, paths: Vec<String>) -> Result<(), MoonClientError> {
        self.calls
            .borrow_mut()
            .push(WireCall::SyncFolders { paths });
        self.sync_result()
    }

    /// Submit the ordered strategy list and folder tree together.
    fn sync_local_strategies_with_folders(
        &self,
        rows: Vec<StrategySnapshot>,
        paths: Vec<String>,
    ) -> Result<(), MoonClientError> {
        self.calls
            .borrow_mut()
            .push(WireCall::SyncWithFolders { rows, paths });
        self.sync_result()
    }

    /// Stage a checkbox change in the runtime.
    fn set_checked(&self, strategy_id: u64, checked: bool) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::SetChecked {
            strategy_id,
            checked,
        });
        Ok(())
    }

    /// Send staged checkbox changes.
    fn send_checked_delta(&self) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::SendCheckedDelta);
        Ok(())
    }

    /// Start checked strategies.
    fn start(&self) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Start);
        Ok(())
    }

    /// Stop checked strategies.
    fn stop(&self) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Stop);
        Ok(())
    }
}
