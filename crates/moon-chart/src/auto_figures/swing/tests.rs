use super::super::test_bars::{M5_MS, ace, bar, from_hl, range};
use super::super::{resample_5m, with_ring_rows, within};
use super::*;

use moon_core::config::auto_figures::{BrokenPolicy, SqueezeParams};

fn params(min_touches: u8, broken: BrokenPolicy) -> DetectorParams {
    DetectorParams::Swing(SwingParams {
        lookback_bars: 10_000,
        pivot_left: 1,
        pivot_right: 1,
        tolerance_pct: 0.5,
        min_touches,
        broken,
        ..SwingParams::default()
    })
}

fn run(bars: &[ChartCandle], p: &DetectorParams) -> Vec<Found> {
    Swing.detect(
        bars,
        p,
        &DetectCtx {
            tf_ms: M5_MS,
            now_ms: 0.0,
            price_tick: None,
        },
    )
}

/// Three highs at 99.8, 100, 100.2 under a 0.5 % tolerance — every bar between them lower.
fn three_tops() -> Vec<ChartCandle> {
    from_hl(&[
        (95.0, 90.0),
        (99.8, 96.0),
        (95.0, 90.0),
        (96.0, 91.0),
        (100.0, 96.0),
        (96.0, 91.0),
        (97.0, 92.0),
        (100.2, 96.0),
        (97.0, 92.0),
    ])
}

/// Three highs within the tolerance are one level at their mean with three touches.
///
/// Breakage: clustering by a running anchor that chains past the tolerance, a level at a single
/// pivot's price instead of the mean, or counting the 90–92 lows into the same group.
#[test]
fn three_close_highs_make_one_level() {
    let found = run(&three_tops(), &params(3, BrokenPolicy::default()));
    assert_eq!(found.len(), 1, "{found:?}");
    let FoundShape::Horizontal { price } = found[0].shape else {
        panic!("a swing level is horizontal");
    };
    assert!((price - 100.0).abs() < 1e-4, "level {price}");
    assert_eq!(found[0].touches.len(), 3);
    assert!(found[0].broken.is_none());
    assert_eq!(found[0].first_ms, found[0].touches[0].t_ms);
}

/// A tolerance too tight for the spread splits the tops, and `min_touches` then drops them.
///
/// Breakage: ignoring `tolerance_pct` or `min_touches`.
#[test]
fn tolerance_and_min_touches_are_honoured() {
    let mut p = params(3, BrokenPolicy::default());
    if let DetectorParams::Swing(s) = &mut p {
        s.tolerance_pct = 0.05;
    }
    assert!(run(&three_tops(), &p).is_empty());
    // A NaN tolerance reads as zero, not as "everything matches".
    if let DetectorParams::Swing(s) = &mut p {
        s.tolerance_pct = f32::NAN;
    }
    assert!(run(&three_tops(), &p).is_empty());
}

/// A close above the resistance after its last touch breaks it: `Remove` drops it, `Keep{3}` keeps
/// it flagged for three bars and drops it on the fourth. A close back below within the three bars
/// was a false break and the level stands; a return on the fourth comes too late — the stay above
/// outlasted the policy, and the level stays dropped however long price then holds below.
///
/// Breakage: testing the high instead of the close, counting bars from the wrong end, applying
/// the policy the wrong way round, or letting a late return resurrect the level (the 21.11.2026
/// audit: supports price had stood under for hours drawn again after one close above).
#[test]
fn broken_policy_remove_vs_keep() {
    let mut bars = three_tops();
    let n = bars.len();
    bars.push(bar(n, 99.0, 103.0, 99.0, 102.0)); // closes above 100: the break
    let found = run(&bars, &params(3, BrokenPolicy::Remove));
    assert!(found.is_empty(), "Remove drops a broken level: {found:?}");

    let keep = params(3, BrokenPolicy::Keep { bars: 3 });
    let flagged = run(&bars, &keep);
    assert_eq!(flagged.len(), 1);
    let broken = flagged[0].broken.expect("flagged broken");
    assert_eq!(broken.bars_since, 0);
    assert_eq!(broken.at_ms, bars[n].t_open_ms);

    for k in 1..=3 {
        bars.push(bar(n + k, 102.0, 104.0, 101.0, 103.0));
    }
    let three_after = run(&bars, &keep);
    assert_eq!(three_after.len(), 1, "kept for exactly three more bars");
    assert_eq!(three_after[0].broken.map(|b| b.bars_since), Some(3));

    let mut four_after = bars.clone();
    four_after.push(bar(n + 4, 103.0, 104.0, 101.0, 103.0));
    assert!(
        run(&four_after, &keep).is_empty(),
        "dropped on the fourth bar"
    );

    // Back below on the third bar after the break: inside the policy, a false break.
    let mut in_time = bars[..n + 3].to_vec();
    in_time.push(bar(n + 3, 101.0, 101.0, 97.0, 98.0));
    let back = run(&in_time, &keep);
    assert_eq!(
        back.len(),
        1,
        "back below within three bars: the level stands"
    );
    assert!(back[0].broken.is_some_and(|b| b.longest_bars == 3));

    // Back below only on the fourth: the stay above already outlasted the policy.
    let mut late = bars;
    late.push(bar(n + 4, 101.0, 101.0, 97.0, 98.0));
    assert!(
        run(&late, &keep).is_empty(),
        "a late return does not resurrect it"
    );
    for k in 5..=8 {
        late.push(bar(n + k, 98.0, 99.0, 96.0, 97.0));
    }
    assert!(
        run(&late, &keep).is_empty(),
        "nor does holding below afterwards"
    );
}

/// Short and empty input, a zero lookback, and zero-width pivots never panic.
///
/// Breakage: slicing the lookback window past the input, or indexing an empty group.
#[test]
fn edge_inputs_are_safe() {
    let p = params(1, BrokenPolicy::default());
    assert!(run(&[], &p).is_empty());
    assert!(run(&from_hl(&[(1.0, 0.5)]), &p).is_empty());
    let mut zero = p;
    if let DetectorParams::Swing(s) = &mut zero {
        s.lookback_bars = 0;
    }
    assert!(run(&three_tops(), &zero).is_empty());
    let mut flat = p;
    if let DetectorParams::Swing(s) = &mut flat {
        s.pivot_left = 0;
        s.pivot_right = 0;
        s.min_touches = 0;
    }
    assert!(!run(&three_tops(), &flat).is_empty());
}

/// On the real `chart-ace` candles: every level lies inside the series' range, every touch is
/// within the tolerance of its level, and touches are in time order inside `[first_ms, last_ms]`.
///
/// Breakage: a level drifting outside its touches (a wrong mean), a touch joined to a level past
/// the tolerance (anchor chaining), or the lookback window mis-sliced.
#[test]
fn real_candles_keep_the_structural_invariants() {
    for kind in [1, 5] {
        let bars = ace(kind);
        let sp = SwingParams {
            lookback_bars: 2_000,
            ..SwingParams::default()
        };
        let found = Swing.detect(
            &bars,
            &DetectorParams::Swing(sp),
            &DetectCtx {
                tf_ms: i64::from(kind) * 60_000,
                now_ms: 0.0,
                price_tick: None,
            },
        );
        assert!(
            !found.is_empty(),
            "kind {kind}: 2000 real bars hold a level"
        );
        let (lo, hi) = range(&bars[bars.len() - 2_000..]);
        let frac = f64::from(sp.tolerance_pct) / 100.0;
        let widest = frac * MAX_ZONE_TOLERANCES;
        for f in &found {
            let FoundShape::Horizontal { price } = f.shape else {
                panic!("horizontal");
            };
            assert!(
                price >= lo && price <= hi,
                "level {price} outside [{lo}, {hi}]"
            );
            assert!(f.touches.len() >= usize::from(sp.min_touches));
            // The level's own tolerance: the row's, or a merged zone's reach, never wider than
            // the widest zone a merge may make.
            let own = f.tolerance_frac;
            assert!(
                own >= frac - 1e-12 && own <= widest + 1e-12,
                "own tolerance {own}"
            );
            for t in &f.touches {
                assert!(
                    within(t.price, price, own + 1e-12),
                    "touch {} vs level {price}",
                    t.price
                );
                assert!(t.t_ms >= f.first_ms && t.t_ms <= f.last_ms);
            }
            assert!(f.touches.windows(2).all(|w| w[0].t_ms < w[1].t_ms));
        }
    }
}

/// A level that broke, came back and broke again reports the SECOND break: `Keep{3}` counts its
/// bars from there, so the level is still kept two bars after the new break even though the first
/// one was six bars ago.
///
/// Breakage: reporting the first-ever break, which would count six bars and drop the level.
#[test]
fn a_second_break_restarts_the_keep_countdown() {
    let mut bars = three_tops();
    let n = bars.len();
    bars.push(bar(n, 99.0, 103.0, 99.0, 102.0)); // first break
    bars.push(bar(n + 1, 101.0, 101.0, 97.0, 98.0)); // back under 100
    bars.push(bar(n + 2, 98.0, 99.0, 96.0, 97.5));
    bars.push(bar(n + 3, 97.5, 99.0, 96.5, 98.0));
    bars.push(bar(n + 4, 99.0, 103.5, 99.0, 102.5)); // second break
    bars.push(bar(n + 5, 102.5, 104.0, 101.5, 103.0));
    bars.push(bar(n + 6, 103.0, 104.5, 102.0, 103.5));
    let found = run(&bars, &params(3, BrokenPolicy::Keep { bars: 3 }));
    assert_eq!(found.len(), 1, "{found:?}");
    let broken = found[0].broken.expect("flagged broken");
    assert_eq!(broken.at_ms, bars[n + 4].t_open_ms);
    assert_eq!(broken.bars_since, 2);
}

/// A pivot of `kind` at bar `idx` and `price`, as `find_pivots` would report it.
fn pivot(idx: usize, price: f64, kind: PivotKind) -> Pivot {
    Pivot {
        idx,
        t_ms: idx as f64 * M5_MS as f64,
        price,
        kind,
    }
}

/// Bars closing at `closes`, each with a range of ±0.1.
fn closing(closes: &[f32]) -> Vec<ChartCandle> {
    closes
        .iter()
        .enumerate()
        .map(|(i, &c)| bar(i, c, c + 0.1, c - 0.1, c))
        .collect()
}

/// A resistance touched at bars 1 and 8: price closing above it in between for longer than the
/// policy keeps a broken level makes the first touch history of a level that broke, and two
/// touches become one — no level. A short visit above (two bars) is a false break and leaves both.
///
/// The oracle: tolerance 0.5 % of 100 puts the break buffer at 100.25, and closes at 102 clear it.
///
/// Breakage: reading breaks only after the last touch (the 21.11.2026 audit found 653 kept levels
/// price had crossed back and forth between their touches), or cutting the history at a false
/// break.
#[test]
fn a_pass_through_between_touches_cuts_the_level_s_history() {
    let p = SwingParams {
        min_touches: 2,
        broken: BrokenPolicy::Keep { bars: 3 },
        ..SwingParams::default()
    };
    let pivots = [
        pivot(1, 100.0, PivotKind::High),
        pivot(8, 100.0, PivotKind::High),
    ];
    let mut closes = [98.0f32; 10];
    let held = levels_from(&closing(&closes), &pivots, &p, 0.005);
    assert_eq!(held.len(), 1, "no pass: one level of two touches");
    assert_eq!(held[0].touches.len(), 2);

    for c in &mut closes[2..=3] {
        *c = 102.0;
    }
    let short = levels_from(&closing(&closes), &pivots, &p, 0.005);
    assert_eq!(short.len(), 1, "two bars above is a false break: {short:?}");
    assert_eq!(short[0].touches.len(), 2);

    for c in &mut closes[2..=6] {
        *c = 102.0;
    }
    let passed = levels_from(&closing(&closes), &pivots, &p, 0.005);
    assert!(
        passed.is_empty(),
        "five bars above: one touch left: {passed:?}"
    );
}

/// Two greedy cuts of one zone — 100 / 100.45 and 100.55 / 100.7 under a 0.5 % tolerance, means
/// 0.4 apart — merge into one group; cuts whose means are farther apart than the tolerance, or a
/// merge wider than two tolerances, stay apart.
///
/// Breakage: no merge (one zone drawn as two levels, 425 split pairs in the 21.11.2026 audit), or
/// a merge that chains neighbouring zones into one wide band.
#[test]
fn neighbouring_cuts_of_one_zone_merge() {
    let prices = |ps: &[f64]| -> Vec<Pivot> {
        ps.iter()
            .enumerate()
            .map(|(i, &p)| pivot(i, p, PivotKind::High))
            .collect()
    };
    let groups = |ps: &[Pivot]| {
        let sorted: Vec<&Pivot> = ps.iter().collect();
        price_groups(&sorted, 0.005)
    };
    let one_zone = prices(&[100.0, 100.45, 100.55, 100.7]);
    assert_eq!(groups(&one_zone), vec![0..4]);

    let two_zones = prices(&[100.0, 100.4, 100.6, 101.0]);
    assert_eq!(groups(&two_zones), vec![0..2, 2..4], "means 0.6 apart");

    // Means 100.3375 and 100.635 are close, but together the cuts span 1.01 %.
    let too_wide = prices(&[
        100.0, 100.45, 100.45, 100.45, 100.51, 100.51, 100.51, 101.01,
    ]);
    assert_eq!(
        groups(&too_wide),
        vec![0..4, 4..8],
        "wider than two tolerances"
    );
}

/// Every number of every figure of `found`, folded bit for bit (FNV-1a over the `f64` bits), with
/// how many there are.
fn digest(found: &[Found]) -> (usize, u64) {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mut eat = |v: f64| {
        for b in v.to_bits().to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for f in found {
        match f.shape {
            FoundShape::Horizontal { price } => eat(price),
            FoundShape::Squeeze {
                level,
                level_t0_ms,
                level_t1_ms,
                t0_ms,
                p0,
                t1_ms,
                p1,
                pressed,
            } => {
                for v in [level, level_t0_ms, level_t1_ms, t0_ms, p0, t1_ms, p1] {
                    eat(v);
                }
                eat(f64::from(u8::from(pressed)));
            }
            _ => panic!("a level or a squeeze"),
        }
        for t in &f.touches {
            eat(t.t_ms);
            eat(t.price);
        }
        let broken = f.broken.map_or([-1.0; 3], |b| {
            [b.at_ms, f64::from(b.bars_since), f64::from(b.longest_bars)]
        });
        for v in broken {
            eat(v);
        }
        for v in [
            f64::from(f.strength),
            f.first_ms,
            f.last_ms,
            f.touch_volume,
            f.tolerance_frac,
        ] {
            eat(v);
        }
        eat(match f.origin {
            Some(Side::Above) => 1.0,
            Some(Side::Below) => 2.0,
            None => 0.0,
        });
    }
    (found.len(), h)
}

/// One run of [`the_shipped_search_finds_exactly_what_it_did`]: the timeframe in minutes, whether
/// the bars came from the core's ring (no open, no close), hours back from the record's end, and
/// the digest of the levels in %, the levels in ATR of one touch and more, and the squeezes.
type Golden = (i64, bool, i64, [(usize, u64); 3]);

/// Without lone spikes the search finds, to the last bit, what it found before they existed: the
/// levels in %, a level row in ATR that keeps single touches, and a squeeze over the same
/// levels, on four timeframes, four moments and both sources of the committed `chart-ace` candles.
///
/// The expected values were printed by the build BEFORE `SwingParams` learned about lone spikes,
/// not by the code under test.
///
/// Breakage: any change to a row that never asked for spikes — a grouping, a price, a touch, a
/// break, a rank.
#[test]
fn the_shipped_search_finds_exactly_what_it_did() {
    #[rustfmt::skip]
    const GOLDEN: &[Golden] = &[
        (5, false, 0, [(7, 2469385837467605434), (12, 7841771345420669877), (3, 12428580369008758955)]),
        (5, false, 21, [(7, 11406262792638114340), (13, 16611690296886523689), (0, 14695981039346656037)]),
        (5, false, 47, [(6, 6752968494911452531), (4, 13885531910964735063), (0, 14695981039346656037)]),
        (5, false, 101, [(4, 14416005163985591600), (10, 4023153879213341088), (5, 10380601915744242387)]),
        (5, true, 0, [(9, 5383821356895963558), (12, 6301797439707765797), (3, 14184744617596968416)]),
        (5, true, 21, [(9, 15966775288551477322), (13, 7631756259634824565), (0, 14695981039346656037)]),
        (5, true, 47, [(7, 16164800182878053454), (5, 13832858815921958005), (0, 14695981039346656037)]),
        (5, true, 101, [(4, 11712875307607898790), (10, 3623645548102864372), (5, 11657444419559949911)]),
        (15, false, 0, [(9, 9200941239435865474), (16, 9735974230133933073), (3, 1608813756497467494)]),
        (15, false, 21, [(9, 8638008671225072544), (9, 17696109793880824552), (2, 18293997300210645905)]),
        (15, false, 47, [(10, 10452857820951984918), (6, 2224203868248799042), (0, 14695981039346656037)]),
        (15, false, 101, [(8, 16815138886176272645), (11, 9824530570679872746), (3, 3556343342100987773)]),
        (15, true, 0, [(10, 12134054609388921403), (16, 170853983758442193), (5, 11502690672999172165)]),
        (15, true, 21, [(11, 17250865697094314938), (9, 5815138565248026362), (2, 12901742537002671202)]),
        (15, true, 47, [(12, 5335873712873937535), (6, 1832414198909561399), (0, 14695981039346656037)]),
        (15, true, 101, [(9, 10476603419979125431), (11, 5268271108706410014), (4, 15497006577802268476)]),
        (60, false, 0, [(1, 9221467239109760683), (8, 16357307479268822656), (1, 4354610763279912698)]),
        (60, false, 21, [(1, 8820403373937693798), (5, 234313098682639975), (1, 4354610763279912698)]),
        (60, false, 47, [(1, 17412901140567368846), (3, 2208346507191929537), (0, 14695981039346656037)]),
        (60, false, 101, [(2, 3076849519873039857), (8, 9663030576436850278), (5, 12891073841432698154)]),
        (60, true, 0, [(1, 14723216347405635026), (8, 3961591067374466148), (1, 4354610763279912698)]),
        (60, true, 21, [(1, 6985401269282167591), (6, 16916740617993611200), (1, 4354610763279912698)]),
        (60, true, 47, [(1, 9599737093339854411), (3, 16166689120982335567), (0, 14695981039346656037)]),
        (60, true, 101, [(2, 15998097659323896624), (10, 3068542537548150649), (6, 1713387381794151743)]),
        (240, false, 0, [(0, 14695981039346656037), (3, 4859623973540892825), (0, 14695981039346656037)]),
        (240, false, 21, [(0, 14695981039346656037), (3, 6012365891990913481), (0, 14695981039346656037)]),
        (240, false, 47, [(0, 14695981039346656037), (3, 10106713162564551233), (1, 15140406526372644579)]),
        (240, false, 101, [(0, 14695981039346656037), (4, 6349692602012213297), (0, 14695981039346656037)]),
        (240, true, 0, [(0, 14695981039346656037), (3, 14048584738098127927), (0, 14695981039346656037)]),
        (240, true, 21, [(0, 14695981039346656037), (3, 5888211489063825983), (0, 14695981039346656037)]),
        (240, true, 47, [(0, 14695981039346656037), (6, 6471280398346412836), (2, 2612243581457305101)]),
        (240, true, 101, [(0, 14695981039346656037), (4, 12749005413138130857), (0, 14695981039346656037)]),
    ];
    let real = ace(5);
    let mut ring = Vec::new();
    with_ring_rows(&[], &real, &mut ring);
    let end = real.last().expect("bars").t_open_ms + M5_MS as f64;
    let rows = [
        DetectorParams::Swing(SwingParams {
            lookback_bars: 1_000,
            ..SwingParams::default()
        }),
        DetectorParams::Swing(SwingParams {
            tolerance_unit: ToleranceUnit::Atr,
            min_touches: 1,
            ..SwingParams::default()
        }),
        DetectorParams::Squeeze(SqueezeParams {
            level: SwingParams {
                min_touches: 1,
                ..SwingParams::default()
            },
            min_trend_touches: 2,
            ..SqueezeParams::default()
        }),
    ];
    let mut got: Vec<Golden> = Vec::new();
    let mut bars = Vec::new();
    for tf_min in [5, 15, 60, 240] {
        for (from_ring, base) in [(false, &real), (true, &ring)] {
            for back_h in [0, 21, 47, 101] {
                let now_ms = end - (back_h * 3_600_000) as f64;
                let tf_ms = tf_min * 60_000;
                resample_5m(base, tf_ms, &mut bars);
                bars.retain(|b| b.t_open_ms + tf_ms as f64 <= now_ms);
                let ctx = DetectCtx {
                    tf_ms,
                    now_ms,
                    price_tick: None,
                };
                let found = [0, 1, 2].map(|i| digest(&super::super::detect(&rows[i], &bars, &ctx)));
                got.push((tf_min, from_ring, back_h, found));
            }
        }
    }
    assert_eq!(got, GOLDEN);
}

/// Bars walking through `turns` — `(bar, price)`, linear between them — each a tenth either side of
/// the path and closing on it, so a turn is a pivot of its own bar at the path's price ± 0.1.
fn walk(turns: &[(usize, f32)]) -> Vec<ChartCandle> {
    let mut closes = Vec::new();
    for w in turns.windows(2) {
        let ((a, pa), (b, pb)) = (w[0], w[1]);
        closes.extend((a..b).map(|i| pa + (pb - pa) * (i - a) as f32 / (b - a) as f32));
    }
    closes.extend(turns.last().map(|t| t.1));
    closing(&closes)
}

/// Prices of the found levels, rounded to a tenth, ascending.
fn level_prices(found: &[Found]) -> Vec<f64> {
    let mut out: Vec<f64> = found
        .iter()
        .filter_map(|f| f.shape.price_at(0.0))
        .map(|p| (p * 10.0).round() / 10.0)
        .collect();
    out.sort_by(f64::total_cmp);
    out
}

/// `params(min_touches, Remove)` with sharp spikes switched on or off.
fn spike_params(min_touches: u8, keep_spikes: bool) -> DetectorParams {
    let mut p = params(min_touches, BrokenPolicy::Remove);
    if let DetectorParams::Swing(s) = &mut p {
        s.keep_spikes = keep_spikes;
    }
    p
}

/// Two lone peaks ten dollars tall and one a dollar tall: the tall ones are spikes, the small one —
/// a tenth of the second sharpest turn — is a step and stays out, and with the option off none of
/// the three is a level of two touches.
///
/// The oracle is the walk itself: 110.1 and 114.1 turn by about 10 % within five bars on both
/// sides, 101.1 by 1 %, and price never closes above any of them afterwards.
///
/// Breakage: keeping every single touch (the row then draws what a minimum of one draws), reading
/// one side of the turn only, or the option acting while it is off.
#[test]
fn a_lone_touch_is_kept_only_when_it_is_a_sharp_spike() {
    let bars = walk(&[
        (0, 100.0),
        (5, 114.0),
        (10, 100.0),
        (15, 110.0),
        (20, 100.0),
        (25, 101.0),
        (30, 100.0),
        (40, 99.0),
    ]);
    assert!(run(&bars, &spike_params(2, false)).is_empty());
    let highs = |found: Vec<Found>| {
        let kept: Vec<Found> = found
            .into_iter()
            .filter(|f| f.origin == Some(Side::Below))
            .collect();
        level_prices(&kept)
    };
    let every_touch = highs(run(&bars, &spike_params(1, false)));
    assert_eq!(every_touch, [101.1, 110.1, 114.1]);
    let sharp = run(&bars, &spike_params(2, true));
    assert_eq!(highs(sharp.clone()), [110.1, 114.1]);
    // One touch: ranked below any level of two, drawn and captioned as a level of one.
    let lone = sharp.iter().find(|f| f.touches.len() == 1).expect("lone");
    assert_eq!(lone.strength, 1.0);
}

/// A run up that never comes back is no spike however tall it is: its top turns on one side only.
/// And a spike is a level only once the bars on its RIGHT that the pivot rule asks for have closed.
///
/// Breakage: sharpness read from the larger of the two sides, or a spike reported from bars still
/// to come (it would vanish as they close).
#[test]
fn a_spike_needs_both_its_sides() {
    // 114 is a spike; the run from 100 to 112 stalls there and drifts away half a dollar.
    let mut turns = vec![
        (0, 100.0),
        (5, 114.0),
        (10, 100.0),
        (15, 113.0),
        (20, 100.0),
        (30, 112.0),
        (36, 111.5),
    ];
    let bars = walk(&turns);
    let tops = |bars: &[ChartCandle]| level_prices(&run(bars, &spike_params(2, true)));
    assert!(tops(&bars).contains(&114.1), "{:?}", tops(&bars));
    assert!(!tops(&bars).contains(&112.1), "{:?}", tops(&bars));

    turns.truncate(3);
    let bars = walk(&turns);
    let peak = 5;
    assert!(!tops(&bars[..=peak]).contains(&114.1), "no bar after it");
    assert!(tops(&bars[..=peak + 1]).contains(&114.1), "pivot_right = 1");
}

/// One outlier bar, wide both ways, is a pivot high AND a pivot low — still one turn, so it does not
/// become both the sharpest and the second sharpest and erase the ordinary spikes beside it.
///
/// The oracle: the bar reaches 160 and 60 from 100 (37 % and 67 %), half of the smaller is 19 %,
/// more than the 9 % and 12 % turns of the two peaks.
///
/// Breakage: the reference taken over pivots instead of bars.
#[test]
fn one_outlier_bar_does_not_erase_the_other_spikes() {
    let mut bars = walk(&[
        (0, 100.0),
        (5, 114.0),
        (10, 100.0),
        (15, 110.0),
        (20, 100.0),
        (30, 100.0),
    ]);
    bars[25].high = 160.0;
    bars[25].low = 60.0;
    let found = level_prices(&run(&bars, &spike_params(2, true)));
    for peak in [110.1, 114.1, 160.0] {
        assert!(found.contains(&peak), "{peak} in {found:?}");
    }
}

/// Every other rule holds for a lone spike: a close beyond it drops it under `Remove`, a wick
/// beyond it does not. And a spike price came back to is not lost on its second touch when the row
/// asks for three.
///
/// Breakage: the sharp levels taken past the broken policy, a wick read as a break, or the option
/// limited to exactly one touch.
#[test]
fn a_lone_spike_lives_by_the_level_s_rules() {
    let turns = [(0, 100.0), (5, 114.0), (10, 100.0), (14, 100.0)];
    let kept = |bars: &[ChartCandle], min| {
        level_prices(&run(bars, &spike_params(min, true))).contains(&114.1)
    };
    let mut bars = walk(&turns);
    let n = bars.len();
    bars.push(bar(n, 100.0, 118.0, 99.9, 101.0));
    assert!(kept(&bars, 2), "a wick through it");
    bars.push(bar(n + 1, 101.0, 118.0, 100.9, 117.0));
    assert!(!kept(&bars, 2), "a close through it");

    let twice = walk(&[
        (0, 100.0),
        (5, 114.0),
        (10, 100.0),
        (15, 114.0),
        (20, 100.0),
    ]);
    assert!(kept(&twice, 3), "two touches of the three asked for");
}

/// On the real `chart-ace` candles, from the exchange and from the core's ring alike: switching
/// spikes on only ADDS levels — every level of enough touches stays, bit for bit — the ones it adds
/// are short of the minimum, are levels a minimum of one finds too, and are fewer than those.
///
/// Breakage: a level of enough touches lost or moved, or a filter that lets every touch through.
#[test]
fn spikes_only_add_to_the_levels_on_real_candles() {
    let real = ace(5);
    let mut ring = Vec::new();
    with_ring_rows(&[], &real, &mut ring);
    let find = |bars: &[ChartCandle], min_touches, keep_spikes| {
        run(
            bars,
            &DetectorParams::Swing(SwingParams {
                lookback_bars: 1_000,
                tolerance_unit: ToleranceUnit::Atr,
                min_touches,
                keep_spikes,
                ..SwingParams::default()
            }),
        )
    };
    let mut bars = Vec::new();
    for base in [&real, &ring] {
        resample_5m(base, 15 * 60_000, &mut bars);
        // Compared as text: a ring touch's volume and all else included, bit for bit.
        let text =
            |found: Vec<Found>| -> Vec<String> { found.iter().map(|f| format!("{f:?}")).collect() };
        let plain = text(find(&bars, 2, false));
        let every = text(find(&bars, 1, false));
        let spiked = find(&bars, 2, true);
        let lone = spiked.iter().filter(|f| f.touches.len() < 2).count();
        let spiked = text(spiked);
        assert!(plain.iter().all(|l| spiked.contains(l)));
        assert!(spiked.iter().all(|l| every.contains(l)));
        assert_eq!(spiked.len(), plain.len() + lone);
        assert!(lone > 0 && spiked.len() < every.len(), "{lone} lone");
    }
}
