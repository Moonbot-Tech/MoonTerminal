//! "Remember selection": the bottom bar kept in `layout.toml` for the next Screener window.
//!
//! While the switch (`layout.screener_remember_selection`) is on, every change of a bottom-bar
//! control writes the bar into `layout.screener_selection` ([`ScreenerView::remember`]), through the
//! layout's usual dirty flag: a crash loses at most the half second before that flush, and typing in
//! a box rewrites the file no more often than it. A window reads the bar once, as it is built
//! ([`opening`]). While the switch is off nothing is written, and switching it off removes what was.
//!
//! The answers of a Calculate press stay out of the file: they describe the market of one moment.
//! A finished set is kept in memory for the next window of the same run ([`KeptAnswers`]).

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{App, Context};
use moon_core::config::{ScreenerSelection, WindowLayout};
use moon_core::market::listing::Listing;
use moon_core::session::CoreId;
use moon_core::venue::MarketKind;

use super::super::auto_figures::ScanBook;
use super::super::table::DEFAULT_MIN_VOL;
use super::scan::ScanChoice;
use super::{LISTED_CHOICES, ScreenerView, TYPE_CHOICES};
use crate::Backend;

/// The finished Calculate answers one Screener window leaves to the next.
pub(crate) struct KeptAnswers(Rc<ScanBook>);

/// Whether "Remember selection" is on.
pub(in crate::screener) fn remembers(layout: &WindowLayout) -> bool {
    layout.screener_remember_selection.unwrap_or(false)
}

/// Switch "Remember selection". Off also removes the stored bar, so that a later "on" starts from
/// what the window shows then.
pub(in crate::screener) fn set_remembers(layout: &mut WindowLayout, on: bool) {
    layout.screener_remember_selection = Some(on);
    if !on {
        layout.screener_selection = None;
    }
}

/// The key a market kind is stored under; `None` is an exchange this build cannot name.
fn type_key(kind: Option<MarketKind>) -> &'static str {
    match kind {
        Some(MarketKind::Spot) => "spot",
        Some(MarketKind::Futures) => "futures",
        Some(MarketKind::Quarterly) => "quarterly",
        None => "unknown",
    }
}

/// The key a Listed answer is stored under. An answer still on its way is never ticked: the list
/// has one tick for both.
fn listed_key(listing: Listing) -> &'static str {
    match listing {
        Listing::Both => "both",
        Listing::SpotOnly => "spot_only",
        Listing::FuturesOnly => "futures_only",
        Listing::Unknown | Listing::Pending => "unknown",
    }
}

/// The choices of a list whose keys are stored, in the list's order; keys of no choice are dropped.
fn choices_of<T: Copy + Eq + std::hash::Hash>(
    all: &[T],
    key: fn(T) -> &'static str,
    stored: &[String],
) -> HashSet<T> {
    all.iter()
        .copied()
        .filter(|choice| stored.iter().any(|held| held == key(*choice)))
        .collect()
}

/// The keys of the ticked choices, in the list's order, so that one selection has one spelling.
fn keys_of<T: Copy + Eq + std::hash::Hash>(
    all: &[T],
    key: fn(T) -> &'static str,
    ticked: &HashSet<T>,
) -> Vec<String> {
    all.iter()
        .filter(|choice| ticked.contains(choice))
        .map(|choice| key(*choice).to_string())
        .collect()
}

/// The controls of the bottom bar, as a window opens with them.
#[derive(Debug, PartialEq)]
pub(super) struct BottomBar {
    /// The selector's ticked cores; empty is every core.
    pub(super) sel_cores: HashSet<CoreId>,
    /// The Type list's ticked kinds; empty is every kind.
    pub(super) type_sel: HashSet<Option<MarketKind>>,
    /// The Listed list's ticked answers; empty is every answer.
    pub(super) listed_sel: HashSet<Listing>,
    /// The Market box's text, a trailing space (exact ticker) included.
    pub(super) coin: String,
    /// The Vol. box's text; an emptied box is "no volume floor".
    pub(super) dvol: String,
    /// The auto-figures list's choice and the approach box beside it.
    pub(super) scan_choice: ScanChoice,
    pub(super) scan_pct: String,
}

impl BottomBar {
    /// The bar a stored selection describes. An empty selection is the clean bar.
    fn read(stored: ScreenerSelection) -> Self {
        Self {
            // A core's id is its uid (`AppConfig` sets one from the other), so the ticks of cores
            // that are not configured now can be held as they are.
            sel_cores: stored.cores.into_iter().collect(),
            type_sel: choices_of(&TYPE_CHOICES, type_key, &stored.types),
            listed_sel: choices_of(&LISTED_CHOICES, listed_key, &stored.listed),
            coin: stored.coin,
            dvol: stored.vol.unwrap_or_else(|| DEFAULT_MIN_VOL.to_string()),
            scan_choice: ScanChoice::from_key(stored.figures.as_deref()),
            scan_pct: stored.approach,
        }
    }

    /// The bar as the layout stores it.
    fn stored(self) -> ScreenerSelection {
        let mut cores: Vec<u64> = self.sel_cores.into_iter().collect();
        cores.sort_unstable();
        ScreenerSelection {
            cores,
            types: keys_of(&TYPE_CHOICES, type_key, &self.type_sel),
            listed: keys_of(&LISTED_CHOICES, listed_key, &self.listed_sel),
            coin: self.coin,
            // The shipped floor stays unwritten, so a build that ships another one is followed.
            vol: (self.dvol != DEFAULT_MIN_VOL).then_some(self.dvol),
            figures: self.scan_choice.key().map(str::to_string),
            approach: self.scan_pct,
        }
    }
}

/// What a new window opens with: the stored bar and the last window's answers while the switch is
/// on, the clean bar and no answers while it is off.
pub(super) fn opening(b: &Backend) -> (BottomBar, Rc<ScanBook>) {
    let bar = BottomBar::read(remembered(&b.layout));
    let answers = remembers(&b.layout)
        .then(|| b.screener_answers.as_ref().map(|kept| kept.0.clone()))
        .flatten();
    (bar, answers.unwrap_or_default())
}

/// The stored selection the switch lets a window read.
fn remembered(layout: &WindowLayout) -> ScreenerSelection {
    match &layout.screener_selection {
        Some(stored) if remembers(layout) => stored.clone(),
        _ => ScreenerSelection::default(),
    }
}

/// Put `bar` into the layout if the switch is on and the layout holds another one.
///
/// Returns:
///     Whether the layout changed and has to be saved.
fn store(layout: &mut WindowLayout, bar: BottomBar) -> bool {
    if !remembers(layout) {
        return false;
    }
    let next = Some(bar.stored());
    if layout.screener_selection == next {
        return false;
    }
    layout.screener_selection = next;
    true
}

/// `book` when its run is complete or it was never pressed, `None` while a run is in progress.
///
/// A run's slices are delivered by the closing window's task, which dies with it: a half-filled
/// book handed to the next window would show "running" forever with nothing left to finish it.
/// Dropping it leaves the reopened window asking for a press, which is the truth.
fn finished_book(book: &Rc<ScanBook>) -> Option<Rc<ScanBook>> {
    book.progress().is_none().then(|| Rc::clone(book))
}

impl ScreenerView {
    /// The bottom bar as it stands.
    fn bottom_bar_state(&self, cx: &App) -> BottomBar {
        BottomBar {
            sel_cores: self.sel_cores.clone(),
            type_sel: self.type_sel.clone(),
            listed_sel: self.listed_sel.clone(),
            coin: self.coin_input.read(cx).value().to_string(),
            dvol: self.dvol_input.read(cx).value().to_string(),
            scan_choice: self.scan_choice,
            scan_pct: self.scan_pct_input.read(cx).value().to_string(),
        }
    }

    /// Keep the bottom bar for the next window, if the switch asks for it. Called by every control
    /// of the bar after it changed; nobody is woken, since nothing on screen reads the copy.
    pub(super) fn remember(&self, cx: &mut Context<Self>) {
        if !remembers(&self.backend.read(cx).layout) {
            return;
        }
        let bar = self.bottom_bar_state(cx);
        self.backend.update(cx, |b, _| {
            if store(&mut b.layout, bar) {
                b.layout_dirty = true;
            }
        });
    }

    /// Leave the finished answers of the last press to the next window, if the switch asks for it,
    /// and nothing of an earlier window otherwise.
    pub(super) fn keep_answers(&self, app: &mut App) {
        self.backend.update(app, |b, _| {
            b.screener_answers = remembers(&b.layout)
                .then(|| finished_book(&self.scan_book))
                .flatten()
                .map(KeptAnswers);
        });
    }
}

#[cfg(test)]
mod tests;
