use moon_core::config::auto_figures::{DetectorKind, DetectorParams, LevelRule, SwingParams};

use super::*;

/// The share is by what a row's answer is made of: every calendar kind needs all its bars, every
/// other kind — the formation among them — nine in ten. Mutation: let a calendar kind answer 90
/// (the screener scans a day's high from an incomplete day the chart calls short), or a formation
/// answer 100.
#[test]
fn calendar_rows_need_every_bar_and_the_others_nine_in_ten() {
    for kind in DetectorKind::ALL {
        let params = kind.default_params();
        let calendar = matches!(
            params,
            DetectorParams::PeriodExtreme(_)
                | DetectorParams::PeriodLevel(_)
                | DetectorParams::VolumeProfile(_)
        );
        assert_eq!(history_full(9, 10, &params), !calendar, "{kind:?}");
        assert!(history_full(10, 10, &params), "{kind:?}");
        assert!(!history_full(8, 10, &params), "{kind:?}");
    }
}

/// The boundary is exact in integers: 90 of 100 is full for a sampling row, 899 of 1000 is not.
/// Mutation: compare in `f32` shares (0.9 × 1000 rounds) or with a strict `>`.
#[test]
fn the_sampling_boundary_is_exact() {
    let swing = DetectorKind::Swing.default_params();
    assert!(history_full(90, 100, &swing));
    assert!(!history_full(899, 1000, &swing));
    assert!(history_full(900, 1000, &swing));
}

/// Levels that live until the first wick are complete on any bars that can hold a turn: 20 on its left,
/// itself, one after it. The same row by the other rule wants nine tenths of its thousand.
///
/// Breakage: a new installation, with 41 hours of five-minute bars, told "not enough history" and given
/// no levels until days later.
#[test]
fn levels_until_the_first_wick_are_complete_on_few_bars() {
    let row = |rule| {
        DetectorParams::Swing(SwingParams {
            rule,
            lookback_bars: 1_000,
            pivot_left: 20,
            ..SwingParams::default()
        })
    };
    assert!(history_full(22, 1_000, &row(LevelRule::FirstWick)));
    assert!(!history_full(21, 1_000, &row(LevelRule::FirstWick)));
    assert!(!history_full(492, 1_000, &row(LevelRule::Clusters)));
}

/// A row read from daily bars on a market listed 100 days ago needs 100 days, not the year's 367;
/// with no listing known, or for a row of any other kind, `needed` stands. Mutation: cap every row
/// (a pivot row's "not enough history" would vanish), or count today (the first minutes of a day,
/// before today has a bar, would turn a listed coin's year short).
#[test]
fn a_listing_caps_what_a_daily_row_needs() {
    use moon_core::config::auto_figures::{ExtremePeriod, PeriodExtremeParams, TfId};
    const DAY: f64 = 86_400_000.0;
    let year = DetectorParams::PeriodExtreme(PeriodExtremeParams {
        period: ExtremePeriod::Year,
        ..PeriodExtremeParams::default()
    });
    let needed = year.bars_needed(TfId::D1);
    assert_eq!(needed, 367);
    let now = 20_000.0 * DAY + 60_000.0;
    let listed = Some((20_000.0 - 100.0) * DAY);
    assert_eq!(needed_since_listing(needed, &year, listed, now), 100);
    assert_eq!(needed_since_listing(needed, &year, None, now), 367);
    let long_ago = Some((20_000.0 - 900.0) * DAY);
    assert_eq!(needed_since_listing(needed, &year, long_ago, now), 367);
    let swing = DetectorParams::Swing(SwingParams::default());
    assert_eq!(needed_since_listing(200, &swing, listed, now), 200);
}
