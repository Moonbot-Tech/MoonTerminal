//! Where the cross of a line stands.

use gpui::px;
use moon_chart::mini_chart::{PlotRect, Scale};
use moon_core::figures::tools::{HLine, Segment};
use moon_core::figures::{FigNode, FigureKind};

use super::cross_box;

/// One pixel per price unit and per millisecond, price `top` at the top.
fn scale(height: f32) -> Scale {
    let plot = PlotRect {
        left: 0.0,
        top: 0.0,
        right: 300.0,
        bottom: height,
    };
    let prices = (100.0, 100.0 + f64::from(height));
    Scale::new(plot, (0.0, 300.0), prices).expect("a plot")
}

/// The cross is whole on the plot wherever its line is, on a plot smaller than itself without a
/// panic, and at the end a line has, not at the plot's. Mutation: centre it on the line and leave it
/// there — the alert at the day's high has half a cross; `clamp` — a tiny cell takes the terminal down.
#[test]
fn a_cross_stands_whole_at_the_end_of_its_line() {
    let level = |price| FigureKind::HLine(HLine { price });
    let on = |price| cross_box(&level(price), &scale(200.0), px(10.0));
    let top = on(299.0).expect("on the plot");
    assert!(top.top >= 0.0 && top.right <= 300.0 && top.right > 290.0);
    assert!(on(101.0).expect("on the plot").bottom <= 200.0);
    assert!(on(350.0).is_none(), "off the plot");
    assert!(cross_box(&level(104.0), &scale(8.0), px(10.0)).is_some());
    let short = FigureKind::Segment(Segment {
        a: FigNode::new(100.0, 150.0),
        b: FigNode::new(0.0, 250.0),
    });
    let end = cross_box(&short, &scale(200.0), px(10.0)).expect("on the plot");
    assert!(end.right <= 100.0 && end.right > 90.0);
}
