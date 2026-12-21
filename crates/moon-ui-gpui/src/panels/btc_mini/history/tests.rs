//! Synthetic trade prints exercise the same incremental reduction as a chart read.

use super::{History, WINDOW};
use moon_core::feed::{Side, Tick};

/// One trade on a synthetic tape, with no live market or feed.
fn tick(time: i64, price: f32) -> Tick {
    Tick {
        time_ms: time as f64,
        price,
        qty: 1.0,
        side: Side::Buy,
    }
}

/// Late prints must not replace the endpoint or erase a spike inside a single pixel.
#[test]
fn short_spikes_are_ordered_and_old_prints_expire() {
    let now = WINDOW * 2;
    let mut history = History::default();
    history.buffers.ticks = vec![
        tick(now - WINDOW - 1, 200.),
        tick(now - WINDOW, 88.),
        tick(now - 4, 100.),
        tick(now - 2, 102.),
        tick(now - 1, 101.),
        tick(now - 3, 92.),
        tick(now, f32::NAN),
    ];
    let points = history.update(now, true).samples;
    assert_eq!(
        points,
        [
            (now - WINDOW, 88.),
            (now - 4, 100.),
            (now - 3, 92.),
            (now - 2, 102.),
            (now - 1, 101.)
        ]
    );
    history.buffers.ticks = vec![tick(now + 1, 108.)];
    let advanced = history.update(now + 1, false);
    assert_eq!(advanced.samples.first(), Some(&(now - 4, 100.)));
    assert_eq!(advanced.samples.last(), Some(&(now + 1, 108.)));
    assert_eq!(history.update(now + 1, true).samples, [(now + 1, 108.)]);
}
