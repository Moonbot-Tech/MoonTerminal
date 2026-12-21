//! The one overlay a chart host is showing.
//!
//! A chart host — the tab strip or a detached window — carries eight overlays that all hang off the
//! same toolbar row: the ⚙ layout popup, candles, graphics, the trade history, labels, volumes, the
//! drawing-tool defaults panel and the market-search list. They used to be independent `bool`s, and nothing but
//! a side effect kept them apart: `MoonPopover` dismisses itself on an outside click in the CAPTURE
//! phase, which happens to fire before the neighbouring button's own press. Two of them never took that
//! path — labels turns outside-click dismissal off because its dropdown menus paint in their own
//! deferred layers, and the tool panel and coin list are plain elements whose dismiss layer sits
//! UNDER the button row, so a press on a settings button never reaches it — and those two stayed on
//! screen under whatever opened next.
//!
//! One slot holding one value removes the question: opening anything displaces whatever was there,
//! and no combination of handlers can leave two up. What a displaced popup owes on the way out (⚙
//! commits its layout fields and custom name) belongs to the host trait, not here — this type is pure state.

/// One of a chart host's mutually exclusive overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChartPopup {
    /// ⚙ layout settings for the target tab.
    Layout,
    /// Candles and trades display settings.
    Candle,
    /// The chart-graphics palette: the lines over the plot and the live trade marks.
    Graphics,
    /// How the closed trades are drawn.
    History,
    /// The chart-labels module list.
    Labels,
    /// The auto-figure rows of the target's KIND of chart: levels, trend lines, squeezes.
    AutoFigures,
    /// The volume indicators: the bottom band and the horizontal volumes' zone.
    Volumes,
    /// Defaults for the armed drawing tool. Tab strip only — a detached window draws no tool row.
    FigStyle,
    /// The market-search match list.
    Coin,
}

/// The single overlay slot: at most one [`ChartPopup`], so two cannot be open at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PopupSlot {
    current: Option<ChartPopup>,
    /// A single click or Enter after '+' creates a custom tab. The intent expires on dismissal.
    new_tab: bool,
}

impl PopupSlot {
    /// Keep the same intent when focus on the input reopens its own popup.
    pub(super) fn pick_for_new_tab(&mut self) {
        self.new_tab = self.shows(ChartPopup::Coin);
    }

    /// The shortcut also pins the search input in a workspace that hides it.
    pub(super) fn picking_for_new_tab(self) -> bool {
        self.new_tab
    }

    /// Which overlay, if any, must be settled before its target tab changes.
    pub(super) fn current(self) -> Option<ChartPopup> {
        self.current
    }

    /// Whether `popup` is the one showing.
    ///
    /// Args:
    ///     popup: The overlay to test.
    ///
    /// Returns:
    ///     `true` when the slot holds exactly that overlay.
    pub(crate) fn shows(self, popup: ChartPopup) -> bool {
        self.current == Some(popup)
    }

    /// Put `popup` in the slot, displacing whatever was there.
    ///
    /// Args:
    ///     popup: The overlay to show.
    ///
    /// Returns:
    ///     The overlay it displaced, or `None` when the slot was empty or already held `popup`.
    ///     The caller settles that one's outstanding business (see `LayoutPopupHost`).
    pub(crate) fn show(&mut self, popup: ChartPopup) -> Option<ChartPopup> {
        self.new_tab &= popup == ChartPopup::Coin;
        self.current.replace(popup).filter(|prev| *prev != popup)
    }

    /// Empty the slot, but only if `popup` is what it holds.
    ///
    /// The ownership check is load-bearing rather than defensive. `MoonPopover` reports a close
    /// TWICE for one press on an open popup's own button — once from the outside-click handler and
    /// once as the trigger re-arms — and by the second report the slot may already hold the popup
    /// that press opened. An unconditional clear would shut that one too.
    ///
    /// Args:
    ///     popup: The overlay asking to be hidden.
    ///
    /// Returns:
    ///     Whether it was the one showing, and so was hidden.
    pub(crate) fn hide(&mut self, popup: ChartPopup) -> bool {
        if self.current != Some(popup) {
            return false;
        }
        self.new_tab = false;
        self.current = None;
        true
    }
}

#[cfg(test)]
mod tests;
