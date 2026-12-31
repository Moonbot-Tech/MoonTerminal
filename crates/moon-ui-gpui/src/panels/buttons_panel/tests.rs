//! Observe the actual target and editor access passed to a placed control's painter.

thread_local! {
    /// The detached and docked fixtures run on their own rendering threads.
    pub(crate) static PAINTER: std::cell::Cell<Option<(gpui::WindowId, bool)>> = const {
        std::cell::Cell::new(None)
    };
}
