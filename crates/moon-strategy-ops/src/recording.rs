//! In-memory recorder for the strategy command goldens.

use std::{cell::RefCell, collections::HashMap};

use moonproto::{MoonClientError, StrategySnapshot};

use crate::{
    view::{StrategyState, StrategyView},
    wire::StrategyWire,
};

/// One wire invocation and its complete payload, in golden output order.
#[derive(Debug)]
pub enum WireCall {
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
pub struct RecordingCore {
    state: RefCell<StrategyState>,
    echo: RefCell<EchoState>,
    calls: RefCell<Vec<WireCall>>,
    echo_deletes: bool,
    fail_sync: bool,
}

/// How much of the recorded stream the fixture has confirmed.
#[derive(Default)]
struct EchoState {
    next_call: usize,
    checks: HashMap<u64, bool>,
}

impl RecordingCore {
    /// Start with confirmed fixture state and no submissions.
    pub fn new(state: StrategyState) -> Self {
        Self {
            state: RefCell::new(state),
            echo: RefCell::default(),
            calls: RefCell::new(Vec::new()),
            echo_deletes: false,
            fail_sync: false,
        }
    }

    /// Have strategy deletes update the next view for the snapshot carry confirmation.
    pub fn with_delete_echo(mut self) -> Self {
        self.echo_deletes = true;
        self
    }

    /// Record synchronization attempts but refuse them before they reach the queue.
    pub fn rejecting_sync(mut self) -> Self {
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

    /// Apply accepted submissions since the last echo to the confirmed fixture state.
    ///
    /// ```
    /// use moon_strategy_ops::{recording::RecordingCore, view::StrategyState, wire::StrategyWire};
    ///
    /// let core = RecordingCore::new(StrategyState::default());
    /// core.sync_local_folders(vec!["dir/a".into()]).unwrap();
    /// core.echo();
    /// assert_eq!(core.with_view(|view| view.folders().count()), Some(1));
    /// ```
    pub fn echo(&self) {
        let calls = self.calls.borrow();
        let mut state = self.state.borrow_mut();
        let mut echo = self.echo.borrow_mut();
        for call in &calls[echo.next_call..] {
            match call {
                WireCall::Sync { rows } | WireCall::SyncApplyToOrders { rows }
                    if !self.fail_sync =>
                {
                    confirm_rows(&mut state, rows);
                }
                WireCall::SyncWithFolders { rows, paths } if !self.fail_sync => {
                    confirm_rows(&mut state, rows);
                    confirm_folders(&mut state, paths);
                }
                WireCall::SyncFolders { paths } if !self.fail_sync => {
                    confirm_folders(&mut state, paths);
                }
                WireCall::SetChecked {
                    strategy_id,
                    checked,
                } => {
                    echo.checks.insert(*strategy_id, *checked);
                }
                WireCall::SendCheckedDelta | WireCall::Start | WireCall::Stop => {
                    for row in &mut state.confirmed {
                        if let Some(checked) = echo.checks.get(&row.strategy_id) {
                            row.checked = *checked;
                        }
                    }
                    echo.checks.clear();
                    match call {
                        WireCall::Start => state.strategies_running = Some(true),
                        WireCall::Stop => state.strategies_running = Some(false),
                        _ => {}
                    }
                }
                WireCall::Delete {
                    strategy_id: 0,
                    folder_path,
                } => {
                    state.folders = crate::folders::without(&state.folders, folder_path);
                    state.folders_last_modified = state.folders_last_modified.saturating_add(1);
                }
                WireCall::Delete { strategy_id, .. } => {
                    state
                        .confirmed
                        .retain(|row| row.strategy_id != *strategy_id);
                    state.open_edits.remove(strategy_id);
                }
                _ => {}
            }
        }
        echo.next_call = calls.len();
    }

    /// Return the recorded submissions in call order.
    pub fn into_calls(self) -> Vec<WireCall> {
        self.calls.into_inner()
    }
}

impl StrategyWire for RecordingCore {
    /// Read the fixture's current confirmed state.
    fn with_view<T>(&self, read: impl FnOnce(StrategyView<'_>) -> T) -> Option<T> {
        Some(read(StrategyView::from_state(&self.state.borrow())))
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
            self.state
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

/// Confirm the submitted list and advance its cursor once.
fn confirm_rows(state: &mut StrategyState, rows: &[StrategySnapshot]) {
    state.confirmed = rows.to_vec();
    state.open_edits.clear();
    state.last_modified = state.last_modified.saturating_add(1);
}

/// Confirm the submitted folder tree and advance its independent cursor once.
fn confirm_folders(state: &mut StrategyState, paths: &[String]) {
    state.folders = paths.to_vec();
    state.folders_last_modified = state.folders_last_modified.saturating_add(1);
}

#[cfg(test)]
mod tests;
