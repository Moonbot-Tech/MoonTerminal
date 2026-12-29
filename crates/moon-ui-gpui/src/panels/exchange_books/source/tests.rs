//! Device rounding of the independent edges on both sides of a splitter.

use super::*;
use gpui::{point, px, size};

/// A split remains adjacent across device pixels, but a wider separation must not bind a chart.
#[test]
fn rounded_dock_edges_keep_their_neighbour() {
    for scale in [0.5_f32, 0.8, 1., 1.1, 1.25, 1.5, 1.6, 1.65, 1.75, 2., 3.] {
        let handle = (6. * scale).round();
        let border = scale.round();
        let gap = handle + 2. * border;
        if scale == 1.6 {
            assert_eq!(gap, 14.);
        }
        if scale == 0.5 {
            assert_eq!(gap / scale, 10.);
        }
        for width in 1000..1040 {
            let edge = (width as f32 * scale).round();
            let left = Bounds::new(point(px(0.), px(0.)), size(px(edge / scale), px(200.)));
            let next = |separation: f32| {
                Bounds::new(
                    point(px((edge + separation) / scale), px(30.)),
                    size(px(254.), px(150.)),
                )
            };
            let right = next(gap);
            assert_eq!(
                neighbour(left, right, scale),
                Some(false),
                "{scale} {width}"
            );
            assert_eq!(neighbour(right, left, scale), Some(true), "{scale} {width}");
            assert_eq!(neighbour(left, next(gap + 4.), scale), None);
        }
    }
}
