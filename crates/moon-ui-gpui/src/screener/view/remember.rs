//! The column menu's "Remember selection": what the bottom bar held when a Screener window closed,
//! handed to the next Screener window of the same run.
//!
//! The switch itself is saved (`layout.screener_remember_selection`); the selection is not. It
//! lives in `Backend::screener_selection` for the life of the process only, because the trader
//! asked for it to survive closing the window, not a restart. It is written once, when the view is
//! released, and read once, when the next view is built — nothing observes it in between, so
//! storing it wakes nobody.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{App, Context};
use moon_core::market::listing::Listing;
use moon_core::session::CoreId;
use moon_core::venue::MarketKind;

use super::super::auto_figures::ScanBook;
use super::ScreenerView;
use super::scan::ScanChoice;

/// The bottom bar's controls as a closing Screener window left them.
///
/// Core ids may name a core that is gone by the time the window reopens; the view's own filter
/// pass drops those (`ScreenerView::filter_cached`), exactly as it does for a core that goes away
/// while the window is open.
#[derive(Clone)]
pub(crate) struct ScreenerSelection {
    /// The source selector's ticked cores; empty is every core.
    pub(super) sel_cores: HashSet<CoreId>,
    /// The Type list's ticked kinds; empty is every kind.
    pub(super) type_sel: HashSet<Option<MarketKind>>,
    /// The Listed list's ticked answers; empty is every answer.
    pub(super) listed_sel: HashSet<Listing>,
    /// The Market box's text, a trailing space (exact ticker) included.
    pub(super) coin: String,
    /// The Vol. box's text, empty included: a cleared box means "no volume floor".
    pub(super) dvol: String,
    /// The auto-figures list's choice and the approach box beside it.
    pub(super) scan_choice: ScanChoice,
    pub(super) scan_pct: String,
    /// The last Calculate press's answers, only when that run finished ([`finished_book`]).
    pub(super) scan_book: Option<Rc<ScanBook>>,
}

/// `book` when its run is complete or it was never pressed, `None` while a run is in progress.
///
/// A run's slices are delivered by the closing window's task, which dies with it: a half-filled
/// book handed to the next window would show "running" forever with nothing left to finish it.
/// Dropping it leaves the reopened window asking for a press, which is the truth.
pub(super) fn finished_book(book: &Rc<ScanBook>) -> Option<Rc<ScanBook>> {
    book.progress().is_none().then(|| Rc::clone(book))
}

impl ScreenerView {
    /// The selection this window would hand to the next one.
    pub(super) fn selection(&self, cx: &App) -> ScreenerSelection {
        ScreenerSelection {
            sel_cores: self.sel_cores.clone(),
            type_sel: self.type_sel.clone(),
            listed_sel: self.listed_sel.clone(),
            coin: self.coin_input.read(cx).value().to_string(),
            dvol: self.dvol_input.read(cx).value().to_string(),
            scan_choice: self.scan_choice,
            scan_pct: self.scan_pct_input.read(cx).value().to_string(),
            scan_book: finished_book(&self.scan_book),
        }
    }

    /// Turn "Remember selection" on or off and save the switch.
    ///
    /// Turning it off also forgets a selection kept from an earlier window, so a later "on" starts
    /// from what the window shows then, never from something closed before the switch was off.
    /// Nothing on screen changes: the switch decides what the NEXT window starts with.
    pub(super) fn set_remember_selection(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.remember_selection == on {
            return;
        }
        self.remember_selection = on;
        self.backend.update(cx, |b, _| {
            b.layout.screener_remember_selection = Some(on);
            b.layout_dirty = true;
            if !on {
                b.screener_selection = None;
            }
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
