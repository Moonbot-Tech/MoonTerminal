//! Verify scale precision and the position of a day close beyond a narrow tape.

use super::{Line, Scale};

/// Even a quiet market needs distinct scale labels and a visible last trade.
#[test]
fn flat_and_sub_tick_prices_keep_their_grid() {
    for price in [100., 100.001] {
        let line = Line {
            samples: vec![(0, 100.), (1, price)],
            day: None,
        };
        let axis = Scale::new(&line, Some(0.01));
        assert!(axis.y(100.) > 0. && axis.y(100.) < 1.);
        let labels: std::collections::HashSet<_> = (0..4)
            .map(|i| moon_chart::axes::format_price(axis.high - i as f64 * axis.step, Some(0.01)))
            .collect();
        assert_eq!(labels.len(), 4);
    }
}

/// A reference outside the two-hour range must land on the same transform as the line.
#[test]
fn reference_is_not_clipped_to_the_intraday_range() {
    let line = Line {
        samples: vec![(0, 101.), (1, 103.)],
        day: Some(93.),
    };
    let axis = Scale::new(&line, None);
    assert!(axis.high >= 103. && axis.high - 3. * axis.step <= 93.);
    let distance = axis.y(93.) - axis.y(103.);
    assert!(distance > 0.6 && ((axis.y(101.) - axis.y(103.)) / distance - 0.2).abs() < 0.001);
}
