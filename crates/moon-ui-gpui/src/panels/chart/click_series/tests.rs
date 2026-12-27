use super::*;
use crate::panels::chart::TradeMouseButton;
use moon_core::config::MouseGestureBinding;

/// A press position every test that does not care about travel reuses.
const SPOT: (f32, f32) = (400.0, 300.0);

/// Well inside any system double-click interval, whose Windows range is 200..=900 ms.
const SOON_MS: f64 = 60.0;

/// Well outside it, so these presses can never read as one series.
const LATER_MS: f64 = 60_000.0;

/// [`press_is_close_residue`] for as long as a closed chart holds its spot.
fn residue(close: Option<(f64, (f32, f32))>, now_ms: f64, pos: (f32, f32)) -> bool {
    press_is_close_residue(close, CLOSE_RESIDUE_MS, now_ms, pos)
}

impl CloseMarks {
    /// When and where the chain that closed a coin list was last seen.
    pub(crate) fn list_mark(&self) -> Option<(f64, (f32, f32))> {
        self.list
    }

    /// Move the last press of that chain to `at_ms`.
    pub(crate) fn date_list(&mut self, at_ms: f64) {
        if let Some((was_ms, _)) = &mut self.list {
            *was_ms = at_ms;
        }
    }
}

impl ClickSeries {
    /// The count of the last press, for the panel tests.
    pub(in crate::panels) fn last_count(&self) -> Option<usize> {
        self.last.map(|last| last.own)
    }
}

#[test]
fn a_first_press_is_a_single_click() {
    let mut series = ClickSeries::default();
    assert_eq!(series.observe(MouseButton::Left, 1, 0.0, SPOT), 1);
}

#[test]
fn a_double_click_this_panel_saw_whole_counts_as_two() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(
        series.observe(MouseButton::Left, 2, SOON_MS, SPOT),
        2,
        "an honest double click on this chart must still trade"
    );
}

#[test]
fn only_a_pair_delivered_to_navigation_opens_main() {
    let mut series = ClickSeries::default();
    let mut closed = CloseMarks::default();
    let mut click = |native, ms, x, reached_plot| {
        let previous = series.main_press();
        let clicks = series.count(MouseButton::Left, native, ms, (x, SPOT.1), &mut closed);
        reached_plot && clicks.is_some() && series.opens_main(previous)
    };
    assert!(!click(1, 0., SPOT.0, true));
    assert!(click(2, SOON_MS, SPOT.0, true));
    assert!(!click(1, 600., SPOT.0, false));
    assert!(!click(2, 600. + SOON_MS, SPOT.0, true));
    assert!(!click(1, 1200., SPOT.0, true));
    assert!(!click(2, 1200. + SOON_MS, SPOT.0 + 18., true));
    assert!(!click(1, 1800., SPOT.0, true));
    assert!(!click(1, 2200., SPOT.0, true));
    assert!(click(1, 2500., SPOT.0, true));
    series.reset();
    assert!(series.main_press().is_none());
}

/// The reported bug: closing charts one after another on the same × delivers press two to the
/// chart the reflow moved under the cursor, with the window's count already at two.
#[test]
fn a_double_click_whose_first_press_went_elsewhere_counts_as_one() {
    let mut series = ClickSeries::default();
    assert_eq!(
        series.observe(MouseButton::Left, 2, 0.0, SPOT),
        1,
        "a panel that never saw press one must not treat press two as a double click"
    );
}

/// The same bug on a panel with a HISTORY: any chart the user has single-clicked before also sits
/// at native 1, so matching the native chain alone would let a stranger's press two chain onto an
/// observation minutes old.
#[test]
fn a_stale_observation_does_not_absorb_a_stranger_press() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(
        series.observe(MouseButton::Left, 2, LATER_MS, SPOT),
        1,
        "a press too late to pair with the last one this panel saw starts a new series"
    );
}

#[test]
fn a_press_somewhere_else_does_not_extend_the_series() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(
        series.observe(MouseButton::Left, 2, SOON_MS, (SPOT.0 + 200.0, SPOT.1)),
        1
    );
}

#[test]
fn the_series_resumes_from_the_presses_this_panel_saw() {
    let mut series = ClickSeries::default();
    // Press one went to the close button of the chart that was here before.
    series.observe(MouseButton::Left, 2, 0.0, SPOT);
    assert_eq!(
        series.observe(MouseButton::Left, 3, SOON_MS, SPOT),
        2,
        "two presses in a row on this chart are its own double click, whatever preceded them"
    );
}

#[test]
fn a_press_the_panel_missed_breaks_the_series() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    // Native count 3 means the panel never received press two.
    assert_eq!(series.observe(MouseButton::Left, 3, SOON_MS, SPOT), 1);
}

#[test]
fn another_button_starts_its_own_series() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(series.observe(MouseButton::Right, 2, SOON_MS, SPOT), 1);
}

#[test]
fn no_close_yet_leaves_every_press_alone() {
    assert!(!residue(None, LATER_MS, SPOT));
}

/// The chain the per-panel count cannot see: presses three, four and five of a closing spree are
/// honest pairs for the chart that happens to sit there, and only the pixel gives them away.
#[test]
fn presses_parked_on_the_close_spot_stay_residue() {
    let close = Some((1_000.0, SPOT));
    for after in [200.0, 800.0, 1_600.0, 2_800.0] {
        assert!(
            residue(close, 1_000.0 + after, SPOT),
            "a press {after} ms after the close, still on its pixel, is part of that closing"
        );
    }
}

/// A hand stabbing the same button drifts a few pixels per press. The mark's POSITION moves onto
/// every press it rejects, but not its clock, so the sequence still ends.
#[test]
fn a_drifting_stab_sequence_stays_residue_while_the_mark_follows() {
    let mut marks = CloseMarks::default();
    marks.chart_closed(0.0, SPOT);
    let mut pos = SPOT;
    for step in 1..=6 {
        pos = (pos.0 + 5.0, pos.1 + 3.0);
        assert!(
            marks.refuse(f64::from(step) * 300.0, pos),
            "press {step} of the sequence escaped the mark"
        );
    }
    assert!(
        !marks.refuse(CLOSE_RESIDUE_MS + 1.0, pos),
        "following the presses must not keep the spot untradeable for as long as the user clicks"
    );
}

/// The same sequence against a mark left where the first × was: this is what moving it prevents.
#[test]
fn a_mark_left_behind_would_lose_that_sequence() {
    assert!(!residue(
        Some((0.0, SPOT)),
        900.0,
        (SPOT.0 + 15.0, SPOT.1 + 9.0)
    ));
}

#[test]
fn a_press_that_moved_off_the_close_spot_trades() {
    let close = Some((1_000.0, SPOT));
    assert!(!residue(close, 1_000.0 + SOON_MS, (SPOT.0 + 40.0, SPOT.1)));
}

#[test]
fn the_close_spot_frees_up_again() {
    assert!(
        !residue(Some((1_000.0, SPOT)), 1_000.0 + LATER_MS, SPOT),
        "the mark must not hold one pixel hostage for the rest of the session"
    );
}

/// A backwards wall-clock step (NTP, resume from sleep) must not latch the mark on.
#[test]
fn a_clock_step_backwards_does_not_latch_the_mark() {
    assert!(!residue(Some((1_000.0, SPOT)), 1_000.0 - SOON_MS, SPOT));
}

#[test]
fn a_close_no_press_explains_leaves_no_mark() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(
        series.fresh_press_pos(LATER_MS),
        None,
        "Escape, a TTL expiry or a teardown must not mark the pixel of some old press"
    );
    assert_eq!(series.fresh_press_pos(SOON_MS), Some(SPOT));
}

/// A close fires on mouse UP, so a × held down for a second still has to leave its mark.
#[test]
fn a_slowly_held_close_still_marks_its_pixel() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    assert_eq!(series.fresh_press_pos(CLOSE_RESIDUE_MS - 1.0), Some(SPOT));
}

#[test]
fn a_reset_slot_starts_counting_again() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Left, 1, 0.0, SPOT);
    series.reset();
    assert_eq!(
        series.observe(MouseButton::Left, 2, SOON_MS, SPOT),
        1,
        "a slot that took a new coin must not trade it on the previous coin's press"
    );
}

#[test]
fn a_claim_holds_for_the_rest_of_its_series_only() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Middle, 1, 0.0, SPOT);
    series.claim();
    series.observe(MouseButton::Middle, 2, SOON_MS, SPOT);
    assert!(
        series.claimed(),
        "the second press of a double click belongs to the gesture that took the first"
    );
    series.observe(MouseButton::Middle, 1, LATER_MS, SPOT);
    assert!(!series.claimed(), "a new series starts unclaimed");
}

/// A vacated slot drops the claim with the series: the panel keeps its identity across a new coin,
/// and a claim carried over would swallow the first press aimed at that coin.
#[test]
fn a_reset_clears_a_claim() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Middle, 1, 0.0, SPOT);
    series.claim();
    series.reset();
    assert!(!series.claimed());
}

/// The claim belongs to ONE button's series. The native count is the one the platform paired, so it
/// keeps counting up while the button changes - which is what isolates the button rule here from the
/// count rule.
#[test]
fn another_button_clears_a_claim() {
    let mut series = ClickSeries::default();
    series.observe(MouseButton::Middle, 1, 0.0, SPOT);
    series.claim();
    assert_eq!(
        series.observe(MouseButton::Left, 2, SOON_MS, SPOT),
        1,
        "a press of another button starts that button's own series"
    );
    assert!(!series.claimed());
}

/// The gestures a chart may place an order with: a pair and a lone press.
const TRADES: [(MouseButton, TradeMouseButton, MouseGestureBinding); 2] = [
    (
        MouseButton::Left,
        TradeMouseButton::Left,
        MouseGestureBinding::LeftDouble,
    ),
    (
        MouseButton::Middle,
        TradeMouseButton::Middle,
        MouseGestureBinding::Middle,
    ),
];

/// A press at 0 closes a coin list, and the hand goes on at the same spot: 300 and 600 ms with the
/// usual interval of 500. Without the renewed mark the third press is a lone-press order; with a
/// mark that only refuses, the second is the first half of a pair. A pause ends the chain.
#[test]
fn a_chain_that_closed_a_coin_list_never_trades_on_a_chart() {
    for (button, trade, binding) in TRADES {
        let mut series = ClickSeries::default();
        let mut marks = CloseMarks::default();
        marks.list_closed(0.0, SPOT);
        let mut trades = |native, at_ms| {
            series
                .count(button, native, at_ms, SPOT, &mut marks)
                .is_some_and(|count| {
                    crate::panels::ChartPanel::gesture_matches(
                        binding,
                        trade,
                        gpui::Modifiers::default(),
                        count,
                    )
                })
        };
        let step = double_click_ms() * 0.6;
        assert!(!trades(2, step), "{binding:?}: the second press");
        assert!(!trades(3, step * 2.0), "{binding:?}: the third press");

        let later = step * 2.0 + double_click_ms() + 1.0;
        let first = trades(1, later);
        let second = trades(2, later + SOON_MS);
        assert!(second, "{binding:?}: a deliberate click after the pause");
        assert_eq!(first, binding == MouseGestureBinding::Middle);
    }
}

/// The press that ran into a × is no half of a pair once the mark has run out.
#[test]
fn a_refused_press_starts_the_series_over() {
    let mut series = ClickSeries::default();
    let mut marks = CloseMarks::default();
    marks.chart_closed(0.0, SPOT);
    let end = CLOSE_RESIDUE_MS;
    let mut count =
        |native, at_ms| series.count(MouseButton::Left, native, at_ms, SPOT, &mut marks);
    assert_eq!(count(1, end - SOON_MS), None);
    assert_eq!(count(2, end), Some(1));
    assert_eq!(count(3, end + SOON_MS), Some(2));
}

/// Charts closed one after another by the × at one spot: each closing press is refused as a trade,
/// and must still name the place of its own mark.
#[test]
fn a_refused_press_still_marks_the_next_closed_chart() {
    let mut series = ClickSeries::default();
    let mut marks = CloseMarks::default();
    marks.chart_closed(0.0, SPOT);
    let count = series.count(MouseButton::Left, 2, SOON_MS, SPOT, &mut marks);
    assert_eq!(count, None);
    assert!(series.main_press().is_none());
    assert_eq!(series.fresh_press_pos(SOON_MS), Some(SPOT));
}

/// One mark for both closings would let a coin list free the spot of a × early.
#[test]
fn a_closed_list_does_not_shorten_the_mark_of_a_closed_chart() {
    let mut marks = CloseMarks::default();
    marks.chart_closed(0.0, SPOT);
    marks.list_closed(SOON_MS, SPOT);
    assert!(marks.refuse(CLOSE_RESIDUE_MS - 1.0, SPOT));
    assert!(!marks.refuse(CLOSE_RESIDUE_MS + double_click_ms(), SPOT));
}
