//! Ring pressure must preserve the worst interval and the full count.
use super::*;

/// A burst of shorter freezes must not hide an earlier long one.
#[test]
fn extremes_outlive_detail() {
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
    assert_eq!(history.minutes.front().unwrap().worst.since, 0);
    assert_eq!(history.minutes.iter().map(|m| m.count).sum::<usize>(), 300);
    history.expire(2_200_000);
    assert!(history.minutes.is_empty() && history.recent.is_empty());
}
