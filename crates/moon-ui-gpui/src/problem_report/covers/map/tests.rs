//! Synthetic frame numbers for native capture and retry tests.

impl super::FrameNumbers {
    /// Let a minimal test root use the production marker without a live dock.
    pub(in crate::problem_report) fn test_stamp(window: &gpui::Window) -> Option<gpui::AnyElement> {
        super::stamp(window, None)
    }

    /// The frame the native reader would see immediately after this paint.
    pub(crate) fn latest(&self) -> u32 {
        self.frames.lock().unwrap().last().unwrap().0
    }

    /// Some test clients only care whether the frame was accepted.
    pub(crate) fn contains(&self, number: u32) -> bool {
        self.theme(number).is_some()
    }

    /// Supply the frame painted by a synthetic client without a running GPUI draw.
    pub(crate) fn stamped(number: u32) -> Self {
        let frames = Self::default();
        frames.publish(number);
        frames
    }

    /// Simulate a UI draw while the native reader waits.
    pub(crate) fn publish(&self, number: u32) {
        self.frames
            .lock()
            .unwrap()
            .push((number, super::UiThemeMode::Dark));
    }

    /// Simulate a refused draw before or after a stamp.
    pub(crate) fn reject(&self) {
        self.refuse(super::Refusal::UnwrappedLayer);
    }
}
