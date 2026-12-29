//! Open the management page without scheduling a disk scan.

impl super::ManageState {
    /// The table reads the same snapshot as the live page.
    pub(in crate::analytics::tuner::ticks::tapes) fn show_table(&mut self) {
        self.on = true;
    }
}
