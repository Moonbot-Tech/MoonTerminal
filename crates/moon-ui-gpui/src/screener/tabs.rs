//! The Screener window's tabs: which there are, and the pages behind them.
//!
//! A tab is a page — an entity that draws itself — and one entry in [`ScreenerTab::spec`]: the key
//! it is remembered by, its caption, and how it is built. The window knows no tab by name, so a new
//! one is a module and that entry.
//!
//! [`TabDeck`] holds the pages. A page is built the first time its tab is chosen and kept until the
//! window closes, so coming back finds it as it was left; between the two it is told it is hidden
//! and owes the window no work.

use std::collections::HashMap;

use gpui::{AnyView, App, AppContext, Context, Entity, FocusHandle, Focusable, Render, Window};
use rust_i18n::t;

use super::level::LevelView;
use super::view::ScreenerView;
use crate::Backend;

/// What a tab of the window must be able to do.
pub(super) trait ScreenerPage: Focusable + Render {
    /// The page went on screen (`true`) or behind another tab (`false`).
    ///
    /// A hidden page must stop everything it runs for the eye — refreshes, timers, requests — and a
    /// shown one must catch up at once. A page is built shown and gets no notice for that.
    fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>);

    /// A setting of the window's gear changed. Told to hidden pages too; a page that reads its
    /// settings as it acts has nothing to do.
    fn settings_changed(&mut self, _cx: &mut Context<Self>) {}

    /// The window put its own popup up: take down one the page left open, or the two would lie one
    /// over the other.
    fn close_popup(&mut self, _cx: &mut Context<Self>) {}
}

/// One tab of the Screener window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ScreenerTab {
    /// The coin table.
    Coin,
    /// The grid of coins near their levels.
    Level,
}

/// Everything the window needs to know about one tab.
struct TabSpec {
    /// What `layout.screener_tab` stores. Never renamed: an unknown key opens the coin table.
    key: &'static str,
    /// Locale key of the caption.
    caption: &'static str,
    /// Builds the page, shown.
    build: fn(&Entity<Backend>, &mut Window, &mut App) -> TabPage,
}

impl ScreenerTab {
    /// Every tab, in strip order.
    pub(super) const ALL: [Self; 2] = [Self::Coin, Self::Level];

    /// The tab's entry.
    fn spec(self) -> TabSpec {
        match self {
            Self::Coin => TabSpec {
                key: "coin",
                caption: "screener.tab.coin",
                build: |backend, window, cx| {
                    let backend = backend.clone();
                    TabPage::new(cx.new(|cx| ScreenerView::new(backend, window, cx)), cx)
                },
            },
            Self::Level => TabSpec {
                key: "level",
                caption: "screener.tab.level",
                build: |backend, window, cx| {
                    let backend = backend.clone();
                    TabPage::new(cx.new(|cx| LevelView::new(backend, window, cx)), cx)
                },
            },
        }
    }

    /// The key the tab is remembered by.
    pub(super) fn key(self) -> &'static str {
        self.spec().key
    }

    /// The tab a stored key names; the coin table for none, and for one this build does not have.
    pub(super) fn from_key(key: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|tab| Some(tab.key()) == key)
            .unwrap_or(Self::Coin)
    }

    /// The caption in the strip.
    pub(super) fn caption(self) -> String {
        t!(self.spec().caption).to_string()
    }

    /// Build the tab's page, shown.
    pub(super) fn build(
        self,
        backend: &Entity<Backend>,
        window: &mut Window,
        cx: &mut App,
    ) -> TabPage {
        (self.spec().build)(backend, window, cx)
    }
}

/// A page with its type erased: what the window draws, focuses and notifies.
pub(super) struct TabPage {
    pub(super) view: AnyView,
    /// Where the keyboard goes when the tab is chosen.
    pub(super) focus: FocusHandle,
    set_shown: Box<dyn Fn(bool, &mut App)>,
    settings_changed: Box<dyn Fn(&mut App)>,
    pub(super) close_popup: Box<dyn Fn(&mut App)>,
}

impl TabPage {
    /// Wrap a freshly built, shown page.
    pub(super) fn new<T: ScreenerPage>(page: Entity<T>, cx: &App) -> Self {
        Self {
            focus: page.focus_handle(cx),
            view: page.clone().into(),
            set_shown: Box::new({
                let page = page.clone();
                move |shown, cx| page.update(cx, |page, cx| page.set_shown(shown, cx))
            }),
            settings_changed: Box::new({
                let page = page.clone();
                move |cx| page.update(cx, |page, cx| page.settings_changed(cx))
            }),
            close_popup: Box::new(move |cx| page.update(cx, |page, cx| page.close_popup(cx))),
        }
    }
}

/// The page on screen and the pages behind it.
pub(super) struct TabDeck {
    active: ScreenerTab,
    page: TabPage,
    hidden: HashMap<ScreenerTab, TabPage>,
}

impl TabDeck {
    /// A deck showing `page`, the only one built so far.
    pub(super) fn new(active: ScreenerTab, page: TabPage) -> Self {
        Self {
            active,
            page,
            hidden: HashMap::new(),
        }
    }

    /// The tab on screen.
    pub(super) fn active(&self) -> ScreenerTab {
        self.active
    }

    /// The page on screen.
    pub(super) fn page(&self) -> &TabPage {
        &self.page
    }

    /// Tell every page built so far that a setting of the window changed.
    pub(super) fn settings_changed(&self, cx: &mut App) {
        (self.page.settings_changed)(cx);
        for page in self.hidden.values() {
            (page.settings_changed)(cx);
        }
    }

    /// Put `tab` on screen: hide the page there now, then show the kept page or build the first.
    ///
    /// Returns:
    ///     `false` when the tab is the one already shown, and nothing was told anything.
    pub(super) fn select(
        &mut self,
        tab: ScreenerTab,
        window: &mut Window,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> TabPage,
    ) -> bool {
        if tab == self.active {
            return false;
        }
        (self.page.set_shown)(false, cx);
        let next = match self.hidden.remove(&tab) {
            Some(page) => {
                (page.set_shown)(true, cx);
                page
            }
            None => build(window, cx),
        };
        let left = std::mem::replace(&mut self.page, next);
        self.hidden.insert(self.active, left);
        self.active = tab;
        true
    }
}

#[cfg(test)]
mod tests;
