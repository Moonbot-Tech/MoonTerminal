use super::super::Touch;
use super::super::test_bars::{M5_MS, ace, bar, from_hl, range};
use super::super::within;
use super::*;
use moon_core::config::auto_figures::{BrokenPolicy, SwingParams};

/// A ceiling at 100 touched on bars 4, 8, 12 and lows rising 90, 92, 94 on bars 2, 6, 10 — an
/// ascending triangle. The lows line projects to 96 on the last bar (14): 4 % under the level.
const ASCENDING: [(f32, f32); 15] = [
    (97.0, 93.0),
    (96.0, 92.0),
    (95.0, 90.0),
    (97.0, 92.0),
    (100.0, 95.0),
    (97.0, 93.0),
    (96.0, 92.0),
    (98.0, 94.0),
    (100.0, 96.0),
    (99.0, 95.0),
    (98.0, 94.0),
    (99.0, 96.0),
    (100.0, 97.0),
    (99.0, 97.5),
    (99.5, 98.0),
];

fn params(pressed_pct: f32) -> SqueezeParams {
    SqueezeParams {
        level: SwingParams {
            lookback_bars: 1_000,
            pivot_left: 1,
            pivot_right: 1,
            tolerance_pct: 0.5,
            min_touches: 3,
            ..SwingParams::default()
        },
        min_trend_touches: 3,
        trend_tolerance_pct: 0.2,
        pressed_pct,
        ..SqueezeParams::default()
    }
}

fn run(bars: &[ChartCandle], p: SqueezeParams) -> Vec<Found> {
    Squeeze.detect(
        bars,
        &DetectorParams::Squeeze(p),
        &DetectCtx {
            tf_ms: M5_MS,
            now_ms: 0.0,
            price_tick: None,
            listed_ms: None,
        },
    )
}

/// The mirror image around 100: a floor at 100 and highs falling 110, 108, 106.
fn descending() -> Vec<ChartCandle> {
    let hl: Vec<(f32, f32)> = ASCENDING
        .iter()
        .map(|&(h, l)| (200.0 - l, 200.0 - h))
        .collect();
    from_hl(&hl)
}

/// Rising lows under a resistance are one squeeze: the level, the lows line through its first and
/// last touch, and all six touches; `pressed` flips exactly where the 4 % projected gap crosses
/// `pressed_pct`.
///
/// Breakage: pairing the level with a line from its own side, measuring the gap at the line's
/// last touch instead of the last bar, or measuring it against the line's price.
#[test]
fn rising_lows_under_a_ceiling() {
    let bars = from_hl(&ASCENDING);
    let found = run(&bars, params(3.9));
    assert_eq!(found.len(), 1, "{found:?}");
    let FoundShape::Squeeze {
        level,
        level_t0_ms,
        level_t1_ms,
        t0_ms,
        p0,
        t1_ms,
        p1,
        pressed,
    } = found[0].shape
    else {
        panic!("a squeeze shape");
    };
    assert!((level - 100.0).abs() < 1e-9);
    // The level's own touches (bars 4..12), not the formation's, which open on the line's bar 2.
    assert_eq!(
        (level_t0_ms, level_t1_ms),
        (bars[4].t_open_ms, bars[12].t_open_ms)
    );
    assert_eq!(found[0].first_ms, bars[2].t_open_ms);
    assert_eq!((t0_ms, p0), (bars[2].t_open_ms, 90.0));
    assert_eq!((t1_ms, p1), (bars[10].t_open_ms, 94.0));
    assert!(!pressed, "96 is 4 % under 100, outside 3.9 %");
    assert_eq!(found[0].touches.len(), 6);
    assert!(found[0].touches.windows(2).all(|w| w[0].t_ms <= w[1].t_ms));

    let found = run(&bars, params(4.1));
    assert!(matches!(
        found[0].shape,
        FoundShape::Squeeze { pressed: true, .. }
    ));
}

/// Falling highs over a support are the mirror formation.
///
/// Breakage: handling only the resistance case, or requiring the line to rise in both.
#[test]
fn falling_highs_over_a_floor() {
    let bars = descending();
    let found = run(&bars, params(0.5));
    assert_eq!(found.len(), 1, "{found:?}");
    let FoundShape::Squeeze { level, p0, p1, .. } = found[0].shape else {
        panic!("a squeeze shape");
    };
    assert!((level - 100.0).abs() < 1e-9);
    assert_eq!((p0, p1), (110.0, 106.0));
}

/// A close through the level is the squeeze's breakout, and the LEVEL's policy decides: `Remove`
/// drops the formation, `Keep{3}` keeps it flagged with the level's break.
///
/// Breakage: filtering broken levels out regardless of the policy (no breakout is ever visible on
/// a squeeze row), or keeping a broken formation unflagged.
#[test]
fn a_broken_level_follows_the_level_policy() {
    let mut bars = from_hl(&ASCENDING);
    bars.push(bar(15, 99.0, 102.0, 99.0, 101.0));
    let mut remove = params(5.0);
    remove.level.broken = BrokenPolicy::Remove;
    assert!(run(&bars, remove).is_empty());

    let mut keep = params(5.0);
    keep.level.broken = BrokenPolicy::Keep { bars: 3 };
    let found = run(&bars, keep);
    assert_eq!(found.len(), 1, "{found:?}");
    let broken = found[0].broken.expect("the level's break is carried");
    assert_eq!(broken.at_ms, bars[15].t_open_ms);
    assert_eq!(broken.bars_since, 0);
}

/// A pivot that is both a level touch and a line touch is counted once.
///
/// Breakage: concatenating the two touch lists, which counts that pivot twice and inflates the
/// formation's touches and strength.
#[test]
fn a_shared_pivot_is_one_touch() {
    let t = |t_ms: f64, price: f64| Touch { t_ms, price };
    let level = [t(1.0, 100.0), t(3.0, 99.7), t(5.0, 100.0)];
    let line = [t(2.0, 98.0), t(3.0, 99.7), t(4.0, 99.0)];
    let merged = merge_touches(&level, &line);
    assert_eq!(
        merged,
        vec![
            t(1.0, 100.0),
            t(2.0, 98.0),
            t(3.0, 99.7),
            t(4.0, 99.0),
            t(5.0, 100.0)
        ]
    );
    // Two different pivots of one bar (its high and its low) are two touches.
    let outside = merge_touches(&[t(1.0, 100.0)], &[t(1.0, 95.0)]);
    assert_eq!(outside.len(), 2);
}

/// Edge inputs: nothing, too few bars, no usable timeframe.
///
/// Breakage: indexing the last bar of an empty window, or a zero bar length reaching a division.
#[test]
fn degenerate_inputs_are_safe() {
    assert!(run(&[], params(0.5)).is_empty());
    assert!(run(&from_hl(&ASCENDING[..3]), params(0.5)).is_empty());
    let bars = from_hl(&ASCENDING);
    assert!(
        Squeeze
            .detect(
                &bars,
                &DetectorParams::Squeeze(params(0.5)),
                &DetectCtx {
                    tf_ms: 0,
                    now_ms: 0.0,
                    price_tick: None,
                    listed_ms: None,
                },
            )
            .is_empty()
    );
}

/// On the real `chart-ace` candles: the level lies in the series' range, every touch is within its
/// tolerance of the level or of the sloped line at its time, the line converges toward the level
/// from the level's other side, and `pressed` agrees with an independent projection and with the
/// last close standing inside the formation.
///
/// Breakage: a sloped half from the level's own side, a diverging line, `pressed` computed
/// against the wrong base, or `pressed` with price outside the formation.
#[test]
fn real_candles_keep_the_structural_invariants() {
    let mut formations = 0;
    for kind in [1u32, 5] {
        let bars = ace(kind);
        let mut p = SqueezeParams::default();
        p.level.lookback_bars = 2_000;
        let found = run_tf(&bars, p, i64::from(kind) * 60_000);
        let win = &bars[bars.len() - 2_000..];
        let (lo, hi) = range(win);
        let last_t = win[win.len() - 1].t_open_ms;
        let level_frac = f64::from(p.level.tolerance_pct) / 100.0;
        let line_frac = f64::from(p.trend_tolerance_pct) / 100.0;
        for f in &found {
            let FoundShape::Squeeze {
                level,
                t0_ms,
                p0,
                t1_ms,
                p1,
                pressed,
                ..
            } = f.shape
            else {
                panic!("squeeze");
            };
            assert!(level >= lo && level <= hi);
            let line_at = |t: f64| super::super::line_price_at(t0_ms, p0, t1_ms, p1, t);
            for t in &f.touches {
                // The level's own tolerance: a merged zone's is wider than the row's.
                let on_level = within(t.price, level, f.tolerance_frac.max(level_frac) + 1e-12);
                let on_line =
                    line_at(t.t_ms).is_some_and(|l| within(t.price, l, line_frac + 1e-12));
                assert!(on_level || on_line, "touch {t:?} is on neither half");
            }
            let resistance = p0 < level;
            if resistance {
                assert!(p1 > p0, "lows must rise into a resistance");
            } else {
                assert!(p1 < p0, "highs must fall into a support");
            }
            let projected = line_at(last_t).expect("projection");
            let gap = if resistance {
                (level - projected) / level
            } else {
                (projected - level) / level
            };
            // Inside the formation, from the last real close and half of each band — computed
            // here, not taken from the detector.
            let close = f64::from(win[win.len() - 1].close);
            let (lb, qb) = (f.tolerance_frac / 2.0, line_frac / 2.0);
            let past_level = if resistance {
                close > level * (1.0 + lb)
            } else {
                close < level * (1.0 - lb)
            };
            let past_line = gap > 0.0
                && if resistance {
                    close < projected * (1.0 - qb)
                } else {
                    close > projected * (1.0 + qb)
                };
            let expected = gap <= f64::from(p.pressed_pct) / 100.0 && !past_level && !past_line;
            assert_eq!(pressed, expected, "gap {gap}, close {close}");
        }
        formations += found.len();
    }
    assert!(
        formations > 0,
        "2000 real bars of two timeframes hold a squeeze"
    );
}

/// A resistance at 100 first touched on bar 0, and a lows line from 90 on bar 0 rising `slope` per
/// bar to its last touch on bar 4.
fn pairing(bars: &[ChartCandle], slope: f64) -> (Level, Line) {
    let t = |i: usize| bars[i].t_open_ms;
    let level = Level {
        price: 100.0,
        touches: vec![Touch {
            t_ms: t(0),
            price: 100.0,
        }],
        first_idx: 0,
        last_idx: 0,
        origin: Side::Below,
        strength: 1.0,
        broken: None,
        tolerance_frac: 0.0025,
    };
    let line = Line {
        t0_ms: t(0),
        p0: 90.0,
        t1_ms: t(4),
        p1: 90.0 + 4.0 * slope,
        touches: vec![
            Touch {
                t_ms: t(0),
                price: 90.0,
            },
            Touch {
                t_ms: t(4),
                price: 90.0 + 4.0 * slope,
            },
        ],
        first_idx: 0,
        last_idx: 4,
    };
    (level, line)
}

/// A rising-lows line that price has CLOSED below after its last touch presses nothing any more,
/// and is not a squeeze; the same line with every later close above it is.
///
/// The oracle is the line itself: 90 + 1 per bar, so on bar 6 it is at 96 and a close of 95 is
/// below it.
///
/// Breakage: accepting any converging line whatever price did after its last touch (the live
/// defect — a line price had left long ago drawn as a squeeze).
#[test]
fn a_line_closed_through_after_its_last_touch_is_no_squeeze() {
    // Nine bars; closes (midpoints) sit two above the line from bar 5 on: 97, 98, 99, 100.
    let mut hl: Vec<(f32, f32)> = (0..9).map(|i| (91.0 + i as f32, 89.0 + i as f32)).collect();
    for (i, h) in hl.iter_mut().enumerate().skip(5) {
        *h = (i as f32 + 93.0, i as f32 + 91.0);
    }
    let bars = from_hl(&hl);
    let last_t = bars[8].t_open_ms;
    let (level, line) = pairing(&bars, 1.0);
    // Line at bar 8 is 98: 2 % under 100.
    let gap = pair_gap(&bars, &level, &line, last_t, 0.005, 0.0).expect("a holding line pairs");
    assert!((gap - 0.02).abs() < 1e-12);

    let mut broken = bars.clone();
    broken[6] = bar(6, 96.0, 96.5, 94.0, 95.0);
    assert!(pair_gap(&broken, &level, &line, last_t, 0.005, 0.0).is_none());
}

/// A line projected PAST the level by more than `pressed_pct` at the last bar has crossed it — the
/// formation is over and is not reported; within `pressed_pct` past it, it is a squeeze at its
/// apex, still pressed.
///
/// The oracle: 90 + 2.4 per bar is 109.2 on bar 8, 9.2 % past a level of 100 (its last touch,
/// 99.6 on bar 4, is still under the level).
///
/// Breakage: counting any negative gap as "pressed" (the line drawn long after the two crossed).
#[test]
fn a_line_well_past_the_level_is_no_squeeze() {
    // Every close stays above the steep line, so only the gap can refuse it.
    let hl: Vec<(f32, f32)> = (0..9)
        .map(|i| (93.0 + 2.4 * i as f32, 91.0 + 2.4 * i as f32))
        .collect();
    let bars = from_hl(&hl);
    let last_t = bars[8].t_open_ms;
    let (level, line) = pairing(&bars, 2.4);
    assert!(pair_gap(&bars, &level, &line, last_t, 0.05, 0.0).is_none());
    let gap =
        pair_gap(&bars, &level, &line, last_t, 0.10, 0.0).expect("within 10 % it still pairs");
    assert!((gap + 0.092).abs() < 1e-9, "{gap}");
}

fn run_tf(bars: &[ChartCandle], p: SqueezeParams, tf_ms: i64) -> Vec<Found> {
    Squeeze.detect(
        bars,
        &DetectorParams::Squeeze(p),
        &DetectCtx {
            tf_ms,
            now_ms: 0.0,
            price_tick: None,
            listed_ms: None,
        },
    )
}

/// A squeeze presses only while price stands inside it: not past the level by more than its break
/// buffer, and — before the line reaches the level — not past the line by more than the line's.
/// Past the apex only the level counts.
///
/// The oracle: the resistance at 100 with tolerance 0.25 % has its buffer at 100.125; the rising
/// lows line is at 98 on bar 8, its buffer (half of 0.2 %) at 97.902.
///
/// Breakage: `pressed` from the gap alone (DRAMUSDT 21.11.2026: a squeeze drawn and marked while
/// price stood under both its lines).
#[test]
fn price_must_stand_between_the_level_and_the_line() {
    let hl: Vec<(f32, f32)> = (0..9).map(|i| (i as f32 + 93.0, i as f32 + 91.0)).collect();
    let bars = from_hl(&hl);
    let (level, line) = pairing(&bars, 1.0);
    // The last bar, bar 8, closing at `price` (its range on the close).
    let inside = |price: f64, gap: f64| {
        let p = price as f32;
        price_inside(&level, &line, &bar(8, p, p, p, p), 0.002, gap)
    };
    assert!(inside(99.0, 0.02));
    assert!(inside(100.1, 0.02), "inside the level's buffer: not broken");
    assert!(!inside(100.5, 0.02), "past the resistance");
    assert!(inside(97.95, 0.02), "inside the line's buffer");
    assert!(!inside(97.5, 0.02), "under the rising lows");
    assert!(inside(97.0, -0.001), "past the apex only the level counts");

    // A ring bar (no close) is past the level only when its whole range is.
    let ring = |high: f32, low: f32| bar(8, f32::NAN, high, low, f32::NAN);
    assert!(price_inside(&level, &line, &ring(100.6, 99.8), 0.002, 0.02));
    assert!(!price_inside(
        &level,
        &line,
        &ring(100.9, 100.3),
        0.002,
        0.02
    ));
}

/// A support at 100 touched on bar 4, then closed under for five bars (6..10) — longer than
/// `Keep{3}` lets a level live through — and touched again on bars 14, 17, 22, with highs falling
/// 112, 107.5, 103 on bars 2, 11, 20 (−0.5 a bar) pressing into it from above.
const BROKEN_AND_REBUILT: [(f32, f32); 24] = [
    (109.0, 104.0),
    (111.0, 106.0),
    (112.0, 107.0),
    (110.0, 103.0),
    (104.0, 100.0),
    (101.5, 100.3),
    (100.2, 97.0),
    (99.0, 96.0),
    (98.5, 95.0),
    (99.0, 96.0),
    (99.3, 97.0),
    (107.5, 101.0),
    (106.0, 102.0),
    (103.0, 100.8),
    (102.0, 100.0),
    (103.0, 100.9),
    (104.0, 101.0),
    (102.5, 100.1),
    (102.7, 101.0),
    (102.8, 101.2),
    (103.0, 101.5),
    (102.0, 100.5),
    (101.5, 99.9),
    (102.0, 100.6),
];

/// A squeeze whose level was passed through and formed again draws its horizontal from the first
/// touch AFTER the pass — and so does everything that reads the drawn stretch: the zone band, the
/// caption's span (`time_span`), the pinned figure and the age (`Found::born_ms`). The sloped half
/// still starts at its own first touch, and the formation's anchor (`Found::first_ms`, its identity
/// across runs) stays there too.
///
/// The oracle is the bar series itself: the stay under 100 on bars 6..10 cuts the bar-4 touch, so
/// the level starts on bar 14; the line's first pivot is bar 2.
///
/// Breakage: drawing the level from `Found::first_ms` (LTC_USDT 22.11.2026: a support drawn from
/// the evening before, across the hours price stood under it), or anchoring it to the uncut touch
/// on bar 4.
#[test]
fn a_rebuilt_level_is_drawn_from_its_touches_after_the_pass() {
    use super::super::draw::{ResolvedStyle, append_shapes, pin_figures, time_span};
    use moon_core::config::auto_figures::{Extend, LineStyle};
    use moon_core::figures::tools::{HorizontalRay, Segment};
    use moon_core::figures::{FigNode, FigureKind};

    let bars = from_hl(&BROKEN_AND_REBUILT);
    let t = |i: usize| bars[i].t_open_ms;
    let mut p = params(0.5);
    p.level.broken = BrokenPolicy::Keep { bars: 3 };
    let found = run(&bars, p);
    assert_eq!(found.len(), 1, "{found:?}");
    let f = &found[0];
    let FoundShape::Squeeze {
        level,
        level_t0_ms,
        level_t1_ms,
        t0_ms,
        p0,
        ..
    } = f.shape
    else {
        panic!("a squeeze shape");
    };
    assert!((level - 100.0).abs() < 1e-9, "{level}");
    assert_eq!((level_t0_ms, level_t1_ms), (t(14), t(22)));
    assert_eq!((t0_ms, p0), (t(2), 112.0));
    assert_eq!(f.first_ms, t(2), "the formation still opens on the line");
    assert_eq!(
        f.born_ms(),
        t(14),
        "its age counts from the level it captions"
    );

    let style = |extend| ResolvedStyle {
        extend,
        zone_alpha: Some(0.2),
        ..ResolvedStyle::new(&LineStyle::default(), [1, 2, 3])
    };
    let (mut figures, mut bands) = (Vec::new(), Vec::new());
    append_shapes(
        f,
        &style(Extend::RightEdge),
        t(23),
        &mut figures,
        &mut bands,
    );
    assert_eq!(
        figures[0].kind,
        FigureKind::HorizontalRay(HorizontalRay {
            origin: FigNode::new(t(14), level),
        })
    );
    assert!(
        matches!(figures[1].kind, FigureKind::Segment(s) if s.a == FigNode::new(t(2), 112.0)),
        "the sloped half keeps its own start: {:?}",
        figures[1].kind
    );
    assert_eq!((bands[0].t0_ms, bands[0].t1_ms), (t(14), f64::INFINITY));
    assert_eq!(time_span(f, Extend::RightEdge), (t(14), f64::INFINITY));
    assert_eq!(time_span(f, Extend::BetweenTouches), (t(14), t(22)));

    let mut pinned = Vec::new();
    pin_figures(f, &style(Extend::BetweenTouches), t(23), &mut pinned);
    assert_eq!(
        pinned[0].kind,
        FigureKind::Segment(Segment {
            a: FigNode::new(t(14), level),
            b: FigNode::new(t(22), level),
        })
    );
}
