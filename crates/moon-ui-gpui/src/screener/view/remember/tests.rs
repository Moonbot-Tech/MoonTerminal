//! Tests for `remember.rs`: what the layout keeps of the control bar. The file itself — a restart,
//! wrong types, an old layout — is tested beside the type, in `moon_core::config::layout`.

use std::collections::HashSet;

use moon_core::config::{ScreenerSelection, WindowLayout};
use moon_core::market::listing::Listing;
use moon_core::venue::MarketKind;

use super::super::super::table::DEFAULT_MIN_VOL;
use super::super::{LISTED_CHOICES, TYPE_CHOICES};
use super::{ControlBar, listed_key, opening, set_remembers, store, type_key};

/// The bar a trader set up: every control moved off its default.
fn bar() -> ControlBar {
    ControlBar {
        sel_cores: [9, 2].into(),
        type_sel: [Some(MarketKind::Futures), None].into(),
        listed_sel: [Listing::SpotOnly].into(),
        coin: "BONK ".into(),
        dvol: String::new(),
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
        opening(&layout),
        ControlBar::read(ScreenerSelection::default())
    );
    assert!(store(&mut layout, bar()));
    assert_eq!(opening(&layout), bar());

    // The shipped floor is stored as "none of the trader's own".
    let shipped = ControlBar {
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
    let opened = opening(&layout);
    assert_eq!(opened, ControlBar::read(ScreenerSelection::default()));
    assert_eq!(opened.dvol, DEFAULT_MIN_VOL);
    assert!(opened.sel_cores.is_empty() && opened.coin.is_empty());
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

    let read = ControlBar::read(ScreenerSelection {
        types: vec!["options".into(), "spot".into()],
        listed: vec!["Both".into()],
        ..Default::default()
    });
    assert_eq!(read.type_sel, [Some(MarketKind::Spot)].into());
    assert!(read.listed_sel.is_empty());
}
