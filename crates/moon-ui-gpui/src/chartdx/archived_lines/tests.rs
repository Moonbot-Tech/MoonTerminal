//! The ranking behind the lines style's asks, and the store it draws.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use moon_core::config::{ChartGraphicsCfg, ChartTheme, OrdersStyle, TradeHistoryStyle};
use moon_core::db::{ChartTradeRecord, ReportAxis};
use moon_core::feed::{ArchivedLineKind, ArchivedOrderTrace};

// Named imports, not `super::*`: the parent's parent glob-imports gpui, whose `test` attribute
// would shadow the built-in one under a glob.
use super::{archived_store, frozen_line_ends, frozen_store_drawn, line_ends, rank_wanted};
use moon_core::session::order_lines::{LineKind, OrderLineStore, RetainedOrder};

/// Compose the same order-line primitives used by the chart's two passes.
fn draw_lines(
    orders: Vec<&RetainedOrder>,
    reports: Option<&HashMap<u64, moon_chart::order_geometry::PartialReportTrade>>,
    epoch: f64,
    graphics: ChartGraphicsCfg,
) -> Vec<moon_chart::layers::SegInstance> {
    let mut segments = Vec::new();
    moon_chart::build_order_geometry(
        orders,
        reports,
        &[],
        None,
        &OrdersStyle::default(),
        &ChartGraphicsCfg {
            hide_entry_fill_arrow: true,
            hide_closed_sell_line: false,
            ..graphics
        },
        false,
        1.0,
        None,
        None,
        epoch,
        epoch + 610_000.0,
        -60_000.0,
        620_000.0,
        620_000.0,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut segments,
        &mut Vec::new(),
    );
    segments
}

fn record(
    id: i64,
    core: u64,
    close_date: i64,
    uid: Option<i64>,
    emulator: bool,
) -> ChartTradeRecord {
    ChartTradeRecord {
        record_id: id,
        core_uid: core,
        coin: "ADAUSDT".into(),
        buy_date: close_date - 600,
        close_date,
        buy_ms: None,
        close_ms: None,
        // The exit order went out a minute before it filled.
        sell_set_date: close_date - 60,
        sell_set_ms: None,
        buy_set_ms: None,
        corridor: None,
        buy_price: 1.0,
        sell_price: 1.1,
        quantity: 100.0,
        is_short: false,
        emulator,
        strategy: None,
        profit: None,
        quote: None,
        profit_pct: None,
        report_uid: uid,
        strategy_id: None,
    }
}

fn lines() -> Arc<[ArchivedOrderTrace]> {
    Arc::from(vec![ArchivedOrderTrace {
        own: true,
        kind: ArchivedLineKind::Entry,
        stop_price: None,
        stop_time_ms: None,
        points: vec![(1_700_000_000_000.0, 1.0)],
    }])
}

#[test]
fn ranking_is_nearest_the_right_edge_first_and_skips_what_cannot_be_asked() {
    let axis = ReportAxis::identity_core_local();
    let records = vec![
        record(1, 7, 1_700_000_000, Some(11), false),
        record(2, 7, 1_700_000_500, Some(12), false),
        record(3, 7, 1_700_000_900, Some(13), false),
        record(4, 7, 1_700_000_950, None, false),
        record(5, 7, 1_700_000_960, Some(15), true),
        record(6, 8, 1_700_000_990, Some(16), false),
    ];
    let graphics = ChartGraphicsCfg {
        show_emulator_trades: false,
        ..ChartGraphicsCfg::default()
    };
    // The edge sits at the last trade's close; nearest first, other core and hidden kind out.
    let edge = 1_700_000_960_000.0;
    let wanted = rank_wanted(&records, &[(7, edge)], &graphics, &axis, 10);
    assert_eq!(wanted, vec![13, 12, 11]);
    // The cap cuts the far end.
    assert_eq!(
        rank_wanted(&records, &[(7, edge)], &graphics, &axis, 1),
        vec![13]
    );
    // A second pane on the other core brings its own trade, once.
    let two = rank_wanted(
        &records,
        &[(7, edge), (8, edge), (8, edge)],
        &graphics,
        &axis,
        10,
    );
    assert_eq!(two, vec![16, 13, 12, 11]);
}

/// Every trade of the pane draws: the answered one with its archived entry line AND the row's
/// exit line, the unanswered one with the row's exit line alone — an exit never waits for the
/// archive. Another core's trade and a stray answer draw nothing.
#[test]
fn store_holds_every_trade_of_the_pane_with_its_exit_line_answered_or_not() {
    let axis = ReportAxis::identity_core_local();
    let records = vec![
        record(1, 7, 1_700_000_000, Some(11), false),
        record(2, 7, 1_700_000_500, Some(12), false),
        record(3, 8, 1_700_000_900, Some(13), false),
    ];
    let mut resolved = HashMap::new();
    resolved.insert(11, lines());
    resolved.insert(13, lines());
    resolved.insert(99, lines());
    let graphics = ChartGraphicsCfg::default();
    let store = archived_store(&records, &resolved, 7, "ADAUSDT", &graphics, &axis)
        .expect("core 7 has two trades");
    let mut drawn = store.market_draw_orders("ADAUSDT", usize::MAX);
    drawn.sort_by_key(|order| order.uid);
    assert_eq!(
        drawn.len(),
        3,
        "11: archived entry + row exit as two orders; 12: row exit; 13 and 99 are not the pane's"
    );
    assert!(
        drawn.iter().all(|order| order.subject),
        "the lines style draws in full colour, as Moonbot does"
    );
    let exits: Vec<_> = drawn
        .iter()
        .filter(|order| !order.lines[LineKind::Sell as usize].steps.is_empty())
        .collect();
    assert_eq!(exits.len(), 2, "one exit line per trade");
    // The row's exit runs from the exit order's creation (a minute before the close) at the
    // row's exit price to the close.
    let first = exits
        .iter()
        .find(|order| order.closed_ms == Some(1_700_000_000_000.0))
        .expect("trade 11's exit");
    assert_eq!(
        first.lines[LineKind::Sell as usize].steps,
        vec![(1_699_999_940_000.0, 1.1)]
    );
    assert_eq!(
        drawn
            .iter()
            .filter(|order| !order.lines[LineKind::Buy as usize].steps.is_empty())
            .count(),
        1,
        "only the answered trade has an entry line"
    );
    assert!(archived_store(&records, &resolved, 9, "ADAUSDT", &graphics, &axis).is_none());
    // No answers at all: the exit lines still draw.
    let unanswered = archived_store(&records, &HashMap::new(), 7, "ADAUSDT", &graphics, &axis)
        .expect("the rows alone place two exit lines");
    assert_eq!(
        unanswered.market_draw_orders("ADAUSDT", usize::MAX).len(),
        2
    );
}

/// The arrows pass keeps only the arrow of an end the lines pass does not draw: the exit is
/// always drawn, the entry only when the core archived its own entry line.
#[test]
fn only_the_entry_keeps_its_arrow_until_the_archive_names_its_line() {
    let mut resolved = HashMap::new();
    resolved.insert(11, lines());
    resolved.insert(
        12,
        Arc::from(vec![ArchivedOrderTrace {
            own: false,
            kind: ArchivedLineKind::Entry,
            stop_price: None,
            stop_time_ms: None,
            points: vec![(1_700_000_000_000.0, 1.0)],
        }]) as Arc<[ArchivedOrderTrace]>,
    );
    let answered = record(1, 7, 1_700_000_000, Some(11), false);
    assert_eq!(line_ends(&answered, &resolved, false), (true, true));
    let inherited_only = record(2, 7, 1_700_000_500, Some(12), false);
    assert_eq!(
        line_ends(&inherited_only, &resolved, false),
        (false, true),
        "an inherited entry is an ancestor's; this trade's entry keeps its arrow"
    );
    let unanswered = record(3, 7, 1_700_000_900, Some(13), false);
    assert_eq!(line_ends(&unanswered, &resolved, false), (false, true));
    let unaskable = record(4, 7, 1_700_000_950, None, false);
    assert_eq!(line_ends(&unaskable, &resolved, false), (false, true));
    // A row that dates its entry's placement is lined from the report, archive or not.
    assert_eq!(line_ends(&unaskable, &resolved, true), (true, true));
    assert_eq!(line_ends(&inherited_only, &resolved, true), (true, true));
}

/// A report arriving after the live close replaces the session marks with the report stamps.
#[test]
fn live_chart_draws_the_report_stamps_after_the_row_arrives() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let epoch = 1_700_000_000_000.0;
        let mut report = record(1, 1, 1_700_000_600, None, false);
        report.buy_ms = Some(1_700_000_000_123);
        report.close_ms = Some(1_700_000_600_456);
        report.buy_set_ms = Some(1_699_999_990_000);
        let fixture = crate::test_support::fixtures::core_store(1, 0, 1, 0, 0);
        let mut order = fixture.core(1).unwrap().orders[0].clone();
        report.coin.clone_from(&order.market);
        order.is_short = false;
        order.emulator = false;
        order.buy_price = report.buy_price;
        order.sell_price = report.sell_price;
        order.create_time_ms = epoch - 10_000.0;
        order.entry_fill_time_ms = epoch + 4_000.0;
        order.sell_create_time_ms = epoch + 540_000.0;
        order.exit_close_time_ms = epoch + 603_000.0;
        order.job_is_done = true;
        order.filled = true;
        order.buy_trace = None;
        order.sell_trace = None;
        let market = order.market.clone();
        let matched_uid = order.uid;
        let mut other = order.clone();
        other.uid += 1;
        other.create_time_ms = epoch - 60_000.0;
        other.entry_fill_time_ms = epoch - 45_000.0;
        let mut live_store = OrderLineStore::default();
        live_store.update(&[order, other], 0);

        let mut engine = super::super::ChartEngine::new(epoch, ChartTheme::default());
        engine.open(1, &market);
        let mut data = engine.data.borrow_mut();
        data.w = 1_000;
        data.set_report_axis(ReportAxis::identity_core_local());
        data.chart_graphics.trade_history_style = TradeHistoryStyle::MoonbotLines;
        engine
            .state
            .borrow_mut()
            .panes
            .push(super::PaneRender::new());
        let visible = data.visible_order_lines(
            &mut engine.state.borrow_mut().panes[0],
            1,
            &market,
            &live_store,
            10,
        );
        assert_eq!(visible.len(), 2);
        let matched = visible
            .iter()
            .find(|order| order.uid == matched_uid)
            .unwrap();
        assert_eq!(matched.entry_fill_ms, Some(epoch + 4_000.0));
        assert_eq!(matched.closed_ms, Some(epoch + 603_000.0));

        data.set_trade_history(Rc::new(vec![report.clone()]), Default::default());
        let visible = data.visible_order_lines(
            &mut engine.state.borrow_mut().panes[0],
            1,
            &market,
            &live_store,
            10,
        );
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].uid,
            matched_uid + 1,
            "a nearby close alone is insufficient"
        );
        let archive = data
            .archived_store_for_pane(1, &market)
            .expect("report lines");
        let segments = draw_lines(
            archive.market_draw_orders(&market, usize::MAX),
            None,
            epoch,
            data.chart_graphics,
        );
        assert!(
            segments
                .iter()
                .any(|line| line.p0 == 1.0 && line.t1_rel == 123.0)
        );
        assert!(
            segments
                .iter()
                .any(|line| line.p0 == 1.1 && line.t1_rel == 600_456.0)
        );
        let mut incomplete = report.clone();
        incomplete.sell_price = 0.0;
        data.set_trade_history(Rc::new(vec![incomplete]), Default::default());
        {
            let mut state = engine.state.borrow_mut();
            let pane = &mut state.panes[0];
            let visible = data.visible_order_lines(pane, 1, &market, &live_store, 10);
            let (_, matches) = pane.report_twins.as_ref().unwrap();
            let session = visible
                .into_iter()
                .filter(|order| order.uid == matched_uid)
                .collect();
            let segments = draw_lines(session, Some(&matches.partial), epoch, data.chart_graphics);
            assert_eq!(
                segments.len(),
                1,
                "only the missing report exit comes from the session"
            );
            assert_eq!((segments[0].p0, segments[0].t1_rel), (1.1, 600_456.0));
        }
        let archive = data
            .archived_store_for_pane(1, &market)
            .expect("report entry");
        let segments = draw_lines(
            archive.market_draw_orders(&market, usize::MAX),
            None,
            epoch,
            data.chart_graphics,
        );
        assert_eq!(segments.len(), 1);
        assert_eq!((segments[0].p0, segments[0].t1_rel), (1.0, 123.0));

        data.set_trade_history(Rc::new(vec![report]), Default::default());
        drop(data);

        let span = (epoch - 20_000.0, epoch + 640_000.0);
        assert!(
            engine
                .trade_geometry_for_tests(1, Some(&[]), span)
                .1
                .is_empty()
        );
        engine.data.borrow_mut().chart_graphics.trade_history_style = TradeHistoryStyle::Marks;
        let (_, arrows, _) = engine.trade_geometry_for_tests(1, None, span);
        let expected = [(1.0, 123.0), (1.1, 600_456.0)];
        assert_eq!(arrows.len(), expected.len());
        for (price, time) in expected {
            assert!(
                arrows
                    .iter()
                    .any(|arrow| arrow.price == price && arrow.t_rel == time)
            );
        }
    });
}

/// A frozen viewer honours the trade style: the store draws in the lines style and not in marks.
///
/// Breakage: the trade window drew its lines AND both arrows of every trade whatever the popup's
/// style row said — the store was handed over in every style.
#[test]
fn a_frozen_viewer_draws_its_store_only_in_the_lines_style() {
    assert!(
        !frozen_store_drawn(false),
        "marks style: the frozen store must not draw"
    );
    assert!(
        frozen_store_drawn(true),
        "lines style: the frozen store draws"
    );
}

/// On a frozen viewer a trade outside the store keeps BOTH arrows: the store never draws its
/// exit, so the row's price alone must not count as a line. Whether the store holds the trade is
/// the caller's close-instant test — a row without a uid is stored too.
///
/// Breakage: with "other trades" on and more trades in the period than the neighbour cap, every
/// trade beyond the cap lost its exit mark — no line from the store, no arrow from the pass.
#[test]
fn a_frozen_viewer_keeps_both_arrows_for_a_trade_its_store_does_not_hold() {
    let with_uid = record(1, 7, 1_700_000_000, Some(11), false);
    let unasked = record(3, 7, 1_700_000_900, None, false);
    let mut map = HashMap::new();
    map.insert(11, lines());
    // Stored: the entry from the archive, the exit from the row.
    assert_eq!(frozen_line_ends(&with_uid, &map, false, true), (true, true));
    // Stored without a uid: no archive to ask, the exit line still comes from the row — and the
    // entry too where the row dates its placement.
    assert_eq!(frozen_line_ends(&unasked, &map, false, true), (false, true));
    assert_eq!(frozen_line_ends(&unasked, &map, true, true), (true, true));
    // Outside the store: both arrows, whatever the archive or the row holds for it.
    assert_eq!(
        frozen_line_ends(&with_uid, &map, false, false),
        (false, false)
    );
    assert_eq!(
        frozen_line_ends(&unasked, &map, true, false),
        (false, false)
    );
    // The live rule is untouched: the row's exit price alone lines the exit there.
    assert_eq!(line_ends(&unasked, &map, false), (false, true));
}

/// Time the frozen close lookup and the lines ranking at the chart's history cap.
///
/// A chart keeps 1000 durable rows and up to 500 closed orders. The twin test used to walk every
/// closed instant for every row, and the ranking sorted every askable row to keep thirty. Both
/// run on the UI thread; this probe is how those two stays are re-measured.
#[test]
#[ignore = "manual heavy-user timing probe"]
fn bench_goal_e_archived_lines() {
    use std::hint::black_box;
    use std::time::Instant;

    const ROWS: i64 = 1_000;
    const CLOSED: usize = 500;
    let live: Vec<f64> = (0..CLOSED)
        .map(|i| 1_800_000_000_000.0 + i as f64 * 30_000.0)
        .collect();
    let closes: Vec<i64> = (0..ROWS).map(|i| 1_700_000_000_000 + i * 60_000).collect();
    let start = Instant::now();
    for _ in 0..20 {
        let mut hits = 0u32;
        for close in &closes {
            if live
                .iter()
                .any(|instant| (instant - *close as f64).abs() <= super::LIVE_TWIN_TOLERANCE_MS)
            {
                hits += 1;
            }
        }
        black_box(hits);
    }
    println!(
        "goal_e_live_twin_linear_1000x500: {} ns/iter",
        start.elapsed().as_nanos() / 20
    );
    let index = super::DrawnCloseIndex::from_closes(&live);
    let start = Instant::now();
    for _ in 0..50 {
        let mut hits = 0u32;
        for close in &closes {
            if index.contains(*close) {
                hits += 1;
            }
        }
        black_box(hits);
    }
    println!(
        "goal_e_live_twin_index_1000x500: {} ns/iter",
        start.elapsed().as_nanos() / 50
    );

    let axis = ReportAxis::identity_core_local();
    let graphics = ChartGraphicsCfg::default();
    let records: Vec<_> = (0..ROWS)
        .map(|i| record(i, 1, 1_700_000_000 + i * 60, Some(i + 1), false))
        .collect();
    // The helper above stamps coin ADAUSDT. Rebuild with the neutral market the probe owns.
    let records: Vec<_> = records
        .into_iter()
        .map(|mut row| {
            row.coin = "XALPHAUSDT".into();
            row
        })
        .collect();
    let edge = 1_700_000_000_000.0 + (ROWS as f64) * 60_000.0;
    let start = Instant::now();
    for _ in 0..50 {
        black_box(rank_wanted(
            black_box(&records),
            &[(1, edge)],
            &graphics,
            &axis,
            30,
        ));
    }
    println!(
        "goal_e_rank_wanted_1000: {} ns/iter",
        start.elapsed().as_nanos() / 50
    );
    let start = Instant::now();
    for _ in 0..20 {
        black_box(archived_store(
            black_box(&records),
            &HashMap::new(),
            1,
            "XALPHAUSDT",
            &graphics,
            &axis,
        ));
    }
    println!(
        "goal_e_archived_store_1000: {} ns/iter",
        start.elapsed().as_nanos() / 20
    );
}

/// The sorted index must accept a close exactly when the linear scan would.
///
/// Rounding the 15 s window differently can make the frozen viewer duplicate a line with an arrow.
#[test]
fn drawn_close_index_matches_the_linear_scan() {
    fn linear(close: i64, live: &[f64]) -> bool {
        let close = close as f64;
        live.iter()
            .any(|instant| (instant - close).abs() <= super::LIVE_TWIN_TOLERANCE_MS)
    }

    let live = vec![
        f64::NAN,
        f64::INFINITY,
        15_000.0,
        0.0,
        -15_000.0,
        1.7e12,
        1.7e12 + 20_000.0,
        f64::NEG_INFINITY,
    ];
    let index = super::DrawnCloseIndex::from_closes(&live);
    let queries = [
        0,
        15_000,
        -15_000,
        15_001,
        -15_001,
        30_000,
        30_001,
        1,
        -1,
        1_700_000_000_000,
        1_700_000_015_000,
        1_700_000_015_001,
        1_700_000_020_000,
        1_700_000_035_000,
        1_700_000_035_001,
    ];
    for close in queries {
        assert_eq!(index.contains(close), linear(close, &live), "close {close}");
    }
}
