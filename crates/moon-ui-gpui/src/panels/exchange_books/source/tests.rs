//! Device rounding of the independent edges on both sides of a splitter.

use super::*;
use gpui::{point, px, size};

/// A split remains adjacent across device pixels, but a wider separation must not bind a chart.
#[test]
fn rounded_dock_edges_keep_their_neighbour() {
    for scale in [0.5_f32, 0.8, 1., 1.1, 1.25, 1.5, 1.6, 1.65, 1.75, 2., 3.] {
        let snap = |x: f32| px((x * scale).round() / scale);
        for width in 1000..1040 {
            let left = Bounds::new(point(px(0.), px(0.)), size(snap(width as f32), px(200.)));
            let next = |gap| {
                Bounds::new(
                    point(snap(width as f32 + gap), px(30.)),
                    size(px(254.), px(150.)),
                )
            };
            let right = next(8.);
            assert_eq!(
                neighbour(left, right, scale),
                Some(false),
                "{scale} {width}"
            );
            assert_eq!(neighbour(right, left, scale), Some(true), "{scale} {width}");
            assert_eq!(neighbour(left, next(8. + 4. / scale), scale), None);
        }
    }
}
