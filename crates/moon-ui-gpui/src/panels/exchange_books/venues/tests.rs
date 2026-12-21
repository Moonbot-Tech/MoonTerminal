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

/// An unavailable row still takes edits. They apply when its coin comes back.
#[test]
fn unavailable_ticks_and_missing_positions_survive_coin_changes() {
    let a = row(1, Availability::Chart);
    let b = row(2, Availability::Unlisted);
    let c = row(3, Availability::Available);
    let live = [a.clone(), b.clone(), c.clone()];
    let mut list = Chooser::project(&live, None);
    assert_eq!(list.count(), Some((1, 1)));
    edit(&mut list.prefs, Edit::Toggle(b.key.clone()), &live);
    let missing = Chooser::project(&[c.clone(), a], Some(&list.prefs));
    assert_eq!(missing.rows[1].availability, Availability::Gone);
    assert_eq!(missing.count(), Some((1, 1)));
    let next = [
        c,
        row(2, Availability::Available),
        row(4, Availability::Offline),
    ];
    let mut back = Chooser::project(&next, Some(&missing.prefs));
    assert_eq!(back.rows[1].key, b.key);
    assert_eq!(back.rows[3].key, next[2].key);
    assert_eq!(back.count(), Some((2, 3)));
    edit(&mut back.prefs, Edit::Toggle(b.key), &next);
    assert_eq!(back.count(), Some((3, 3)));
    assert_eq!(Chooser::project(&[], Some(&back.prefs)).count(), None);
}

/// Compare real insertion positions in both directions. The row being dragged no longer
/// occupies its old slot when computing the insertion index.
#[test]
fn arrow_midpoint_and_self_drop_preserve_ticks_until_reset() {
    let live = [1, 2, 3].map(|code| row(code, Availability::Available));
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
