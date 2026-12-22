//! Tests for the volume floors: what a tab filters by before and after the first edit, and how a
//! number is typed, written and placed on the slider. The set itself is tested beside its type, in
//! `moon_core::config::layout`.

use moon_core::config::{ScreenerLevels, ScreenerSelection, WindowLayout};

use super::{
    Spread, TICKS, Volumes, caption_text, edit, floor_at, floor_text, parse_floor, place_of,
    tick_reached,
};

/// A layout as a build before the shared set left it.
fn old_layout() -> WindowLayout {
    let mut layout = WindowLayout::default();
    layout.screener_selection = Some(ScreenerSelection {
        vol: Some("250k".into()),
        ..ScreenerSelection::default()
    });
    layout.screener_levels = Some(Box::new(ScreenerLevels {
        min_volume: Some(2e7),
        ..ScreenerLevels::default()
    }));
    layout
}

/// Untouched, a tab goes by its own number. The first edit, on either tab, starts the shared set from
/// the number of that tab; from then on it rules both, and the older numbers stay as they were.
///
/// Mutation: a set made by reading instead of by an edit; one started from the other tab's number, or
/// from none, after which opening the lock moves the coins; an old field rewritten along the way.
#[test]
fn the_first_edit_starts_the_shared_set_from_its_tab() {
    let (coins, levels) = (2.5e5, 2e7);
    let old = old_layout();
    assert_eq!(Volumes::saved(&old, coins).floor("2:0"), coins);
    assert_eq!(Volumes::saved(&old, levels).floor("2:0"), levels);

    for own in [coins, levels] {
        let mut layout = old.clone();
        edit(&mut layout, own, |v| v.set_unlocked(true));
        edit(&mut layout, own, |v| v.set_floor("2:0", 0.0));
        for tab in [coins, levels] {
            let volumes = Volumes::saved(&layout, tab);
            assert_eq!(volumes.floor("2:0"), 0.0);
            assert_eq!(volumes.floor("13:77"), own);
        }
        assert_eq!(layout.screener_selection, old.screener_selection);
        let levels = layout.screener_levels.expect("the set is in it");
        assert_eq!(levels.min_volume, Some(2e7));
    }

    // The box took a text like these, and filtered by none of them.
    for text in [-5.0, f64::NAN] {
        assert_eq!(Volumes::saved(&old, text).floor("2:0"), 0.0);
    }

    // Nothing was stored for either tab.
    let mut fresh = WindowLayout::default();
    edit(&mut fresh, 1e6, |v| v.set_floor("2:0", 5e5));
    assert_eq!(Volumes::saved(&fresh, 5e6).floor("13:77"), 5e5);
}

/// Mutation: an unknown text read as "no floor", which shows every coin while the trader is typing;
/// `b` or a comma left out; a sign, an exponent or an infinity let through.
#[test]
fn a_field_reads_numbers_only() {
    for (text, floor) in [
        ("", 0.0),
        ("  ", 0.0),
        ("0", 0.0),
        ("500", 500.0),
        ("500k", 5e5),
        ("1.5M", 1.5e6),
        ("1,5м", 1.5e6),
        ("2b", 2e9),
        ("1 000 000", 1e6),
        (".5m", 5e5),
    ] {
        assert_eq!(parse_floor(text), Some(floor), "{text:?}");
    }
    for text in ["m", "1x", "1.2.3", "-5", "+5", "1e5", "inf", "nan", "5mk"] {
        assert_eq!(parse_floor(text), None, "{text:?}");
    }
}

/// A field left alone holds the number it was given: read back, its text is that very number.
///
/// Mutation: a number between the units rounded for the eye, after which a click into the field and
/// out of it changes the filter.
#[test]
fn a_floor_is_written_the_way_it_reads_back() {
    for (floor, text) in [
        (0.0, "0"),
        (500.0, "500"),
        (1.5e6, "1.5m"),
        (1e9, "1b"),
        (1_234_567.0, "1234567"),
        (0.25, "0.25"),
        (123_456_789.0, "123456789"),
    ] {
        assert_eq!(floor_text(floor), text);
        assert_eq!(parse_floor(text), Some(floor));
    }
    for cents in 1..5_000 {
        let floor = f64::from(cents) / 100.0 * 1e6;
        assert_eq!(parse_floor(&floor_text(floor)), Some(floor));
    }
}

/// The button has room for five characters whatever the number.
///
/// Mutation: the whole number printed, which the button cuts off in its middle.
#[test]
fn the_button_prints_a_long_number_short() {
    for (floor, text) in [
        (5e5, "500k"),
        (1.25e6, "1.25m"),
        (1_234_567.0, "1.23m"),
        (12_345_678.0, "12.3m"),
        (123_456_789.0, "123m"),
        (0.12345, "0.12"),
    ] {
        assert_eq!(caption_text(floor), text);
        assert!(text.len() <= super::CAPTION_CHARS);
    }
}

/// Every tick is a place of its own number, and what lies between two stands between them.
///
/// Mutation: the ticks spaced by their value, which puts eight of the ten at the left end, or a number
/// between them moved to one.
#[test]
fn a_floor_stands_between_its_ticks() {
    for (at, floor) in TICKS.into_iter().enumerate() {
        assert_eq!(place_of(floor), at as f32);
        assert_eq!(floor_at(at as f32), floor);
    }
    let places = [5e4, 1.2e6, 3e6, 7e8].map(place_of);
    assert!((0.4..0.6).contains(&places[0]));
    assert!((3.0..3.2).contains(&places[1]));
    assert!((3.6..3.8).contains(&places[2]));
    assert!((8.4..8.6).contains(&places[3]));
    assert_eq!(place_of(4e12), 9.0, "past the last tick it stands on it");
}

/// The wheel reports a whole tick from where the slider stands: from between two ticks it goes to the
/// next one, not over it, and at the end it goes nowhere. A number past the last tick stands on it.
///
/// Mutation: the reported place rounded, where 3m goes to 10m at once, or taken as it is at the end,
/// where 2b typed in the field becomes 1b.
#[test]
fn a_notch_of_the_wheel_goes_to_the_next_tick() {
    let notch = |floor: f64, by: f32| {
        let was = place_of(floor);
        tick_reached(was, (was + by).clamp(0.0, 9.0)).map(floor_at)
    };
    assert_eq!((notch(1e6, 1.0), notch(1e6, -1.0)), (Some(5e6), Some(5e5)));
    assert_eq!((notch(3e6, 1.0), notch(3e6, -1.0)), (Some(5e6), Some(1e6)));
    assert_eq!((notch(5e4, -1.0), notch(0.0, -1.0)), (Some(0.0), None));
    assert_eq!((notch(2e9, 1.0), notch(2e9, -1.0)), (None, Some(5e8)));
}

/// Mutation: a number named for exchanges that have different ones.
#[test]
fn floors_that_differ_have_no_common_number() {
    assert_eq!(Spread::of([1e6, 1e6], 0.0), Spread::Same(1e6));
    assert_eq!(Spread::of([1e6, 0.0, 1e6], 0.0), Spread::Differ(0.0));
    assert_eq!(Spread::of([5e6, 1e6, 5e6], 0.0), Spread::Differ(1e6));
    assert_eq!(Spread::of([], 5e6), Spread::Same(5e6));
}
