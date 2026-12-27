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
    figure.alert_state = moon_core::figures::AlertState::Confirmed;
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

/// A press takes the cross it is on and no line's body, and of two crosses that overlap the nearer.
/// Mutation: ask for the line under the pointer instead — a click on a line deletes its alert.
#[test]
fn a_cross_is_taken_at_the_end_of_its_line_only() {
    let held = alerts(vec![at_price(1, 200.0), at_price(2, 210.0)]);
    let core = |x, y| {
        let line = held.crossed((x, y), &scale(), gpui::px(10.0));
        line.map(|line| line.core)
    };
    assert_eq!(core(50.0, 100.0), None);
    assert_eq!(core(290.0, 101.0), Some(1));
    assert_eq!(core(290.0, 94.0), Some(2));
    assert_eq!(core(290.0, 60.0), None);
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
        !held.stands_at(200.0, None),
        "a sloped line stands at no one price"
    );
}

/// The menu offers no second alert at a level that has one, also when that level has crept on since,
/// and offers it at any other. Mutation: compare exactly — a sloped level collects an alert with every press; within a
/// percent — a level next to an old alert cannot be given its own.
#[test]
fn an_alert_stands_at_its_own_price_only() {
    let held = alerts(vec![at_price(1, 0.123_4)]);
    assert!(held.stands_at(0.123_4, None));
    assert!(!held.stands_at(0.123_5, None));
    // An ATR of 0.002: a tenth of it is two steps of the last digit.
    assert!(held.stands_at(0.123_5, Some(0.002)));
    assert!(!held.stands_at(0.123_7, Some(0.002)));
}

/// An armed figure looks here as it does on the chart: heavier, in the inverse of its colour.
/// Mutation: draw the figure as stored — the same alert is black on one and white on the other.
#[test]
fn an_alert_is_drawn_as_the_chart_draws_it() {
    let mut line = at_price(1, 200.0);
    line.figure.color = [255, 0, 10, 255];
    line.figure.thickness = 1.0;
    let held = alerts(vec![line]);
    let drawn = held.drawn("alert", Some(0.5)).next().expect("a line");
    assert_eq!(drawn.caption.as_deref(), Some("alert 200.0"));
    assert_eq!(drawn.figure.color, [0, 255, 245, 255]);
    assert!(drawn.figure.thickness > 2.0);
}
