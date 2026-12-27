use super::*;
use moon_core::config::ChartGraphicsCfg;
use moon_core::feed::{OrderRow, OrderTrace, OrderTracePoint};
use moon_core::session::order_lines::OrderLineStore;
use moon_core::util::time::now_unix_ms;

/// Measures geometry for the knot count of a day at one reprice per 5 seconds. Updates are
/// delivered immediately; geometry visits the same 17,281 knots regardless of their spacing.
#[test]
#[ignore = "manual day-long order history geometry measurement"]
fn bench_day_of_order_reprices_geometry() {
    let mut row = scale_probe_order(1, "COIN_A".into(), false, 0);
    row.buy_trace = None;
    let mut store = OrderLineStore::default();
    for step in 0..=17_280 {
        row.buy_price = 100.0 + (step % 2) as f64;
        assert!(store.update(std::slice::from_ref(&row), 0));
    }
    let order = store.iter_market("COIN_A").next().unwrap();
    assert_eq!(order.lines[0].steps.len(), 17_281);
    let now = now_unix_ms();
    let (mut zones, mut lines, mut segs, mut markers) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut samples = Vec::new();
    for _ in 0..31 {
        let start = std::time::Instant::now();
        zones.clear();
        lines.clear();
        segs.clear();
        markers.clear();
        build_order_geometry(
            store.market_draw_orders("COIN_A", OrdersStyle::default().max_closed_orders as usize),
            Some(&HashMap::new()),
            &[],
            None,
            &OrdersStyle::default(),
            &ChartGraphicsCfg::default(),
            true,
            1.0,
            None,
            None,
            now - 86_400_000.0,
            now,
            0.0,
            86_400_000.0,
            86_400_000.0,
            &mut zones,
            &mut lines,
            &mut segs,
            &mut markers,
        );
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box((&segs, &markers));
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] 24h reprice geometry one line: median {:.3} ms segments={} markers={}",
        samples[15],
        segs.len(),
        markers.len()
    );
}

/// Build neutral scale-probe rows independently of the older market-specific regression fixture.
fn scale_probe_order(uid: u64, market: String, closed: bool, points: usize) -> OrderRow {
    OrderRow {
        market_display: market.clone(),
        coin: market.trim_end_matches("USDT").to_owned(),
        market,
        quote: "USDT".into(),
        is_short: false,
        size: 1.0,
        remaining_size: 1.0,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 10.0,
        sell_price: 0.0,
        create_time_ms: 1_000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 11.0,
        fill_pct: 0.0,
        strat: "UNIT_01".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid,
        target: uid.into(),
        emulator: false,
        job_is_done: closed,
        pending: false,
        filled: false,
        stop_loss: None,
        trailing: None,
        take_profit: None,
        vstop: None,
        pending_cond: None,
        liq: None,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        buy_trace: Some(OrderTrace {
            points: (0..points)
                .map(|i| OrderTracePoint {
                    time_ms: 1_000.0 + i as f64 * 10.0,
                    price: 10.0 + i as f32 * 0.01,
                })
                .collect(),
            tmp_point: Some(OrderTracePoint {
                time_ms: 2_500.0,
                price: 11.5,
            }),
            stop_price: Some(9.5),
            stop_time_ms: Some(2_000.0),
        }),
        sell_trace: None,
    }
}

/// Time traced orders against retained history without touching the GPU or live data.
#[test]
#[ignore = "manual heavy-user timing probe"]
fn bench_goal_b_order_geometry_revision() {
    use std::{hint::black_box, time::Instant};
    let stores: Vec<_> = (0..10)
        .map(|_| {
            let mut store = OrderLineStore::default();
            let closed: Vec<_> = (0..5_000)
                .map(|i| scale_probe_order(i, format!("XALPHA{}USDT", i % 25), true, 4))
                .collect();
            store.update(&closed, 0);
            let open: Vec<_> = (0..200)
                .map(|i| {
                    scale_probe_order(5_000 + i, "XALPHAUSDT".into(), false, 50 + i as usize % 151)
                })
                .collect();
            store.update(&open, 0);
            store
        })
        .collect();
    let (mut zones, mut lines, mut segs, mut markers) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let start = Instant::now();
    for _ in 0..30 {
        for store in &stores {
            zones.clear();
            lines.clear();
            segs.clear();
            markers.clear();
            build_order_geometry(
                black_box(store).market_draw_orders(
                    "XALPHAUSDT",
                    OrdersStyle::default().max_closed_orders as usize,
                ),
                Some(&HashMap::new()),
                &[],
                None,
                &OrdersStyle::default(),
                &ChartGraphicsCfg::default(),
                true,
                1.0,
                None,
                None,
                0.0,
                10_000.0,
                0.0,
                10_000.0,
                10_000.0,
                &mut zones,
                &mut lines,
                &mut segs,
                &mut markers,
            );
            black_box((&segs, &markers));
        }
    }
    println!(
        "goal_b_geometry_10_cores: {} ns/iter",
        start.elapsed().as_nanos() / 30
    );
    let start = Instant::now();
    for _ in 0..30 {
        for store in &stores {
            black_box(store.market_draw_orders(
                "XALPHAUSDT",
                OrdersStyle::default().max_closed_orders as usize,
            ));
        }
    }
    println!(
        "goal_b_geometry_collection_10_cores: {} ns/iter",
        start.elapsed().as_nanos() / 30
    );
}

fn test_order_with_buy_trace() -> OrderRow {
    OrderRow {
        market: "BTCUSDT".into(),
        market_display: "BTCUSDT".into(),
        coin: "BTC".into(),
        quote: "USDT".into(),
        is_short: false,
        size: 0.01,
        remaining_size: 0.01,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 60_000.0,
        sell_price: 0.0,
        create_time_ms: 1_000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 61_000.0,
        fill_pct: 0.0,
        strat: "test".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid: 42,
        target: 42u64.into(),
        emulator: false,
        job_is_done: false,
        pending: false,
        filled: false,
        stop_loss: None,
        trailing: None,
        take_profit: None,
        vstop: None,
        pending_cond: None,
        liq: None,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        buy_trace: Some(OrderTrace {
            points: vec![
                OrderTracePoint {
                    time_ms: 1_000.0,
                    price: 60_000.0,
                },
                OrderTracePoint {
                    time_ms: 2_000.0,
                    price: 60_000.0,
                },
                OrderTracePoint {
                    time_ms: 0.0,
                    price: 0.0,
                },
                OrderTracePoint {
                    time_ms: 2_000.0,
                    price: 61_000.0,
                },
            ],
            tmp_point: Some(OrderTracePoint {
                time_ms: 2_500.0,
                price: 61_500.0,
            }),
            stop_price: Some(59_500.0),
            stop_time_ms: Some(2_000.0),
        }),
        sell_trace: None,
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}

/// Whether a segment is the still-holding continuation drawn past a filled entry's arrow.
///
/// Identified by COLOUR, because that is the only thing separating it from the entry line's own
/// objects: it sits at the same price, on the same line kind, and it deliberately runs past the fill
/// that every other entry object stops at. Assertions about the entry line therefore have to exclude
/// it explicitly, or they read the continuation as the very overrun they exist to forbid.
fn is_position_hold(seg: &SegInstance) -> bool {
    let hold = crate::layers::rgb_with_alpha(POSITION_HOLD_RGB, 1.0);
    near(seg.color[0], hold[0]) && near(seg.color[1], hold[1]) && near(seg.color[2], hold[2])
}

/// Builds the primary order-line segments for the shared BTCUSDT fixture market.
fn draw_order_segments(
    store: &OrderLineStore,
    style: &OrdersStyle,
    graphics: &ChartGraphicsCfg,
) -> Vec<SegInstance> {
    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", style.max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        style,
        graphics,
        true,
        1.0,
        None,
        None,
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );
    segs
}

/// Builds the primary order-line markers for the shared BTCUSDT fixture market.
fn draw_order_markers(
    store: &OrderLineStore,
    style: &OrdersStyle,
    graphics: &ChartGraphicsCfg,
) -> Vec<MarkerInstance> {
    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", style.max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        style,
        graphics,
        true,
        1.0,
        None,
        None,
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );
    markers
}

/// Counts straight segments at one deliberately unique fixture price.
fn segment_count_at(segs: &[SegInstance], price: f32) -> usize {
    segs.iter()
        .filter(|seg| near(seg.p0, price) && near(seg.p1, price))
        .count()
}

/// `order_geometry.rs:build_order_geometry` must suppress only a closed order's sell line when
/// `hide_closed_sell_line` is enabled; deleting that guard leaves a stale exit stripe after closure.
#[test]
fn closed_sell_line_visibility_keeps_live_exit_lines() {
    let mut closed = test_order_with_buy_trace();
    closed.uid = 101;
    closed.buy_trace = None;
    closed.buy_price = 60_101.0;
    closed.filled = true;
    closed.fill_pct = 100.0;
    closed.sell_create_time_ms = 2_000.0;
    closed.sell_price = 61_101.0;
    closed.job_is_done = true;

    let mut live = test_order_with_buy_trace();
    live.uid = 202;
    live.buy_trace = None;
    live.buy_price = 60_202.0;
    live.filled = true;
    live.fill_pct = 100.0;
    live.sell_create_time_ms = 2_000.0;
    live.sell_price = 61_202.0;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[closed, live], 0));

    let style = OrdersStyle::default();
    let hidden = draw_order_segments(&store, &style, &ChartGraphicsCfg::default());
    assert_eq!(
        segment_count_at(&hidden, 61_101.0),
        0,
        "the closed order's unique sell price must not leave a segment by default"
    );
    assert_eq!(
        segment_count_at(&hidden, 61_202.0),
        1,
        "a live order must keep its unique sell segment while closed exits are hidden"
    );

    let visible = draw_order_segments(
        &store,
        &style,
        &ChartGraphicsCfg {
            hide_closed_sell_line: false,
            ..ChartGraphicsCfg::default()
        },
    );
    assert_eq!(segment_count_at(&visible, 61_101.0), 1);
    assert_eq!(segment_count_at(&visible, 61_202.0), 1);
}

/// An order the core dates not at all keeps the local clock as its own creation while its exit line
/// still carries a real wire time from before that. Culling on the creation alone would drop the
/// whole order out of a window its line demonstrably occupies.
#[test]
fn an_order_dated_only_by_its_exit_survives_a_window_before_its_creation() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock must be after the epoch")
        .as_millis() as f64;
    let mut row = test_order_with_buy_trace();
    row.buy_trace = None;
    row.create_time_ms = 0.0;
    row.sell_create_time_ms = now - 600_000.0;
    row.filled = true;
    row.fill_pct = 100.0;
    row.sell_price = 61_000.0;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[row], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    // A window that ends before the fallback creation but holds the exit line's start.
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        now - 900_000.0,
        now,
        0.0,
        400_000.0,
        400_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    assert!(
        !segs.is_empty(),
        "an order whose exit line reaches into the window must not be culled by its creation"
    );
}

#[test]
fn moonshot_zone_keeps_moonbot_fixed_opacity() {
    check_moonshot_zone(59_000.0, 61_000.0);
    check_moonshot_zone(1e-7, 1.001e-7);
    check_moonshot_zone(1e-7, 1e-7);
}

fn check_moonshot_zone(down: f32, up: f32) {
    let mut row = test_order_with_buy_trace();
    row.is_moon_shot = true;
    row.corridor_price_down = down;
    row.corridor_price_up = up;
    row.fill_pct = 0.0;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[row], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    if down == up {
        assert!(zones.is_empty());
        return;
    }
    assert_eq!(zones.len(), 1);
    assert_eq!((zones[0].price0, zones[0].price1), (down, up));
    assert!(
        near(zones[0].color[3], MB_MOONSHOT_ZONE_ALPHA),
        "MoonShot area opacity must not inherit pending order line alpha"
    );
}

#[test]
fn server_trace_is_separate_from_active_order_line() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[test_order_with_buy_trace()], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    assert!(
        segs.iter().any(|s| {
            near(s.extend, 1.0)
                && near(s.p0, 60_000.0)
                && near(s.p1, 60_000.0)
                && near(s.t0_rel, 1_000.0)
        }),
        "active order line must stay a straight live-price segment"
    );
    assert!(
        segs.iter().any(|s| {
            near(s.extend, 0.0)
                && near(s.t0_rel, 1_000.0)
                && near(s.t1_rel, 2_000.0)
                && near(s.p0, 60_000.0)
                && near(s.p1, 60_000.0)
                && near(s.pattern, SEG_PATTERN_DASH_DOT_DOT)
                && near(s.thickness, 1.0)
        }),
        "server trace must keep its own horizontal history segment"
    );
    assert!(
        segs.iter().any(|s| {
            near(s.extend, 0.0)
                && near(s.t0_rel, 2_000.0)
                && near(s.t1_rel, 2_000.0)
                && near(s.p0, 60_000.0)
                && near(s.p1, 61_000.0)
                && near(s.pattern, SEG_PATTERN_DASH_DOT_DOT)
                && near(s.thickness, 1.0)
        }),
        "server trace must keep its own vertical price-change segment"
    );
    assert!(
        segs.iter().any(|s| {
            near(s.extend, 0.0)
                && near(s.t0_rel, 2_500.0)
                && near(s.t1_rel, 2_500.0)
                && near(s.p0, 61_000.0)
                && near(s.p1, 61_500.0)
                && near(s.pattern, SEG_PATTERN_DOT)
                && near(s.thickness, 1.0)
        }),
        "server trace temp point must be drawn as Moonbot dotted vertical preview"
    );
    assert!(
        segs.iter().any(|s| {
            near(s.extend, 0.0)
                && near(s.t0_rel, 1_000.0)
                && near(s.t1_rel, 2_000.0)
                && near(s.p0, 59_500.0)
                && near(s.p1, 59_500.0)
                && near(s.pattern, SEG_PATTERN_DOT)
                && near(s.thickness, 2.0)
        }),
        "server trace stop-line must be drawn like Moonbot SetStopPrice"
    );
}

/// `order_geometry.rs:build_order_geometry` must keep Moonbot's `SetStopPrice` segment outside
/// the movement-history gate; folding it under that guard deletes the stop's visible price interval
/// when a user hides repricing trails.
#[test]
fn hidden_move_history_keeps_server_stop_line_but_removes_server_trace() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[test_order_with_buy_trace()], 0));

    let style = OrdersStyle::default();
    let hidden = draw_order_segments(
        &store,
        &style,
        &ChartGraphicsCfg {
            hide_order_move_history: true,
            ..ChartGraphicsCfg::default()
        },
    );
    // The stop interval shares the trace's opacity: `trace_alpha` scaled by the order's own alpha,
    // which for this unfilled long fixture is the entry line's pending alpha.
    let stop_color = crate::layers::rgb_with_alpha(
        style.stop.color,
        style.trace_alpha * style.buy.pending_alpha,
    );

    assert!(
        !hidden.iter().any(|seg| {
            near(seg.t0_rel, 1_000.0)
                && near(seg.t1_rel, 2_000.0)
                && near(seg.p0, 60_000.0)
                && near(seg.p1, 60_000.0)
                && near(seg.pattern, SEG_PATTERN_DASH_DOT_DOT)
        }),
        "hiding movement history must remove the server trace"
    );
    assert!(
        !hidden.iter().any(|seg| {
            near(seg.t0_rel, 2_500.0)
                && near(seg.t1_rel, 2_500.0)
                && near(seg.p0, 61_000.0)
                && near(seg.p1, 61_500.0)
                && near(seg.pattern, SEG_PATTERN_DOT)
        }),
        "hiding movement history must remove the server temporary-point riser"
    );
    assert!(
        hidden.iter().any(|seg| {
            near(seg.extend, SEG_EXTEND_EDGE) && near(seg.p0, 60_000.0) && near(seg.p1, 60_000.0)
        }),
        "hiding movement history must retain the current-price order line"
    );
    assert!(
        hidden.iter().any(|seg| {
            near(seg.t0_rel, 1_000.0)
                && near(seg.t1_rel, 2_000.0)
                && near(seg.p0, 59_500.0)
                && near(seg.p1, 59_500.0)
                && near(seg.pattern, SEG_PATTERN_DOT)
                && near(seg.thickness, 2.0)
                && near(seg.color[0], stop_color[0])
                && near(seg.color[1], stop_color[1])
                && near(seg.color[2], stop_color[2])
                && near(seg.color[3], stop_color[3])
        }),
        "Moonbot SetStopPrice must remain a dotted stop-coloured two-pixel segment"
    );
}

/// `order_geometry.rs:build_order_geometry` must hide local fallback repricing steps and knots
/// without removing the current-price line; dropping either history guard leaves a reprice trail
/// after the user turns it off.
#[test]
fn hidden_move_history_removes_local_staircase_and_knots_only() {
    let mut row = test_order_with_buy_trace();
    row.buy_trace = None;
    row.create_time_ms = 1_000.0;
    row.buy_price = 60_000.0;
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row.clone()], 0));
    row.buy_price = 61_000.0;
    assert!(store.update(&[row], 0));

    let style = OrdersStyle::default();
    let shown = draw_order_segments(&store, &style, &ChartGraphicsCfg::default());
    let shown_markers = draw_order_markers(&store, &style, &ChartGraphicsCfg::default());
    let hidden = draw_order_segments(
        &store,
        &style,
        &ChartGraphicsCfg {
            hide_order_move_history: true,
            ..ChartGraphicsCfg::default()
        },
    );
    let hidden_markers = draw_order_markers(
        &store,
        &style,
        &ChartGraphicsCfg {
            hide_order_move_history: true,
            ..ChartGraphicsCfg::default()
        },
    );

    assert!(
        shown.iter().any(|seg| {
            near(seg.p0, 60_000.0) && near(seg.p1, 60_000.0) && near(seg.extend, SEG_EXTEND_NONE)
        }),
        "the default must retain the fallback staircase"
    );
    assert!(
        !hidden.iter().any(|seg| {
            near(seg.p0, 60_000.0) && near(seg.p1, 60_000.0) && near(seg.extend, SEG_EXTEND_NONE)
        }),
        "hiding movement history must remove the fallback staircase"
    );
    assert!(
        hidden.iter().any(|seg| {
            near(seg.p0, 61_000.0) && near(seg.p1, 61_000.0) && near(seg.extend, SEG_EXTEND_EDGE)
        }),
        "hiding movement history must retain the current-price line"
    );
    assert!(
        hidden_markers.iter().any(|marker| {
            near(marker.shape, MARKER_SHAPE_CROSS) && near(marker.price, 61_000.0)
        }),
        "hiding movement history must retain the live-line start cross"
    );
    assert!(
        shown_markers
            .iter()
            .any(|marker| near(marker.shape, MARKER_SHAPE_KNOT)),
        "the default must retain a knot for the fallback reprice"
    );
    assert!(
        !hidden_markers
            .iter()
            .any(|marker| near(marker.shape, MARKER_SHAPE_KNOT)),
        "hiding movement history must remove every fallback reprice knot"
    );
}

#[test]
fn dragging_order_keeps_server_trace_visible() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[test_order_with_buy_trace()], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        Some((42, LineKind::Buy, 62_000.0)),
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    assert!(
        segs.iter().any(|s| {
            near(s.extend, 1.0)
                && near(s.p0, 62_000.0)
                && near(s.p1, 62_000.0)
                && near(s.t0_rel, 1_000.0)
        }),
        "drag preview must move only the active order line"
    );
    assert!(
        segs.iter().any(|s| {
            near(s.extend, 0.0)
                && near(s.t0_rel, 1_000.0)
                && near(s.t1_rel, 2_000.0)
                && near(s.p0, 60_000.0)
                && near(s.p1, 60_000.0)
                && near(s.pattern, SEG_PATTERN_DASH_DOT_DOT)
        }),
        "drag preview must not hide the server trace object"
    );
}

/// Whether a segment matches the fixture's server-trace history step: 1 000..2 000 ms at 60 000.
fn is_server_history_step(seg: &SegInstance) -> bool {
    near(seg.extend, SEG_EXTEND_NONE)
        && near(seg.t0_rel, 1_000.0)
        && near(seg.t1_rel, 2_000.0)
        && near(seg.p0, 60_000.0)
        && near(seg.p1, 60_000.0)
}

/// Whether a segment is the fixture's Moonbot `SetStopPrice` interval: 1 000..2 000 ms at 59 500.
fn is_server_stop_segment(seg: &SegInstance) -> bool {
    near(seg.t0_rel, 1_000.0)
        && near(seg.t1_rel, 2_000.0)
        && near(seg.p0, 59_500.0)
        && near(seg.p1, 59_500.0)
        && near(seg.pattern, SEG_PATTERN_DOT)
}

/// A store holding one order WITHOUT a server trace, repriced once locally: 60 000 → 61 000.
fn store_with_local_staircase() -> OrderLineStore {
    let mut row = test_order_with_buy_trace();
    row.buy_trace = None;
    row.create_time_ms = 1_000.0;
    row.buy_price = 60_000.0;
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row.clone()], 0));
    row.buy_price = 61_000.0;
    assert!(store.update(&[row], 0));
    store
}

/// Whether a segment is the local staircase's first step: a finite horizontal at 60 000.
fn is_local_history_step(seg: &SegInstance) -> bool {
    near(seg.extend, SEG_EXTEND_NONE) && near(seg.p0, 60_000.0) && near(seg.p1, 60_000.0)
}

/// `order_geometry.rs:build_order_geometry` must ignore `PathStyle::show` (#612): the field only
/// survives so an old `orders.toml` still decodes, and the per-tab `hide_order_move_history` is the
/// one gate on the repricing history. A `show = false` left on disk must hide nothing — the trace,
/// the local staircase and its knots all draw exactly as with the default style.
#[test]
fn a_stale_path_show_off_in_orders_toml_hides_nothing() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[test_order_with_buy_trace()], 0));
    let mut style = OrdersStyle::default();
    style.path.show = false;

    let segs = draw_order_segments(&store, &style, &ChartGraphicsCfg::default());
    assert!(
        segs.iter().any(is_server_history_step),
        "path.show=false must not remove the server trace"
    );
    assert!(
        segs.iter().any(is_server_stop_segment),
        "path.show=false must leave Moonbot's SetStopPrice interval alone"
    );

    let local = store_with_local_staircase();
    let segs = draw_order_segments(&local, &style, &ChartGraphicsCfg::default());
    assert!(
        segs.iter().any(is_local_history_step),
        "path.show=false must not remove the local staircase"
    );
    let markers = draw_order_markers(&local, &style, &ChartGraphicsCfg::default());
    assert!(
        markers
            .iter()
            .any(|marker| near(marker.shape, MARKER_SHAPE_KNOT)),
        "path.show=false must not remove the fallback reprice knots"
    );
}

/// `order_geometry.rs:build_order_geometry` must scale the path's opacity by the ORDER's own
/// alpha: a closed order without a server trace keeps fading its staircase to `closed_alpha`, as it
/// did before the two representations shared a style, rather than jumping to a full-strength
/// `trace_alpha` over a line drawn at a third of it.
#[test]
fn a_closed_orders_local_staircase_fades_with_the_order() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.buy_price = 60_000.0;
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row.clone()], 0));
    row.buy_price = 60_100.0;
    assert!(store.update(&[row.clone()], 0));
    row.job_is_done = true;
    assert!(store.update(&[row], 0));

    let style = OrdersStyle::default();
    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", style.max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &style,
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        now - 700_000.0,
        now + 100_000.0,
        0.0,
        800_000.0,
        800_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    // A filled long's line colour is the buy colour proper, and a closed order sits at closed_alpha.
    let want =
        crate::layers::rgb_with_alpha(style.buy.color, style.trace_alpha * style.closed_alpha);
    let step = segs
        .iter()
        .find(|seg| is_local_history_step(seg))
        .expect("the closed order's first staircase step must still be drawn");
    assert!(
        (0..4).all(|i| near(step.color[i], want[i])),
        "a closed order's staircase must fade to trace_alpha × closed_alpha, got {:?} want {:?}",
        step.color,
        want
    );
}

/// `order_geometry.rs:build_order_geometry` must draw the server trace AND the local staircase
/// from one `PathStyle`: an explicit colour, thickness and dash reach both representations of the
/// repricing history. A trace that keeps its own hard-coded pen while the staircase follows the
/// settings is how "Lines → Path changes nothing" came to be reported.
#[test]
fn path_style_colour_thickness_and_dash_reach_both_trace_representations() {
    let mut server = OrderLineStore::default();
    assert!(server.update(&[test_order_with_buy_trace()], 0));
    let local = store_with_local_staircase();

    let mut style = OrdersStyle::default();
    style.path.use_line_color = false;
    style.path.color = [12, 34, 56];
    style.path.thickness = 3.0;
    style.path.dashed = false;
    // Both fixtures are unfilled longs, so the path sits at the trace alpha scaled by the entry
    // line's pending alpha — the history is never brighter than the line it belongs to.
    let want =
        crate::layers::rgb_with_alpha([12, 34, 56], style.trace_alpha * style.buy.pending_alpha);
    let same_color = |seg: &SegInstance| (0..4).all(|i| near(seg.color[i], want[i]));

    let server_segs = draw_order_segments(&server, &style, &ChartGraphicsCfg::default());
    let step = server_segs
        .iter()
        .find(|seg| is_server_history_step(seg))
        .expect("the server trace step must be drawn");
    assert!(same_color(step), "server trace must take the path colour");
    assert!(
        near(step.thickness, 3.0),
        "server trace must take the path thickness"
    );
    assert!(
        near(step.pattern, SEG_PATTERN_SOLID),
        "server trace must take the path dash setting"
    );
    let riser = server_segs
        .iter()
        .find(|seg| {
            near(seg.t0_rel, 2_000.0) && near(seg.t1_rel, 2_000.0) && near(seg.p1, 61_000.0)
        })
        .expect("the server trace riser must be drawn");
    assert!(
        near(riser.thickness, 3.0),
        "server trace riser must take the path thickness"
    );
    assert!(
        near(riser.pattern, SEG_PATTERN_SOLID),
        "an undashed path draws a solid riser, not Moonbot's dotted one"
    );

    let local_segs = draw_order_segments(&local, &style, &ChartGraphicsCfg::default());
    let step = local_segs
        .iter()
        .find(|seg| is_local_history_step(seg))
        .expect("the local staircase step must be drawn");
    assert!(
        same_color(step),
        "local staircase must take the path colour"
    );
    assert!(
        near(step.thickness, 3.0),
        "local staircase must take the path thickness"
    );
    assert!(
        near(step.pattern, SEG_PATTERN_SOLID),
        "local staircase must take the path dash setting"
    );
}

/// `order_geometry.rs:build_order_geometry` with `PathStyle::use_line_color` must paint both
/// representations in the colour of the line they belong to — the server trace's historical look,
/// now the shipped default for the staircase too, so a fresh install keeps the chart it had.
#[test]
fn path_in_line_colour_paints_both_trace_representations_like_their_line() {
    let mut server = OrderLineStore::default();
    assert!(server.update(&[test_order_with_buy_trace()], 0));
    let local = store_with_local_staircase();

    let style = OrdersStyle::default();
    assert!(
        style.path.use_line_color,
        "the shipped default is the line's own colour"
    );
    // The fixture entry is unfilled, so its line colour is the buy line's PENDING colour and the
    // path's alpha is the trace alpha scaled by the pending alpha.
    let line_rgb = style.buy.pending_color.unwrap_or(style.buy.color);
    let want = crate::layers::rgb_with_alpha(line_rgb, style.trace_alpha * style.buy.pending_alpha);
    let same_color = |seg: &SegInstance| (0..4).all(|i| near(seg.color[i], want[i]));

    let server_segs = draw_order_segments(&server, &style, &ChartGraphicsCfg::default());
    assert!(
        server_segs
            .iter()
            .any(|seg| is_server_history_step(seg) && same_color(seg)),
        "server trace must be drawn in its line's colour"
    );
    let local_segs = draw_order_segments(&local, &style, &ChartGraphicsCfg::default());
    assert!(
        local_segs
            .iter()
            .any(|seg| is_local_history_step(seg) && same_color(seg)),
        "local staircase must be drawn in its line's colour"
    );
}

/// A filled order fixture with one distinct price per drawable line kind, so geometry assertions
/// identify the user-visible line rather than relying on the flat GPU-vector order.
fn filled_order_without_trace(now: f64) -> OrderRow {
    let mut row = test_order_with_buy_trace();
    row.buy_trace = None;
    row.create_time_ms = now - 600_000.0;
    row.entry_fill_time_ms = now - 400_000.0;
    row.sell_create_time_ms = now - 300_000.0;
    row.buy_price = 60_000.0;
    row.sell_price = 61_000.0;
    row.stop_loss = Some(59_000.0);
    row.trailing = Some(59_500.0);
    row.take_profit = Some(62_000.0);
    // The take-profit line exists only while the order's own trailing is on (#1409).
    row.ts_on = true;
    row.vstop = Some(58_000.0);
    row.pending_cond = Some(57_000.0);
    row.filled = true;
    row.fill_pct = 100.0;
    row.remaining_size = 0.0;
    row
}

/// Builds one order's chart geometry in a window whose relative coordinates are stable around now.
fn geometry_for(row: OrderRow, now: f64) -> (Vec<SegInstance>, Vec<MarkerInstance>) {
    geometry_for_scaled(row, now, 1.0, &ChartGraphicsCfg::default())
}

/// As [`geometry_for`], with the device scale and graphics settings the caller wants to vary.
fn geometry_for_scaled(
    row: OrderRow,
    now: f64,
    scale: f32,
    graphics: &ChartGraphicsCfg,
) -> (Vec<SegInstance>, Vec<MarkerInstance>) {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        graphics,
        true,
        scale,
        None,
        None,
        now - 700_000.0,
        now + 100_000.0,
        0.0,
        800_000.0,
        800_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );
    (segs, markers)
}

/// Closing a session order must draw its entry on the wire fill even if receipt time was earlier.
#[test]
fn terminal_session_geometry_keeps_wire_marks_ahead_of_local_time() {
    let now = now_unix_ms();
    let graphics = ChartGraphicsCfg {
        hide_closed_sell_line: false,
        ..ChartGraphicsCfg::default()
    };
    for wire_close in [0.0, now + 5_000.0] {
        let mut row = filled_order_without_trace(now);
        row.job_is_done = true;
        row.entry_fill_time_ms = now + 4_000.0;
        row.exit_close_time_ms = wire_close;
        let (segments, markers) = geometry_for_scaled(row, now, 1.0, &graphics);
        assert!(markers.iter().any(|marker| {
            marker.price == 60_000.0
                && marker.shape == MARKER_SHAPE_ARROW_UP
                && marker.t_rel == 704_000.0
        }));
        if wire_close > 0.0 {
            assert!(
                segments
                    .iter()
                    .any(|line| line.p0 == 61_000.0 && line.t1_rel == 705_000.0)
            );
        }
    }
}

/// `order_geometry.rs:build_order_geometry` must keep `fill_ms` limited to Buy; applying it to
/// every kind would truncate every live TP, SL, and trailing line at entry fill and hide working
/// order state from every filled order.
#[test]
fn filled_long_ends_only_its_entry_at_the_fill_arrow() {
    let now = now_unix_ms();
    let fill_rel = 300_000.0;
    let (segs, markers) = geometry_for(filled_order_without_trace(now), now);

    assert!(segs.iter().any(|seg| {
        near(seg.p0, 60_000.0)
            && near(seg.p1, 60_000.0)
            && near(seg.t1_rel, fill_rel)
            && near(seg.extend, 0.0)
    }));
    let endpoint_markers: Vec<_> = markers
        .iter()
        .filter(|marker| near(marker.t_rel, fill_rel) && near(marker.price, 60_000.0))
        .collect();
    assert_eq!(
        endpoint_markers
            .iter()
            .filter(|marker| near(marker.shape, MARKER_SHAPE_ARROW_UP))
            .count(),
        1,
        "a long entry fill must have exactly one buy arrow"
    );
    assert!(
        endpoint_markers
            .iter()
            .all(|marker| !near(marker.shape, MARKER_SHAPE_CROSS)),
        "the fill arrow must replace the entry endpoint cross"
    );

    for price in [61_000.0, 59_000.0, 59_500.0, 62_000.0, 58_000.0] {
        assert!(
            segs.iter().any(|seg| {
                near(seg.p0, price)
                    && near(seg.p1, price)
                    && near(seg.t1_rel, 800_000.0)
                    && near(seg.extend, 1.0)
            }),
            "the live line at {price} must remain extended to the pane edge"
        );
    }
}

/// `order_geometry.rs:build_order_geometry` must select a short entry's sell arrow; inverting
/// `if ord.is_short` would make the chart describe the trade direction as the opposite action.
#[test]
fn filled_short_ends_its_entry_with_only_a_down_arrow() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.is_short = true;
    let (_, markers) = geometry_for(row, now);

    let endpoint_markers: Vec<_> = markers
        .iter()
        .filter(|marker| near(marker.t_rel, 300_000.0) && near(marker.price, 60_000.0))
        .collect();
    assert_eq!(
        endpoint_markers
            .iter()
            .filter(|marker| near(marker.shape, MARKER_SHAPE_ARROW_DOWN))
            .count(),
        1,
        "a short entry fill must have exactly one sell arrow"
    );
    assert!(
        endpoint_markers
            .iter()
            .all(|marker| !near(marker.shape, MARKER_SHAPE_ARROW_UP)),
        "a short entry must not show a buy arrow"
    );
}

/// `order_lines.rs:OrderLineStore::update` must retain the `filled` gate; dropping it would mark
/// a cancelled, unfilled entry at its wire close and falsely claim that the user made a trade.
#[test]
fn unfilled_order_with_a_dated_close_stays_live_and_unmarked() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.filled = false;
    row.fill_pct = 0.0;
    row.remaining_size = row.size;
    let (segs, markers) = geometry_for(row, now);

    assert!(segs.iter().any(|seg| {
        near(seg.p0, 60_000.0)
            && near(seg.p1, 60_000.0)
            && near(seg.t1_rel, 800_000.0)
            && near(seg.extend, 1.0)
    }));
    assert!(
        markers
            .iter()
            .all(|marker| !near(marker.shape, MARKER_SHAPE_ARROW_UP)
                && !near(marker.shape, MARKER_SHAPE_ARROW_DOWN)),
        "an unfilled order must not emit a fill arrow"
    );
}

/// `order_geometry.rs:build_order_geometry` must preserve the old live entry when the wire never
/// dated a fill; treating zero as a fill would truncate the order line and invent a trade marker.
#[test]
fn filled_order_without_a_dated_fill_keeps_the_old_live_entry() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.entry_fill_time_ms = 0.0;
    let (segs, markers) = geometry_for(row, now);

    assert!(segs.iter().any(|seg| {
        near(seg.p0, 60_000.0)
            && near(seg.p1, 60_000.0)
            && near(seg.t1_rel, 800_000.0)
            && near(seg.extend, 1.0)
    }));
    assert!(
        markers
            .iter()
            .all(|marker| !near(marker.shape, MARKER_SHAPE_ARROW_UP)
                && !near(marker.shape, MARKER_SHAPE_ARROW_DOWN)),
        "an undated fill must not emit an arrow"
    );
}

/// `order_geometry.rs:build_order_geometry` must keep the `max(start_t)` side of its fill clamp;
/// removing it lets an old wire fill precede a locally-fallback-created order and draws an inverted
/// entry segment that smears the chart.
#[test]
fn entry_fill_before_a_fallback_creation_is_clamped_to_the_line_start() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.create_time_ms = 0.0;
    row.entry_fill_time_ms = now - 600_000.0;
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        now - 700_000.0,
        now + 100_000.0,
        0.0,
        800_000.0,
        800_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );
    assert!(segs.iter().any(|seg| {
        near(seg.p0, 60_000.0)
            && near(seg.p1, 60_000.0)
            && near(seg.t0_rel, seg.t1_rel)
            && near(seg.extend, 0.0)
    }));
    assert!(markers.iter().any(|marker| {
        near(marker.price, 60_000.0) && near(marker.shape, MARKER_SHAPE_ARROW_UP)
    }));
}

/// `order_geometry.rs:build_order_geometry` must leave the old cross branch behind `else if`;
/// splitting it into independent branches would draw both a fill arrow and a close cross together.
#[test]
fn closed_filled_entry_marks_the_fill_not_the_later_close() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    row.job_is_done = true;
    let (segs, markers) = geometry_for(row, now);
    let fill_rel = 300_000.0;

    assert!(segs.iter().any(|seg| {
        near(seg.p0, 60_000.0)
            && near(seg.p1, 60_000.0)
            && near(seg.t1_rel, fill_rel)
            && near(seg.extend, 0.0)
    }));
    let endpoint_markers: Vec<_> = markers
        .iter()
        .filter(|marker| near(marker.t_rel, fill_rel) && near(marker.price, 60_000.0))
        .collect();
    assert_eq!(
        endpoint_markers
            .iter()
            .filter(|marker| near(marker.shape, MARKER_SHAPE_ARROW_UP))
            .count(),
        1
    );
    assert!(
        endpoint_markers
            .iter()
            .all(|marker| !near(marker.shape, MARKER_SHAPE_CROSS)),
        "a filled entry must not draw a second close cross at its fill"
    );
}

/// `bright_closed_trades` lifts a closed TRADE to the active opacity and leaves a cancelled order
/// under `closed_alpha`. The "Moonbot lines" style used to get its bright closed trades by
/// swapping `closed_alpha` for `active_alpha` across the whole live pass, which also lit up every
/// cancelled order and left the "closed/cancelled visibility" slider dead in that style.
#[test]
fn bright_closed_trades_leave_cancelled_orders_under_closed_alpha() {
    let now = now_unix_ms();
    let mut traded = filled_order_without_trace(now);
    traded.job_is_done = true;
    let mut cancelled = test_order_with_buy_trace();
    cancelled.uid = 43;
    cancelled.buy_trace = None;
    cancelled.create_time_ms = now - 500_000.0;
    cancelled.buy_price = 50_000.0;
    cancelled.job_is_done = true;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[traded, cancelled], 0));
    let style = OrdersStyle::default();
    let graphics = ChartGraphicsCfg {
        bright_closed_trades: true,
        ..ChartGraphicsCfg::default()
    };
    let (mut zones, mut hlines, mut segs, mut markers) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", style.max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &style,
        &graphics,
        true,
        1.0,
        None,
        None,
        now - 700_000.0,
        now + 100_000.0,
        0.0,
        800_000.0,
        800_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );
    let alpha_at = |price: f32| {
        segs.iter()
            .find(|seg| near(seg.p0, price) && near(seg.p1, price))
            .unwrap_or_else(|| panic!("no entry segment at {price}"))
            .color[3]
    };
    assert!(
        near(alpha_at(60_000.0), style.active_alpha),
        "a closed trade's entry must draw at active_alpha in the lines style"
    );
    assert!(
        near(alpha_at(50_000.0), style.closed_alpha),
        "a cancelled order must stay at closed_alpha whatever the trade style says"
    );
}

/// The retained fill date of the shared BTCUSDT fixture order.
///
/// Assertions about adoption have to read THIS rather than `update`'s boolean: "nothing changed" is
/// also what a store that never adopted anything reports, so the flag alone cannot tell a fill held
/// steady from a fill that was never taken.
fn retained_fill(store: &OrderLineStore) -> Option<f64> {
    store
        .iter_market("BTCUSDT")
        .find(|order| order.uid == 42)
        .expect("the retained order must remain observable")
        .entry_fill_ms
}

/// `order_lines.rs:OrderLineStore::update` must ADOPT a folded fill once and then hold it steady
/// against its own moving local-clock stand-in.
///
/// Two edits must fail here, and the test used to catch only one of them. Replacing the current
/// match with bare equality re-adopts the clamp on every refresh, rebuilding and re-uploading all
/// order geometry for as long as the skew lasts — that is the `!store.update(..)` half. But DELETING
/// the adoption block outright also left this green, because a store that never adopts anything
/// reports "nothing changed" just as loudly as one holding a fill steady. So the retained timestamp
/// itself is now observed: it must be present, it must be the FOLDED stand-in rather than the raw
/// future wire date, and it must be bit-identical across the second update.
#[test]
fn future_fill_timestamp_is_adopted_once_without_rebuilding_each_update() {
    let now = now_unix_ms();
    let mut row = filled_order_without_trace(now);
    let wire_fill_ms = now + 600_000.0;
    row.entry_fill_time_ms = wire_fill_ms;
    let mut store = OrderLineStore::default();

    assert!(store.update(&[row.clone()], 0));
    let adopted = retained_fill(&store).expect(
        "a filled entry must adopt a fill date on the first update, folded or not — deleting the \
         adoption block leaves this None while every `changed` flag still looks correct",
    );
    assert!(
        adopted < wire_fill_ms,
        "a fill the core dates in the FUTURE must be folded back to the local clock, not taken \
         raw: adopted {adopted}, wire {wire_fill_ms}"
    );

    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(
        !store.update(&[row], 0),
        "the changing local clamp must not make an already-adopted fill look different"
    );
    assert_eq!(
        retained_fill(&store),
        Some(adopted),
        "the folded stand-in must be held EXACTLY, not re-folded to the later local clock"
    );
}

/// `order_lines.rs:OrderLineStore::update` must replace its first folded fill date when the wire
/// clock catches up; collapsing the current match to a presence-only comparison would leave the
/// entry arrow at the local time it was first observed instead of the trade's wire-dated fill.
#[test]
fn future_fill_timestamp_settles_to_wire_time_after_clock_catches_up() {
    let now = now_unix_ms();
    let wire_fill_ms = now + 100.0;
    let mut row = filled_order_without_trace(now);
    row.entry_fill_time_ms = wire_fill_ms;
    let mut store = OrderLineStore::default();

    assert!(store.update(&[row.clone()], 0));
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(
        now_unix_ms() > wire_fill_ms,
        "the local clock must have passed the wire fill before the settling update"
    );
    assert!(
        store.update(&[row], 0),
        "settling a folded fill to the dated wire instant must update the retained order"
    );
    assert_eq!(
        retained_fill(&store),
        Some(wire_fill_ms),
        "the retained fill date must settle to the wire timestamp once the clocks agree"
    );
}

/// `order_geometry.rs:build_order_geometry` must bound a filled entry's repricing staircase at
/// `line_end_eff` and reject raw reprices after that bound; restoring `line_end` would draw the
/// path beyond the fill arrow, while testing clamped endpoints would stack false risers at it.
#[test]
fn filled_repriced_entry_path_stops_at_fill_without_post_fill_risers() {
    let now = now_unix_ms();
    let fill_rel = 300_000.0;
    let mut row = filled_order_without_trace(now);
    row.buy_price = 60_000.0;
    let mut store = OrderLineStore::default();
    assert!(store.update(&[row.clone()], 0));

    row.buy_price = 60_100.0;
    assert!(store.update(&[row.clone()], 0));
    row.buy_price = 60_200.0;
    assert!(store.update(&[row], 0));

    let mut zones = Vec::new();
    let mut hlines = Vec::new();
    let mut segs = Vec::new();
    let mut markers = Vec::new();
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
        Some(&HashMap::new()),
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg::default(),
        true,
        1.0,
        None,
        None,
        now - 700_000.0,
        now + 100_000.0,
        0.0,
        800_000.0,
        800_000.0,
        &mut zones,
        &mut hlines,
        &mut segs,
        &mut markers,
    );

    assert!(
        !segs.iter().any(|seg| {
            // The still-holding continuation is the ONE object that legitimately runs past the fill at
            // the entry price, so it is excluded by colour rather than by price or time. Every other
            // segment at one of these prices reaching past the fill is the overrun this forbids.
            !is_position_hold(seg)
                && near(seg.p0, seg.p1)
                && [60_000.0, 60_100.0, 60_200.0]
                    .iter()
                    .any(|price| near(seg.p0, *price))
                && seg.t1_rel > fill_rel + 1.0
        }),
        "the repricing path must not extend beyond the entry fill"
    );
    assert!(
        !segs.iter().any(|seg| {
            near(seg.t0_rel, fill_rel) && near(seg.t1_rel, fill_rel) && !near(seg.p0, seg.p1)
        }),
        "a reprice after the fill must not add a vertical riser at the fill"
    );
    assert!(
        segs.iter().any(|seg| {
            near(seg.p0, 60_000.0) && near(seg.p1, 60_000.0) && near(seg.t1_rel, fill_rel)
        }),
        "the first repricing path step must terminate at the entry fill"
    );
}

/// Dropping the still-holding continuation must fail here.
///
/// The entry line stops at the fill arrow, which is right — the entry LEG ended there — but on its own
/// it deletes an OPEN position from the chart: the user sees an arrow and then nothing, while the money
/// is still on the table. One orange segment carries the entry price on to the pane edge for as long as
/// the order is open, in `SEG_EXTEND_EDGE` so it follows the pane's own edge uniform rather than a
/// relative time computed here. It must END when the order closes, or a closed order would advertise a
/// position nobody holds.
#[test]
fn a_filled_open_order_continues_from_its_fill_arrow_to_the_edge() {
    let now = now_unix_ms();
    let fill_rel = 300_000.0;
    let (segs, _) = geometry_for(filled_order_without_trace(now), now);
    let held: Vec<&SegInstance> = segs.iter().filter(|seg| is_position_hold(seg)).collect();
    assert_eq!(
        held.len(),
        1,
        "a filled open order must emit exactly one continuation segment"
    );
    let held = held[0];
    assert!(
        near(held.t0_rel, fill_rel),
        "the continuation must start at the fill, got {}",
        held.t0_rel
    );
    assert!(
        near(held.p0, 60_000.0) && near(held.p1, 60_000.0),
        "the continuation must hold the entry price"
    );
    assert!(
        near(held.extend, SEG_EXTEND_EDGE),
        "the continuation must run to the pane edge through the edge uniform"
    );
    assert!(
        near(held.pattern, SEG_PATTERN_SOLID),
        "the continuation must be SOLID: the entry's dash means 'placed, not yet filled', and this \
         segment only exists after the fill, so inheriting it would fly the pending flag over a \
         position that is actually held"
    );

    // Sell/Stop/Trailing/TakeProfit/VStop each have their own distinct fixture price; none of them may
    // have picked up a continuation of its own.
    for price in [61_000.0, 59_000.0, 59_500.0, 62_000.0, 58_000.0] {
        assert!(
            !segs
                .iter()
                .any(|seg| is_position_hold(seg) && near(seg.p0, price)),
            "only the entry may continue; price {price} must not"
        );
    }

    // Closing the order ends the hold. `job_is_done` is the terminal status the store closes on.
    let mut closed = filled_order_without_trace(now);
    closed.job_is_done = true;
    let (closed_segs, _) = geometry_for(closed, now);
    assert!(
        !closed_segs.iter().any(is_position_hold),
        "a closed order must not advertise a held position"
    );
}

/// The fill arrow must be the SAME SIZE as a closed-trade-history arrow at the same device scale and
/// the same user setting.
///
/// `MarkerInstance::size`/`thickness` are PHYSICAL px while `ARROW_HALF_*` are LOGICAL, so passing the
/// bare constants left the fill arrow at its 1x size on every HiDPI monitor — visibly smaller than the
/// trade-history arrow it deliberately reuses the glyph of — and deaf to the triangle-size slider. The
/// oracle here is `trade_marks` itself rather than a copied number, so the two cannot drift apart
/// again.
#[test]
fn the_fill_arrow_matches_a_trade_history_arrow_at_every_scale_and_setting() {
    let now = now_unix_ms();
    for (scale, setting) in [(1.0_f32, 1.0_f32), (2.0, 1.0), (1.5, 2.5), (2.0, 0.1)] {
        let graphics = ChartGraphicsCfg {
            trade_arrow_scale: setting,
            ..ChartGraphicsCfg::default()
        };
        let (_, markers) =
            geometry_for_scaled(filled_order_without_trace(now), now, scale, &graphics);
        let arrow = markers
            .iter()
            .find(|m| near(m.shape, crate::layers::MARKER_SHAPE_ARROW_UP))
            .unwrap_or_else(|| panic!("a filled long entry must mark its fill (scale {scale})"));

        // What `build_trade_geometry` would emit for the same inputs. `clamp_arrow_scale` is shared on
        // purpose: a setting of 0.1 clamps, and clamping it differently on the two paths is exactly how
        // one arrow ends up a different size from the other.
        let expected = crate::trade_marks::clamp_arrow_scale(setting) * scale;
        assert!(
            near(arrow.size, ARROW_HALF_H * expected),
            "half height at scale {scale} setting {setting}: got {}, want {}",
            arrow.size,
            ARROW_HALF_H * expected
        );
        assert!(
            near(arrow.thickness, ARROW_HALF_W * expected),
            "half width at scale {scale} setting {setting}: got {}, want {}",
            arrow.thickness,
            ARROW_HALF_W * expected
        );
    }
}

/// Turning the corridor off must silence the MoonShot area and NOTHING else. A panic-sell fill on
/// the same order is a separate warning the user did not ask to hide, and the order's own lines are
/// what the chart is for: hiding either of them would turn "hide the corridor" into "hide the order".
#[test]
fn moonshot_zone_toggle_hides_only_the_corridor() {
    let mut row = test_order_with_buy_trace();
    row.is_moon_shot = true;
    row.corridor_price_down = 59_000.0;
    row.corridor_price_up = 61_000.0;
    // A panic sell needs both legs priced to fill between them, and the store only materializes the
    // exit leg once the entry has FILLED (`order_lines.rs`, `let f = r.filled`). Without that the
    // second zone is never built and the assertions below would pass on one zone vanishing.
    row.panic_sell = true;
    row.filled = true;
    row.fill_pct = 100.0;
    row.sell_price = 60_500.0;
    row.sell_create_time_ms = 2_000.0;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[row], 0));

    let draw = |show_corridor: bool| {
        let mut zones = Vec::new();
        let mut hlines = Vec::new();
        let mut segs = Vec::new();
        let mut markers = Vec::new();
        let graphics = ChartGraphicsCfg {
            moonshot_zone: show_corridor,
            ..ChartGraphicsCfg::default()
        };
        build_order_geometry(
            store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
            Some(&HashMap::new()),
            &[],
            None,
            &OrdersStyle::default(),
            &graphics,
            true,
            1.0,
            None,
            None,
            0.0,
            3_000.0,
            0.0,
            10_000.0,
            10_000.0,
            &mut zones,
            &mut hlines,
            &mut segs,
            &mut markers,
        );
        (zones, segs)
    };

    let (shown, shown_segs) = draw(true);
    let (hidden, hidden_segs) = draw(false);

    let is_corridor = |z: &ZoneInstance| near(z.price0, 59_000.0) && near(z.price1, 61_000.0);
    assert_eq!(
        shown.iter().filter(|z| is_corridor(z)).count(),
        1,
        "the corridor is drawn while the toggle is on"
    );
    assert_eq!(
        hidden.iter().filter(|z| is_corridor(z)).count(),
        0,
        "the corridor is gone while the toggle is off"
    );
    let is_panic_fill = |z: &ZoneInstance| near(z.price0, 60_000.0) && near(z.price1, 60_500.0);
    assert_eq!(
        shown.len(),
        2,
        "the fixture must build BOTH zones, or hiding one proves nothing"
    );
    assert_eq!(
        hidden.len(),
        1,
        "only the corridor leaves the zone layer; the panic-sell fill stays"
    );
    assert!(
        is_panic_fill(&hidden[0]),
        "the surviving zone is the panic-sell fill"
    );
    assert_eq!(
        hidden_segs.len(),
        shown_segs.len(),
        "the order's own lines are untouched by the corridor toggle"
    );
}

/// `order_geometry.rs:pin_line_y` is the CPU mirror of the seg shaders' `SEG_CLAMP_PLOT` branch.
/// The hit test and the label column both read it, so a line that leaves the price band is drawn,
/// grabbed and captioned at one Y or at none — and it answers "did it move", "which edge" and "by
/// how far" together, so the readers cannot disagree about those either.
#[test]
fn pin_line_y_pins_an_off_band_line_to_the_nearer_edge() {
    // On screen: nothing moves, and the caller is told so.
    assert_eq!(pin_line_y(150.0, 100.0, 200.0), None);
    // Above the plot and below it: pinned to that edge, centre exactly on the boundary.
    let top = pin_line_y(-500.0, 100.0, 200.0).expect("a price above the band is pinned");
    assert!(near(top.y, 100.0));
    assert_eq!(top.edge, PlotEdge::Top);
    assert!(near(top.overshoot, 600.0));
    let bottom = pin_line_y(5_000.0, 100.0, 200.0).expect("a price below the band is pinned");
    assert!(near(bottom.y, 300.0));
    assert_eq!(bottom.edge, PlotEdge::Bottom);
    assert!(near(bottom.overshoot, 4_700.0));
    // Both edges of a degenerate plot collapse onto one Y instead of inverting.
    assert!(near(
        pin_line_y(5_000.0, 100.0, 0.0).expect("still pinned").y,
        100.0
    ));
    // A NaN layout must not panic on the frame path, which `f32::clamp` would: `max`/`min` ignore
    // the NaN operand, so the line simply stays where its price put it and reports no pin.
    assert_eq!(pin_line_y(150.0, f32::NAN, 200.0), None);
    assert_eq!(pin_line_y(150.0, 100.0, f32::NAN), None);
}

/// `order_geometry.rs:line_is_pinned` is the single answer to "is this line drawn on the edge",
/// asked by the geometry, the hit test and the label column alike. It takes the ORDER, so no caller
/// can reassemble that state wrongly. A line that is disabled or belongs to a closed order has no
/// current price for the other two to find, so pinning it would leave a stripe on the edge that
/// cannot be grabbed and carries no caption.
#[test]
fn only_a_live_enabled_exit_answers_the_pin_predicate() {
    let mut row = test_order_with_buy_trace();
    row.buy_trace = None;
    row.filled = true;
    row.fill_pct = 100.0;
    row.sell_create_time_ms = 2_000.0;
    row.sell_price = 61_000.0;
    row.stop_loss = Some(59_000.0);
    let pinned_kind = |store: &OrderLineStore, kind| {
        let order = store
            .iter_market("BTCUSDT")
            .next()
            .expect("the fixture order is retained");
        line_is_pinned(order, kind)
    };

    let mut store = OrderLineStore::default();
    assert!(store.update(&[row.clone()], 0));
    assert!(pinned_kind(&store, LineKind::Sell));
    for kind in [
        LineKind::Buy,
        LineKind::Stop,
        LineKind::Trailing,
        LineKind::TakeProfit,
        LineKind::VStop,
        LineKind::PendingCond,
    ] {
        assert!(!pinned_kind(&store, kind), "{kind:?} must not pin");
    }

    // The same exit once the core stops reporting it: the line is disabled, has no current price,
    // and neither the hit test nor the label column would find the stripe pinning would draw.
    let mut disabled = row.clone();
    disabled.sell_price = 0.0;
    let mut off_store = OrderLineStore::default();
    assert!(off_store.update(&[row.clone()], 0));
    off_store.update(&[disabled], 0);
    assert!(!pinned_kind(&off_store, LineKind::Sell));

    let mut closed = row;
    closed.job_is_done = true;
    let mut closed_store = OrderLineStore::default();
    assert!(closed_store.update(&[closed], 0));
    assert!(!pinned_kind(&closed_store, LineKind::Sell));
}

/// Only a LIVE exit line is pinned to the plot. The entry and the stop keep their own Y — the pin
/// exists for the line a running position is managed by, and every extra kind on the edge is one
/// more line to tell apart there. A closed order's exit is excluded for the same reason its stripe
/// is hidden by default: it is history, and it would bury the live line under it.
#[test]
fn only_a_live_exit_line_is_pinned_to_the_plot() {
    let mut live = test_order_with_buy_trace();
    live.uid = 303;
    live.buy_trace = None;
    live.buy_price = 60_303.0;
    live.filled = true;
    live.fill_pct = 100.0;
    live.sell_create_time_ms = 2_000.0;
    live.sell_price = 61_303.0;
    live.stop_loss = Some(59_303.0);

    let mut closed = test_order_with_buy_trace();
    closed.uid = 404;
    closed.buy_trace = None;
    closed.buy_price = 60_404.0;
    closed.filled = true;
    closed.fill_pct = 100.0;
    closed.sell_create_time_ms = 2_000.0;
    closed.sell_price = 61_404.0;
    closed.job_is_done = true;

    let mut store = OrderLineStore::default();
    assert!(store.update(&[live, closed], 0));

    let segs = draw_order_segments(
        &store,
        &OrdersStyle::default(),
        &ChartGraphicsCfg {
            // The closed exit has to be DRAWN before its pin flag can be asserted about.
            hide_closed_sell_line: false,
            ..ChartGraphicsCfg::default()
        },
    );
    let clamp_at = |price: f32| {
        segs.iter()
            .find(|seg| near(seg.p0, price) && near(seg.p1, price))
            .map(|seg| seg.clamp)
    };
    assert_eq!(
        clamp_at(61_303.0),
        Some(SEG_CLAMP_PLOT),
        "a live exit line must be pinned"
    );
    assert_eq!(
        clamp_at(60_303.0),
        Some(SEG_CLAMP_NONE),
        "the entry line must keep its own Y"
    );
    assert_eq!(
        clamp_at(59_303.0),
        Some(SEG_CLAMP_NONE),
        "the stop line must keep its own Y"
    );
    assert_eq!(
        clamp_at(61_404.0),
        Some(SEG_CLAMP_NONE),
        "a closed order's exit must not be pinned"
    );
}

/// Confirmed wire-format fields for a strategy whose RGB channels cannot match theme defaults.
fn custom_strategy() -> moon_core::feed::StrategyRow {
    moon_core::feed::StrategyRow {
        id: 7,
        name: "custom".into(),
        kind: "test".into(),
        kind_ordinal: 0,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(true),
        checked: true,
        is_short: false,
        fields: vec![
            ("UseCustomColors".into(), "Yes".into()),
            ("BuyOrderColor".into(), "80123456".into()),
            ("SellOrderColor".into(), "FFABCDEF".into()),
            ("OrderLineKind".into(), "Dot".into()),
        ],
    }
}

/// Draws a supplied snapshot against retained orders without changing their revision.
fn draw_strategy_segments(
    store: &OrderLineStore,
    rows: &[moon_core::feed::StrategyRow],
    schema: Option<&moon_core::feed::StrategySchemaModel>,
    style: &OrdersStyle,
) -> (Vec<SegInstance>, Vec<LineInstance>) {
    let mut segs = Vec::new();
    let mut hlines = Vec::new();
    let graphics = ChartGraphicsCfg {
        hide_closed_sell_line: false,
        ..Default::default()
    };
    build_order_geometry(
        store.market_draw_orders("BTCUSDT", style.max_closed_orders as usize),
        Some(&HashMap::new()),
        rows,
        schema,
        style,
        &graphics,
        true,
        1.0,
        None,
        None,
        0.0,
        3_000.0,
        0.0,
        10_000.0,
        10_000.0,
        &mut Vec::new(),
        &mut hlines,
        &mut segs,
        &mut Vec::new(),
    );
    (segs, hlines)
}

/// Numeric-only parsing loses named strategy patterns on all lines; colors and widths must survive.
#[test]
fn strategy_colors_and_all_five_patterns_reach_order_geometry() {
    let themes = moon_core::config::OrdersStyleSet::default();
    for style in [&themes.dark, &themes.light] {
        for short in [false, true] {
            for fill in [0.0, 100.0] {
                for closed in [false, true] {
                    let mut row = test_order_with_buy_trace();
                    row.strat_id = 7;
                    row.strat_name = "stale name".into();
                    row.is_short = short;
                    row.fill_pct = fill;
                    row.filled = fill > 0.0;
                    row.pending = fill == 0.0;
                    row.sell_price = 62_000.0;
                    row.sell_create_time_ms = 1_000.0;
                    row.entry_fill_time_ms = 1_500.0;
                    row.stop_loss = Some(59_000.0);
                    row.trailing = Some(59_100.0);
                    row.take_profit = Some(63_000.0);
                    // Trailing on, or the take-profit line is not drawn at all (#1409).
                    row.ts_on = true;
                    row.vstop = Some(58_000.0);
                    row.pending_cond = Some(60_500.0);
                    row.liq = Some(50_000.0);
                    let mut store = OrderLineStore::default();
                    store.update(&[row.clone()], 0);
                    if closed {
                        row.job_is_done = true;
                        store.update(&[row], 0);
                    }
                    for (name, pattern) in [
                        ("Solid", 0.0),
                        ("Dash", 1.0),
                        ("Dot", 2.0),
                        ("DashDot", 3.0),
                        ("DashDotDot", 4.0),
                        ("dAsH", 1.0),
                    ] {
                        let mut strategy = custom_strategy();
                        strategy.fields[3].1 = name.into();
                        let (segs, hlines) =
                            draw_strategy_segments(&store, &[strategy], None, style);
                        assert!(!segs.is_empty());
                        assert!(segs.iter().all(|s| s.pattern == pattern));
                        let entry_style = if short { &style.buy_short } else { &style.buy };
                        let alpha = if closed {
                            style.closed_alpha
                        } else if fill == 0.0 {
                            entry_style.pending_alpha
                        } else {
                            style.active_alpha
                        };
                        let buy = segs
                            .iter()
                            .find(|s| {
                                s.p0 == 60_000.0
                                    && s.thickness == entry_style.thickness
                                    && s.color[0] == 0x12 as f32 / 255.0
                            })
                            .expect("custom entry");
                        assert_eq!(
                            &buy.color[..3],
                            &[
                                0x12 as f32 / 255.0,
                                0x34 as f32 / 255.0,
                                0x56 as f32 / 255.0
                            ]
                        );
                        assert!((buy.color[3] - alpha * 128.0 / 255.0).abs() <= f32::EPSILON);
                        if fill == 0.0 {
                            assert!(hlines.is_empty());
                            if !closed {
                                let condition = segs
                                    .iter()
                                    .find(|s| s.p0 == 60_500.0)
                                    .expect("pending condition");
                                assert_eq!(condition.color, rgba(style.pending_cond.color, alpha));
                                assert_eq!(condition.thickness, style.pending_cond.thickness);
                            }
                            assert!(
                                !segs.iter().any(|s| s.p0 == 62_000.0
                                    || s.p0 == 59_000.0
                                    || s.p0 == 50_000.0),
                                "unfilled orders have no exit or protective lines"
                            );
                            continue;
                        }
                        let sell = segs.iter().find(|s| s.p0 == 62_000.0).expect("custom exit");
                        assert_eq!(
                            sell.color,
                            [
                                0xAB as f32 / 255.0,
                                0xCD as f32 / 255.0,
                                0xEF as f32 / 255.0,
                                alpha
                            ]
                        );
                        assert_eq!(
                            sell.thickness,
                            if short {
                                style.sell_short.thickness
                            } else {
                                style.sell.thickness
                            }
                        );
                        if !closed {
                            let liq = hlines
                                .iter()
                                .find(|line| line.price == 50_000.0)
                                .expect("liquidation line");
                            assert_eq!(liq.style, pattern);
                            assert_eq!(liq.color, rgba(style.liq.color, alpha));
                            assert_eq!(liq.thickness, style.liq.thickness);
                            for (price, line) in [
                                (59_000.0, &style.stop),
                                (59_100.0, &style.trailing),
                                (63_000.0, &style.take_profit),
                                (58_000.0, &style.vstop),
                            ] {
                                let seg = segs
                                    .iter()
                                    .find(|s| s.p0 == price)
                                    .expect("protective line");
                                assert_eq!(seg.color, rgba(line.color, alpha));
                                assert_eq!(seg.thickness, line.thickness);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Late snapshots recolor unchanged orders; disabled, missing and malformed overrides preserve defaults.
#[test]
fn strategy_snapshot_arrival_and_fallbacks_preserve_order_authority() {
    let mut row = test_order_with_buy_trace();
    row.strat_id = 7;
    row.strat_name = "custom".into();
    let mut store = OrderLineStore::default();
    store.update(&[row.clone()], 0);
    let style = OrdersStyle::default();
    let original = draw_strategy_segments(&store, &[], None, &style).0;
    let custom = draw_strategy_segments(&store, &[custom_strategy()], None, &style).0;
    assert_ne!(
        bytemuck::cast_slice::<SegInstance, u8>(&original),
        bytemuck::cast_slice::<SegInstance, u8>(&custom)
    );
    for variant in 0..4 {
        let mut strategy = custom_strategy();
        match variant {
            0 => strategy.fields[0].1 = "No".into(),
            1 => strategy.id = 8,
            2 => strategy.fields.clear(),
            _ => {
                for (_, value) in &mut strategy.fields[1..] {
                    *value = "invalid".into();
                }
            }
        }
        let fallback = draw_strategy_segments(&store, &[strategy], None, &style).0;
        assert_eq!(
            bytemuck::cast_slice::<SegInstance, u8>(&original),
            bytemuck::cast_slice::<SegInstance, u8>(&fallback)
        );
    }
    row.strat_id = 0;
    assert!(
        store.update(&[row.clone()], 0),
        "identity alone must invalidate geometry"
    );
    let named = draw_strategy_segments(&store, &[custom_strategy()], None, &style).0;
    assert_eq!(
        bytemuck::cast_slice::<SegInstance, u8>(&named),
        bytemuck::cast_slice::<SegInstance, u8>(&custom)
    );
    let mut duplicate = custom_strategy();
    duplicate.id = 8;
    let ambiguous = draw_strategy_segments(&store, &[custom_strategy(), duplicate], None, &style).0;
    assert_eq!(
        bytemuck::cast_slice::<SegInstance, u8>(&ambiguous),
        bytemuck::cast_slice::<SegInstance, u8>(&original)
    );
    row.strat_name.clear();
    store.update(&[row], 0);
    let manual = draw_strategy_segments(&store, &[custom_strategy()], None, &style).0;
    assert_eq!(
        bytemuck::cast_slice::<SegInstance, u8>(&manual),
        bytemuck::cast_slice::<SegInstance, u8>(&original)
    );
}

/// Numeric parsing or a fabricated zero default loses schema names or overrides global stop patterns.
#[test]
fn sparse_strategy_defaults_and_late_schema_override_global_styles() {
    use moon_core::feed::{
        SchemaField, SchemaFieldUi, SchemaKind, SchemaSection, StrategySchemaModel,
    };
    let mut row = test_order_with_buy_trace();
    row.strat_id = 7;
    row.filled = true;
    row.fill_pct = 100.0;
    row.stop_loss = Some(59_000.0);
    row.sell_price = 62_000.0;
    row.sell_create_time_ms = 1_000.0;
    row.entry_fill_time_ms = 1_500.0;
    let mut store = OrderLineStore::default();
    store.update(&[row], 0);
    let mut style = OrdersStyle::default();
    style.stop.dashed = true;
    let mut strategy = custom_strategy();
    strategy.kind_ordinal = 9;
    strategy.fields.clear();
    let schema = StrategySchemaModel {
        kinds: vec![SchemaKind {
            ordinal: 9,
            name: "test".into(),
            sections: vec![SchemaSection {
                title: "style".into(),
                fields: [
                    ("UseCustomColors", "Yes"),
                    ("BuyOrderColor", "112233"),
                    ("SellOrderColor", "445566"),
                    ("OrderLineKind", "Solid"),
                ]
                .into_iter()
                .map(|(name, value)| SchemaField {
                    name: name.into(),
                    type_name: "String".into(),
                    ui: SchemaFieldUi::Edit,
                    picklist: Vec::new(),
                    default: Some(value.into()),
                })
                .collect(),
            }],
        }],
    };
    let before = draw_strategy_segments(&store, &[strategy.clone()], None, &style).0;
    assert_eq!(
        before
            .iter()
            .find(|s| s.p0 == 59_000.0)
            .expect("stop before schema")
            .pattern,
        4.0
    );
    let after = draw_strategy_segments(&store, &[strategy.clone()], Some(&schema), &style).0;
    assert!(after.iter().all(|s| s.pattern == 0.0));
    assert!(after.iter().any(|s| s.p0 == 60_000.0 && s.color == [17.0/255.0, 34.0/255.0, 51.0/255.0, 1.0]));
    assert!(
        after.iter().any(
            |s| s.p0 == 62_000.0 && s.color == [68.0 / 255.0, 85.0 / 255.0, 102.0 / 255.0, 1.0]
        )
    );
    // An absent or unknown pattern must retain the global dashed stop, never invent Solid.
    for value in [None, Some("FuturePattern")] {
        let mut fallback_schema = schema.clone();
        fallback_schema.kinds[0].sections[0]
            .fields
            .iter_mut()
            .find(|f| f.name == "OrderLineKind")
            .expect("pen schema")
            .default = value.map(str::to_owned);
        let fallback =
            draw_strategy_segments(&store, &[strategy.clone()], Some(&fallback_schema), &style).0;
        assert_eq!(
            fallback
                .iter()
                .find(|s| s.p0 == 59_000.0)
                .expect("global stop")
                .pattern,
            4.0
        );
    }
    strategy
        .fields
        .push(("OrderLineKind".into(), "FuturePattern".into()));
    let unknown = draw_strategy_segments(&store, &[strategy.clone()], Some(&schema), &style).0;
    assert_eq!(
        unknown
            .iter()
            .find(|s| s.p0 == 59_000.0)
            .expect("unknown global stop")
            .pattern,
        4.0
    );
    strategy.fields.last_mut().expect("explicit pattern").1 = "DashDot".into();
    let explicit = draw_strategy_segments(&store, &[strategy.clone()], Some(&schema), &style).0;
    assert!(explicit.iter().all(|s| s.pattern == 3.0));
    strategy
        .fields
        .push(("UseCustomColors".into(), "No".into()));
    let disabled = draw_strategy_segments(&store, &[strategy.clone()], Some(&schema), &style).0;
    assert_eq!(
        bytemuck::cast_slice::<SegInstance, u8>(&before),
        bytemuck::cast_slice::<SegInstance, u8>(&disabled)
    );
    strategy.fields.clear();
    strategy.kind_ordinal = 10;
    let other_kind = draw_strategy_segments(&store, &[strategy], Some(&schema), &style).0;
    assert_eq!(
        bytemuck::cast_slice::<SegInstance, u8>(&before),
        bytemuck::cast_slice::<SegInstance, u8>(&other_kind)
    );
}

/// `OrdersStyleSet::draw_take_profit` off removes the take-profit line from the picture and nothing
/// else: the stop, the trailing stop and the exit of the same order stay where they were (#1409).
#[test]
fn take_profit_switch_off_hides_only_the_take_profit_line() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    assert!(store.update(&[filled_order_without_trace(now)], 0));
    let draw = |draw_take_profit: bool| {
        let (mut zones, mut hlines, mut segs, mut markers) = Default::default();
        build_order_geometry(
            store.market_draw_orders("BTCUSDT", OrdersStyle::default().max_closed_orders as usize),
            Some(&HashMap::new()),
            &[],
            None,
            &OrdersStyle::default(),
            &ChartGraphicsCfg::default(),
            draw_take_profit,
            1.0,
            None,
            None,
            now - 700_000.0,
            now + 100_000.0,
            0.0,
            800_000.0,
            800_000.0,
            &mut zones,
            &mut hlines,
            &mut segs,
            &mut markers,
        );
        segs
    };
    let has = |segs: &[SegInstance], price: f32| segs.iter().any(|seg| near(seg.p0, price));

    let shown = draw(true);
    assert!(
        has(&shown, 62_000.0),
        "switch on: the take-profit line is drawn"
    );
    let hidden = draw(false);
    assert!(!has(&hidden, 62_000.0), "switch off: no take-profit line");
    for price in [61_000.0, 59_000.0, 59_500.0, 58_000.0] {
        assert!(has(&hidden, price), "price {price} must stay drawn");
    }
    assert!(!line_kind_drawn(LineKind::TakeProfit, false));
    assert!(line_kind_drawn(LineKind::Stop, false));
}

/// A report trade's archived lines take its strategy's CURRENT colours by id (#1597): the own entry
/// and exit are painted, an inherited line keeps the theme, and so do a strategy that no longer
/// exists and one whose own-colours box is off. A rename keeps the id and so the colours.
#[test]
fn archived_trade_lines_take_their_strategys_current_colours() {
    use moon_core::feed::{ArchivedLineKind, ArchivedOrderTrace};
    use moon_core::session::order_lines::ArchivedOrdersInput;
    let trace = |own: bool, kind: ArchivedLineKind, at_ms: f64, price: f64| ArchivedOrderTrace {
        own,
        kind,
        stop_price: None,
        stop_time_ms: None,
        points: vec![(at_ms, price)],
    };
    let store = OrderLineStore::archived(
        ArchivedOrdersInput {
            market: "BTCUSDT",
            is_short: false,
            quantity: 1.0,
            entry_fill_ms: Some(1_500.0),
            close_ms: 2_500.0,
            exit: None,
            entry: None,
            bright: false,
            strategy_id: 7,
        },
        &[
            trace(true, ArchivedLineKind::Entry, 1_000.0, 60_000.0),
            trace(true, ArchivedLineKind::Exit, 1_600.0, 62_000.0),
            trace(false, ArchivedLineKind::Exit, 900.0, 61_000.0),
        ],
    );
    let style = OrdersStyle {
        max_closed_orders: u32::MAX,
        ..OrdersStyle::default()
    };
    let custom_buy = [
        0x12 as f32 / 255.0,
        0x34 as f32 / 255.0,
        0x56 as f32 / 255.0,
    ];
    let custom_sell = [
        0xAB as f32 / 255.0,
        0xCD as f32 / 255.0,
        0xEF as f32 / 255.0,
    ];
    let painted_at = |segs: &[SegInstance], price: f32, rgb: [f32; 3]| {
        segs.iter().any(|s| s.p0 == price && s.color[..3] == rgb)
    };
    let theme = draw_strategy_segments(&store, &[], None, &style).0;
    let painted = draw_strategy_segments(&store, &[custom_strategy()], None, &style).0;
    assert!(
        theme.iter().any(|s| s.p0 == 61_000.0),
        "the inherited line is drawn"
    );
    assert!(
        painted_at(&painted, 60_000.0, custom_buy),
        "own entry in the buy colour"
    );
    assert!(
        painted_at(&painted, 62_000.0, custom_sell),
        "own exit in the sell colour"
    );
    assert!(
        !painted_at(&painted, 61_000.0, custom_buy) && !painted_at(&painted, 61_000.0, custom_sell),
        "an inherited line belongs to an ancestor and keeps the theme"
    );
    assert!(!painted_at(&theme, 60_000.0, custom_buy));
    let bytes = |segs: &[SegInstance]| bytemuck::cast_slice::<SegInstance, u8>(segs).to_vec();
    let mut deleted = custom_strategy();
    deleted.id = 8;
    let mut unchecked = custom_strategy();
    unchecked.fields[0].1 = "No".into();
    for rows in [vec![deleted], vec![unchecked]] {
        let fallback = draw_strategy_segments(&store, &rows, None, &style).0;
        assert_eq!(bytes(&fallback), bytes(&theme));
    }
    let mut renamed = custom_strategy();
    renamed.name = "renamed".into();
    let after_rename = draw_strategy_segments(&store, &[renamed], None, &style).0;
    assert_eq!(bytes(&after_rename), bytes(&painted));
}
