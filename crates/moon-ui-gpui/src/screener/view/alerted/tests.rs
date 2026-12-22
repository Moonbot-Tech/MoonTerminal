//! When the table reads the alerts again, and which coins it takes from them.

use std::rc::Rc;

use moon_core::feed::ExchangeId;
use moon_core::figures::tools::HLine;
use moon_core::figures::{DrawStyle, Figure, FigureKind, FigureStore};

use super::{AlertedCoins, has_alert};

const ONE: ExchangeId = ExchangeId::new(4);
const OTHER: ExchangeId = ExchangeId::new(5);

/// A price line, with its alert on or off.
fn line(alert: bool) -> Figure {
    let kind = FigureKind::HLine(HLine { price: 1.0 });
    Figure {
        alert,
        ..Figure::new(kind, DrawStyle::default(), 0.0)
    }
}

/// An alert of any core of an exchange marks the coin on that exchange and on no other, and goes with
/// the last one; a line drawn without an alert marks nothing.
///
/// Mutation: drop the `alert` test, and every coin ever drawn on has a bell; key by the core, and a row
/// that folds two cores misses the alert of the second.
#[test]
fn a_coin_has_the_bell_while_an_alert_stands_on_it() {
    let exchange = |core| Some(if core == 9 { OTHER } else { ONE });
    let mut store = FigureStore::default();
    let mut alerted = AlertedCoins::default();
    store.add(1, "AAAUSDT", line(false));
    assert!(!alerted.follow(&store, exchange));

    let first = store.add(2, "AAAUSDT", line(true));
    let second = store.add(3, "AAAUSDT", line(true));
    store.add(9, "BBBUSDT", line(true));
    assert!(alerted.follow(&store, exchange));
    let marked = |alerted: &AlertedCoins, on, market| has_alert(&alerted.markets(), on, market);
    assert!(marked(&alerted, Some(ONE), "AAAUSDT"));
    assert!(!marked(&alerted, Some(OTHER), "AAAUSDT"));
    assert!(!marked(&alerted, Some(ONE), "BBBUSDT"));
    assert!(!marked(&alerted, None, "AAAUSDT"));

    store.remove(2, "AAAUSDT", first);
    assert!(!alerted.follow(&store, exchange), "one more stands on it");
    assert!(marked(&alerted, Some(ONE), "AAAUSDT"));
    store.remove(3, "AAAUSDT", second);
    assert!(alerted.follow(&store, exchange));
    assert!(!marked(&alerted, Some(ONE), "AAAUSDT"));
}

/// The store is read when it changed, and when a core with an alert names its exchange: not on every
/// event of the feed.
///
/// Mutation: leave the cores out of the gate, and an alert of a core still connecting never shows.
#[test]
fn the_store_is_read_only_when_something_changed() {
    let mut store = FigureStore::default();
    store.add(1, "AAAUSDT", line(true));
    let mut alerted = AlertedCoins::default();
    assert!(
        !alerted.follow(&store, |_| None),
        "its exchange is not known"
    );
    assert!(alerted.follow(&store, |_| Some(ONE)));

    let kept = alerted.markets();
    let asked = std::cell::Cell::new(0);
    for _ in 0..3 {
        let count = |_| {
            asked.set(asked.get() + 1);
            Some(ONE)
        };
        assert!(!alerted.follow(&store, count));
    }
    assert_eq!(
        asked.get(),
        3,
        "only the core with the alert is asked about"
    );
    assert!(Rc::ptr_eq(&kept, &alerted.markets()));
}
