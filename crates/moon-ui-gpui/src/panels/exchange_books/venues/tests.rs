//! The saved order is independent of which markets happen to fit this chart.

use super::*;

/// The first identity to arrive cannot freeze the default order. After the first edit
/// the same discovery must append, even if a venue sorts ahead of the previous ones.
#[test]
fn identity_arrival_order_only_matters_after_the_first_edit() {
    let a = row(1, Availability::Available);
    let b = row(2, Availability::Available);
    let mut saved = None;
    let initial = Chooser::project(std::slice::from_ref(&b), saved.as_ref());
    assert!(!initial.remember_new(&mut saved));
    let live = [a.clone(), b.clone()];
    let both = Chooser::project(&live, saved.as_ref());
    assert_eq!(both.prefs.order, [a.key.clone(), b.key.clone()]);
    saved = Some(initial.prefs);
    let appended = Chooser::project(&live, saved.as_ref());
    assert!(appended.remember_new(&mut saved));
    assert_eq!(saved.expect("explicit order").order, [b.key, a.key]);
}

/// Build distinct synthetic markets with directory identities.
fn row(code: u8, availability: Availability) -> VenueRow {
    let venue = CoreVenue::from_id(ExchangeId::new(code));
    VenueRow {
        key: venue_key(&venue),
        venue,
        names: vec![],
        availability,
    }
}

/// The denominator represents the entire chooser, including checked but hidden venues.
#[test]
fn live4_counter_includes_every_listed_venue() {
    let rows = [
        Availability::Available,
        Availability::Offline,
        Availability::Chart,
        Availability::Hidden,
        Availability::Unlisted,
        Availability::Unknown,
        Availability::Gone,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, state)| row(i as u8 + 1, state))
    .collect::<Vec<_>>();
    assert_eq!(Chooser::project(&rows, None).count(), Some((2, 7)));
}

/// An unavailable row still takes edits. They apply when its coin comes back.
#[test]
fn unavailable_ticks_and_missing_positions_survive_coin_changes() {
    let a = row(1, Availability::Chart);
    let b = row(2, Availability::Unlisted);
    let c = row(3, Availability::Available);
    let live = [a.clone(), b.clone(), c.clone()];
    let mut list = Chooser::project(&live, None);
    assert_eq!(list.count(), Some((1, 3)));
    edit(&mut list.prefs, Edit::Toggle(b.key.clone()), &live);
    let missing = Chooser::project(&[c.clone(), a], Some(&list.prefs));
    assert_eq!(missing.rows[1].availability, Availability::Gone);
    assert_eq!(missing.count(), Some((1, 3)));
    let next = [
        c,
        row(2, Availability::Available),
        row(4, Availability::Offline),
    ];
    let mut back = Chooser::project(&next, Some(&missing.prefs));
    assert_eq!(back.rows[1].key, b.key);
    assert_eq!(back.rows[3].key, next[2].key);
    assert_eq!(back.count(), Some((2, 4)));
    edit(&mut back.prefs, Edit::Toggle(b.key), &next);
    assert_eq!(back.count(), Some((3, 4)));
    assert_eq!(
        Chooser::project(&[], Some(&back.prefs)).count(),
        Some((0, 4))
    );
    assert_eq!(Chooser::project(&[], None).count(), None);
}

/// Compare real insertion positions in both directions. The row being dragged no longer
/// occupies its old slot when computing the insertion index.
#[test]
fn arrow_midpoint_and_self_drop_preserve_ticks_until_reset() {
    let live = [3, 2, 8].map(|code| row(code, Availability::Available));
    let [a, b, c] = live.clone().map(|r| r.key);
    let mut list = Chooser::project(&live, None);
    let p = &mut list.prefs;
    edit(p, Edit::Toggle(a.clone()), &live);
    edit(p, Edit::Step(b.clone(), -1), &live);
    assert_eq!(p.order, [b.clone(), a.clone(), c.clone()]);
    edit(p, Edit::Step(b.clone(), 1), &live);
    edit(
        p,
        Edit::Drop(a.clone(), c.clone(), after_midpoint(70., 40., 90.)),
        &live,
    );
    assert_eq!(p.order, [b.clone(), c.clone(), a.clone()]);
    edit(
        p,
        Edit::Drop(a.clone(), c.clone(), after_midpoint(70., 40., 89.)),
        &live,
    );
    edit(p, Edit::Drop(a.clone(), a.clone(), true), &live);
    assert_eq!(p.order, [b.clone(), a.clone(), c.clone()]);
    assert_eq!(p.off, std::slice::from_ref(&a));
    edit(p, Edit::Reset, &live);
    assert_eq!(p.order, [a, b, c]);
    assert!(p.off.is_empty());
}

/// A reset on a partial fleet ranks a missing Gate between Binance and OKX even on reconnect.
#[test]
fn reset_restores_missing_directory_positions() {
    let live = [3, 8, 14].map(|code| row(code, Availability::Available));
    let mut prefs = Chooser::project(&live, None).prefs;
    prefs.order.reverse();
    let partial = [live[0].clone(), live[2].clone()];
    edit(&mut prefs, Edit::Reset, &partial);
    let restored = Chooser::project(&live, Some(&prefs));
    assert_eq!(restored.rows, live);
}

/// A DEX hash and unknown ordinal alone cannot recover which row the operator ticked.
#[test]
fn absent_dex_and_unknown_venues_keep_their_own_captions() {
    let live = [(13, "EX-A", ""), (13, "EX-B", ""), (240, "", "EX-C")].map(|(code, dex, name)| {
        let venue = CoreVenue::identify(code, dex, Some(name));
        VenueRow {
            key: venue_key(&venue),
            venue,
            ..row(code, Availability::Available)
        }
    });
    let list = Chooser::project(&live, None);
    let missing = Chooser::project(&[], Some(&list.prefs));
    assert_eq!(missing.rows.len(), 3);
    for (gone, original) in missing.rows.iter().zip(&live) {
        assert_eq!(gone.venue, original.venue);
        assert_eq!(gone.availability, Availability::Gone);
    }
}
