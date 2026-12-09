//! The Detects feed's admission rule: its cut, its three gates and the card lifetime they return.

use super::*;

/// One sounding, unrouted detect row with `KeepAlert = 60`, on a market named after its index.
fn detect_row(index: usize, time_ms: f64) -> DetectRow {
    DetectRow {
        seq: index as u64,
        market: format!("XALPHA{index}"),
        time_ms,
        sound_alert: true,
        keep_alert_secs: 60,
        add_to_chart: 0,
        keep_in_chart_secs: 60,
        sound_name: None,
        is_alert: false,
        kind: 0,
        is_short: false,
        msg: String::new(),
        strat_name: "UNIT_01".to_string(),
        native: None,
    }
}

/// The feed takes a row in only through all three of its gates, and Main's detect switch opens a
/// chart on the same answer.
///
/// Mutation: drop any one gate. Without the sound gate every silent strategy detect earns a card
/// and a Main chart; without the routing gate the "show AddToChart detects" setting stops meaning
/// anything; without the expiry gate a replayed ring opens charts for detects long gone.
#[test]
fn a_row_enters_the_feed_only_through_all_three_gates() {
    let now = 1_000_000.0;
    // `detect_row` is a sounding, unrouted row with `KeepAlert = 60`.
    assert_eq!(
        feed_admits(&detect_row(1, now), false, 30, now),
        Some(60_000.0)
    );

    let mut silent = detect_row(1, now);
    silent.sound_alert = false;
    assert_eq!(feed_admits(&silent, true, 30, now), None);
    // An alert firing earns its place without `SoundAlert`.
    silent.is_alert = true;
    assert_eq!(feed_admits(&silent, true, 30, now), Some(60_000.0));

    let mut routed = detect_row(1, now);
    routed.add_to_chart = 3;
    assert_eq!(feed_admits(&routed, false, 30, now), None);
    assert_eq!(feed_admits(&routed, true, 30, now), Some(60_000.0));

    // Born a full `KeepAlert` ago: its card would be pruned on the pass that built it.
    assert_eq!(
        feed_admits(&detect_row(1, now - 60_000.0), true, 30, now),
        None
    );
}

/// Only the newest row of a market survives the cut, and rows an earlier pass took are not reread.
///
/// Mutation: judge every fresh row instead. An older row of a market would then open a Main chart
/// — and pay for a feed snapshot — when the market's newest row is the one that decides.
#[test]
fn the_cut_keeps_the_newest_row_of_each_market() {
    let mut rows: Vec<_> = (1..=4).map(|index| detect_row(index, 0.0)).collect();
    // Sequence 3 fires on the market sequence 1 already fired on.
    rows[2].market = rows[0].market.clone();
    let taken = |last: u64| -> Vec<u64> {
        newest_per_market(rows.iter(), last)
            .iter()
            .map(|row| row.seq)
            .collect()
    };
    assert_eq!(
        taken(0),
        vec![4, 3, 2],
        "newest first, the repeated market once"
    );
    assert_eq!(taken(3), vec![4], "the cursor ends the walk");
    assert!(taken(4).is_empty());
}

/// A figure alert with no strategy takes the Alerts panel duration; one with a strategy keeps
/// that strategy's `KeepAlert`. Ordinary detects still use the 1-second floor when KeepAlert is 0.
///
/// Mutation: `max(keep_alert_secs, 1)` for every row. A strategy-less figure alert flashes for a
/// second regardless of the duration stepper. Mutation: apply the panel duration to a detect that
/// already carries KeepAlert. An Alerts strategy's KeepAlert would no longer reach the card.
#[test]
fn figure_alert_ttl_uses_strategy_keep_alert_or_the_panel_duration() {
    assert_eq!(detect_card_ttl_ms(60, true, 30), 60_000.0);
    assert_eq!(detect_card_ttl_ms(10, true, 30), 10_000.0);
    assert_eq!(detect_card_ttl_ms(0, true, 30), 30_000.0);
    assert_eq!(detect_card_ttl_ms(0, true, 20), 20_000.0);
    assert_eq!(detect_card_ttl_ms(0, false, 30), 1_000.0);
    assert_eq!(detect_card_ttl_ms(45, false, 30), 45_000.0);
}

/// A figure alert with no strategy (`KeepAlert = 0`) enters the feed by its alert flag alone and
/// lives for the Alerts panel duration, not the one-second floor; a chart-routed row still needs
/// that flag or `SoundAlert`, whatever the routing setting.
///
/// Mutation: clamp `keep_alert_secs` to 1 before resolving the lifetime and the alert's card is
/// gone a second after it fired; let the routing gate admit on its own and a silent chart-routed
/// detect earns a card.
#[test]
fn a_strategy_less_alert_lives_for_the_panel_duration() {
    let now = 1_000_000.0;
    let mut alert = detect_row(1, now);
    alert.sound_alert = false;
    alert.is_alert = true;
    alert.keep_alert_secs = 0;
    assert_eq!(feed_admits(&alert, false, 30, now), Some(30_000.0));
    // Still on screen just short of the duration, gone at it.
    assert_eq!(
        feed_admits(&alert, false, 30, now + 29_999.0),
        Some(30_000.0)
    );
    assert_eq!(feed_admits(&alert, false, 30, now + 30_000.0), None);

    // An ordinary detect with no `KeepAlert` keeps the one-second floor.
    let mut plain = detect_row(2, now);
    plain.keep_alert_secs = 0;
    assert_eq!(feed_admits(&plain, false, 30, now), Some(1_000.0));

    // The sound gate stands apart from the routing gate.
    let mut routed_silent = detect_row(3, now);
    routed_silent.add_to_chart = 3;
    routed_silent.sound_alert = false;
    assert_eq!(feed_admits(&routed_silent, true, 30, now), None);
}
