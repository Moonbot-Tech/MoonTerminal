//! The tool in the trader's hand: pressed in the header of any cell, the bell or the ruler waits for
//! what he does next on any chart, does it once, and goes off.
//!
//! One for all the cells, because he presses the button of one coin and may go on over another. One
//! tool at a time, because the next press on a chart can be only one thing. The cells observe it;
//! nothing else says what is armed.

use gpui::{Context, FocusHandle, Window};

/// What a button of a cell's header arms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    /// The next click sets an alert at the price clicked.
    Bell,
    /// The next drag measures, and what it measured stays on the chart.
    Ruler,
}

pub(super) struct Armed {
    tool: Option<Tool>,
    /// The page's keyboard: Esc puts the tool down, and is heard only while the page has it.
    page: FocusHandle,
}

impl Armed {
    pub(super) fn new(page: FocusHandle) -> Self {
        Self { tool: None, page }
    }

    pub(super) fn tool(&self) -> Option<Tool> {
        self.tool
    }

    /// A press on the button of `tool`: take it, instead of the other one, or change one's mind.
    pub(super) fn press(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.tool = (self.tool != Some(tool)).then_some(tool);
        if self.tool.is_some() {
            window.focus(&self.page, cx);
        }
        cx.notify();
    }

    /// Put it down.
    ///
    /// Returns:
    ///     Whether any was armed.
    pub(super) fn disarm(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.tool.take().is_some();
        if was {
            cx.notify();
        }
        was
    }
}
