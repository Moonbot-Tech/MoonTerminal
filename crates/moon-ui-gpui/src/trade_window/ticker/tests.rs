use super::Whole;

const DAY_MS: i64 = 86_400_000;

const WHOLE: Whole = Whole {
    before: (100, 200),
    prices: None,
    left_at: Some((0, DAY_MS)),
};

/// The second press gives back what was on screen, to the millisecond and with no padding of its
/// own; a chart moved since goes to the trade in focus, and to what was before where there is none.
///
/// Mutation: always go to the trade in focus, or compare the intervals to the millisecond.
#[test]
fn the_whole_period_leads_back() {
    let focus = Some((5_000, 6_000));
    assert_eq!(WHOLE.way_back(WHOLE.left_at, focus), ((100, 200), 0.0));
    let rounded = Some((-90, DAY_MS + 70));
    assert_eq!(WHOLE.way_back(rounded, focus), ((100, 200), 0.0));
    let moved = Some((DAY_MS / 1_000, DAY_MS + DAY_MS / 1_000));
    let (span, pad) = WHOLE.way_back(moved, focus);
    assert_eq!(span, (5_000, 6_000));
    assert!(pad > 0.0, "the frame a trade is opened with");
    assert_eq!(WHOLE.way_back(moved, None), ((100, 200), 0.0));
}
