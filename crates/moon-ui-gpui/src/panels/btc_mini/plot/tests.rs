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

/// A distant day close pins to either edge without pulling the tape off center.
#[test]
fn only_visible_ticks_set_the_range() {
    for day in [Some(3.), Some(500.), None] {
        let line = Line {
            samples: vec![(0, 101.), (7_200_000, 103.)],
            day,
        };
        let axis = Scale::new(&line, Some(0.1));
        assert!((axis.y(101.) + axis.y(103.) - 1.).abs() < 0.001);
        assert!(axis.y(101.) - axis.y(103.) > 0.5);
        assert!(axis.y(103.) > 0. && axis.y(101.) < 1.);
        assert_eq!((axis.y(3.), axis.y(500.)), (1., 0.));
        assert_eq!(axis.edge(103.1), Some(0.));
        assert_eq!(axis.edge(100.9), Some(1.));
        assert_eq!(axis.edge(102.), None);
    }
}
