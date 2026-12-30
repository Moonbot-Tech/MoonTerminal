//! Synthetic order replica changes on the feed thread.

use super::*;

/// An existing queue must appear before the first change notification, once per UID.
#[test]
fn first_read_and_coalesced_edges_only() {
    let mut reader = Reader::default();
    let rows = [1, 2, 3].map(|uid| ParkedOrder {
        uid,
        market_name: "XALPHA".into(),
        emulator_mode: uid != 1,
        is_terminal: uid == 3,
    });
    let sample = reader
        .update(&[], |first| {
            Some(Observation::new(&rows, first.then_some(true)))
        })
        .unwrap();
    assert_eq!(sample.initial_gap, Some(true));
    assert_eq!((sample.waiting.count, sample.waiting.emulator), (2, 1));
    assert_eq!(
        sample
            .waiting
            .orders
            .iter()
            .map(|o| o.uid)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let other = [
        Event::Order(OrderEvent::Snapshot),
        Event::Order(OrderEvent::GapsChanged { has_gaps: false }),
    ];
    assert!(
        reader
            .update(&other, |_| panic!("ordinary drain read the queue"))
            .is_none()
    );
    let changed = [
        Event::Order(OrderEvent::ParkedChanged),
        Event::Order(OrderEvent::ParkedChanged),
    ];
    assert!(reader.update(&changed, |_| None).is_none());
    let released = reader
        .update(&[], |first| {
            Some(Observation::new(&[], first.then_some(false)))
        })
        .unwrap();
    assert_eq!(released.initial_gap, None);
    assert_eq!(released.waiting.count, 0);
    assert!(
        reader
            .update(&[], |_| panic!("duplicate refresh"))
            .is_none()
    );
}

/// An uninitialized replica cannot answer zero. A real empty page can, even after a failed read.
#[test]
fn no_data_is_distinct_from_a_confirmed_empty_queue() {
    let mut reader = Reader::default();
    assert!(reader.update(&[], |_| None).is_none());
    let empty = |_| Some(Observation::new(&[], Some(false)));
    assert!(reader.update(&[], empty).is_none());
    assert!(
        reader
            .update(&[], |_| panic!("polled an idle replica"))
            .is_none()
    );
    assert!(
        reader
            .update(&[Event::Order(OrderEvent::Snapshot)], |_| None)
            .is_none()
    );
    assert_eq!(reader.update(&[], empty).unwrap().waiting.count, 0);
}
