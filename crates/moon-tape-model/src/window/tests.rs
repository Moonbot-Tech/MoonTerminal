use super::*;

const LONG_POSITION_MS: i64 = 30 * MINUTE_MS;
const MARGIN_MS: i64 = 5 * MINUTE_MS;

/// `replay_window_with` must frame a same-second trade on its context
/// floors, reject reversed or non-positive stamps, and retain a pre-epoch trade at the Unix epoch.
#[test]
fn replay_window_accepts_same_second_stamps_and_rejects_invalid_inputs() {
    let same_second = replay_window_with(100_000_000, 100_000_000, MARGIN_MS, LONG_POSITION_MS)
        .expect("same-second trade");
    assert_eq!(
        (same_second.from_ms, same_second.to_ms),
        (78_400_000, 107_200_000),
        "a same-second trade needs the six-hour lead and two-hour trail floors"
    );
    assert!(
        !same_second.over_budget,
        "the floor-only same-second window stays inside the replay budget"
    );
    assert_eq!(
        replay_window_with(101_000, 100_000, MARGIN_MS, LONG_POSITION_MS),
        None,
        "replay_window accepting an exit before its open would request an impossible chart"
    );
    assert_eq!(
        replay_window_with(0, 100_000, MARGIN_MS, LONG_POSITION_MS),
        None,
        "replay_window accepting a non-positive open would send an invalid venue request"
    );

    let pre_epoch = replay_window_with(1_000, 2_000, MARGIN_MS, LONG_POSITION_MS)
        .expect("short positive trade");
    assert_eq!(
        pre_epoch.from_ms, 0,
        "replay_window must not send a negative start time to a venue"
    );
    assert!(
        pre_epoch.to_ms >= 2_000,
        "replay_window moving a pre-epoch edge must still retain the trade exit"
    );
}

/// `replay_window_with` must keep proportional context when it exceeds
/// each floor; replacing `pad_ms.max(LEAD_FLOOR_MS)` with addition doubles long replay requests.
#[test]
fn replay_window_uses_maximum_floors_and_proportional_context() {
    let open_s = 200_000;
    let open_ms = open_s * 1_000;
    for (held_hours, lead_hours, trail_hours) in [(0, 6, 2), (4, 6, 2), (16, 8, 8), (32, 16, 16)] {
        let close_s = open_s + held_hours * 60 * 60;
        let window =
            replay_window_with(open_s * 1_000, close_s * 1_000, MARGIN_MS, LONG_POSITION_MS)
                .expect("valid trade");
        assert_eq!(
            open_ms - window.from_ms,
            lead_hours * 60 * MINUTE_MS,
            "the lead must retain six hours or half the holding time, whichever is greater"
        );
        assert_eq!(
            window.to_ms - close_s * 1_000,
            trail_hours * 60 * MINUTE_MS,
            "the trail must retain two hours or half the holding time, whichever is greater"
        );
        assert_eq!(
            window.span_ms(),
            (held_hours + lead_hours + trail_hours) * 60 * MINUTE_MS,
            "context floors must not be added on top of proportional padding"
        );
    }
}

/// `replay_window_with` must trim only context; restoring its centred
/// MAX_SPAN_MS clip hides an eight-day trade's entry and exit outside the replay picture.
#[test]
fn replay_window_keeps_trade_and_floors_when_trimming_the_budget() {
    let open_s = 1_000_000;
    let close_s = open_s + 8 * 24 * 60 * 60;
    let open_ms = open_s * 1_000;
    let close_ms = close_s * 1_000;
    let long = replay_window_with(open_s * 1_000, close_s * 1_000, MARGIN_MS, LONG_POSITION_MS)
        .expect("valid eight-day trade");

    assert!(
        long.from_ms <= open_ms,
        "replay_window restoring a centred MAX_SPAN_MS clip would hide the entry outside its chart"
    );
    assert!(
        long.to_ms >= close_ms,
        "replay_window restoring a centred MAX_SPAN_MS clip would hide the exit outside its chart"
    );
    assert!(
        open_ms - long.from_ms >= 6 * 60 * MINUTE_MS,
        "replay_window trimming past LEAD_FLOOR_MS would remove required context before the entry"
    );
    assert!(
        long.to_ms - close_ms >= 2 * 60 * MINUTE_MS,
        "replay_window trimming past TRAIL_FLOOR_MS would remove required context after the exit"
    );
    assert!(
        long.over_budget,
        "replay_window retaining floors beyond MAX_SPAN_MS must label the wider request over_budget"
    );

    let threshold_ms = 7 * 24 * 60 * MINUTE_MS - 8 * 60 * MINUTE_MS;
    let just_under_s = threshold_ms / 1_000 - 60;
    let just_over_s = threshold_ms / 1_000 + 60;
    let just_under = replay_window_with(
        open_s * 1_000,
        (open_s + just_under_s) * 1_000,
        MARGIN_MS,
        LONG_POSITION_MS,
    )
    .expect("valid under-budget trade");
    let just_over = replay_window_with(
        open_s * 1_000,
        (open_s + just_over_s) * 1_000,
        MARGIN_MS,
        LONG_POSITION_MS,
    )
    .expect("valid over-budget trade");

    assert!(
        !just_under.over_budget,
        "replay_window marking a floor-preserving window over_budget below MAX_SPAN_MS misstates request cost"
    );
    assert!(
        just_over.over_budget,
        "replay_window discarding floors above MAX_SPAN_MS would hide that the request exceeds its budget"
    );
}

/// A position held up to `LONG_POSITION_MS` keeps one focus; past it the focus is two
/// neighbourhoods — the whole margin on both sides of each end, so the run-up before the entry
/// and the tail past the exit are the margin, as on a short position — clamped into the window
/// like the whole one.
#[test]
fn focus_spans_split_only_a_long_position() {
    // A margin well under the position's length, so the two ends of a long one stay apart:
    // neighbourhoods that reach each other fold into one stretch, which the end of this test
    // pins.
    let margin_ms: i64 = LONG_POSITION_MS / 5;
    let short = replay_window_with(
        100_000_000,
        100_000_000 + LONG_POSITION_MS,
        margin_ms,
        LONG_POSITION_MS,
    )
    .expect("window");
    assert_eq!(short.focus_spans(), Coverage::one(short.focus()));

    let open_ms = 100_000_000;
    let close_ms = open_ms + LONG_POSITION_MS + 1;
    let long = replay_window_with(open_ms, close_ms, margin_ms, LONG_POSITION_MS).expect("window");
    let spans = long.focus_spans();
    assert_eq!(
        spans.spans(),
        &[
            (open_ms - margin_ms, open_ms + margin_ms),
            (close_ms - margin_ms, close_ms + margin_ms),
        ]
    );
    let (left, right) = long.focus();
    assert!(left >= long.from_ms && right <= long.to_ms);
    assert!(spans.hull().is_some_and(|(a, b)| a >= left && b <= right));
    // Zero margin: the position alone, and a long one only its two end stamps.
    let bare = replay_window_with(open_ms, close_ms, 0, LONG_POSITION_MS).expect("window");
    assert_eq!(bare.focus(), (open_ms, close_ms));
    assert_eq!(
        bare.focus_spans().spans(),
        &[(open_ms, open_ms), (close_ms, close_ms)]
    );
    // A margin whose two neighbourhoods reach each other folds the two ends into one stretch —
    // the whole focus, the margin before the entry and past the exit as on a short one.
    let length = close_ms - open_ms;
    let wide = replay_window_with(open_ms, close_ms, length, LONG_POSITION_MS).expect("window");
    assert_eq!(
        wide.focus_spans(),
        Coverage::one((open_ms - length, close_ms + length))
    );
    assert_eq!(wide.focus_spans(), Coverage::one(wide.focus()));
}
