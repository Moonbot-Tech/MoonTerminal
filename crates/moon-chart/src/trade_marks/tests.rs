//! Unit tests for closed-trade-history geometry.

use super::*;

/// The pre-optimization connector loop, retained independently to catch culling or style drift.
fn old_trade_connectors(
    marks: &[TradeMark],
    window: Option<(f64, f64)>,
    ctx: &TradeGeometryCtx,
) -> Vec<SegInstance> {
    let mut segs = Vec::with_capacity(marks.len());
    let thickness = clamp_connector_thickness(ctx.connector_thickness) * ctx.scale;
    let min_px = (CONNECTOR_MIN_PX * ctx.scale.max(0.1)) as f64;
    for mark in marks {
        if !mark.whole() {
            continue;
        }
        if let Some((lo, hi)) = window {
            let (a, b) = (mark.buy_ms as f64, mark.close_ms as f64);
            if a.max(b) < lo || a.min(b) > hi {
                continue;
            }
        }
        let dx = (mark.close_ms - mark.buy_ms) as f64 * ctx.px_per_ms as f64;
        let dy = (mark.sell_price - mark.buy_price) * ctx.px_per_price as f64;
        let len_px = dx.hypot(dy);
        if len_px.is_finite() && len_px < min_px {
            continue;
        }
        let rgb = if mark.is_short {
            ctx.short_rgb
        } else {
            ctx.long_rgb
        };
        segs.push(SegInstance {
            t0_rel: (mark.buy_ms as f64 - ctx.epoch_ms) as f32,
            p0: mark.buy_price as f32,
            t1_rel: (mark.close_ms as f64 - ctx.epoch_ms) as f32,
            p1: mark.sell_price as f32,
            thickness,
            pattern: SEG_PATTERN_DASH,
            extend: SEG_EXTEND_NONE,
            clamp: SEG_CLAMP_NONE,
            color: rgba(rgb, CONNECTOR_ALPHA),
        });
    }
    segs
}

/// Compare every GPU field without adding equality behavior to the production instance type.
fn connector_fields(seg: &SegInstance) -> [f32; 12] {
    [
        seg.t0_rel,
        seg.p0,
        seg.t1_rel,
        seg.p1,
        seg.thickness,
        seg.pattern,
        seg.extend,
        seg.clamp,
        seg.color[0],
        seg.color[1],
        seg.color[2],
        seg.color[3],
    ]
}

/// Moving culling before per-trade work must preserve segments and full-list hover identities.
#[test]
fn trade_marks_hit_test_unchanged() {
    // Outside trades precede visible trades, so filtering and re-enumerating breaks hover keys.
    let marks: Vec<_> = [
        (0, 20_000, 100.0, 102.0, true, true),
        (400_000, 420_000, 110.0, 112.0, true, true),
        (150_000, 180_000, 120.0, 122.0, true, true),
        (50_000, 350_000, 130.0, 132.0, true, true),
        (300_000, 100_000, 140.0, 142.0, true, true),
        (220_000, 250_000, 150.0, 152.0, true, false),
        (270_000, 270_001, 160.0, 160.0, true, true),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (buy_ms, close_ms, buy_price, sell_price, show_entry, show_exit))| TradeMark {
            buy_ms,
            close_ms,
            buy_price,
            sell_price,
            qty: 1.0,
            is_short: index % 2 == 0,
            show_entry,
            show_exit,
            fills: FillSpan::NONE,
            faded: false,
        },
    )
    .collect();
    let sorted = sort_actions(&explode_actions(&marks, &[]));
    let ctx = TradeGeometryCtx {
        epoch_ms: 100_000.0,
        long_rgb: [20, 200, 80],
        short_rgb: [200, 40, 60],
        scale: 1.25,
        px_per_ms: 0.001,
        px_per_price: 5.0,
        arrow_scale: 1.5,
        connector_thickness: 2.0,
        hovered: Some(HotAction {
            mark: 2,
            buy: true,
            fill: NO_FILL,
        }),
    };
    let x_of = |t: f64| ((t - ctx.epoch_ms) * f64::from(ctx.px_per_ms)) as f32;
    let y_of = |p: f64| (1000.0 - p * f64::from(ctx.px_per_price)) as f32;
    for window in [Some((100_000.0, 300_000.0)), None, Some((0.0, 0.0))] {
        let mut markers = Vec::new();
        let mut segs = Vec::new();
        let clusters = build_trade_geometry_sorted(
            &marks,
            &[],
            &sorted,
            window,
            &ctx,
            &mut markers,
            &mut segs,
        );
        let old_segs = old_trade_connectors(&marks, window, &ctx);
        assert_eq!(
            segs.iter().map(connector_fields).collect::<Vec<_>>(),
            old_segs.iter().map(connector_fields).collect::<Vec<_>>()
        );
        // The old build clustered the complete action list, independently of connector culling.
        let old_clusters = cluster_sorted(
            &sorted,
            window,
            ctx.px_per_ms,
            ctx.px_per_price,
            ctx.scale,
            ctx.arrow_scale,
        );
        assert_eq!(clusters, old_clusters);
        let order = order_by_time(&clusters);
        let old_arrows: Vec<_> = old_clusters
            .iter()
            .map(|cluster| TradeMarkAt {
                x: x_of(cluster.t_ms),
                apex_y: y_of(cluster.price),
                buy: cluster.buy,
                count: cluster.members.len() as u32,
            })
            .collect();
        for arrow in &old_arrows {
            for offset in [-20.0, 0.0, 20.0] {
                let cursor = (
                    arrow.x + offset,
                    arrow.apex_y + if arrow.buy { 2.0 } else { -2.0 },
                );
                assert_eq!(
                    hit_trade_marks_windowed(
                        &clusters,
                        &order,
                        x_of,
                        y_of,
                        cursor,
                        ctx.scale,
                        ctx.arrow_scale
                    ),
                    hit_trade_marks(
                        old_arrows.iter().copied(),
                        cursor,
                        ctx.scale,
                        ctx.arrow_scale
                    )
                );
            }
        }
        if window == Some((100_000.0, 300_000.0)) {
            let hit = hit_trade_marks_windowed(
                &clusters,
                &order,
                x_of,
                y_of,
                (x_of(150_000.0), y_of(120.0) - 2.0),
                ctx.scale,
                ctx.arrow_scale,
            )
            .expect("visible entry hits");
            assert_eq!(clusters[hit.nearest].members, vec![(2, NO_FILL)]);
            assert!(!clusters[hit.nearest].buy, "a short entry sells");
        }
    }
}

/// Measures the production culled rebuild with 50k closed trades, retaining sorted actions.
#[test]
#[ignore = "synthetic performance baseline"]
fn bench_closed_geometry_50k_marks() {
    let marks: Vec<_> = (0..50_000)
        .map(|index| TradeMark {
            buy_ms: 1_000_000 + index * 60_000,
            close_ms: 1_030_000 + index * 60_000,
            buy_price: 100.0 + (index % 10) as f64,
            sell_price: 101.0 + (index % 10) as f64,
            qty: 1.0,
            is_short: index % 2 == 0,
            show_entry: true,
            show_exit: true,
            fills: FillSpan::NONE,
            faded: false,
        })
        .collect();
    let sorted = sort_actions(&explode_actions(&marks, &[]));
    let window = Some((
        1_000_000.0 + 49_000.0 * 60_000.0,
        1_000_000.0 + 49_100.0 * 60_000.0,
    ));
    let ctx = TradeGeometryCtx {
        epoch_ms: 1_000_000.0,
        long_rgb: [20, 200, 80],
        short_rgb: [200, 40, 60],
        scale: 1.0,
        px_per_ms: 0.001,
        px_per_price: 5.0,
        arrow_scale: 1.0,
        connector_thickness: CONNECTOR_THICKNESS,
        hovered: None,
    };
    let mut markers = Vec::new();
    let mut segs = Vec::new();
    let mut total = std::time::Duration::ZERO;
    for repetition in 0..20 {
        markers.clear();
        segs.clear();
        let started = std::time::Instant::now();
        let clusters = build_trade_geometry_sorted(
            std::hint::black_box(&marks),
            &[],
            &sorted,
            window,
            &ctx,
            &mut markers,
            &mut segs,
        );
        std::hint::black_box((&clusters, &markers, &segs));
        let elapsed = started.elapsed();
        total += elapsed;
        assert!(!clusters.is_empty() && !segs.is_empty());
        println!(
            "[bench] bench_closed_geometry_50k_marks repetition={repetition} rebuild_us={:.3} markers={} connectors={}",
            elapsed.as_secs_f64() * 1e6,
            markers.len(),
            segs.len()
        );
    }
    println!(
        "[bench] bench_closed_geometry_50k_marks marks=50000 rebuilds=20 visible_minutes=100 mean_us={:.3}",
        total.as_secs_f64() * 1e6 / 20.0
    );
}

/// `trade_marks.rs:fold_cluster` — replacing the shared `cluster_weight` clamp with the raw
/// quantity in the `total` accumulator lets a cluster holding a positive and a negative quantity
/// divide the (still clamped) numerators by an unclamped denominator, placing the aggregate
/// marker outside the range of its own members — a price at which nothing traded.
#[test]
fn fold_cluster_aggregate_stays_inside_member_range_with_mixed_sign_qty() {
    let higher = TradeAction {
        t_ms: 1_000,
        price: 10.0,
        qty: 2.0,
        buy: true,
        is_short: false,
        mark: 0,
        fill: NO_FILL,
        faded: false,
    };
    let lower = TradeAction {
        t_ms: 500,
        price: 5.0,
        qty: -1.0,
        buy: true,
        is_short: false,
        mark: 1,
        fill: NO_FILL,
        faded: false,
    };
    let group = [higher, lower];
    let cluster = fold_cluster(&group, (true, false));

    let (t_lo, t_hi) = (lower.t_ms as f64, higher.t_ms as f64);
    let (p_lo, p_hi) = (lower.price, higher.price);
    assert!(
        cluster.t_ms >= t_lo && cluster.t_ms <= t_hi,
        "aggregate t_ms {} escaped member range [{t_lo}, {t_hi}]",
        cluster.t_ms
    );
    assert!(
        cluster.price >= p_lo && cluster.price <= p_hi,
        "aggregate price {} escaped member range [{p_lo}, {p_hi}]",
        cluster.price
    );
}

/// `trade_marks.rs:hit_trade_marks` must apply the same arrow-size multiplier as
/// `build_trade_geometry`; omitting it leaves the enlarged arrow's lower body unclickable.
#[test]
fn trade_hit_area_grows_with_the_drawn_arrow_scale() {
    let mark = TradeMark {
        buy_ms: 1_000,
        close_ms: 2_000,
        buy_price: 100.0,
        sell_price: 101.0,
        qty: 1.0,
        is_short: false,
        show_entry: true,
        show_exit: true,
        fills: FillSpan::NONE,
        faded: false,
    };
    let base_ctx = TradeGeometryCtx {
        epoch_ms: 0.0,
        long_rgb: [1, 2, 3],
        short_rgb: [4, 5, 6],
        scale: 1.0,
        px_per_ms: 1.0,
        px_per_price: 1.0,
        arrow_scale: 1.0,
        connector_thickness: CONNECTOR_THICKNESS,
        hovered: None,
    };
    let mut base_markers = Vec::new();
    let mut base_segs = Vec::new();
    build_trade_geometry(&[mark], &[], &base_ctx, &mut base_markers, &mut base_segs);

    let enlarged_ctx = TradeGeometryCtx {
        arrow_scale: 2.0,
        ..base_ctx
    };
    let mut enlarged_markers = Vec::new();
    let mut enlarged_segs = Vec::new();
    build_trade_geometry(
        &[mark],
        &[],
        &enlarged_ctx,
        &mut enlarged_markers,
        &mut enlarged_segs,
    );
    let base_arrow = base_markers
        .iter()
        .find(|marker| marker.shape == MARKER_SHAPE_ARROW_UP)
        .expect("a long entry must draw an up arrow");
    let enlarged_arrow = enlarged_markers
        .iter()
        .find(|marker| marker.shape == MARKER_SHAPE_ARROW_UP)
        .expect("a long entry must draw an up arrow");
    assert_eq!(enlarged_arrow.size, base_arrow.size * 2.0);
    assert_eq!(enlarged_arrow.thickness, base_arrow.thickness * 2.0);

    let drawn_arrow = TradeMarkAt {
        x: 0.0,
        apex_y: 0.0,
        buy: true,
        count: 1,
    };
    let cursor_in_only_the_enlarged_body = (0.0, 20.0);
    assert_eq!(
        hit_trade_marks([drawn_arrow], cursor_in_only_the_enlarged_body, 1.0, 1.0,),
        None,
        "the cursor must be beyond the default-size arrow body"
    );
    assert_eq!(
        hit_trade_marks([drawn_arrow], cursor_in_only_the_enlarged_body, 1.0, 2.0,)
            .expect("the drawn two-times arrow must reach the same cursor")
            .stack,
        vec![0]
    );
}

/// The shipped graphics settings must survive their own normalizer.
///
/// `normalize_chart_graphics` exists because this value is COMPARED — a chart re-bakes its base
/// texture when its settings differ from the ones it drew with — so a value that the normalizer
/// still moves differs from itself on every notification, which is a re-bake per frame rather than
/// a wrong pixel. The defaults are handed straight to a chart by
/// `WindowLayout::reset_chart_graphics_default`, without passing the normalizer on the way, and
/// this is what keeps that shortcut honest: a `def_*` that ever drifts outside its own clamp fails
/// here rather than in the frame loop.
#[test]
fn the_shipped_graphics_survive_their_own_normalizer() {
    let shipped = ChartGraphicsCfg::default();
    assert_eq!(
        normalize_chart_graphics(shipped),
        shipped,
        "a shipped graphics default sits outside the range its own normalizer accepts"
    );
}

/// `trade_marks.rs:normalize_chart_graphics` — the two stored band fields come out as ONE switch:
/// a profile on bars, or on hills with the split off, or on the split over an OFF candle half, is
/// hills with the split on; a profile with the band off stays off. Reading either field without
/// the other would carry a half-state into the renderer and the popup.
#[test]
fn normalize_folds_the_band_fields_onto_the_one_switch() {
    use moon_core::market::candles::{
        VOLUME_STYLE_HILLS, VOLUME_STYLE_LEGACY_BARS, VOLUME_STYLE_OFF,
    };
    let mut cfg = ChartGraphicsCfg {
        candle_volume_style: VOLUME_STYLE_LEGACY_BARS,
        candle_volume_sides: false,
        ..ChartGraphicsCfg::default()
    };
    let out = normalize_chart_graphics(cfg);
    assert_eq!(out.candle_volume_style, VOLUME_STYLE_HILLS);
    assert!(out.candle_volume_sides);

    cfg.candle_volume_style = VOLUME_STYLE_OFF;
    cfg.candle_volume_sides = true;
    let out = normalize_chart_graphics(cfg);
    assert_eq!(out.candle_volume_style, VOLUME_STYLE_HILLS);
    assert!(out.candle_volume_sides);

    cfg.candle_volume_style = VOLUME_STYLE_OFF;
    cfg.candle_volume_sides = false;
    let out = normalize_chart_graphics(cfg);
    assert_eq!(out.candle_volume_style, VOLUME_STYLE_OFF);
    assert!(!out.candle_volume_sides);

    // The shipped default is the switch ON, and it is already normal.
    let def = ChartGraphicsCfg::default();
    assert_eq!(normalize_chart_graphics(def), def);
    assert!(def.candle_volume_sides);
}

/// Seeded xorshift so every fixture is reproducible.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

/// Random round trips plus a dense chain of entries every 3 px, spanning many window widths.
fn culling_fixture(rng: &mut Rng, ppm: f64) -> Vec<TradeMark> {
    let mut marks = Vec::new();
    for _ in 0..1_500 {
        let buy_ms = 1_000_000 + rng.below(4_000_000) as i64;
        let close_ms = buy_ms + rng.below(200_000) as i64;
        marks.push(TradeMark {
            buy_ms,
            close_ms,
            buy_price: 100.0 + rng.below(40) as f64 * 0.25,
            sell_price: 100.0 + rng.below(40) as f64 * 0.25,
            qty: 1.0 + rng.below(5) as f64,
            is_short: rng.below(2) == 0,
            show_entry: true,
            show_exit: rng.below(8) != 0,
            fills: FillSpan::NONE,
            faded: false,
        });
    }
    // 3 px apart at one price: every member is within reach of its neighbour, so where a group
    // starts depends only on where the sweep started the chain.
    let step = (3.0 / ppm) as i64;
    for i in 0..2_000 {
        marks.push(TradeMark {
            buy_ms: 2_000_000 + i * step,
            close_ms: 9_000_000,
            buy_price: 120.0,
            sell_price: 120.0,
            qty: 1.0,
            is_short: false,
            show_entry: true,
            show_exit: false,
            fills: FillSpan::NONE,
            faded: false,
        });
    }
    marks
}

/// Times of the actions a cluster was built from.
fn member_times<'a>(c: &'a TradeCluster, marks: &'a [TradeMark]) -> impl Iterator<Item = i64> + 'a {
    c.members.iter().map(move |&(m, _)| {
        let mark = &marks[m];
        // An entry buys for a long; an exit buys for a short.
        if c.buy != mark.is_short {
            mark.buy_ms
        } else {
            mark.close_ms
        }
    })
}

fn bitwise_eq(a: &TradeCluster, b: &TradeCluster) -> bool {
    a.members == b.members
        && a.buy == b.buy
        && a.is_short == b.is_short
        && a.t_ms.to_bits() == b.t_ms.to_bits()
        && a.price.to_bits() == b.price.to_bits()
}

/// `trade_marks.rs:cluster_sorted` starting its windowed sweep at the first action inside the
/// window (dropping the backward walk to a gap the full sweep also cuts at) regroups the clusters
/// at the window's edge, so arrows jump or split as the user pans. Every cluster with a member in
/// the window must be bitwise the one the unculled sweep builds, and a pan by one cell must leave
/// the clusters both windows see unchanged.
#[test]
fn culled_clusters_equal_the_full_sweep_across_the_window_edges() {
    let ppm = 0.01_f32;
    let ppp = 4.0_f32;
    let mut rng = Rng(0x5EED_1234);
    let marks = culling_fixture(&mut rng, f64::from(ppm));
    let sorted = sort_actions(&explode_actions(&marks, &[]));
    take_cluster_visited();
    let full = cluster_sorted(&sorted, None, ppm, ppp, 1.0, 1.0);
    let before = take_cluster_visited();
    let width = 150_000.0;
    let cell = 30_000.0;
    let mut chain_edges = 0;
    for q in 0..300 {
        let lo = 900_000.0 + rng.below(5_200_000) as f64 + if q % 2 == 0 { 0.5 } else { 0.0 };
        let hi = lo + width;
        let a = cluster_sorted(&sorted, Some((lo, hi)), ppm, ppp, 1.0, 1.0);
        let after = take_cluster_visited();
        let b = cluster_sorted(&sorted, Some((lo + cell, hi + cell)), ppm, ppp, 1.0, 1.0);
        take_cluster_visited();
        for c in &full {
            let times: Vec<i64> = member_times(c, &marks).collect();
            let in_a = times.iter().any(|&t| t as f64 >= lo && t as f64 <= hi);
            let in_b = times
                .iter()
                .any(|&t| t as f64 >= lo + cell && t as f64 <= hi + cell);
            if in_a {
                assert!(
                    a.iter().any(|x| bitwise_eq(x, c)),
                    "window [{lo}, {hi}] lost or regrouped {c:?}"
                );
                if times.iter().any(|&t| (t as f64) < lo) && c.price == 120.0 {
                    chain_edges += 1;
                }
            }
            if in_a && in_b {
                assert!(a.iter().chain(&b).filter(|x| bitwise_eq(x, c)).count() == 2);
            }
        }
        if q % 100 == 0 {
            println!("[cluster] before={before} after={after}");
        }
    }
    assert!(
        chain_edges > 0,
        "no window edge fell inside a chain cluster"
    );
}

/// `trade_marks.rs:hit_trade_marks_windowed` / `hit_indexed` dropping the ascending sort of
/// `stack`, or reaching only as far as an ungrown arrow (the `GROWTH_CAP` term), makes hover pick
/// a different arrow or miss the edge of a big cluster. Compared with the full forward scan of
/// `hit_trade_marks` over every cluster.
#[test]
fn windowed_hit_equals_the_full_scan() {
    let ppm = 0.02_f32;
    let ppp = 3.0_f32;
    let scale = 1.25_f32;
    let arrow_scale = 1.0_f32;
    let mut rng = Rng(0xABCD_EF01);
    let mut marks = culling_fixture(&mut rng, f64::from(ppm));
    // Buy and sell arrows stacked on one spot, emitted far apart in cluster order.
    for i in 0..200 {
        let t = 1_500_000 + i * 20_000;
        marks.push(TradeMark {
            buy_ms: t,
            close_ms: t + 50,
            buy_price: 110.0,
            sell_price: 110.0,
            qty: 1.0,
            is_short: i % 2 == 0,
            show_entry: true,
            show_exit: true,
            fills: FillSpan::NONE,
            faded: false,
        });
    }
    // Ten entries on one spot: a cluster drawn at the growth cap.
    for g in 0..40 {
        for _ in 0..10 {
            marks.push(TradeMark {
                buy_ms: 1_200_000 + g * 97_000,
                close_ms: 9_500_000,
                buy_price: 95.0,
                sell_price: 95.0,
                qty: 1.0,
                is_short: false,
                show_entry: true,
                show_exit: false,
                fills: FillSpan::NONE,
                faded: false,
            });
        }
    }
    let clusters = cluster_actions(&explode_actions(&marks, &[]), ppm, ppp, scale, arrow_scale);
    let order = order_by_time(&clusters);
    let x_of = |t: f64| ((t - 1_000_000.0) * f64::from(ppm)) as f32;
    let y_of = |p: f64| (500.0 - (p - 100.0) * f64::from(ppp)) as f32;
    let all: Vec<TradeMarkAt> = clusters
        .iter()
        .map(|c| TradeMarkAt {
            x: x_of(c.t_ms),
            apex_y: y_of(c.price),
            buy: c.buy,
            count: c.members.len() as u32,
        })
        .collect();
    let mut cursors = Vec::new();
    for (c, at) in clusters.iter().zip(&all) {
        // The far x edge of the resting glyph, where only a fully grown reach still hits.
        let reach =
            ARROW_HALF_W * scale * cluster_growth(c.members.len() as u32) + HIT_SLACK * scale;
        let dy = if c.buy { 2.0 } else { -2.0 };
        cursors.push((at.x + reach * 0.98, at.apex_y + dy));
        cursors.push((at.x - reach * 0.98, at.apex_y + dy));
        cursors.push((at.x, at.apex_y + dy));
    }
    for _ in 0..3_000 {
        cursors.push((
            rng.below(90_000) as f32 * 0.1,
            rng.below(3_000) as f32 * 0.25,
        ));
    }
    let (mut hits, mut multi, mut big_edge) = (0, 0, 0);
    for (k, &cursor) in cursors.iter().enumerate() {
        take_hit_visited();
        let want = hit_trade_marks(all.iter().copied(), cursor, scale, arrow_scale);
        let before = take_hit_visited();
        let got =
            hit_trade_marks_windowed(&clusters, &order, x_of, y_of, cursor, scale, arrow_scale);
        let after = take_hit_visited();
        assert_eq!(got, want, "cursor {cursor:?}");
        if let Some(hit) = &want {
            hits += 1;
            multi += usize::from(hit.stack.len() > 1);
            big_edge += usize::from(k % 3 == 0 && clusters[hit.nearest].members.len() >= 8);
        }
        if k % 1_000 == 0 {
            println!("[hit] before={before} after={after}");
        }
    }
    assert!(
        hits > 0 && multi > 0 && big_edge > 0,
        "{hits} {multi} {big_edge}"
    );
}

/// A short with a report point distinct from the observed exits.
fn split_mark(len: u32) -> TradeMark {
    TradeMark {
        buy_ms: 0,
        close_ms: 200,
        buy_price: 100.0,
        sell_price: 98.0,
        qty: 4.0,
        is_short: true,
        show_entry: true,
        show_exit: true,
        fills: FillSpan {
            len,
            ..FillSpan::NONE
        },
        faded: false,
    }
}

/// Unit scales give each millisecond and price step a pixel.
fn fill_ctx() -> TradeGeometryCtx {
    TradeGeometryCtx {
        epoch_ms: 0.0,
        long_rgb: [1, 2, 3],
        short_rgb: [4, 5, 6],
        scale: 1.0,
        px_per_ms: 1.0,
        px_per_price: 1.0,
        arrow_scale: 1.0,
        connector_thickness: CONNECTOR_THICKNESS,
        hovered: None,
    }
}

/// Build through the public path so tests inspect both uploaded buffers and the hit snapshot.
fn draw(
    mark: TradeMark,
    fills: &[ExitFill],
    ctx: &TradeGeometryCtx,
) -> (Vec<TradeCluster>, Vec<MarkerInstance>, Vec<SegInstance>) {
    let (mut markers, mut segs) = (Vec::new(), Vec::new());
    let clusters = build_trade_geometry(&[mark], fills, ctx, &mut markers, &mut segs);
    (clusters, markers, segs)
}

/// A report-average exit or arena-relative hover index loses an individual close.
#[test]
fn two_fill_trade_emits_two_exits_and_two_connectors() {
    let mut mark = split_mark(2);
    mark.fills.start = 1;
    let first = ExitFill {
        t_ms: 100,
        price: 95.0,
        qty: 1.0,
    };
    let last = ExitFill {
        t_ms: 200,
        price: 99.0,
        qty: 3.0,
    };
    let fills = [first, first, last];
    let actions = explode_actions(&[mark], &fills);
    assert_eq!(actions.len(), 3);
    assert!(!actions[0].buy);
    assert_eq!(actions[0].fill, NO_FILL);
    let (clusters, markers, segs) = draw(mark, &fills, &fill_ctx());
    assert_eq!((clusters.len(), markers.len(), segs.len()), (3, 3, 2));
    for (i, fill) in [first, last].into_iter().enumerate() {
        let action = actions[i + 1];
        assert!(action.buy && action.is_short);
        assert_eq!((action.qty, action.fill), (fill.qty, i as u32));
        let endpoint = (fill.t_ms as f32, fill.price as f32);
        let arrow = markers[i + 1];
        assert_eq!((arrow.t_rel, arrow.price), endpoint);
        assert_eq!((segs[i].t0_rel, segs[i].p0), (0.0, 100.0));
        assert_eq!((segs[i].t1_rel, segs[i].p1), endpoint);
    }
    let near = ExitFill { t_ms: 1, ..first };
    let (_, _, segs) = draw(mark, &[first, near, last], &fill_ctx());
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].t1_rel, 200.0);
}

/// A fixed merge count or the inter-trade radius would group the minute-spaced fills wrongly.
#[test]
fn twenty_five_fills_merge_at_overview_and_separate_zoomed() {
    // At 4 px per minute in the overview, allow two minutes for the first visible connector.
    let fills: Vec<_> = (2..=26)
        .map(|minute| ExitFill {
            t_ms: minute * 60_000,
            price: 98.0,
            qty: 1.0,
        })
        .collect();
    let mark = TradeMark {
        close_ms: 26 * 60_000,
        qty: 25.0,
        ..split_mark(25)
    };
    assert_eq!(explode_actions(&[mark], &fills).len(), 26);
    for minutes in [240, 30] {
        let ctx = TradeGeometryCtx {
            px_per_ms: 960.0 / (minutes as f32 * 60_000.0),
            arrow_scale: 1.3,
            ..fill_ctx()
        };
        let (clusters, _, segs) = draw(mark, &fills, &ctx);
        assert_eq!(segs.len(), 2);
        assert_eq!((segs[0].t1_rel, segs[1].t1_rel), (120_000.0, 1_560_000.0));
        let exits = &clusters[1..];
        let width = 2.0 * ARROW_HALF_W * ctx.arrow_scale * GROWTH_CAP;
        let per_group = 1 + (width / (960.0 / minutes as f32)).floor() as usize;
        assert_eq!(exits.len(), fills.len().div_ceil(per_group));
        if minutes == 30 {
            assert_eq!(exits.len(), 25);
        } else {
            assert!(exits.len() < 10);
        }
        let indices: Vec<_> = exits
            .iter()
            .flat_map(|c| c.members.iter().map(|&(_, i)| i))
            .collect();
        assert_eq!(indices, (0..25).collect::<Vec<_>>());
    }
}

/// A mark-only highlight would grow both the merged pair and the separate exit.
#[test]
fn hover_on_one_fill_marks_only_its_cluster() {
    let fill = |price| ExitFill {
        t_ms: 100,
        price,
        qty: 1.0,
    };
    let fills = [fill(80.0), fill(100.0), fill(102.0)];
    let ctx = TradeGeometryCtx {
        hovered: Some(HotAction {
            mark: 0,
            buy: true,
            fill: 1,
        }),
        ..fill_ctx()
    };
    let (clusters, markers, _) = draw(split_mark(3), &fills, &ctx);
    assert_eq!(clusters[1].members, [(0, 0), (0, 1)]);
    assert_eq!(clusters[2].members, [(0, 2)]);
    assert_eq!(markers[0].size, ARROW_HALF_H);
    assert_eq!(markers[1].size, ARROW_HALF_H * TRADE_HOVER_SCALE);
    assert_eq!(markers[1].color[3], 1.0);
    assert_eq!(markers[2].size, ARROW_HALF_H);
    assert_eq!(markers[2].color[3], MARKER_ALPHA);

    // A neighbouring trade inside the arrow box still uses the narrower inter-trade radius.
    let other = TradeMark {
        close_ms: 112,
        sell_price: 102.0,
        ..split_mark(0)
    };
    let sorted = sort_actions(&explode_actions(&[other, split_mark(3)], &fills));
    let all = cluster_sorted(&sorted, None, 1.0, 1.0, 1.0, 1.0);
    assert_eq!(all.len(), 4);
    let filtered = sorted.remap(|a| (a.mark == 1).then_some(0));
    assert_eq!(
        cluster_sorted(&filtered, None, 1.0, 1.0, 1.0, 1.0),
        clusters
    );
}

/// A single recorded point must not displace the report exit or change its hover key.
#[test]
fn single_fill_draws_as_today() {
    let fills = [ExitFill {
        t_ms: 190,
        price: 97.0,
        qty: 4.0,
    }];
    let (a, arrows, lines) = draw(split_mark(1), &fills, &fill_ctx());
    let (b, original, connectors) = draw(split_mark(0), &[], &fill_ctx());
    assert_eq!(a, b);
    assert_eq!(a[1].members, [(0, NO_FILL)]);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&arrows),
        bytemuck::cast_slice::<_, u8>(&original)
    );
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&lines),
        bytemuck::cast_slice::<_, u8>(&connectors)
    );
}

/// Checking show_exit only on the report path would double-draw Moonbot lines.
#[test]
fn lines_style_hides_all_fill_arrows() {
    let fills = [ExitFill {
        t_ms: 100,
        price: 98.0,
        qty: 2.0,
    }; 2];
    let mut mark = split_mark(2);
    mark.show_exit = false;
    let (clusters, arrows, segs) = draw(mark, &fills, &fill_ctx());
    assert_eq!(clusters.len(), 1);
    assert_eq!(arrows[0].shape, MARKER_SHAPE_ARROW_DOWN);
    assert!(segs.is_empty());
}

/// Only the unobserved exit and its connector fade, preserving entry and neighbour opacity.
#[test]
fn faded_mark_alpha_and_hot_full() {
    let mut mark = split_mark(0);
    mark.faded = true;
    let mut ctx = fill_ctx();
    let (_, arrows, segs) = draw(mark, &[], &ctx);
    assert_eq!(arrows[0].color, rgba(ctx.short_rgb, MARKER_ALPHA));
    assert_eq!(arrows[1].color[3], MARKER_ALPHA * 0.4);
    assert_eq!(segs[0].color[3], CONNECTOR_ALPHA * 0.4);
    ctx.hovered = Some(HotAction {
        mark: 0,
        buy: true,
        fill: NO_FILL,
    });
    let (_, arrows, segs) = draw(mark, &[], &ctx);
    assert_eq!(arrows[1].color[3], 1.0);
    assert_eq!(arrows[0].color[3], MARKER_ALPHA);
    assert_eq!(segs[0].color[3], CONNECTOR_ALPHA);
    let actions = explode_actions(&[mark, split_mark(0)], &[]);
    let mixed = cluster_actions(&actions, 1.0, 1.0, 1.0, 1.0);
    assert_eq!(mixed.len(), 2);
    assert!(mixed.iter().all(|c| !c.faded));
}

/// Both window edges need the scaled full box, even across gaps wider than CLUSTER_PX.
#[test]
fn windowed_sweep_matches_full_with_fills() {
    let fills: Vec<_> = (0..6)
        .map(|i| ExitFill {
            t_ms: 100 + i * 24,
            price: 98.0,
            qty: 1.0,
        })
        .collect();
    let sorted = sort_actions(&explode_actions(&[split_mark(6)], &fills));
    let sweep = |window| cluster_sorted(&sorted, window, 1.0, 1.0, 1.25, 1.5);
    let full = sweep(None);
    assert_eq!(full.len(), 4);
    for (i, fill) in fills.iter().enumerate() {
        let time = fill.t_ms as f64;
        let visible = sweep(Some((time, time)));
        assert!(visible.contains(&full[1 + i / 2]));
    }
}
