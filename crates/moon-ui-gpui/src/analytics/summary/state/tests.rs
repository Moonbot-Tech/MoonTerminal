//! Pick toggling of the Summary view state.

use super::{CoreLines, SummaryUi};

/// A table click that does not switch the chart to `Selected` leaves the picked line invisible
/// under the default top-5 mode, so the click looks broken.
#[test]
fn picking_a_core_switches_the_chart_to_selected() {
    let mut ui = SummaryUi::default();
    assert_eq!(ui.lines, CoreLines::Top5);
    ui.toggle_pick(7);
    assert_eq!(ui.lines, CoreLines::Selected);
    assert!(ui.picked.contains(&7));
}

/// A second click must remove the core again; the mode stays `Selected` so the chart does not
/// jump back to five unrelated lines.
#[test]
fn a_double_toggle_removes_the_pick_and_keeps_the_mode() {
    let mut ui = SummaryUi::default();
    ui.toggle_pick(7);
    ui.toggle_pick(7);
    assert!(ui.picked.is_empty());
    assert_eq!(ui.lines, CoreLines::Selected);
}

/// Periods without a series hide its line until the next matching query.
#[test]
fn a_pick_survives_an_empty_period_and_a_second_selection() {
    use crate::analytics::summary::model::shown_cores;
    use moon_core::db::analytics::CoreSeries;
    let mut ui = SummaryUi::default();
    ui.toggle_pick(7);
    assert!(shown_cores(&[], ui.lines, &ui.picked).is_empty());
    ui.toggle_pick(9);
    let present = [7, 9, 11].map(|uid| CoreSeries {
        uid,
        ..Default::default()
    });
    assert_eq!(shown_cores(&present, ui.lines, &ui.picked), [0, 1]);
}
