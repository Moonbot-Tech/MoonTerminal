//! The tab list, and the notices a page gets as the window switches tabs.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AppContext, Context, FocusHandle, Focusable, IntoElement, Render, TestAppContext, Window, div,
};

use super::{ScreenerPage, ScreenerTab, TabDeck, TabPage};

/// Two tabs under one key would open one of them for both, and the other could never be reopened.
#[test]
fn every_tab_is_remembered_by_a_key_of_its_own() {
    let keys: HashSet<&str> = ScreenerTab::ALL.iter().map(|tab| tab.key()).collect();
    assert_eq!(keys.len(), ScreenerTab::ALL.len());
    for tab in ScreenerTab::ALL {
        assert_eq!(ScreenerTab::from_key(Some(tab.key())), tab);
    }
}

/// `layout.toml` is hand-edited and outlives builds: a key this one does not have is the coin
/// table, not an error. The two stored keys are pinned, since renaming one forgets the choice.
#[test]
fn an_unknown_or_absent_key_opens_the_coin_table() {
    for key in [None, Some(""), Some("1"), Some("Level"), Some("density")] {
        assert_eq!(ScreenerTab::from_key(key), ScreenerTab::Coin, "{key:?}");
    }
    assert_eq!(ScreenerTab::from_key(Some("coin")), ScreenerTab::Coin);
    assert_eq!(ScreenerTab::from_key(Some("level")), ScreenerTab::Level);
}

/// What the pages of one test were told, in order.
type Notices = Rc<RefCell<Vec<(&'static str, bool)>>>;

/// A page that records its notices.
struct Page {
    name: &'static str,
    notices: Notices,
    focus: FocusHandle,
}

impl ScreenerPage for Page {
    fn set_shown(&mut self, shown: bool, _cx: &mut Context<Self>) {
        self.notices.borrow_mut().push((self.name, shown));
    }
}

impl Focusable for Page {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A freshly built page recording into `notices`.
fn page(name: &'static str, notices: &Notices, cx: &mut gpui::App) -> TabPage {
    let notices = notices.clone();
    let page = cx.new(|cx| Page {
        name,
        notices,
        focus: cx.focus_handle(),
    });
    TabPage::new(page, cx)
}

/// The page left behind is told so, the page returned to is told so, and nothing else is: a second
/// notice to a shown Coin table is a second rebuild of every market, and a missed one to a hidden
/// table leaves it rebuilding behind the other tab.
#[gpui::test]
fn a_switch_hides_the_page_left_and_shows_the_one_returned_to(cx: &mut TestAppContext) {
    let notices = Notices::default();
    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        let mut deck = TabDeck::new(ScreenerTab::Coin, page("coin", &notices, cx));

        // The tab already shown: nothing happens, and nothing is built.
        assert!(!deck.select(ScreenerTab::Coin, window, cx, |_, _| unreachable!()));
        assert!(notices.borrow().is_empty());

        // The first visit builds the page, shown, so it gets no notice of its own.
        assert!(deck.select(ScreenerTab::Level, window, cx, |_, cx| page(
            "level", &notices, cx
        )));
        assert_eq!(notices.take(), [("coin", false)]);
        assert_eq!(deck.active(), ScreenerTab::Level);

        // Later visits find the same page.
        assert!(deck.select(ScreenerTab::Coin, window, cx, |_, _| unreachable!()));
        assert_eq!(notices.take(), [("level", false), ("coin", true)]);
        assert!(deck.select(ScreenerTab::Level, window, cx, |_, _| unreachable!()));
        assert_eq!(notices.take(), [("coin", false), ("level", true)]);
    });
}
