use super::LiveWindow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Only an effective tail change invalidates consumers sharing the same window.
#[test]
fn cloned_windows_see_effective_tail_edits() {
    let changes = Arc::new(AtomicUsize::new(0));
    let count = changes.clone();
    let source = LiveWindow::new(60, 30, 30, 0, move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let reader = source.clone();

    source.set_min_tail_s(60);
    assert_eq!(changes.load(Ordering::Relaxed), 0);
    source.set_min_tail_s(120);
    assert_eq!(reader.record_tail_ms(), 120_000);
    assert_eq!(changes.load(Ordering::Relaxed), 1);
}

/// The edge follows both the retention setting and the current time of each pass.
#[test]
fn retention_cutoff_follows_clock_and_horizon() {
    let source = LiveWindow::new(60, 30, 30, 0, || {});
    let reader = source.clone();
    assert_eq!(reader.retention_edge_ms(300_000_000), None);
    assert_eq!(source.swap_max_age_days(2), 0);
    assert_eq!(reader.retention_edge_ms(300_000_000), Some(127_200_000));
    assert_eq!(reader.retention_edge_ms(300_001_000), Some(127_201_000));
    assert_eq!(source.swap_max_age_days(0), 2);
    assert_eq!(reader.retention_edge_ms(300_002_000), None);
}
