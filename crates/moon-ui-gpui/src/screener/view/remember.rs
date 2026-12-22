//! "Remember selection": the bottom bar kept in `layout.toml` for the next Screener window.
//!
//! While the switch (`layout.screener_remember_selection`) is on, every change of a bottom-bar
//! control writes the bar into `layout.screener_selection` ([`ScreenerView::remember`]), through the
//! layout's usual dirty flag: a crash loses at most the half second before that flush, and typing in
//! a box rewrites the file no more often than it. A window reads the bar once, as it is built
//! ([`opening`]). While the switch is off nothing is written, and switching it off removes what was.

use std::collections::HashSet;

use gpui::{App, Context};
use moon_core::config::{ScreenerSelection, WindowLayout};
use moon_core::market::listing::Listing;
use moon_core::session::CoreId;
use moon_core::venue::MarketKind;

use super::super::table::DEFAULT_MIN_VOL;
use super::{LISTED_CHOICES, ScreenerView, TYPE_CHOICES};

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
    /// The table's own least volume as it was typed once (`ScreenerView::dvol`), an empty text for
    /// none.
    pub(super) dvol: String,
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
        }
    }
}

/// The bar a new window opens with: the stored one while the switch is on, the clean one while it is
/// off.
pub(super) fn opening(layout: &WindowLayout) -> BottomBar {
    BottomBar::read(match &layout.screener_selection {
        Some(stored) if remembers(layout) => stored.clone(),
        _ => ScreenerSelection::default(),
    })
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

impl ScreenerView {
    /// The bottom bar as it stands.
    fn bottom_bar_state(&self, cx: &App) -> BottomBar {
        BottomBar {
            sel_cores: self.sel_cores.clone(),
            type_sel: self.type_sel.clone(),
            listed_sel: self.listed_sel.clone(),
            coin: self.coin_input.read(cx).value().to_string(),
            dvol: self.dvol.clone(),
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
}

#[cfg(test)]
mod tests;
