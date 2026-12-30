//! Tests for the popup's lines, which exchanges it lists, and for what the button says of them.

use moon_core::config::WindowLayout;
use moon_core::venue::CoreVenue;

use super::super::{Volumes, edit};
use super::{rows_of, spread_of};

/// Entering the editor cancels the last number and its pending timer on both tabs.
#[test]
fn lock_discards_pending_volume_edits() {
    use super::{Home, MoonInputEvent, VolumePopup};
    use gpui::AppContext as _;
    crate::test_support::fixtures::edit_popup(
        concat!(module_path!(), "::lock_discards_pending_volume_edits"),
        |b, w, cx| {
            b.update(cx, |b, _| {
                b.session
                    .seed_venue(1, CoreVenue::identify(2, "", None), "USDT")
            });
            [Home::Coins, Home::Levels].map(|home| {
                let popup = cx.new(|cx| VolumePopup::new(b.clone(), home, 0., w, cx));
                popup.update(cx, |p, cx| {
                    p.show(true, cx);
                    p.fit_editors(w, cx);
                    let exchange = p.rows.first().unwrap().exchange.clone();
                    p.editors[&exchange]
                        .field
                        .update(cx, |f, cx| f.set_value("42000", w, cx));
                    p.on_field(&exchange, &MoonInputEvent::Change, w, cx);
                    assert!(p.typed.is_some());
                });
                popup
            })
        },
        |popups, _, cx| {
            for popup in popups {
                let p = popup.read(cx);
                assert!(!p.open && p.typed.is_none() && p.editors.is_empty());
            }
        },
    );
}

/// Two cores of one exchange are one line, and the cores of the exchanges nobody can name share one,
/// the last.
///
/// Mutation: a line per core; the nameless ones dropped, after which the volume of their coins, which
/// a trader could always set, is out of reach.
#[test]
fn an_exchange_is_one_line_however_many_cores_are_on_it() {
    let _locale = crate::test_locale::force("en");
    let venues = [
        CoreVenue::identify(200, "", None),
        CoreVenue::identify(2, "", None),
        CoreVenue::identify(4, "", None),
        CoreVenue::identify(2, "", None),
        CoreVenue::identify(201, "", None),
    ];
    let rows = rows_of(venues.iter());
    let keys: Vec<_> = rows.iter().map(|row| row.exchange.as_str()).collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(keys[..2].contains(&"4:0") && keys[..2].contains(&"2:0"));
    assert!(rows[0].label < rows[1].label);
    assert_eq!(keys[2], "other");
    assert!(rows_of([].iter()).is_empty());
}

/// While the connected exchanges have one number the button says it, otherwise the least of theirs
/// with the sign that they differ. An exchange that is away has no say, one without a number of its
/// own goes by the common one.
///
/// Mutation: the least taken over every stored number, the first row's shown for it, or an exchange
/// with no floor left out of it.
#[test]
fn the_button_names_the_least_floor_of_the_connected_exchanges() {
    let _locale = crate::test_locale::force("en");
    let venues = [4, 2, 200].map(|code| CoreVenue::identify(code, "", None));
    let rows = rows_of(venues.iter());
    let mut layout = WindowLayout::default();
    let mut face = |changes: &[(&str, f64)]| {
        edit(&mut layout, 1e6, |v| v.set_unlocked(true));
        for (exchange, floor) in changes {
            edit(&mut layout, 1e6, |v| v.set_floor(exchange, *floor));
        }
        spread_of(&rows, &Volumes::saved(&layout, 1e6)).caption()
    };
    assert_eq!(face(&[]), "≥ 1m");
    assert_eq!(face(&[("13:77", 1e5)]), "≥ 1m", "it is not connected");
    assert_eq!(face(&[("4:0", 5e6)]), ">1m ≠");
    assert_eq!(face(&[("2:0", 5e5)]), ">500k ≠");
    assert_eq!(face(&[("other", 2.5e5)]), ">250k ≠", "the nameless core's");
    assert_eq!(face(&[("2:0", 0.0)]), ">0 ≠");
}
