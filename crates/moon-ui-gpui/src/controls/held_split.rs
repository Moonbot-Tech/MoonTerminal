use gpui::{App, AppContext, Entity};
use moon_ui::MoonResizableState;

/// MoonUI distributes a resize over both panes. Start a fresh split for a new viewport
/// or fitted width, without publishing a user resize. During a drag the preference
/// stays unchanged until mouse-up, so redraws keep the live divider.
pub(crate) struct HeldSplit {
    state: Entity<MoonResizableState>,
    made_for: (f32, f32),
}

impl HeldSplit {
    /// A splitter nothing was drawn with yet.
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|_| MoonResizableState::default()),
            made_for: (0.0, 0.0),
        }
    }

    /// The state to draw a panel `size` long with, in a window with `room` for both, in pixels.
    pub(crate) fn at(&mut self, room: f32, size: f32, cx: &mut App) -> &Entity<MoonResizableState> {
        if self.made_for != (room, size) {
            self.made_for = (room, size);
            self.state = cx.new(|_| MoonResizableState::default());
        }
        &self.state
    }
}
