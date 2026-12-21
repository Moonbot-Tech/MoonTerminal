//! Tests for `remember.rs`: what the layout keeps of the bottom bar, and which Calculate answers a
//! closing window may hand on. The file itself — a restart, wrong types, an old layout — is tested
//! beside the type, in `moon_core::config::layout`.

use std::collections::HashSet;
use std::rc::Rc;

use moon_core::config::{ScreenerSelection, WindowLayout};
use moon_core::market::listing::Listing;
use moon_core::venue::MarketKind;

use super::super::super::auto_figures::ScanBook;
use super::super::super::table::DEFAULT_MIN_VOL;
use super::super::scan::ScanChoice;
use super::super::{LISTED_CHOICES, TYPE_CHOICES};
use super::{BottomBar, finished_book, listed_key, remembered, set_remembers, store, type_key};

/// The bar a trader set up: every control moved off its default.
fn bar() -> BottomBar {
    BottomBar {
        sel_cores: [9, 2].into(),
        type_sel: [Some(MarketKind::Futures), None].into(),
        listed_sel: [Listing::SpotOnly].into(),
        coin: "BONK ".into(),
        dvol: String::new(),
        scan_choice: ScanChoice::Approach,
        scan_pct: "0,7".into(),
    }
}

/// With the switch on, the next window opens on the bar this one was left with, an emptied Vol. box
/// included: read back as "absent" it would return with the shipped floor and hide coins.
#[test]
fn the_next_window_opens_on_the_stored_bar() {
    let mut layout = WindowLayout::default();
    set_remembers(&mut layout, true);
    // The switch alone, as a build that kept the bar in memory left it: the clean bar.
    assert_eq!(
        BottomBar::read(remembered(&layout)),
        BottomBar::read(ScreenerSelection::default())
    );
    assert!(store(&mut layout, bar()));
    assert_eq!(BottomBar::read(remembered(&layout)), bar());

    // The shipped floor is stored as "none of the trader's own".
    let shipped = BottomBar {
        dvol: DEFAULT_MIN_VOL.into(),
        ..bar()
    };
    assert_eq!(shipped.stored().vol, None);
}

/// Off, nothing is stored and nothing left in the file is read. Switching off removes what was
/// stored, or a later "on" would bring back a bar closed long before.
#[test]
fn nothing_is_stored_or_read_while_the_switch_is_off() {
    let mut layout = WindowLayout::default();
    assert!(!store(&mut layout, bar()));
    assert_eq!(layout.screener_selection, None);

    set_remembers(&mut layout, true);
    store(&mut layout, bar());
    set_remembers(&mut layout, false);
    assert_eq!(layout.screener_selection, None);

    // A bar left in the file by hand is not read either.
    layout.screener_selection = Some(bar().stored());
    let opened = BottomBar::read(remembered(&layout));
    assert_eq!(opened, BottomBar::read(ScreenerSelection::default()));
    assert_eq!(opened.dvol, DEFAULT_MIN_VOL);
    assert!(opened.sel_cores.is_empty() && opened.coin.is_empty());
    assert_eq!(opened.scan_choice, ScanChoice::Any);
}

/// A bar that did not change must not dirty the layout, and the ticked set has no order of its own
/// to be mistaken for a change.
#[test]
fn an_unchanged_bar_is_not_written_again() {
    let mut layout = WindowLayout::default();
    set_remembers(&mut layout, true);
    assert!(store(&mut layout, bar()));
    assert!(!store(&mut layout, bar()));
    assert_eq!(layout.screener_selection.as_ref().unwrap().cores, [2, 9]);

    let mut moved = bar();
    moved.coin.push('1');
    assert!(store(&mut layout, moved));
}

/// Keys are the file format: two choices under one key would come back as both, and a key of a
/// newer build must cost its own tick only.
#[test]
fn choices_keep_keys_of_their_own_and_unknown_keys_are_dropped() {
    let types: HashSet<_> = TYPE_CHOICES.map(type_key).into();
    assert_eq!(types.len(), TYPE_CHOICES.len());
    let listed: HashSet<_> = LISTED_CHOICES.map(listed_key).into();
    assert_eq!(listed.len(), LISTED_CHOICES.len());
    for choice in [
        ScanChoice::Any,
        ScanChoice::Squeeze,
        ScanChoice::Approach,
        ScanChoice::Breakout,
        ScanChoice::FalseBreak,
    ] {
        assert_eq!(ScanChoice::from_key(choice.key()), choice);
    }

    let read = BottomBar::read(ScreenerSelection {
        types: vec!["options".into(), "spot".into()],
        listed: vec!["Both".into()],
        figures: Some("retest".into()),
        ..Default::default()
    });
    assert_eq!(read.type_sel, [Some(MarketKind::Spot)].into());
    assert!(read.listed_sel.is_empty());
    assert_eq!(read.scan_choice, ScanChoice::Any);
}

/// A run still in progress must not be handed on: its slices die with the closing window, and the
/// next window would show the run as going forever.
#[test]
fn a_run_in_progress_is_not_handed_on() {
    let mut book = ScanBook::default();
    book.begin(1_700_000_000_000, 3);
    assert!(finished_book(&Rc::new(book)).is_none());
}

/// A complete run, and a book never pressed, are handed on as they are.
#[test]
fn a_finished_or_unpressed_book_is_handed_on() {
    let mut finished = ScanBook::default();
    finished.begin(1_700_000_000_000, 0);
    let finished = Rc::new(finished);
    let kept = finished_book(&finished).expect("a finished run is kept");
    assert!(Rc::ptr_eq(&kept, &finished));

    assert!(finished_book(&Rc::new(ScanBook::default())).is_some());
}
