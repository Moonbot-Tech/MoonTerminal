//! Open the production matrix and its controlled popup without a key command.

use super::{TriggerView, TriggersState};

impl TriggersState {
    /// Pick a real cell so the pane refresh retains the popup.
    pub(in crate::strategies) fn matrix_fixture(&mut self, popup: bool) {
        self.view = TriggerView::Matrix;
        self.open_cell = popup.then_some((1, 17, None));
    }
}
