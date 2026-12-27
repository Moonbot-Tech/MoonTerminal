use super::*;
use crate::feed::OrderTracePoint;

#[test]
fn a_reprice_below_one_nanounit_adds_a_step() {
    let mut trace = LineTrace::default();
    assert!(trace.update(Some(1e-7), 10.0, 10.0, false));
    assert!(trace.update(Some(1.001e-7), 10.0, 20.0, false));
    assert!(!trace.update(Some(1.001e-7), 10.0, 30.0, false));
    assert_eq!(trace.steps.len(), 2);
}

/// Measures residual paths on ten synthetic cores, including long-lived line histories.
#[test]
#[ignore = "manual residual order-line scale measurement"]
fn bench_order_line_residuals() {
    let mut cores: Vec<_> = (0..10).map(|_| heavy_core_store()).collect();
    for (store, rows) in &mut cores {
        for row in rows {
            let line = &mut store.orders.get_mut(&row.uid).unwrap().lines[0];
            line.steps = (0..10_000)
                .map(|i| (1000.0 + i as f64, 100.0 + (i % 2) as f32))
                .collect();
            let trace = row.buy_trace.as_mut().unwrap();
            trace.points = (0..10_000)
                .map(|i| OrderTracePoint {
                    time_ms: 1000.0 + i as f64,
                    price: 100.0 + (i % 2) as f32,
                })
                .collect();
            line.update_server(Some(trace));
        }
    }
    for mode in [
        "membership",
        "labels",
        "draw",
        "trace unchanged",
        "trace temporary",
    ] {
        let mut samples = Vec::new();
        for iteration in 0..31 {
            let start = std::time::Instant::now();
            for (store, rows) in &mut cores {
                match mode {
                    "membership" => {
                        rows[0].job_is_done = iteration % 2 == 0;
                        std::hint::black_box(store.update(rows, 0));
                    }
                    "labels" => {
                        std::hint::black_box(
                            store
                                .iter_market("SYN007")
                                .filter(|o| o.closed_ms.is_none())
                                .count(),
                        );
                    }
                    "draw" => {
                        for market in 0..40 {
                            std::hint::black_box(
                                store.market_draw_orders(&format!("SYN{market:03}"), 50),
                            );
                        }
                    }
                    _ => {
                        for row in rows {
                            let trace = row.buy_trace.as_mut().unwrap();
                            if mode == "trace temporary" {
                                trace.tmp_point = Some(OrderTracePoint {
                                    time_ms: 100_000.0 + iteration as f64,
                                    price: 105.0,
                                });
                            }
                            std::hint::black_box(
                                store.orders.get_mut(&row.uid).unwrap().lines[0]
                                    .update_server(Some(trace)),
                            );
                        }
                    }
                }
            }
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "[bench] ten-core residual {mode}: median {:.3} ms",
            samples[15]
        );
    }
}

/// Preserves the old restart-at-one assignment as an independent chart-label oracle.
fn reference_chart_numbers(store: &OrderLineStore, rows: &[OrderRow]) -> HashMap<u64, u32> {
    let mut new_nums = HashMap::new();
    let mut fresh: Vec<&OrderRow> = rows
        .iter()
        .filter(|r| !store.orders.contains_key(&r.uid))
        .collect();
    let mut used: HashMap<&str, HashSet<u32>> = HashMap::new();
    for uid in &store.open_uids {
        if let Some(order) = store.orders.get(uid) {
            if order.chart_num > 0 {
                used.entry(order.market.as_str())
                    .or_default()
                    .insert(order.chart_num);
            }
        }
    }
    fresh.sort_by_key(|r| r.uid);
    for r in fresh {
        let set = used.entry(r.market.as_str()).or_default();
        let mut n = 1u32;
        while set.contains(&n) {
            n += 1;
        }
        set.insert(n);
        new_nums.insert(r.uid, n);
    }
    new_nums
}

/// Skipping a hole or sharing a cursor between markets would change the chart's order labels.
#[test]
fn chart_numbers_match_reference_assignment() {
    let mut store = OrderLineStore::default();
    let mut rows = bench_rows(21, 3);
    store.update(&rows, 0);
    for row in &mut rows {
        let slot = store.orders[&row.uid].chart_num;
        row.job_is_done = ![1, 2, 4, 7].contains(&slot);
    }
    store.update(&rows, 0);
    for market in 0..3 {
        let mut occupied: Vec<_> = store
            .orders
            .values()
            .filter(|o| o.market == format!("SYN{market:03}") && o.closed_ms.is_none())
            .map(|o| o.chart_num)
            .collect();
        occupied.sort_unstable();
        assert_eq!(occupied, [1, 2, 4, 7]);
    }
    for batch in 0..4 {
        let mut fresh = bench_rows(18, 3);
        for row in &mut fresh {
            row.uid += 100 + batch * 18;
            row.job_is_done = row.uid % 5 == 0;
        }
        fresh.reverse();
        rows.extend(fresh);
        let mut expected: HashMap<_, _> = store
            .orders
            .iter()
            .map(|(uid, order)| (*uid, order.chart_num))
            .collect();
        expected.extend(reference_chart_numbers(&store, &rows));
        store.update(&rows, 0);
        for (uid, chart_num) in expected {
            assert_eq!(store.orders[&uid].chart_num, chart_num, "uid {uid}");
        }
        for row in &mut rows {
            if row.uid % 4 == batch {
                row.job_is_done = true;
            }
        }
        store.update(&rows, 0);
    }
}

/// Allocating per row would leak slots and overwrite a fresh order's label; deduplicating the
/// update rows instead would lose the final closure or revival carried by its later rows.
#[test]
fn repeated_fresh_uid_reserves_one_chart_number_per_batch() {
    for terminal_rows in [
        [false, false, false, false],
        [true, false, true, false],
        [false, true, false, true],
    ] {
        let mut store = OrderLineStore::default();
        let fresh = bench_rows(3, 1);
        let mut rows = vec![fresh[1].clone()];
        for (index, terminal) in terminal_rows.into_iter().enumerate() {
            let mut row = fresh[0].clone();
            row.job_is_done = terminal;
            row.buy_price = 100.0 + index as f64;
            rows.push(row);
        }
        assert!(store.update(&rows, 0));
        assert_eq!(store.orders[&0].chart_num, 1);
        assert_eq!(store.orders[&1].chart_num, 2);
        assert_eq!(store.current_line_price(0, LineKind::Buy), Some(103.0));
        assert_eq!(store.order_state(0).unwrap().active, !terminal_rows[3]);

        let mut next_batch = vec![fresh[1].clone(), fresh[2].clone()];
        if !terminal_rows[3] {
            next_batch.push(rows.last().unwrap().clone());
        }
        assert!(store.update(&next_batch, 0));
        assert_eq!(store.orders[&0].chart_num, 1);
        assert_eq!(store.orders[&1].chart_num, 2);
        assert_eq!(
            store.orders[&2].chart_num,
            if terminal_rows[3] { 1 } else { 3 }
        );
    }
}

/// Preserves the old full-store scan and closed-ring traversal as the draw-query oracle.
fn reference_market_draw_orders<'a>(
    store: &'a OrderLineStore,
    market: &str,
    max_closed: usize,
) -> Vec<&'a RetainedOrder> {
    let mut out: Vec<&RetainedOrder> = store
        .orders
        .values()
        .filter(|o| o.market == market && o.closed_ms.is_none())
        .collect();
    let mut taken = 0usize;
    let mut seen: HashSet<u64> = HashSet::new();
    for uid in store.closed_ring.iter().rev() {
        if taken >= max_closed {
            break;
        }
        if !seen.insert(*uid) {
            continue;
        }
        if let Some(o) = store.orders.get(uid) {
            if o.closed_ms.is_some() && o.market == market {
                out.push(o);
                taken += 1;
            }
        }
    }
    out
}

/// Compares draw order and panic membership against the original retained-map scans.
fn assert_market_draw_reference(store: &OrderLineStore) {
    for market in ["SYN000", "SYN001", "SYN002", "absent"] {
        let expected_panic = store
            .orders
            .values()
            .any(|order| order.market == market && order.closed_ms.is_none() && order.panic_sell);
        assert_eq!(store.market_panic_sell(market), expected_panic, "{market}");
        for cap in [0, 1, 50, CLOSED_RING_CAP + 1] {
            let actual = store.market_draw_orders(market, cap);
            let expected = reference_market_draw_orders(store, market, cap);
            // Open map order is incidental: geometry and captions sort it by arrival before
            // drawing. Closed order is painter order and remains exact below.
            let open = |orders: &[&RetainedOrder]| {
                let mut ids: Vec<_> = orders
                    .iter()
                    .filter(|o| o.closed_ms.is_none())
                    .map(|o| o.uid)
                    .collect();
                ids.sort_unstable();
                ids
            };
            assert_eq!(open(&actual), open(&expected), "market {market}, cap {cap}");
            let sequence = |orders: &[&RetainedOrder]| {
                let mut ids: Vec<_> = orders
                    .iter()
                    .filter(|o| o.closed_ms.is_none())
                    .map(|o| (o.seq, o.uid))
                    .collect();
                ids.sort_unstable();
                ids
            };
            assert_eq!(sequence(&actual), sequence(&expected));
            let closed = |orders: &[&RetainedOrder]| {
                orders
                    .iter()
                    .filter(|o| o.closed_ms.is_some())
                    .map(|o| o.uid)
                    .collect::<Vec<_>>()
            };
            assert_eq!(closed(&actual), closed(&expected));
            assert!(
                actual
                    .iter()
                    .skip_while(|o| o.closed_ms.is_none())
                    .all(|o| o.closed_ms.is_some())
            );
        }
    }
}

/// Appended closed lines can rehash live UIDs without changing their membership. The next
/// reprice must preserve the sorted painter order and the exact closed prefix.
#[test]
fn market_draw_order_survives_archived_appends_before_a_reprice() {
    let mut store = OrderLineStore::default();
    let mut rows = bench_rows(12, 3);
    store.update(&rows, 0);
    for _ in 0..64 {
        store.append_archived(
            ArchivedOrdersInput {
                market: "SYN000",
                is_short: false,
                quantity: 1.0,
                entry_fill_ms: None,
                close_ms: 2000.0,
                exit: Some(ReportExit {
                    price: 100.0,
                    set_ms: 1000.0,
                }),
                entry: None,
                bright: false,
                strategy_id: 0,
            },
            &[],
        );
        rows[0].buy_price += 1.0;
        assert!(store.update(&rows, 0));
        assert_market_draw_reference(&store);
    }
}

/// Live retention pruning must also remove archived draw entries the old ring no longer visits.
#[test]
fn closed_draw_index_matches_ring_when_archives_and_live_evictions_mix() {
    for markets in [3, 40] {
        let mut store = OrderLineStore {
            closed_keep: 1000,
            ..Default::default()
        };
        store.append_archived(
            ArchivedOrdersInput {
                market: "SYN000",
                is_short: false,
                quantity: 1.0,
                entry_fill_ms: None,
                close_ms: 2000.0,
                exit: Some(ReportExit {
                    price: 100.0,
                    set_ms: 1000.0,
                }),
                entry: None,
                bright: false,
                strategy_id: 0,
            },
            &[],
        );
        let mut rows = bench_rows(6500, markets);
        for row in &mut rows {
            row.uid += 100;
            row.job_is_done = true;
        }
        store.update(&rows, 0);
        assert_market_draw_reference(&store);
        assert_eq!(
            store
                .closed_draw_per_market
                .values()
                .map(VecDeque::len)
                .sum::<usize>(),
            store.closed_queued.len()
        );
    }
}

/// The open-only query must never return a terminal row or miss a reopened order's labels.
#[test]
fn open_market_query_matches_retained_scan_across_transitions() {
    let (mut store, mut rows) = heavy_core_store();
    for step in 0..5 {
        rows[step].job_is_done = true;
        rows[0].job_is_done = step % 2 == 0;
        store.update(&rows, 0);
        for market in ["SYN000", "SYN001", "absent"] {
            let mut expected: Vec<_> = store
                .iter_market(market)
                .filter(|o| o.closed_ms.is_none())
                .map(|o| o.uid)
                .collect();
            let mut actual: Vec<_> = store.iter_open_market(market).map(|o| o.uid).collect();
            expected.sort_unstable();
            actual.sort_unstable();
            assert_eq!(actual, expected);
        }
    }
}

/// Frozen pre-change synchronization, including metadata changes that copied every point.
fn reference_update_server(line: &mut LineTrace, trace: Option<&OrderTrace>) -> bool {
    let Some(trace) = trace else {
        let changed = !line.server_points.is_empty()
            || line.tmp_point.is_some()
            || line.server_stop_price.is_some()
            || line.server_stop_time_ms.is_some();
        if changed {
            line.server_points.clear();
            line.tmp_point = None;
            line.server_stop_price = None;
            line.server_stop_time_ms = None;
        }
        return changed;
    };
    let tmp = trace.tmp_point.map(|p| (p.time_ms, p.price));
    let same_points = line.server_points.len() == trace.points.len()
        && line
            .server_points
            .iter()
            .zip(&trace.points)
            .all(|(held, p)| *held == (p.time_ms, p.price));
    let changed = !same_points
        || line.tmp_point != tmp
        || line.server_stop_price != trace.stop_price
        || line.server_stop_time_ms != trace.stop_time_ms;
    if changed {
        line.server_points = trace.points.iter().map(|p| (p.time_ms, p.price)).collect();
        line.tmp_point = tmp;
        line.server_stop_price = trace.stop_price;
        line.server_stop_time_ms = trace.stop_time_ms;
    }
    changed
}

/// Assuming a committed prefix can never change would miss corrected points, shrinking traces,
/// and clock rebases. Metadata-only changes must still publish the same revision and values.
#[test]
fn server_tail_sync_matches_frozen_full_copy() {
    let mut held = LineTrace::default();
    let mut reference = LineTrace::default();
    let mut trace = OrderTrace::default();
    for step in 0..30 {
        match step % 7 {
            0 | 1 => trace.points.push(OrderTracePoint {
                time_ms: 1000.0 + step as f64,
                price: 100.0 + step as f32,
            }),
            2 => {
                trace.tmp_point = Some(OrderTracePoint {
                    time_ms: 2000.0 + step as f64,
                    price: 102.0,
                })
            }
            3 => trace.points[0].time_ms += 15.0,
            4 => {
                trace.stop_price = Some(99.0);
                trace.stop_time_ms = Some(1800.0 + step as f64);
            }
            5 => {
                trace.points.pop();
            }
            _ => {}
        }
        for input in [Some(&trace), Some(&trace), None, Some(&trace)] {
            assert_eq!(
                held.update_server(input),
                reference_update_server(&mut reference, input)
            );
            assert_eq!(held.server_points, reference.server_points);
            assert_eq!(held.tmp_point, reference.tmp_point);
            assert_eq!(held.server_stop_price, reference.server_stop_price);
            assert_eq!(held.server_stop_time_ms, reference.server_stop_time_ms);
        }
    }
}

/// A 24-hour line at one reprice every 5 seconds has 17,281 distinct knots. Equal and
/// jitter-only updates already compact losslessly; genuine knots remain drawable after a pan.
#[test]
#[ignore = "manual retained-history memory measurement"]
fn bench_day_of_order_reprices() {
    let mut line = LineTrace::default();
    for step in 0..=17_280 {
        let price = 100.0 + (step % 2) as f32;
        let time = 1000.0 + step as f64 * 5000.0;
        assert!(line.update(Some(price), 1000.0, time, false));
        assert!(!line.update(Some(price), 1000.0, time, false));
    }
    assert_eq!(line.steps.len(), 17_281);
    println!(
        "[bench] 24h reprice line: steps={} logical_bytes={} allocated_bytes={} seven_lines_bytes={}",
        line.steps.len(),
        line.steps.len() * std::mem::size_of::<(f64, f32)>(),
        line.steps.capacity() * std::mem::size_of::<(f64, f32)>(),
        7 * line.steps.capacity() * std::mem::size_of::<(f64, f32)>()
    );
}

/// Counterbalanced same-store controls isolate query and trace-copy gains from machine load.
#[test]
#[ignore = "manual paired residual measurement"]
fn bench_order_line_paired_controls() {
    let (mut store, _) = heavy_core_store();
    let trace = OrderTrace {
        points: (0..17_281)
            .map(|step| OrderTracePoint {
                time_ms: 1000.0 + step as f64 * 5000.0,
                price: 100.0 + (step % 2) as f32,
            })
            .collect(),
        ..Default::default()
    };
    let mut lines = [LineTrace::default(), LineTrace::default()];
    for line in &mut lines {
        line.update_server(Some(&trace));
    }
    for mode in [
        "index membership",
        "draw",
        "labels",
        "trace temporary",
        "trace append",
    ] {
        let mut samples: [Vec<f64>; 2] = Default::default();
        let mut traces = [trace.clone(), trace.clone()];
        for iteration in 0..31 {
            for pass in 0..2 {
                let legacy = (iteration + pass) % 2;
                traces[legacy].tmp_point = Some(OrderTracePoint {
                    time_ms: 90_000_000.0 + iteration as f64,
                    price: 102.0,
                });
                if mode == "trace append" {
                    traces[legacy].points.push(OrderTracePoint {
                        time_ms: 90_000_000.0 + iteration as f64,
                        price: 103.0,
                    });
                }
                let start = std::time::Instant::now();
                for _ in 0..10 {
                    match mode {
                        "index membership" => {
                            if legacy == 1 {
                                store.open_by_market.clear();
                                for order in store.orders.values().filter(|o| o.closed_ms.is_none())
                                {
                                    store
                                        .open_by_market
                                        .entry(order.market.clone())
                                        .or_default()
                                        .push(order.uid);
                                }
                            } else {
                                // A remove plus reinsert is conservative: either individual
                                // closure or revival needs only one of these operations.
                                OrderLineStore::remove_open_uid(
                                    &mut store.open_by_market,
                                    "SYN007",
                                    7,
                                );
                                store.open_by_market.get_mut("SYN007").unwrap().push(7);
                            }
                        }
                        "draw" => {
                            for market in 0..40 {
                                let name = format!("SYN{market:03}");
                                if legacy == 1 {
                                    std::hint::black_box(reference_market_draw_orders(
                                        &store, &name, 50,
                                    ));
                                } else {
                                    std::hint::black_box(store.market_draw_orders(&name, 50));
                                }
                            }
                        }
                        "labels" => {
                            for _ in 0..40 {
                                if legacy == 1 {
                                    std::hint::black_box(
                                        store
                                            .iter_market("SYN007")
                                            .filter(|o| o.closed_ms.is_none())
                                            .count(),
                                    );
                                } else {
                                    std::hint::black_box(store.iter_open_market("SYN007").count());
                                }
                            }
                        }
                        _ => {
                            traces[legacy].tmp_point.as_mut().unwrap().time_ms += 1.0;
                            if legacy == 1 {
                                std::hint::black_box(reference_update_server(
                                    &mut lines[legacy],
                                    Some(&traces[legacy]),
                                ));
                            } else {
                                std::hint::black_box(
                                    lines[legacy].update_server(Some(&traces[legacy])),
                                );
                            }
                        }
                    }
                }
                samples[legacy].push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        for arm in &mut samples {
            arm.sort_by(f64::total_cmp);
        }
        println!(
            "[bench] paired {mode}: before {:.3} ms after {:.3} ms",
            samples[1][15], samples[0][15]
        );
    }
}

/// Trace, label and excluded-line edits must retain the current-price range; changing or disabling
/// any contributing price must refresh it, including after closure and revival.
#[test]
fn auto_fit_tracks_current_prices_without_using_trace_or_label_values() {
    let mut store = OrderLineStore::default();
    let mut row = order(1);
    row.buy_price = 100.0;
    row.sell_price = 110.0;
    row.filled = true;
    row.stop_loss = Some(95.0);
    row.trailing = Some(96.0);
    row.vstop = Some(97.0);
    store.update(std::slice::from_ref(&row), 0);
    assert_eq!(store.auto_fit_range(&row.market), Some((95.0, 110.0)));
    row.buy_trace = Some(OrderTrace {
        points: vec![OrderTracePoint {
            time_ms: 1000.0,
            price: 900.0,
        }],
        ..OrderTrace::default()
    });
    row.size += 10.0;
    row.take_profit = Some(1000.0);
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.auto_fit_range(&row.market), Some((95.0, 110.0)));
    for (stop, trailing, vstop, expected) in [
        (None, Some(96.0), Some(97.0), (96.0, 110.0)),
        (None, None, Some(97.0), (97.0, 110.0)),
        (None, None, None, (100.0, 110.0)),
    ] {
        row.stop_loss = stop;
        row.trailing = trailing;
        row.vstop = vstop;
        assert!(store.update(std::slice::from_ref(&row), 0));
        assert_eq!(store.auto_fit_range(&row.market), Some(expected));
    }
    row.sell_price = 120.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.auto_fit_range(&row.market), Some((100.0, 120.0)));
    row.job_is_done = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.auto_fit_range(&row.market), None);
    row.job_is_done = false;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.auto_fit_range(&row.market), Some((100.0, 120.0)));
}

/// Missing index maintenance on insertion, closure, or revival would hide chart lines or stale panic state.
#[test]
fn market_draw_orders_matches_reference() {
    let mut store = OrderLineStore::default();
    let mut rows = bench_rows(12, 3);
    rows[0].panic_sell = true;
    rows[1].panic_sell = true;
    rows[0].job_is_done = true;
    store.update(&rows, 0);
    assert_market_draw_reference(&store);

    // Price/trace-only batches reuse membership, retaining the exact original map order.
    rows[2].buy_price += 1.0;
    rows[2].buy_trace = Some(OrderTrace {
        points: vec![OrderTracePoint {
            time_ms: 1000.0,
            price: 102.0,
        }],
        ..OrderTrace::default()
    });
    assert!(store.update(&rows, 0));
    assert_market_draw_reference(&store);

    rows[1].job_is_done = true;
    store.update(&rows, 0);
    assert_market_draw_reference(&store);

    let missing = rows.remove(2);
    store.orders.get_mut(&missing.uid).unwrap().last_seen_ms -= CLOSE_GRACE_MS + 1.0;
    store.update(&rows, 0);
    assert_eq!(
        store.order_state(missing.uid).unwrap().closed_reason,
        Some(OrderCloseReason::BackstopMissing)
    );
    assert_market_draw_reference(&store);

    rows[0].job_is_done = false;
    rows[1].job_is_done = false;
    rows.push(missing);
    store.update(&rows, 0);
    assert_market_draw_reference(&store);
    for row in rows.iter_mut().filter(|r| r.uid < 3) {
        row.job_is_done = true;
    }
    store.update(&rows, 0);
    assert_market_draw_reference(&store);

    // The final row revives this UID before closure cleanup.
    rows[0].job_is_done = false;
    store.update(&rows, 0);
    assert_market_draw_reference(&store);
    rows[0].job_is_done = true;
    let mut revived = rows[0].clone();
    revived.job_is_done = false;
    rows.push(revived);
    store.update(&rows, 0);
    assert!(store.order_state(0).unwrap().active);
    assert_market_draw_reference(&store);
    rows.pop();

    let mut terminal = bench_rows(CLOSED_RING_CAP as u64 + 1, 3);
    for row in &mut terminal {
        row.uid += 100;
        row.job_is_done = true;
    }
    rows.extend(terminal);
    store.update(&rows, 0);
    assert_eq!(store.closed_ring.len(), CLOSED_RING_CAP);
    assert!(!store.knows(0));
    assert_market_draw_reference(&store);
}

/// Generates seeded synthetic rows using the existing order constructor.
fn bench_rows(count: u64, markets: u64) -> Vec<OrderRow> {
    let mut seed = 0x1234_abcd_u64;
    (0..count)
        .map(|uid| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut row = order(uid);
            row.market = format!("SYN{:03}", uid % markets);
            row.market_display = row.market.clone();
            row.coin = "SYN".into();
            row.strat = "synthetic".into();
            row.buy_price = 100.0 + (seed % 1000) as f64 / 100.0;
            row.price = row.buy_price as f32;
            row
        })
        .collect()
}

/// Measures first-snapshot chart-number assignment with one dense and many small markets.
#[test]
#[ignore]
fn bench_first_snapshot_chart_numbers() {
    for (count, markets, label) in [(5000, 1, "5k one market"), (5100, 300, "300 markets x 17")] {
        let rows = bench_rows(count, markets);
        let mut samples = Vec::new();
        for _ in 0..50 {
            let mut store = OrderLineStore::default();
            let start = std::time::Instant::now();
            std::hint::black_box(store.update(std::hint::black_box(&rows), 0));
            samples.push(start.elapsed().as_micros());
            std::hint::black_box(store);
        }
        samples.sort_unstable();
        println!(
            "[bench] B2 first_snapshot {label}: median {} us",
            samples[25]
        );
    }
}

/// Measures each draw query over 5k open rows and a 5k retained closed ring.
#[test]
#[ignore]
fn bench_market_draw_orders_10k() {
    let mut rows = bench_rows(10000, 300);
    let mut store = OrderLineStore::default();
    store.update(&rows, 0);
    for row in &mut rows[5000..] {
        row.job_is_done = true;
    }
    store.update(&rows, 0);
    assert_eq!(store.open_uids.len(), 5000);
    assert_eq!(store.closed_ring.len(), 5000);
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start = std::time::Instant::now();
        for market in 0..300 {
            let name = format!("SYN{market:03}");
            std::hint::black_box(store.market_draw_orders(std::hint::black_box(&name), 50));
        }
        samples.push(start.elapsed().as_secs_f64() * 1_000_000.0 / 300.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] B3 market_draw_orders 10k max_closed=50: median {:.3} us/call",
        samples[25]
    );
}

fn order(uid: u64) -> OrderRow {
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
        price: 60_000.0,
        fill_pct: 0.0,
        strat: "test".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid,
        target: uid.into(),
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
        buy_trace: None,
        sell_trace: None,
    }
}

/// First step time of one retained line, which is where the chart starts drawing it.
fn line_start(store: &OrderLineStore, uid: u64, kind: LineKind) -> f64 {
    store
        .orders
        .get(&uid)
        .expect("retained order must exist")
        .lines[kind as usize]
        .steps
        .first()
        .expect("line must have a first step")
        .0
}

/// A filled order holding a position, with the leg times a live core supplies.
fn filled_order(uid: u64, now: f64) -> OrderRow {
    let mut r = order(uid);
    r.create_time_ms = now - 600_000.0;
    r.entry_fill_time_ms = now - 400_000.0;
    r.sell_create_time_ms = now - 300_000.0;
    r.filled = true;
    r.fill_pct = 100.0;
    r.sell_price = 61_000.0;
    r.stop_loss = Some(59_000.0);
    r
}

/// Closing before the local clock catches up must keep the trade on its wire times.
#[test]
fn lagging_local_clock_keeps_the_wire_fill_and_close() {
    let mut store = OrderLineStore::default();
    let local_now = now_unix_ms();
    let core_now = local_now + 5_000.0;
    let mut row = filled_order(77, core_now);
    row.create_time_ms = core_now - 60_000.0;
    row.entry_fill_time_ms = core_now - 1_000.0;
    row.sell_create_time_ms = core_now - 1_000.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    row.job_is_done = true;
    row.exit_close_time_ms = core_now;
    assert!(store.update(std::slice::from_ref(&row), 0));

    let order = &store.orders[&77];
    assert_eq!(order.entry_fill_ms, Some(row.entry_fill_time_ms));
    assert_eq!(order.closed_ms, Some(core_now));
    assert!(order.closed_store_ms.unwrap() < core_now);
}

/// A late wire close replaces local receipt time without reopening or reinserting the order.
#[test]
fn terminal_order_replaces_the_receipt_fallback_when_the_wire_close_arrives() {
    let mut store = OrderLineStore::default();
    let now = now_unix_ms();
    let mut row = filled_order(77, now);
    row.job_is_done = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    let initial = store.order_state(77).unwrap();
    assert_eq!(store.orders[&77].closed_ms, initial.closed_store_ms);

    row.exit_close_time_ms = now - 1_000.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.orders[&77].closed_ms, Some(now - 1_000.0));
    assert_eq!(store.order_state(77).unwrap(), initial);
    assert_eq!(store.market_draw_orders("BTCUSDT", 10).len(), 1);
}

/// An explicit close after the missing-order backstop must activate terminal wire endpoints.
#[test]
fn terminal_row_supersedes_an_inferred_close() {
    let now = now_unix_ms();
    for wire_close in [0.0, now + 5_000.0] {
        let mut store = OrderLineStore::default();
        let mut row = filled_order(77, now);
        row.entry_fill_time_ms = now + 4_000.0;
        assert!(store.update(std::slice::from_ref(&row), 0));
        store.orders.get_mut(&77).unwrap().last_seen_ms -= CLOSE_GRACE_MS + 1.0;
        assert!(store.update(&[], 0));
        let inferred = store.order_state(77).unwrap();
        assert_eq!(
            inferred.closed_reason,
            Some(OrderCloseReason::BackstopMissing)
        );
        let inferred_end = store.orders[&77].closed_ms.unwrap();

        row.job_is_done = true;
        row.exit_close_time_ms = wire_close;
        let before_terminal = now_unix_ms();
        assert!(store.update(std::slice::from_ref(&row), 0));
        let after_terminal = now_unix_ms();
        let explicit = store.order_state(77).unwrap();
        assert_eq!(explicit.closed_reason, Some(OrderCloseReason::Filled));
        assert_eq!(explicit.closed_rev, inferred.closed_rev);
        assert_eq!(store.market_draw_orders("BTCUSDT", 10).len(), 1);
        assert_eq!(
            store.orders[&77].entry_fill_ms,
            Some(row.entry_fill_time_ms)
        );
        let explicit_end = store.orders[&77].closed_ms.unwrap();
        assert!(explicit_end > inferred_end);
        if wire_close > 0.0 {
            assert_eq!(explicit_end, wire_close);
        } else {
            assert!((before_terminal..=after_terminal).contains(&explicit_end));
        }
    }
}

#[test]
fn missing_order_does_not_close_without_terminal_status_or_backstop_grace() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[order(42)], 0));

    assert!(!store.update(&[], 0));

    let state = store.order_state(42).expect("retained order must stay");
    assert_eq!(state.closed_reason, None);
    assert!(state.closed_store_ms.is_none());
    assert!(state.closed_rev.is_none());
    assert!(state.active);
}

#[test]
fn terminal_status_closes_order_immediately() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[order(42)], 0));

    let mut done = order(42);
    done.job_is_done = true;
    assert!(store.update(&[done], 0));

    let state = store.order_state(42).expect("retained order must stay");
    assert_eq!(state.closed_reason, Some(OrderCloseReason::Cancel));
    assert!(state.closed_store_ms.is_some());
    assert!(state.closed_rev.is_some());
    assert!(!state.active);
}

/// `order_lines.rs:update` omitting batch removal from `open_uids` would leave a terminal order in
/// auto-fit and prevent its line from disappearing until retained-history eviction.
#[test]
fn terminal_order_leaves_auto_fit_and_revival_restores_it() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[order(42)], 0));
    assert_eq!(store.auto_fit_range("BTCUSDT"), Some((60_000.0, 60_000.0)));

    let mut done = order(42);
    done.job_is_done = true;
    assert!(store.update(&[done], 0));
    assert_eq!(store.auto_fit_range("BTCUSDT"), None);

    assert!(store.update(&[order(42)], 0));
    assert_eq!(store.auto_fit_range("BTCUSDT"), Some((60_000.0, 60_000.0)));
}

/// Removing a revived UID during batch cleanup loses auto-fit, reuses its label slot, and
/// prevents the missing-order backstop from ever closing it. Duplicate revival entries must
/// also not survive when a UID closes and reopens several times in one batch.
#[test]
fn close_and_revive_batch_preserves_open_order_services() {
    for initially_open in [false, true] {
        let mut store = OrderLineStore::default();
        let mut active = bench_rows(1, 1).pop().unwrap();
        active.buy_price = 100.0;
        active.filled = true;
        active.fill_pct = 100.0;
        active.sell_price = 110.0;
        active.stop_loss = Some(90.0);
        assert!(store.update(std::slice::from_ref(&active), 0));
        let mut closed = active.clone();
        closed.job_is_done = true;
        if !initially_open {
            assert!(store.update(std::slice::from_ref(&closed), 0));
        }
        assert!(store.update(&[closed.clone(), active.clone(), closed, active.clone()], 0,));
        let state = store.order_state(active.uid).unwrap();
        assert!(state.active);
        assert_eq!(state.closed_reason, None);
        assert_eq!(state.closed_store_ms, None);
        assert_eq!(state.closed_rev, None);
        assert_eq!(store.open_uids, [active.uid]);
        assert_eq!(store.auto_fit_range("SYN000"), Some((90.0, 110.0)));
        assert_eq!(store.orders[&active.uid].chart_num, 1);

        let mut fresh = active.clone();
        fresh.uid = 1;
        assert!(store.update(&[active.clone(), fresh.clone()], 0));
        assert_eq!(store.orders[&active.uid].chart_num, 1);
        assert_eq!(store.orders[&fresh.uid].chart_num, 2);

        store.orders.get_mut(&active.uid).unwrap().last_seen_ms -= CLOSE_GRACE_MS + 1.0;
        assert!(store.update(&[fresh], 0));
        let state = store.order_state(active.uid).unwrap();
        assert!(!state.active);
        assert_eq!(state.closed_reason, Some(OrderCloseReason::BackstopMissing));
        assert!(state.closed_rev.is_some());
    }
}

/// Keeping every UID that revived at any point would retain a slot and auto-fit range even
/// when the last row closes it; final-terminal batches must still release both.
#[test]
fn revived_order_ending_batch_closed_releases_open_order_services() {
    let mut store = OrderLineStore::default();
    let active = bench_rows(1, 1).pop().unwrap();
    assert!(store.update(std::slice::from_ref(&active), 0));
    let mut closed = active.clone();
    closed.job_is_done = true;
    assert!(store.update(&[closed.clone(), active, closed], 0));
    let state = store.order_state(0).unwrap();
    assert!(!state.active);
    assert_eq!(state.closed_reason, Some(OrderCloseReason::Cancel));
    assert_eq!(state.closed_rev, Some(store.rev));
    assert!(store.open_uids.is_empty());
    assert_eq!(store.auto_fit_range("SYN000"), None);
    let mut fresh = bench_rows(1, 1).pop().unwrap();
    fresh.uid = 1;
    assert!(store.update(&[fresh], 0));
    assert_eq!(store.orders[&1].chart_num, 1);
}

/// `order_lines.rs:update` marking every open UID as seen without comparing snapshot generations
/// would keep an order missing beyond the grace period visible forever.
#[test]
fn missing_order_closes_after_backstop_grace() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[order(42)], 0));
    store
        .orders
        .get_mut(&42)
        .expect("retained order must exist")
        .last_seen_ms -= CLOSE_GRACE_MS + 1.0;

    assert!(store.update(&[], 0));

    let state = store.order_state(42).expect("retained order must stay");
    assert_eq!(state.closed_reason, Some(OrderCloseReason::BackstopMissing));
    assert!(!state.active);
    assert_eq!(store.auto_fit_range("BTCUSDT"), None);
}

/// `order_lines.rs:update` counting closed UIDs as used chart slots would make labels grow with
/// retained history instead of reusing the smallest available number for a new open order.
#[test]
fn new_order_reuses_the_smallest_slot_released_by_a_terminal_order() {
    let mut store = OrderLineStore::default();
    assert!(store.update(&[order(20), order(10)], 0));
    assert_eq!(
        store
            .orders
            .get(&10)
            .expect("first order must exist")
            .chart_num,
        1
    );
    assert_eq!(
        store
            .orders
            .get(&20)
            .expect("second order must exist")
            .chart_num,
        2
    );

    let mut done = order(10);
    done.job_is_done = true;
    assert!(store.update(&[order(20), done], 0));
    assert!(store.update(&[order(20), order(30)], 0));

    assert_eq!(
        store
            .orders
            .get(&30)
            .expect("replacement order must exist")
            .chart_num,
        1
    );
}

/// `order_lines.rs:update` starting the exit line at the local clock dated the sell of every
/// position older than the process to the terminal's launch, while its entry stayed correct.
#[test]
fn sell_and_stop_lines_start_at_their_wire_times() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    assert!(store.update(&[filled_order(42, now)], 0));

    assert_eq!(line_start(&store, 42, LineKind::Buy), now - 600_000.0);
    assert_eq!(line_start(&store, 42, LineKind::Sell), now - 300_000.0);
    assert_eq!(line_start(&store, 42, LineKind::Stop), now - 400_000.0);
}

/// An entry leg reporting no close time — a position inherited without a buy leg — still must not
/// drop its stop line onto the local clock while the exit leg knows when the position opened.
#[test]
fn stop_line_falls_back_to_the_exit_leg_when_the_fill_time_is_absent() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    let mut r = filled_order(42, now);
    r.entry_fill_time_ms = 0.0;
    assert!(store.update(&[r], 0));

    assert_eq!(line_start(&store, 42, LineKind::Stop), now - 300_000.0);
}

/// With no wire time at all the lines keep their previous behaviour — start here and now — rather
/// than collapsing onto the epoch and stretching a line across the whole chart.
#[test]
fn lines_without_wire_times_start_at_the_local_clock() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    let mut r = filled_order(42, now);
    r.entry_fill_time_ms = 0.0;
    r.sell_create_time_ms = 0.0;
    assert!(store.update(&[r], 0));

    for kind in [LineKind::Sell, LineKind::Stop] {
        let start = line_start(&store, 42, kind);
        assert!(
            start >= now && start - now < 60_000.0,
            "{kind:?} line must start at the local clock, got {start} against {now}"
        );
    }
}

/// An order the core dates not at all — a sale from an already-held asset, which has no buy leg —
/// falls back to the local clock for its own creation. Using that fallback as the floor for the
/// other lines would re-anchor the exit to the terminal's launch, which is the whole defect.
#[test]
fn an_order_without_a_creation_time_still_dates_its_exit_from_the_wire() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    let mut r = filled_order(42, now);
    r.create_time_ms = 0.0;
    r.entry_fill_time_ms = 0.0;
    assert!(store.update(&[r], 0));

    assert_eq!(line_start(&store, 42, LineKind::Sell), now - 300_000.0);
}

/// The fill is when a protective line came into existence, so it outranks the exit leg's creation
/// even when the exit was placed first. Anchoring a stop to the earlier of the two would draw it
/// across a window in which it did not exist.
#[test]
fn the_fill_outranks_the_exit_leg_for_the_stop_lines() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    let mut r = filled_order(42, now);
    r.sell_create_time_ms = now - 500_000.0;
    assert!(store.update(&[r], 0));

    assert_eq!(line_start(&store, 42, LineKind::Stop), now - 400_000.0);
    assert_eq!(line_start(&store, 42, LineKind::Sell), now - 500_000.0);
}

/// A first batch whose wire create time is AHEAD of the local clock is folded to `now_ms` by
/// `wire_line_start` — a stand-in, not a real wire time. A later adoption re-derives `create_ms`
/// from the corrected row and REBASES `steps[0]` onto that start.
///
/// `order_lines.rs:LineTrace::update` ignoring the `rebase` flag leaves the entry mark at the
/// folded stand-in; delta-shifting that stand-in (`folded + (0 - 2h)`) lands it two hours LEFT of
/// the candles, which is the reviewed failure `shift_wire_times` produced.
#[test]
fn a_folded_first_step_is_rebased_from_the_re_derived_start() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut folded = order(42);
    folded.create_time_ms = now1 + 500_000.0;
    assert!(store.update(&[folded], 0));
    let folded_create_ms = store.orders.get(&42).unwrap().create_ms;
    let folded_step0 = line_start(&store, 42, LineKind::Buy);
    assert!(
        (folded_create_ms - now1).abs() < 1_000.0,
        "a future wire time must fold to now, not read as-is"
    );
    assert!(
        (folded_step0 - folded_create_ms).abs() < 1.0,
        "the entry line's first step is the folded stand-in"
    );

    let mut corrected = order(42);
    let real_create_ms = now1 - 300_000.0;
    corrected.create_time_ms = real_create_ms;
    assert!(store.update(&[corrected], 1));

    let after_create = store.orders.get(&42).unwrap().create_ms;
    let after_step0 = line_start(&store, 42, LineKind::Buy);
    let shifted_stand_in = folded_step0 - 7_200_000.0;
    assert!(
        (after_create - real_create_ms).abs() < 1.0,
        "create_ms must re-derive from the corrected row, got {after_create}"
    );
    assert!(
        (after_step0 - real_create_ms).abs() < 1.0,
        "steps[0] must rebase onto the re-derived start, not stay folded, got {after_step0}"
    );
    assert!(
        (after_step0 - shifted_stand_in).abs() > 1_000.0,
        "must not land on folded + delta ({shifted_stand_in})"
    );
}

/// HIGH 2's pin: `wire_line_start` may fold a wire time that reads AHEAD of the local clock to
/// `now_ms` — a stand-in, not a real wire time. `shift_wire_times` no longer touches `create_ms` at
/// all; instead `update` RE-DERIVES it from each order's own row whenever its correction generation
/// is stale, so a later batch carrying the real (un-folded) time replaces the stand-in outright
/// rather than moving it by some delta that has no meaning for a value that was never a wire time.
#[test]
fn a_folded_start_is_re_derived_not_delta_shifted() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut folded = order(42);
    folded.create_time_ms = now1 + 500_000.0;
    assert!(store.update(&[folded], 0));
    let folded_create_ms = store.orders.get(&42).unwrap().create_ms;
    assert!(
        (folded_create_ms - now1).abs() < 1_000.0,
        "a future wire time must fold to now, not read as-is"
    );

    // The estimate is adopted (generation bumps to 1) and this order's row reappears carrying the
    // CORRECTED, un-folded wire time.
    let mut corrected = order(42);
    let real_create_ms = now1 - 300_000.0;
    corrected.create_time_ms = real_create_ms;
    assert!(store.update(&[corrected], 1));

    let after = store.orders.get(&42).unwrap().create_ms;
    assert!(
        (after - real_create_ms).abs() < 1.0,
        "must re-derive from the row rather than delta-shift the folded stand-in, got {after}"
    );
}

/// #1661: a core whose clock LEADS the local one ships a live fill dated ahead of `now`, so the
/// take, the stop and the exit line are first drawn from a fold — the moment the terminal saw
/// them. The entry fill mark moves onto the wire fill once the local clock reaches it; the lines
/// must move with it, or they start in empty space beside the mark. Measured on a live core on
/// 2026-12-11: every fill arrived 0.35 s ahead of the local clock, so this is every live fill there.
///
/// The second batch stands in for the clock catching up: the store sees nothing but the wire time
/// against `now`, so a wire time that is no longer ahead is what "settled" looks like to it.
/// `order_lines.rs:update_rows` handing `stale_correction` alone to `LineTrace::update` again
/// leaves every one of these starts on the stand-in.
#[test]
fn a_folded_fill_start_settles_onto_the_wire_fill_with_the_mark() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut row = filled_order(42, now1);
    row.ts_on = true;
    row.take_profit = Some(63_000.0);
    row.entry_fill_time_ms = now1 + 500_000.0;
    row.sell_create_time_ms = now1 + 500_010.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    let stand_in = store.orders[&42]
        .entry_fill_ms
        .expect("a filled order carries a mark");
    assert!(
        (stand_in - now1).abs() < 1_000.0,
        "a fill ahead of the local clock folds to now"
    );
    for kind in [LineKind::Stop, LineKind::TakeProfit, LineKind::Sell] {
        assert!(
            (line_start(&store, 42, kind) - now1).abs() < 1_000.0,
            "{kind:?} is first drawn on the fold"
        );
    }

    let fill = now1 - 100_000.0;
    row.entry_fill_time_ms = fill;
    row.sell_create_time_ms = fill + 10.0;
    assert!(store.update(std::slice::from_ref(&row), 0));

    assert_eq!(
        store.orders[&42].entry_fill_ms,
        Some(fill),
        "the mark settles"
    );
    assert_eq!(line_start(&store, 42, LineKind::Stop), fill);
    assert_eq!(line_start(&store, 42, LineKind::TakeProfit), fill);
    assert_eq!(line_start(&store, 42, LineKind::Sell), fill + 10.0);
    assert!(
        !store.update(std::slice::from_ref(&row), 0),
        "a settled start moves once, not on every batch"
    );
}

/// The entry line's start is the order's creation, folded the same way when the core clock leads,
/// and settled the same way: `create_ms` and the Buy line's first step move onto the wire creation
/// once it is no longer ahead. `order_lines.rs:update_rows` re-deriving `create_ms` only on a
/// generation change leaves the entry line starting where it was first drawn.
#[test]
fn a_folded_creation_settles_onto_the_wire_creation() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut row = order(42);
    row.create_time_ms = now1 + 500_000.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert!((store.orders[&42].create_ms - now1).abs() < 1_000.0);

    let create = now1 - 300_000.0;
    row.create_time_ms = create;
    assert!(store.update(std::slice::from_ref(&row), 0));

    assert_eq!(store.orders[&42].create_ms, create);
    assert_eq!(line_start(&store, 42, LineKind::Buy), create);
}

/// A start that is STILL folded keeps the first stand-in rather than following `now` batch after
/// batch: following it would rebuild the market's geometry on every batch for as long as the lead
/// lasts. `order_lines.rs:update_rows` passing `rebase = true` for a folded start fails this.
#[test]
fn a_start_still_folded_keeps_its_first_stand_in() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut row = filled_order(42, now1);
    row.create_time_ms = now1 + 400_000.0;
    row.entry_fill_time_ms = now1 + 500_000.0;
    row.sell_create_time_ms = now1 + 500_010.0;
    assert!(store.update(std::slice::from_ref(&row), 0));
    let first = line_start(&store, 42, LineKind::Stop);
    let create = store.orders[&42].create_ms;
    std::thread::sleep(std::time::Duration::from_millis(5));

    assert!(!store.update(std::slice::from_ref(&row), 0));
    assert_eq!(line_start(&store, 42, LineKind::Stop), first);
    assert_eq!(store.orders[&42].create_ms, create);
}

/// A reprice recorded while the start was still folded sits at a local time the settled wire
/// start can exceed. The first step then stops at that reprice instead of passing it, or the
/// staircase would run backwards. `order_lines.rs:LineTrace::update` dropping its bound by
/// `steps[1]` fails this.
#[test]
fn a_settled_start_never_passes_the_lines_second_step() {
    let mut store = OrderLineStore::default();
    let now1 = now_unix_ms();
    let mut row = filled_order(42, now1);
    row.entry_fill_time_ms = now1 + 500_000.0;
    row.trailing = Some(59_500.0);
    assert!(store.update(std::slice::from_ref(&row), 0));
    row.trailing = Some(59_600.0);
    assert!(store.update(std::slice::from_ref(&row), 0));
    std::thread::sleep(std::time::Duration::from_millis(20));

    row.entry_fill_time_ms = now_unix_ms();
    assert!(store.update(std::slice::from_ref(&row), 0));

    let steps = &store.orders[&42].lines[LineKind::Trailing as usize].steps;
    assert_eq!(steps.len(), 2);
    assert!(
        row.entry_fill_time_ms > steps[1].0,
        "the settled fill is past the reprice"
    );
    assert_eq!(
        steps[0].0, steps[1].0,
        "the first step stops at the reprice rather than passing it"
    );
}

/// A trade that closes before the local clock reaches the times the core stamped ahead of it may
/// leave the snapshot before any later batch could settle a fold, so a terminal row derives its
/// starts from the raw wire, as its entry fill mark already does. `order_lines.rs:update_rows`
/// bounding a terminal row's starts by `now_ms` again leaves the exit line beside the mark.
#[test]
fn a_terminal_row_starts_its_lines_on_the_raw_wire_times() {
    let mut store = OrderLineStore::default();
    let local_now = now_unix_ms();
    let core_now = local_now + 300_000.0;
    let mut row = filled_order(77, core_now);
    row.job_is_done = true;
    row.exit_close_time_ms = core_now;
    assert!(store.update(std::slice::from_ref(&row), 0));

    let order = &store.orders[&77];
    assert_eq!(order.create_ms, row.create_time_ms);
    assert_eq!(order.entry_fill_ms, Some(row.entry_fill_time_ms));
    assert_eq!(
        line_start(&store, 77, LineKind::Sell),
        row.sell_create_time_ms
    );
}

/// An order cancelled inside the lead window, with no close on the wire, closes at receipt — which
/// its wire creation can still be after. `order_lines.rs:update_rows` closing at plain `now_ms`
/// ends the order before it began.
#[test]
fn an_undated_close_never_precedes_the_creation() {
    let mut store = OrderLineStore::default();
    let mut row = order(77);
    row.create_time_ms = now_unix_ms() + 300_000.0;
    row.job_is_done = true;
    assert!(store.update(std::slice::from_ref(&row), 0));

    let order = &store.orders[&77];
    assert!(order.closed_ms.unwrap() >= order.create_ms);
}

/// The core initialises both legs of a new worker with a placeholder dated one day before it
/// started, and an exit leg that was never placed keeps it. An entry cancelled with no fill must
/// end where its entry leg closed. `order_lines.rs:update_rows` reading the exit leg's close for
/// every order ends the line a day before it began, a straight stick across the whole day.
#[test]
fn an_unfilled_cancel_ends_on_the_entry_close_not_on_the_unplaced_exit_leg() {
    let now = now_unix_ms();
    let placeholder = now - 86_400_000.0 - 5_000.0;
    let mut row = order(77);
    row.create_time_ms = now - 5_000.0;
    row.entry_fill_time_ms = now - 1_000.0;
    row.sell_create_time_ms = placeholder;
    row.exit_close_time_ms = placeholder;
    row.job_is_done = true;
    let mut store = OrderLineStore::default();
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.orders[&77].closed_ms, Some(now - 1_000.0));

    // An entry that never reached the exchange keeps the placeholder on both legs: no wire time is
    // left to end it, so it closes at receipt, after its creation.
    row.entry_fill_time_ms = placeholder;
    let mut store = OrderLineStore::default();
    let before = now_unix_ms();
    assert!(store.update(std::slice::from_ref(&row), 0));
    let closed = store.orders[&77].closed_ms.unwrap();
    assert!(closed >= before && closed >= store.orders[&77].create_ms);
}

/// The clock-skew estimator gates its TIGHT sample class on this: a uid must read as unknown until
/// the store has actually retained it from a batch.
#[test]
fn knows_is_false_until_the_first_batch_retains_the_uid() {
    let mut store = OrderLineStore::default();
    assert!(!store.knows(42));

    assert!(store.update(&[order(42)], 0));

    assert!(store.knows(42));
}

#[test]
fn wire_line_start_stays_inside_the_order_lifetime() {
    let create = 1_000_000.0;
    let now = 2_000_000.0;

    assert_eq!(wire_line_start(1_500_000.0, create, now), 1_500_000.0);
    // Earlier than the order it belongs to, or past the right edge: pulled back to the bounds.
    assert_eq!(wire_line_start(900_000.0, create, now), create);
    assert_eq!(wire_line_start(9_000_000.0, create, now), now);
    // A local clock that stepped back behind the order's own creation must not panic or invert.
    assert_eq!(wire_line_start(9_000_000.0, create, 5_000.0), create);
    // Absent or unusable: reported as absent, not as a time near the epoch.
    assert_eq!(wire_line_start(0.0, create, now), 0.0);
    assert_eq!(wire_line_start(-1.0, create, now), 0.0);
    assert_eq!(wire_line_start(f64::NAN, create, now), 0.0);
    assert_eq!(wire_line_start(f64::INFINITY, create, now), 0.0);
}

/// Interleaved terminal rows, one market per step, so each market's newest closes stay
/// inside a core-wide ring together.
///
/// Args:
///     markets: Market names, cycled once per round.
///     per_market: Closed orders to emit for each market.
///     uid: First uid. Later rows use the following integers.
///
/// Returns:
///     Terminal rows in close order.
fn interleaved_terminal_rows(markets: &[String], per_market: usize, mut uid: u64) -> Vec<OrderRow> {
    let mut rows = Vec::with_capacity(markets.len().saturating_mul(per_market));
    for _ in 0..per_market {
        for market in markets {
            let mut row = order(uid);
            uid += 1;
            row.market.clone_from(market);
            row.market_display.clone_from(market);
            row.job_is_done = true;
            rows.push(row);
        }
    }
    rows
}

/// Closed orders of `market` still retained.
fn closed_on_market(store: &OrderLineStore, market: &str) -> usize {
    store
        .orders
        .values()
        .filter(|order| order.market == market && order.closed_ms.is_some())
        .count()
}

/// Queue entries must not outlive the ring, and neither index may hold an empty or dead slot.
fn assert_closed_indexes_fit(store: &OrderLineStore) {
    let entries: usize = store
        .closed_per_market
        .values()
        .map(|queue| queue.len())
        .sum();
    assert!(
        entries <= store.closed_ring.len(),
        "queue entries {entries} exceed ring {}",
        store.closed_ring.len()
    );
    assert!(
        store
            .closed_per_market
            .values()
            .all(|queue| !queue.is_empty()),
        "an empty market queue was kept"
    );
    assert!(
        store.closed_ring.iter().all(|uid| {
            store
                .orders
                .get(uid)
                .is_some_and(|order| order.closed_ms.is_some())
        }),
        "the ring kept a uid that is not a closed order"
    );
    for queue in store.closed_per_market.values() {
        for uid in queue {
            assert!(
                store
                    .orders
                    .get(uid)
                    .is_some_and(|order| order.closed_ms.is_some()),
                "market queue kept uid {uid} after it stopped being closed"
            );
        }
    }
}

/// Lowering the per-market keep below the drawable window would hide a closed line the chart
/// still asks for. Two times `max_closed_orders` is the keep that must not do that.
#[test]
fn per_market_keep_preserves_the_drawable_closed_window() {
    let markets: Vec<String> = (0..3).map(|index| format!("SYN{index:03}")).collect();
    let rows = interleaved_terminal_rows(&markets, 3000, 1);
    let mut limited = OrderLineStore {
        closed_keep: 1000,
        ..Default::default()
    };
    assert!(limited.update(&rows, 0));
    let mut full = OrderLineStore {
        closed_keep: CLOSED_RING_CAP,
        ..Default::default()
    };
    assert!(full.update(&rows, 0));
    for market in &markets {
        assert_eq!(
            closed_on_market(&limited, market),
            1000,
            "{market} kept a closed-order count other than its keep"
        );
        let limited_draw: Vec<u64> = limited
            .market_draw_orders(market, 500)
            .iter()
            .map(|order| order.uid)
            .collect();
        let full_draw: Vec<u64> = full
            .market_draw_orders(market, 500)
            .iter()
            .map(|order| order.uid)
            .collect();
        assert_eq!(limited_draw.len(), 500, "{market}");
        assert_eq!(limited_draw, full_draw, "{market}");
    }
}

/// Eager compaction would scan every close; unbounded slack would grow after market evictions.
#[test]
fn repeated_market_closes_bound_ring_slack_and_membership() {
    let mut store = OrderLineStore {
        closed_keep: 1000,
        ..Default::default()
    };
    for uid in 1..=5000 {
        let mut row = order(uid);
        row.job_is_done = true;
        store.update_partial(&[row], 0);
        assert!(store.closed_ring.len() <= CLOSED_RING_CAP + CLOSED_RING_CAP / 2);
        assert!(store.closed_dead.len() <= CLOSED_RING_CAP / 2);
        assert!(store.closed_dead.len() <= store.closed_ring.len() / 2);
        assert_eq!(store.closed_queued.len(), (uid as usize).min(1000));
        assert_eq!(
            store.closed_dead.len() + store.closed_queued.len(),
            store.closed_ring.len()
        );
    }
    assert_eq!(store.orders.len(), 1000);
    assert!(
        store.closed_ring.len() > 1000,
        "dead slack must be compacted in batches"
    );
    assert_eq!(
        store
            .market_draw_orders("BTCUSDT", 500)
            .iter()
            .map(|row| row.uid)
            .collect::<Vec<_>>(),
        (4501..=5000).rev().collect::<Vec<_>>()
    );
    // Reusing a UID still present as dead slack must remove its old closure position first.
    let reused = *store.closed_dead.iter().next().unwrap();
    let mut row = order(reused);
    row.job_is_done = true;
    store.update_partial(&[row], 0);
    assert_eq!(
        store
            .closed_ring
            .iter()
            .filter(|uid| **uid == reused)
            .count(),
        1
    );
    assert_eq!(store.market_draw_orders("BTCUSDT", 1)[0].uid, reused);
    assert_eq!(store.closed_queued.len(), 1000);
    assert_eq!(
        store.closed_dead.len() + store.closed_queued.len(),
        store.closed_ring.len()
    );
}

/// Overlaying earlier captured turns would re-close an evicted UID and displace a newer line.
#[test]
fn coalesced_terminal_turns_keep_the_same_newest_lines_as_sequential_publishes() {
    let turns: Vec<Vec<OrderRow>> = [(1, 1000), (1001, 1001)]
        .into_iter()
        .map(|(first, last)| {
            (first..=last)
                .map(|uid| {
                    let mut row = order(uid);
                    row.job_is_done = true;
                    row.status = "Cancel".into();
                    row
                })
                .collect()
        })
        .collect();
    let core = || {
        let mut core = crate::session::store::CoreData::new();
        core.order_lines = OrderLineStore {
            closed_keep: 1000,
            ..Default::default()
        };
        core
    };
    let newest = |core: &crate::session::store::CoreData| {
        core.order_lines
            .market_draw_orders("BTCUSDT", 500)
            .iter()
            .map(|row| row.uid)
            .collect::<Vec<_>>()
    };
    let mut sequential = core();
    for turn in &turns {
        sequential.apply(crate::feed::FeedMsg::Orders(turn.clone().into()));
    }
    for table in [false, true] {
        let mut coalesced = core();
        let payload = crate::feed::live::coalesced_order_rows(vec![], turns.clone(), Vec::new());
        assert_eq!(
            payload.rows.iter().map(|row| row.uid).collect::<Vec<_>>(),
            [1001]
        );
        coalesced.apply(if table {
            crate::feed::FeedMsg::Orders(payload)
        } else {
            crate::feed::FeedMsg::OrderLines(payload)
        });
        assert_eq!(newest(&coalesced), (502..=1001).rev().collect::<Vec<_>>());
        assert_eq!(newest(&coalesced), newest(&sequential));
        assert_eq!(
            coalesced
                .order_lines
                .order_state(500)
                .unwrap()
                .closed_reason,
            Some(OrderCloseReason::Cancel)
        );
    }
}

/// Replaying the final turn twice would re-close its oldest evicted UID as the newest line.
#[test]
fn a_single_oversized_terminal_turn_matches_an_uncoalesced_publish() {
    let rows: Vec<_> = (1..=1001)
        .map(|uid| {
            let mut row = order(uid);
            row.job_is_done = true;
            row.status = "Cancel".into();
            row
        })
        .collect();
    let mut plain = OrderLineStore {
        closed_keep: 1000,
        ..Default::default()
    };
    plain.update(&rows, 0);
    for table in [false, true] {
        let mut core = crate::session::store::CoreData::new();
        core.order_lines = OrderLineStore {
            closed_keep: 1000,
            ..Default::default()
        };
        let payload =
            crate::feed::live::coalesced_order_rows(vec![], vec![rows.clone()], Vec::new());
        assert!(payload.captured_turns.is_empty());
        core.apply(if table {
            crate::feed::FeedMsg::Orders(payload)
        } else {
            crate::feed::FeedMsg::OrderLines(payload)
        });
        assert_eq!(core.order_lines.closed_ring, plain.closed_ring);
        assert_eq!(core.order_lines.closed_queued, plain.closed_queued);
        assert_eq!(core.order_lines.closed_dead, plain.closed_dead);
        assert_eq!(
            core.order_lines
                .orders
                .keys()
                .copied()
                .collect::<HashSet<_>>(),
            (2..=1001).collect()
        );
        assert_eq!(
            core.order_lines
                .market_draw_orders("BTCUSDT", 500)
                .iter()
                .map(|row| row.uid)
                .collect::<Vec<_>>(),
            (502..=1001).rev().collect::<Vec<_>>()
        );
    }
}

/// Replaying an earlier captured X over a later snapshot-only turn would publish stale prices.
#[test]
fn coalesced_snapshot_only_turn_keeps_the_newest_snapshot_row() {
    let mut older = order(1);
    older.buy_price = 100.0;
    let mut current = older.clone();
    current.buy_price = 102.0;
    let mut terminal = order(2);
    terminal.job_is_done = true;
    terminal.status = "Cancel".into();
    for table in [false, true] {
        let payload = crate::feed::live::coalesced_order_rows(
            vec![current.clone()],
            vec![vec![older.clone(), terminal.clone()], vec![]],
            Vec::new(),
        );
        assert_eq!(payload.rows.len(), 1);
        assert_eq!(payload.rows[0].buy_price, 102.0);
        let mut core = crate::session::store::CoreData::new();
        core.apply(if table {
            crate::feed::FeedMsg::Orders(payload)
        } else {
            crate::feed::FeedMsg::OrderLines(payload)
        });
        let retained = core.order_lines.orders.get(&1).unwrap();
        assert_eq!(
            retained.lines[LineKind::Buy as usize]
                .steps
                .iter()
                .map(|(_, price)| *price)
                .collect::<Vec<_>>(),
            [100.0, 102.0]
        );
        assert_eq!(
            core.order_lines.order_state(2).unwrap().closed_reason,
            Some(OrderCloseReason::Cancel)
        );
        if table {
            assert_eq!(core.orders[0].buy_price, 102.0);
        }
    }
}

/// Sparse markets must not leave empty queues or queue entries the global ring already dropped.
/// Otherwise a core that visits many quiet markets grows its closed indexes without a bound.
#[test]
fn sparse_markets_drop_queue_entries_the_global_ring_evicts() {
    let markets: Vec<String> = (0..2000).map(|index| format!("SYN{index:04}")).collect();
    let mut store = OrderLineStore::default();
    let rows = interleaved_terminal_rows(&markets, 3, 1);
    assert!(store.update(&rows, 0));
    assert_eq!(store.closed_ring.len(), CLOSED_RING_CAP);
    assert_closed_indexes_fit(&store);

    let overflow: Vec<String> = (0..CLOSED_RING_CAP)
        .map(|index| format!("OVF{index:04}"))
        .collect();
    let more = interleaved_terminal_rows(&overflow, 1, 10_000);
    assert!(store.update(&more, 0));
    assert_eq!(store.closed_ring.len(), CLOSED_RING_CAP);
    assert_closed_indexes_fit(&store);
    assert!(
        !store.closed_per_market.contains_key("SYN0000"),
        "a market whose orders the ring evicted kept its queue"
    );
}

/// Leaving the previous close in the queue would make one order consume two keep slots and
/// evict a different closed line the chart can still draw.
#[test]
fn reclosed_uid_occupies_one_queue_slot() {
    let mut store = OrderLineStore::default();
    let mut row = order(7);
    row.market = "SYNRE".into();
    row.market_display = row.market.clone();
    row.job_is_done = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.closed_per_market["SYNRE"].len(), 1);

    row.job_is_done = false;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert!(store.order_state(7).unwrap().active);
    assert!(
        !store.closed_per_market.contains_key("SYNRE"),
        "reopening left a closed queue behind"
    );
    assert!(!store.closed_ring.contains(&7));

    row.job_is_done = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    let queue = &store.closed_per_market["SYNRE"];
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.iter().filter(|uid| **uid == 7).count(), 1);
    assert_eq!(store.closed_ring.iter().filter(|uid| **uid == 7).count(), 1);
}

/// Treating a captured turn as complete would falsely close an unrelated order after a gap.
#[test]
fn partial_updates_leave_absent_orders_open_but_full_updates_keep_the_backstop() {
    let mut store = OrderLineStore::default();
    store.update(&[order(42)], 0);
    store.orders.get_mut(&42).unwrap().last_seen_ms -= CLOSE_GRACE_MS + 1.0;

    assert!(!store.update_partial(&[], 0));
    assert!(store.order_state(42).unwrap().active);
    assert!(store.update_partial(&[order(43)], 0));
    assert!(store.order_state(42).unwrap().active);

    assert!(store.update(&[order(43)], 0));
    assert_eq!(
        store.order_state(42).unwrap().closed_reason,
        Some(OrderCloseReason::BackstopMissing)
    );
}

/// Heavy-user core: 5 000 retained closed orders and 200 open orders carrying 50-200 trace points
/// on both legs, spread over 40 markets.
fn heavy_core_store() -> (OrderLineStore, Vec<OrderRow>) {
    let mut store = OrderLineStore::default();
    let mut terminal = bench_rows(CLOSED_RING_CAP as u64, 40);
    for row in &mut terminal {
        row.uid += 1_000_000;
        row.job_is_done = true;
    }
    store.update(&terminal, 0);
    let mut open = bench_rows(200, 40);
    for (i, row) in open.iter_mut().enumerate() {
        let points = (0..50 + (i % 151))
            .map(|k| OrderTracePoint {
                time_ms: 1_000.0 + k as f64 * 1_000.0,
                price: 100.0 + k as f32 * 0.01,
            })
            .collect::<Vec<_>>();
        let trace = OrderTrace {
            points,
            ..OrderTrace::default()
        };
        row.buy_trace = Some(trace.clone());
        row.sell_trace = Some(trace);
    }
    store.update(&open, 0);
    assert_eq!(store.closed_ring.len(), CLOSED_RING_CAP);
    assert_eq!(store.open_uids.len(), 200);
    (store, open)
}

/// Measures one feed batch on a heavy core: unchanged, and with one repriced order.
#[test]
#[ignore]
fn bench_heavy_core_update() {
    let (mut store, mut open) = heavy_core_store();
    for label in ["unchanged", "one repriced"] {
        let mut samples = Vec::new();
        for i in 0..50 {
            if label == "one repriced" {
                open[7].buy_price = 100.0 + (i % 2) as f64;
                open[7].price = open[7].buy_price as f32;
            }
            let start = std::time::Instant::now();
            std::hint::black_box(store.update(std::hint::black_box(&open), 0));
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        println!("[bench] heavy update {label}: median {:.3} ms", samples[25]);
    }
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start = std::time::Instant::now();
        for market in 0..40 {
            let name = format!("SYN{market:03}");
            std::hint::black_box(store.market_draw_orders(&name, 50));
        }
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] heavy draw 40 markets: median {:.3} ms",
        samples[25]
    );
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start = std::time::Instant::now();
        std::hint::black_box(store.iter_market("SYN007").count());
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] heavy iter_market one market: median {:.3} ms",
        samples[25]
    );
    // Proxy for the feed's per-publish row build: the same 200 rows and both traces allocated anew.
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start = std::time::Instant::now();
        std::hint::black_box(open.clone());
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] heavy 200-row rebuild proxy: median {:.3} ms",
        samples[25]
    );
}

/// Replays the pre-change range and index rebuilds as a timed control on the identical store.
/// Only trace edits use this control, so these rebuilds reproduce their original batch work.
fn legacy_render_cache_rebuild(store: &mut OrderLineStore) {
    store.rebuild_auto_fit_ranges();
    store.open_by_market.clear();
    for order in store
        .orders
        .values()
        .filter(|order| order.closed_ms.is_none())
    {
        store
            .open_by_market
            .entry(order.market.clone())
            .or_default()
            .push(order.uid);
    }
}

/// Measures synchronized feed batches at ten-core scale and catches lost trace edits or spurious
/// revisions on unchanged batches. Full scale is intentional: retained history affects scan cost.
#[test]
#[ignore = "manual ten-core scale measurement"]
fn bench_ten_core_ingest() {
    let mut cores: Vec<_> = (0..10).map(|_| heavy_core_store()).collect();
    for changed in [false, true] {
        let mut samples = [Vec::new(), Vec::new()];
        for iteration in 0..50 {
            for pass in 0..2 {
                let control = (iteration + pass) % 2;
                if changed {
                    for (_, rows) in &mut cores {
                        rows[7].buy_trace.as_mut().unwrap().points[25].price =
                            101.0 + (iteration * 2 + pass) as f32;
                    }
                }
                let revisions: Vec<_> = cores.iter().map(|(store, _)| store.rev).collect();
                let start = std::time::Instant::now();
                for (store, rows) in &mut cores {
                    let updated = std::hint::black_box(store.update(std::hint::black_box(rows), 0));
                    if control == 1 && updated {
                        legacy_render_cache_rebuild(store);
                    }
                }
                samples[control].push(start.elapsed().as_secs_f64() * 1000.0);
                for ((store, rows), revision) in cores.iter().zip(revisions) {
                    assert_eq!(store.rev, revision + u64::from(changed));
                    assert_eq!(store.closed_ring.len(), CLOSED_RING_CAP);
                    assert_eq!(store.open_uids.len(), 200);
                    for row in rows {
                        let retained = &store.orders[&row.uid];
                        assert!(retained.closed_ms.is_none());
                        for (kind, trace) in [
                            (LineKind::Buy, row.buy_trace.as_ref().unwrap()),
                            (LineKind::Sell, row.sell_trace.as_ref().unwrap()),
                        ] {
                            let expected: Vec<_> = trace
                                .points
                                .iter()
                                .map(|point| (point.time_ms, point.price))
                                .collect();
                            assert_eq!(retained.lines[kind as usize].server_points, expected);
                        }
                    }
                }
            }
        }
        for (control, samples) in samples.iter_mut().enumerate() {
            samples.sort_by(f64::total_cmp);
            println!(
                "[bench] ten-core ingest trace_changed={changed} legacy_caches={control}: median {:.3} ms p95 {:.3} ms",
                samples[25], samples[47]
            );
        }
    }
}

/// Times the available publication tail and the real session message handlers at ten-core scale.
/// Losing a captured reprice or advancing the table revision for lines-only delivery fails this
/// probe. Snapshot projection itself requires a MoonProto-owned snapshot and is not timed here.
#[test]
#[ignore = "manual ten-core publication and session measurement"]
fn bench_ten_core_publication() {
    use crate::feed::{FeedMsg, live::coalesced_order_rows};
    use crate::session::store::CoreData;

    let mut cores: Vec<_> = (0..10)
        .map(|_| {
            let (store, rows) = heavy_core_store();
            let mut core = CoreData::new();
            core.order_lines = store;
            core.apply(FeedMsg::OrderLines(rows.clone().into()));
            (core, rows)
        })
        .collect();
    for table in [false, true] {
        let mut publication_samples = Vec::new();
        let mut ingestion_samples = [Vec::new(), Vec::new()];
        for iteration in 0..50 {
            for pass in 0..2 {
                let control = (iteration + pass) % 2;
                let mut deliveries = Vec::new();
                for (_, rows) in &mut cores {
                    let mut captured = rows[7].clone();
                    captured.buy_trace.as_mut().unwrap().points[25].price =
                        201.0 + (iteration * 2 + pass) as f32;
                    let start = std::time::Instant::now();
                    let payload =
                        coalesced_order_rows(rows.clone(), vec![vec![captured]], Vec::new());
                    publication_samples.push(start.elapsed().as_secs_f64() * 1000.0);
                    deliveries.push(if table {
                        FeedMsg::Orders(payload)
                    } else {
                        FeedMsg::OrderLines(payload)
                    });
                }
                let revisions: Vec<_> = cores
                    .iter()
                    .map(|(core, _)| (core.order_lines_rev, core.orders_table_rev))
                    .collect();
                let start = std::time::Instant::now();
                for ((core, _), delivery) in cores.iter_mut().zip(deliveries) {
                    core.apply(delivery);
                    if control == 1 {
                        legacy_render_cache_rebuild(&mut core.order_lines);
                    }
                }
                ingestion_samples[control].push(start.elapsed().as_secs_f64() * 1000.0);
                for ((core, rows), (lines_rev, table_rev)) in cores.iter().zip(revisions) {
                    assert_eq!(core.order_lines_rev, lines_rev + 1);
                    assert_eq!(core.orders_table_rev, table_rev + u64::from(table));
                    assert_eq!(core.order_lines.closed_ring.len(), CLOSED_RING_CAP);
                    assert_eq!(core.order_lines.open_uids.len(), 200);
                    let expected = 201.0 + (iteration * 2 + pass) as f32;
                    assert_eq!(
                        core.order_lines.orders[&rows[7].uid].lines[LineKind::Buy as usize]
                            .server_points[25]
                            .1,
                        expected
                    );
                    if table {
                        assert_eq!(core.orders.len(), rows.len());
                        assert_eq!(
                            core.orders[7].buy_trace.as_ref().unwrap().points[25].price,
                            expected
                        );
                    }
                }
            }
        }
        publication_samples.sort_by(f64::total_cmp);
        println!(
            "[bench] converted-row publication table={table} per-core: median {:.3} ms p95 {:.3} ms",
            publication_samples[500], publication_samples[950]
        );
        for (control, ingestion_samples) in ingestion_samples.iter_mut().enumerate() {
            ingestion_samples.sort_by(f64::total_cmp);
            println!(
                "[bench] ten-core CoreData::apply table={table} legacy_caches={control}: median {:.3} ms p95 {:.3} ms",
                ingestion_samples[25], ingestion_samples[47]
            );
        }
    }
}

/// Measures unchanged-trace comparison separately from index and session work. Full scale keeps
/// the ten-core working set and both legs' 50-200-point histories in the measurement.
#[test]
#[ignore = "manual trace-comparison scale measurement"]
fn bench_ten_core_trace_comparison() {
    let mut cores: Vec<_> = (0..10).map(|_| heavy_core_store()).collect();
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start = std::time::Instant::now();
        let mut equal = 0;
        for (store, rows) in &mut cores {
            for row in rows {
                for (kind, trace) in [
                    (LineKind::Buy, row.buy_trace.as_ref().unwrap()),
                    (LineKind::Sell, row.sell_trace.as_ref().unwrap()),
                ] {
                    let held = &mut store.orders.get_mut(&row.uid).unwrap().lines[kind as usize];
                    equal += usize::from(!std::hint::black_box(
                        held.update_server(Some(std::hint::black_box(trace))),
                    ));
                }
            }
        }
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(equal, 4000);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] ten-core trace comparison: median {:.3} ms p95 {:.3} ms",
        samples[25], samples[47]
    );
}

/// Attributes the combined drain's residual work to real methods, allocation teardown and lookups.
/// These measurements guide the next edit; input setup and cloning stay outside each timer.
#[test]
#[ignore = "manual drain component profiling"]
fn bench_ten_core_components() {
    use crate::session::store::CoreData;
    let mut cores: Vec<_> = (0..10)
        .map(|_| {
            let (store, rows) = heavy_core_store();
            let mut core = CoreData::new();
            core.order_lines = store;
            (core, rows)
        })
        .collect();
    let mut samples: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::new());
    for _ in 0..50 {
        let batches: Vec<_> = cores.iter().map(|(_, rows)| rows.clone()).collect();
        let start = std::time::Instant::now();
        drop(batches);
        samples[0].push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        for (core, _) in &mut cores {
            core.order_lines.rebuild_auto_fit_ranges();
        }
        samples[1].push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        for (core, rows) in &mut cores {
            std::hint::black_box(core.clock_skew.observe(
                rows,
                |uid| core.order_lines.knows(uid),
                now_unix_ms(),
            ));
            core.clock_skew.correct(rows);
        }
        samples[2].push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        for (core, rows) in &cores {
            std::hint::black_box(
                rows.iter()
                    .filter(|row| !core.order_lines.orders.contains_key(&row.uid))
                    .count(),
            );
            for uid in &core.order_lines.open_uids {
                std::hint::black_box(core.order_lines.orders.get(uid));
            }
        }
        samples[3].push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        for (core, rows) in &mut cores {
            assert!(!core.order_lines.update(rows, 0));
        }
        samples[4].push(start.elapsed().as_secs_f64() * 1000.0);
    }
    for (name, samples) in [
        "row drop",
        "auto-fit rebuild",
        "clock skew",
        "fresh/backstop lookups",
        "unchanged store update",
    ]
    .into_iter()
    .zip(&mut samples)
    {
        samples.sort_by(f64::total_cmp);
        println!(
            "[bench] ten-core {name}: median {:.3} ms p95 {:.3} ms",
            samples[25], samples[47]
        );
    }
}

/// The take-profit line follows the order's own trailing flag (#1409): absent while it is off, gone
/// whole when it is switched off, and back at the same price when it is switched on again. The row's
/// take-profit stays set throughout — only the line answers to trailing.
#[test]
fn take_profit_line_exists_only_while_the_orders_trailing_is_on() {
    let now = now_unix_ms();
    let mut store = OrderLineStore::default();
    let mut row = filled_order(7, now);
    row.take_profit = Some(63_000.0);
    row.ts_on = false;
    store.update(std::slice::from_ref(&row), 0);
    assert_eq!(
        store.current_line_price(7, LineKind::TakeProfit),
        None,
        "trailing off: the take-profit price points at nothing, so no line"
    );
    assert_eq!(
        store.current_line_price(7, LineKind::Stop),
        Some(59_000.0),
        "the gate is the take-profit's alone"
    );

    row.ts_on = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(
        store.current_line_price(7, LineKind::TakeProfit),
        Some(63_000.0)
    );
    let started = line_start(&store, 7, LineKind::TakeProfit);

    row.ts_on = false;
    assert!(
        store.update(std::slice::from_ref(&row), 0),
        "switching trailing off must reach the chart"
    );
    assert_eq!(store.current_line_price(7, LineKind::TakeProfit), None);
    assert!(
        store.orders[&7].lines[LineKind::TakeProfit as usize]
            .off_ms
            .is_some(),
        "the line is disabled, which the geometry drops whole, drawn piece included"
    );

    row.ts_on = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(
        store.current_line_price(7, LineKind::TakeProfit),
        Some(63_000.0),
        "back at the same take-profit price"
    );
    assert_eq!(line_start(&store, 7, LineKind::TakeProfit), started);
}

/// Before the fill there is no take-profit line whatever trailing says: the gate adds a condition,
/// it does not replace the fill one.
#[test]
fn take_profit_line_waits_for_the_fill_even_with_trailing_on() {
    let mut store = OrderLineStore::default();
    let mut row = order(8);
    row.take_profit = Some(63_000.0);
    row.ts_on = true;
    store.update(std::slice::from_ref(&row), 0);
    assert_eq!(store.current_line_price(8, LineKind::TakeProfit), None);
}

/// The mark changes the number on the chart and nothing else about the order, so its flip alone has
/// to move the store's revision: the labels are rebuilt on that revision only.
///
/// Breaks on: reading the flag once at the order's first row, or leaving it out of the change test.
/// The menu's checkmark would turn over while the chart kept the old number.
#[test]
fn click_immunity_marks_the_chart_number_and_moves_the_revision() {
    let mut store = OrderLineStore::default();
    let mut row = order(7);
    store.update(std::slice::from_ref(&row), 0);
    assert_eq!(store.orders[&7].chart_tag(), "[1]");

    let before = store.rev;
    row.immune_for_clicks = true;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_ne!(store.rev, before);
    assert_eq!(store.orders[&7].chart_tag(), "[X1]");

    row.immune_for_clicks = false;
    assert!(store.update(std::slice::from_ref(&row), 0));
    assert_eq!(store.orders[&7].chart_tag(), "[1]");

    store.orders.get_mut(&7).unwrap().chart_num = 0;
    assert_eq!(store.orders[&7].chart_tag(), "");
}

/// An active entry may become ineligible for dragging before the next full order table.
#[test]
fn a_partial_turn_updates_the_live_entry_fill() {
    let mut store = OrderLineStore::default();
    let mut buy = order(700);
    buy.fill_pct = 0.0;
    store.update(std::slice::from_ref(&buy), 0);
    assert_eq!(store.order_state(700).unwrap().fill_pct, 0.0);
    buy.fill_pct = 0.001;
    store.update_partial(&[buy], 0);
    let line = store.order_state(700).unwrap();
    assert!(line.active);
    assert_eq!(line.fill_pct, 0.001);
}
