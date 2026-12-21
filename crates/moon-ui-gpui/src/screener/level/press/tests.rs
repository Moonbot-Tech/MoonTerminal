//! A click against a drag, and a cell that changes under a held button.

use moon_chart::mini_chart::Viewport;

use super::Press;

const LEN: f64 = 240.0;

fn view() -> Viewport {
    Viewport::latest(120.0, 0.0, LEN)
}

/// A press on `coin` over a chart whose bars are 5 pixels wide.
fn press(coin: &'static str) -> Press<&'static str> {
    Press::new(coin, (100.0, 50.0), view(), Some(5.0))
}

/// A hand that trembles still clicks; one that travels, in either direction, does not open the coin
/// it was panning.
#[test]
fn only_a_press_that_stayed_opens_the_coin() {
    let mut still = press("SOL");
    assert_eq!(still.drag(&"SOL", (103.0, 52.0), LEN), None);
    assert_eq!(still.release(), Some("SOL"));
    for to in [(110.0, 50.0), (100.0, 80.0)] {
        let mut moved = press("SOL");
        moved.drag(&"SOL", to, LEN);
        // Back where it began: still a drag.
        moved.drag(&"SOL", (100.0, 50.0), LEN);
        assert_eq!(moved.release(), None, "{to:?}");
    }
}

/// The chart follows the pointer by the pixel, from the view the press began on.
#[test]
fn a_drag_moves_the_chart_with_the_pointer() {
    let mut held = press("SOL");
    let there = held.drag(&"SOL", (150.0, 50.0), LEN);
    assert_eq!(there, Some(view().pan(10.0, LEN)));
    // Far past the oldest bar, and back: nothing was lost on the way.
    held.drag(&"SOL", (9_000.0, 50.0), LEN);
    assert_eq!(held.drag(&"SOL", (150.0, 50.0), LEN), there);
}

/// A ranking lands between the press and the release and another coin takes the cell: the release
/// opens the coin that was pressed, and a drag does not move the newcomer's chart.
///
/// Breakage: remembering the cell — the trader clicks SOL and trades DOGE.
#[test]
fn a_reshuffle_under_the_hand_does_not_change_what_was_pressed() {
    let mut held = press("SOL");
    assert_eq!(held.drag(&"DOGE", (101.0, 50.0), LEN), None);
    assert_eq!(held.release(), Some("SOL"));
    let mut dragged = press("SOL");
    assert_eq!(dragged.drag(&"DOGE", (200.0, 50.0), LEN), None);
    assert_eq!(dragged.release(), None);
}
