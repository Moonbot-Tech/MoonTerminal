//! The ring and time horizon independently bound retained detail.
use super::*;

/// A burst of shorter gaps cannot displace the longest stall or reduce the total.
#[test]
fn longest_details_survive_ring_pressure() {
    let mut history = History::default();
    for index in 0..300 {
        let end = 10_000 + index * 1000;
        history.push(Freeze {
            since: if index == 0 { 0 } else { end - 1000 },
            end,
            operation: None,
        });
    }
    assert_eq!(history.recent.len(), 256);
    assert_eq!(history.recent.front().unwrap().end, 10_000);
    assert_eq!(history.recent[1].end, 55_000);
    assert_eq!(history.recent.back().unwrap().end, 309_000);
    assert_eq!(history.omitted(), 44);
    assert_eq!(history.through(12_000).omitted(), 2);
    history.expire(1_811_000);
    assert_eq!(history.omitted(), 43);
    history.expire(2_200_000);
    assert!(history.recent.is_empty());
    assert_eq!(history.omitted(), 0);
}

/// A partial minute survives while its last end is inside the rolling window.
#[test]
fn keep_the_partial_first_minute() {
    let mut history = History::default();
    for end in [10_000, 59_000] {
        history.push(Freeze {
            since: end - 1000,
            end,
            operation: None,
        });
    }
    let earlier = history.through(5_000);
    assert!(earlier.recent.is_empty());
    assert_eq!(history.through(40_000).recent.len(), 1);
    history.expire(1_850_000);
    assert_eq!(history.recent.len(), 1);
    assert_eq!(history.recent[0].end, 59_000);
    history.expire(1_859_000);
    assert!(history.recent.is_empty());
}
