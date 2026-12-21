//! The alert lines of a cell: which is under the pointer, and how it is drawn.

use moon_chart::mini_chart::{PlotRect, Scale};
use moon_core::figures::tools::{HLine, Segment};
use moon_core::figures::{DrawStyle, FigNode, Figure, FigureKind};
use moon_core::session::CoreId;

use super::super::host::AlertLine;
use super::Alerts;

fn armed(core: CoreId, kind: FigureKind) -> AlertLine {
    let mut figure = Figure::new(kind, DrawStyle::default(), 0.0);
    figure.id = 7;
    figure.alert = true;
    AlertLine { core, figure }
}

fn at_price(core: CoreId, price: f64) -> AlertLine {
    armed(core, FigureKind::HLine(HLine { price }))
}

fn alerts(lines: Vec<AlertLine>) -> Alerts {
    Alerts {
        lines,
        ..Alerts::default()
    }
}

/// One pixel per price unit and per millisecond: price 300 at the top.
fn scale() -> Scale {
    let plot = PlotRect {
        left: 0.0,
        top: 0.0,
        right: 300.0,
        bottom: 200.0,
    };
    Scale::new(plot, (0.0, 300.0), (100.0, 300.0)).expect("a plot")
}

/// The nearest line within reach, whichever core holds it: two cores may number their lines alike.
/// Mutation: pick by the line's id, or take the first within reach — the menu deletes the wrong one.
#[test]
fn the_pointer_means_the_nearest_line() {
    let held = alerts(vec![at_price(1, 200.0), at_price(2, 205.0)]);
    let core = |y| held.at((50.0, y), &scale()).map(|line| line.core);
    assert_eq!(core(99.0), Some(1));
    assert_eq!(core(96.0), Some(2));
    assert_eq!(core(120.0), None);
}

/// A sloped alert is under the pointer where it runs, not all along its price range.
#[test]
fn a_sloped_line_is_hit_where_it_runs() {
    let line = Segment {
        a: FigNode::new(0.0, 100.0),
        b: FigNode::new(200.0, 300.0),
    };
    let held = alerts(vec![armed(1, FigureKind::Segment(line))]);
    assert!(held.at((100.0, 100.0), &scale()).is_some());
    assert!(held.at((20.0, 100.0), &scale()).is_none());
    assert!(
        held.stand_at(200.0, None).is_none(),
        "a sloped line stands at no one price"
    );
}

/// The bell rests on the level it was pressed for, also when that level has crept on since, and on
/// no other. Mutation: compare exactly — a sloped level collects an alert with every press; within a
/// percent — a level next to an old alert cannot be given its own.
#[test]
fn an_alert_stands_at_its_own_price_only() {
    let held = alerts(vec![at_price(1, 0.123_4)]);
    let at = Some(0.123_4);
    assert_eq!(held.stand_at(0.123_4, None), at);
    assert_eq!(held.stand_at(0.123_5, None), None);
    // An ATR of 0.002: a tenth of it is two steps of the last digit.
    assert_eq!(held.stand_at(0.123_5, Some(0.002)), at);
    assert_eq!(held.stand_at(0.123_7, Some(0.002)), None);
}

/// An armed figure looks here as it does on the chart: heavier, in the inverse of its colour.
/// Mutation: draw the figure as stored — the same alert is black on one and white on the other.
#[test]
fn an_alert_is_drawn_as_the_chart_draws_it() {
    let mut line = at_price(1, 200.0);
    line.figure.color = [255, 0, 10, 255];
    line.figure.thickness = 1.0;
    let held = alerts(vec![line]);
    let drawn = held.drawn(&"alert".into()).next().expect("a line");
    assert_eq!(drawn.figure.color, [0, 255, 245, 255]);
    assert!(drawn.figure.thickness > 2.0);
}
