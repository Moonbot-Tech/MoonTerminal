//! The saved order is independent of which markets happen to fit this chart.

use super::*;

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
    assert_eq!(p.off, [a.clone()]);
    edit(p, Edit::Reset, &live);
    assert_eq!(p.order, [a, b, c]);
    assert!(p.off.is_empty());
}
