//! Pairing the two presses of a Report row double-click with the row the FIRST press clicked.
//!
//! The comment pane under the table follows the current row, so the first press of a double-click
//! can make it appear, disappear or change height. When a frame is drawn before the second press,
//! the table changes height with it, and at the bottom of the scroll the list re-clamps its offset:
//! the rows move under a pointer that did not (#1598). The table then reports the double-click for
//! whatever row slid under the second press — or for nothing, when the pane now covers that spot.
//!
//! The platform already decides which two presses form a double-click: it numbers every press of a
//! window (`click_count`, from `GetDoubleClickTime` and `SM_CXDOUBLECLK` in the GPUI fork's
//! `ClickState`) without looking at what was hit. The panel sees each press inside it before any
//! row does (capture phase on its root) and each press outside its bounds (`on_mouse_down_out`), so
//! the second press finds the first one's outcome here — no timing or distance guess.
//!
//! Known limit: a press on an overlay that occludes the panel (a popup or menu drawn over it) is
//! neither hovered nor outside, so it reaches neither listener. A row clicked BEFORE such a press
//! could then pair with a second press that the platform paired with the overlay press. That needs
//! the overlay to vanish between two presses on one spot inside the double-click time, and every
//! overlay in this panel is opened by a press the tracker does see.

use gpui::{Modifiers, MouseButton};

use super::selection::ReportRowKey;

/// Where the current left-button press series stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Series {
    /// No series this tracker can act on: nothing pressed yet, a press outside the panel, another
    /// button, or a second press whose first one clicked no row.
    #[default]
    Idle,
    /// A first press landed in the panel; its release has not clicked a row (yet).
    Pressed,
    /// The first press clicked this row.
    Clicked(ReportRowKey),
    /// The second press opened the first press's row; the rest of the series is part of that
    /// double-click, so the table's own row events for it are swallowed.
    Resolved,
}

/// Double-click tracker for one Report panel.
#[derive(Debug, Default)]
pub(super) struct RowDoubleClick {
    series: Series,
}

impl RowDoubleClick {
    /// Record a press that landed inside the panel, before any child sees it.
    ///
    /// Args:
    ///     button: Mouse button of the press.
    ///     click_count: The platform's count for this press.
    ///     modifiers: Modifiers held at the press.
    ///
    /// Returns:
    ///     The row to highlight and open when this press completes a plain double-click whose first
    ///     press clicked a row. Shift and Ctrl/Command double-clicks return `None`: the two clicks
    ///     are a range or toggle gesture whose result must stand, as the table callback already
    ///     treats them.
    pub(super) fn press(
        &mut self,
        button: MouseButton,
        click_count: usize,
        modifiers: Modifiers,
    ) -> Option<ReportRowKey> {
        let previous = std::mem::take(&mut self.series);
        if button != MouseButton::Left {
            return None;
        }
        match (click_count, previous) {
            (0 | 1, _) => {
                self.series = Series::Pressed;
                None
            }
            (2, Series::Clicked(key)) if !modifiers.shift && !modifiers.secondary() => {
                self.series = Series::Resolved;
                Some(key)
            }
            // A triple click continues the double-click that already opened its row; without this
            // its release would reach the table as a plain click and clear that row's selection.
            (3.., Series::Resolved) => {
                self.series = Series::Resolved;
                None
            }
            _ => None,
        }
    }

    /// Record a press that landed outside the panel: it starts a series this panel never saw.
    pub(super) fn press_elsewhere(&mut self) {
        self.series = Series::Idle;
    }

    /// Record the table's row click and say whether it should apply as usual.
    ///
    /// Args:
    ///     key: Stable identity of the clicked row, `None` for a row without one.
    ///
    /// Returns:
    ///     `false` when the click is the release of a double-click this tracker already resolved —
    ///     it would otherwise select, or toggle off, the row that slid under the pointer.
    pub(super) fn row_clicked(&mut self, key: Option<ReportRowKey>) -> bool {
        match self.series {
            Series::Pressed => {
                if let Some(key) = key {
                    self.series = Series::Clicked(key);
                }
                true
            }
            Series::Resolved => false,
            Series::Idle | Series::Clicked(_) => true,
        }
    }

    /// Whether the press series in progress was already resolved as a double-click here, so the
    /// table's own double-click callback for it must do nothing.
    pub(super) fn resolved(&self) -> bool {
        self.series == Series::Resolved
    }
}

#[cfg(test)]
mod tests;
