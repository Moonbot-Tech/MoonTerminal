//! Every series is flat between 99 and 100 but for the turns named in the test, so each answer can be
//! read off them. That the rule is the reference's to the last touch was measured, not frozen here: over
//! 249 markets on four timeframes the two found the same 17 170 levels (21.12.2026).

use moon_core::config::auto_figures::TfId;

use super::super::test_bars::from_hl;
use super::super::{DetectCtx, detect};
use super::*;

/// `n` bars from 99 to 100, with the highs of `tops` and the lows of `bottoms` put in.
fn bars(n: usize, tops: &[(usize, f32)], bottoms: &[(usize, f32)]) -> Vec<ChartCandle> {
    let mut hl = vec![(100.0, 99.0); n];
    for &(at, high) in tops {
        hl[at].0 = high;
    }
    for &(at, low) in bottoms {
        hl[at].1 = low;
    }
    from_hl(&hl)
}

/// Turns of five bars, one percent apart at most.
fn row(broken: BrokenPolicy) -> SwingParams {
    SwingParams {
        rule: LevelRule::FirstWick,
        lookback_bars: 1_000,
        pivot_left: 5,
        tolerance_pct: 1.0,
        broken,
        ..SwingParams::default()
    }
}

fn found(bars: &[ChartCandle], p: SwingParams) -> Vec<Found> {
    let ctx = DetectCtx {
        tf_ms: TfId::M5.ms(),
        now_ms: 0.0,
        // Coarser than any distance here: this rule never widens to it.
        price_tick: Some(50.0),
        listed_ms: None,
    };
    detect(&DetectorParams::Swing(p), bars, &ctx)
}

/// Each level as its price in cents and the bars that touched it.
fn seen(bars: &[ChartCandle], p: SwingParams) -> Vec<(i64, Vec<usize>)> {
    let ix = |t: &Touch| bars.iter().position(|b| b.t_open_ms == t.t_ms).unwrap();
    found(bars, p)
        .iter()
        .map(|f| {
            let price = f.shape.price_at(0.0).expect("a level has a price");
            let touches = f.touches.iter().map(ix).collect();
            ((price * 100.0).round() as i64, touches)
        })
        .collect()
}

fn remove() -> SwingParams {
    row(BrokenPolicy::Remove)
}

/// Two tops half a percent apart are one level at the OLDER one's price; a bottom beside them is a level
/// of its own side. A bar without a close (the core's ring) counts like any other.
///
/// Breakage: a mean of the touches, or the highs and lows of one price sharing a level.
#[test]
fn turns_within_the_tolerance_are_one_level_at_the_oldest() {
    let mut series = bars(40, &[(10, 110.0), (20, 109.5)], &[(15, 90.0)]);
    let expected = [(11_000, vec![10, 20]), (9_000, vec![15])];
    assert_eq!(seen(&series, remove()), expected);
    let level = &found(&series, remove())[0];
    assert_eq!((level.origin, level.broken), (Some(Side::Below), None));
    for b in &mut series {
        (b.open, b.close) = (f32::NAN, f32::NAN);
    }
    assert_eq!(seen(&series, remove()), expected);
}

/// A wick past the level by any amount ends it, wherever the bar closed; one that only reaches it is one
/// more touch — and ends the lower top beside it, which it did go past. The turn that ended the level is
/// a level itself, one the old tops had come near to.
///
/// Breakage: waiting for a close beyond, a slack on the wick, or an equal high taken for one past it.
#[test]
fn the_first_wick_past_a_level_ends_it() {
    let tops = [(10, 110.0), (20, 109.5)];
    let reached = bars(40, &[tops[0], tops[1], (30, 110.0)], &[]);
    assert_eq!(seen(&reached, remove()), [(11_000, vec![10, 30])]);
    let past = bars(40, &[tops[0], tops[1], (30, 110.1)], &[]);
    assert_eq!(seen(&past, remove()), [(11_010, vec![10, 20, 30])]);
    // The bar that went past it closed far inside.
    assert!(past[30].close < 105.0);
}

/// The first of two tops stands in the window of the second, which went a little further: the level is at
/// the second and starts at the first. A bar past the level in between ends the search, and so does a
/// stay at the level: price has to leave it before it can come back.
///
/// By hand: 110 at bar 20 with 109.5 at 16 is a level from 16. With 113 at bar 12, nothing before bar
/// 12 belongs to it. Were every bar between 16 and 20 at 108 or above, it would be one visit.
///
/// Breakage: the level drawn from its last turn only, or across the bars that broke it.
#[test]
fn a_level_starts_at_the_first_swing_that_reached_it() {
    let double = bars(40, &[(16, 109.5), (20, 110.0)], &[]);
    assert_eq!(seen(&double, remove()), [(11_000, vec![16, 20])]);
    let walled = bars(
        40,
        &[(6, 109.8), (12, 113.0), (16, 109.5), (20, 110.0)],
        &[],
    );
    let levels = seen(&walled, remove());
    assert!(levels.contains(&(11_000, vec![16, 20])), "{levels:?}");
    let mut stayed = double;
    for b in &mut stayed[13..=23] {
        b.low = 108.0;
        b.high = b.high.max(108.5);
    }
    // The first of what is found: the highs come before the low the stay ends with.
    assert_eq!(seen(&stayed, remove())[0], (11_000, vec![20]));
}

/// Of three lone turns the one less than half as sharp as the second sharpest is a step, not a level;
/// touched twice it stays. With two turns there is nothing to compare with.
///
/// By hand, from the 99 the bars around them fall to: 114 turns by 15/114, 110 by 11/110, 104 by
/// 5/104 — under half of 11/110.
///
/// Breakage: every pullback of a climb drawn as a level, or one outlier taking the rest with it.
#[test]
fn a_level_of_one_touch_has_to_be_a_sharp_spike() {
    let tall = [(10, 114.0), (20, 110.0)];
    let three = bars(50, &[tall[0], tall[1], (30, 104.0)], &[]);
    let expected = [(11_400, vec![10]), (11_000, vec![20])];
    assert_eq!(seen(&three, remove()), expected);
    let twice = bars(50, &[tall[0], tall[1], (30, 104.0), (40, 104.0)], &[]);
    assert_eq!(seen(&twice, remove())[2], (10_400, vec![30, 40]));
    let two = bars(50, &[tall[0], (30, 104.0)], &[]);
    assert_eq!(seen(&two, remove()).len(), 2);
}

/// A turn is a level one bar later, and not before.
///
/// Breakage: the right side of the window asked for in full — a level twenty bars late — or none of it.
#[test]
fn a_turn_is_a_level_one_bar_later() {
    let series = bars(13, &[(11, 110.0)], &[]);
    assert!(seen(&series[..12], remove()).is_empty());
    assert_eq!(seen(&series, remove()), [(11_000, vec![11])]);
}

/// A row that keeps its broken levels keeps one for as many bars after the one that went past it, as it
/// stood before that bar, beside the levels that stand now.
///
/// Breakage: the level judged after its end — without the touch the bar took from it, or as a step the
/// newer spike outgrew — or kept by the bars since its last touch.
#[test]
fn a_broken_level_is_kept_as_it_stood() {
    let series = bars(33, &[(10, 110.0), (20, 109.5), (30, 118.0)], &[]);
    let now = (11_800, vec![30]);
    let kept = |bars| row(BrokenPolicy::Keep { bars });
    assert_eq!(seen(&series, remove()), std::slice::from_ref(&now));
    assert_eq!(seen(&series, kept(1)), std::slice::from_ref(&now));
    assert_eq!(seen(&series, kept(2)), [now, (11_000, vec![10, 20])]);
    let broken = found(&series, kept(2))[1].broken.expect("flagged");
    assert_eq!(broken.at_ms, series[30].t_open_ms);
    assert_eq!((broken.bars_since, broken.longest_bars), (2, 2));
}

/// The timeframe's own tolerance, not the row's: 110 and 109.62 are 0.35 % apart, one level on fifteen
/// minutes and two on five.
#[test]
fn the_tolerance_can_be_the_timeframe_s_own() {
    let series = bars(40, &[(10, 110.0), (20, 109.62)], &[]);
    let own = DetectorParams::Swing(SwingParams {
        tolerance_by_tf: true,
        ..remove()
    });
    let levels = |tf: TfId| {
        let ctx = DetectCtx {
            tf_ms: tf.ms(),
            now_ms: 0.0,
            price_tick: None,
            listed_ms: None,
        };
        detect(&own, &series, &ctx).len()
    };
    assert_eq!((levels(TfId::M5), levels(TfId::M15)), (2, 1));
    assert_eq!(seen(&series, remove()).len(), 1);
}

/// What price did after the last closed bar ends a level the same way: past it by any amount, by a wick
/// or by the price itself, each side by its own extreme — and not by standing exactly on it, whatever
/// digits the price carries. A row that keeps its broken levels, and any row whose levels a close
/// breaks, loses none.
///
/// Breakage: a level on a four-hour chart standing for hours over a wick through it, or one gone from the
/// grid while the coin is touching it.
#[test]
fn price_since_the_last_closed_bar_ends_a_level_at_once() {
    let series = bars(40, &[(10, 110.1)], &[(20, 90.1)]);
    let gone = |p: SwingParams, span: PriceSpan| -> Vec<bool> {
        let lines = found(&series, p);
        assert_eq!(lines.len(), 2);
        let params = DetectorParams::Swing(p);
        lines.iter().map(|f| swept(&params, f, span)).collect()
    };
    let span = PriceSpan::default();
    assert_eq!(gone(remove(), span), [false, false]);
    assert_eq!(gone(remove(), span.with(90.1, 110.1)), [false, false]);
    assert_eq!(gone(remove(), span.with(95.0, 110.2)), [true, false]);
    assert_eq!(gone(remove(), span.with(90.0, 90.0)), [false, true]);
    assert_eq!(gone(remove(), span.with(f32::NAN, 0.0)), [false, false]);
    let both = span.with(1.0, 1.0).with(200.0, 200.0);
    assert_eq!(gone(remove(), both), [true, true]);
    assert_eq!(
        gone(row(BrokenPolicy::Keep { bars: 3 }), both),
        [false, false]
    );
    let closes = SwingParams {
        rule: LevelRule::Clusters,
        ..remove()
    };
    let lines = found(&series, remove());
    assert!(!swept(&DetectorParams::Swing(closes), &lines[0], both));
}

/// Series too short for a turn, and none at all.
#[test]
fn short_series_have_no_levels() {
    let series = bars(6, &[(5, 110.0)], &[]);
    for n in 0..=6 {
        assert!(found(&series[..n], remove()).is_empty(), "{n} bars");
        let kept = row(BrokenPolicy::Keep { bars: u16::MAX });
        assert!(found(&series[..n], kept).is_empty(), "{n} bars");
    }
}
