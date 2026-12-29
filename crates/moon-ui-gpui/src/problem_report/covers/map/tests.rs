//! Synthetic frame numbers for native capture and retry tests.

impl super::FrameNumbers {
    /// Supply the frame painted by a synthetic client without a running GPUI draw.
    pub(crate) fn stamped(number: u32) -> Self {
        let frames = Self::default();
        frames.publish(number);
        frames
    }

    /// Simulate a UI draw while the native reader waits.
    pub(crate) fn publish(&self, number: u32) {
        self.frames.lock().unwrap().push(number);
    }

    /// Simulate a refused draw before or after a stamp.
    pub(crate) fn reject(&self) {
        self.refuse(super::Refusal::UnwrappedLayer);
    }
}
