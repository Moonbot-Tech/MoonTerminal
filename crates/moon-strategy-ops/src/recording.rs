//! In-memory recorder for the strategy command goldens.

use std::{cell::RefCell, collections::HashMap};

use moonproto::{MoonClientError, StrategySnapshot};

use crate::{
    view::{StrategyState, StrategyView},
    wire::StrategyWire,
};

pub mod golden;

/// Request UID [`RecordingCore`] returns for every Start, so a test can address its receipt.
pub const START_REQUEST_UID: u64 = 0x5A47;

/// Request UID [`RecordingCore`] returns for every Stop.
pub const STOP_REQUEST_UID: u64 = 0x5709;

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
    echo_snapshot: bool,
    fail_sync: bool,
    fail_checks: bool,
    fail_deletes: bool,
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
            echo_snapshot: false,
            fail_sync: false,
            fail_checks: false,
            fail_deletes: false,
        }
    }

    /// Echo queued snapshot carry commands at the next read, keeping extras until deleted.
    pub fn with_snapshot_echo(mut self) -> Self {
        self.echo_snapshot = true;
        self
    }

    /// Refuse each staged checkbox change while recording its ID.
    pub fn rejecting_checks(mut self) -> Self {
        self.fail_checks = true;
        self
    }

    /// Refuse each delete while recording its ID.
    pub fn rejecting_deletes(mut self) -> Self {
        self.fail_deletes = true;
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
                    confirm_rows(&mut state, rows, self.echo_snapshot);
                }
                WireCall::SyncWithFolders { rows, paths } if !self.fail_sync => {
                    confirm_rows(&mut state, rows, self.echo_snapshot);
                    confirm_folders(&mut state, paths);
                }
                WireCall::SyncFolders { paths } if !self.fail_sync => {
                    confirm_folders(&mut state, paths);
                }
                WireCall::SetChecked {
                    strategy_id,
                    checked,
                } if !self.fail_checks => {
                    echo.checks.insert(*strategy_id, *checked);
                }
                WireCall::SendCheckedDelta | WireCall::Start | WireCall::Stop => {
                    for id in echo.checks.keys() {
                        state.acknowledged_checks.remove(id);
                    }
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
                } if !self.fail_deletes => {
                    state.folders = crate::folders::without(&state.folders, folder_path);
                    state.folders_last_modified = state.folders_last_modified.saturating_add(1);
                }
                WireCall::Delete { strategy_id, .. } if !self.fail_deletes => {
                    state
                        .confirmed
                        .retain(|row| row.strategy_id != *strategy_id);
                    state.open_edits.remove(strategy_id);
                    state.acknowledged_checks.remove(strategy_id);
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
        if self.echo_snapshot {
            self.echo();
        }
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
        if self.fail_deletes {
            return Err(MoonClientError::StateUnavailable("fixture rejected delete"));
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
        if self.fail_checks {
            return Err(MoonClientError::StateUnavailable("fixture rejected check"));
        }
        Ok(())
    }

    /// Send staged checkbox changes.
    fn send_checked_delta(&self) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(WireCall::SendCheckedDelta);
        Ok(())
    }

    /// Start checked strategies.
    fn start(&self) -> Result<u64, MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Start);
        Ok(START_REQUEST_UID)
    }

    /// Stop checked strategies.
    fn stop(&self) -> Result<u64, MoonClientError> {
        self.calls.borrow_mut().push(WireCall::Stop);
        Ok(STOP_REQUEST_UID)
    }
}

/// Confirm the submitted list and advance its cursor once.
fn confirm_rows(state: &mut StrategyState, rows: &[StrategySnapshot], snapshot_carry: bool) {
    let mut confirmed = rows.to_vec();
    if snapshot_carry {
        let previous: HashMap<_, _> = state
            .confirmed
            .iter()
            .map(|row| (row.strategy_id, row.checked))
            .collect();
        let wanted: std::collections::HashSet<_> = rows.iter().map(|row| row.strategy_id).collect();
        for row in &mut confirmed {
            row.checked = previous.get(&row.strategy_id).copied().unwrap_or_default();
        }
        confirmed.extend(
            state
                .confirmed
                .drain(..)
                .filter(|row| !wanted.contains(&row.strategy_id)),
        );
    }
    state.confirmed = confirmed;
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
