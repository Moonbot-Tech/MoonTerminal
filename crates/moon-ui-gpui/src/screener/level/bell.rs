//! The bell of the grid: pressed in any cell, it makes the next click on any chart of the grid an
//! alert at the price clicked, and goes off.
//!
//! One for all the cells, because the trader presses the bell of one coin and may click another. The
//! cells observe it; nothing else says whether it is armed.

use gpui::{Context, FocusHandle, Window};

pub(super) struct Bell {
    armed: bool,
    /// The page's keyboard: Esc disarms the bell, and is heard only while the page has it.
    page: FocusHandle,
}

impl Bell {
    pub(super) fn new(page: FocusHandle) -> Self {
        Self { armed: false, page }
    }

    pub(super) fn armed(&self) -> bool {
        self.armed
    }

    /// A press on it: arm it, or change one's mind.
    pub(super) fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.armed = !self.armed;
        if self.armed {
            window.focus(&self.page, cx);
        }
        cx.notify();
    }

    /// Put it out.
    ///
    /// Returns:
    ///     Whether it was armed.
    pub(super) fn disarm(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.armed);
        if was {
            cx.notify();
        }
        was
    }
}
