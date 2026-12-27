use super::*;

/// Supplies synthetic rows with distinguishable captured values without a live snapshot.
fn overlay_row(uid: u64, revision: u64) -> OrderRow {
    OrderRow {
        market: format!("SYN{}", uid % 300),
        market_display: "SYN".into(),
        coin: "SYN".into(),
        quote: "QUOTE".into(),
        is_short: revision % 2 == 1,
        size: revision as f64 + 1.0,
        remaining_size: 1.0,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 100.0,
        sell_price: revision as f64,
        create_time_ms: 1000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 100.0,
        fill_pct: 0.0,
        strat: "synthetic".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: format!("revision-{revision}"),
        uid,
        target: uid.into(),
        emulator: false,
        job_is_done: revision.is_multiple_of(3),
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

/// Preserves the original linear loop as an independent equivalence oracle.
fn reference_overlay(order_rows: &mut Vec<OrderRow>, captured: impl IntoIterator<Item = OrderRow>) {
    for row in captured {
        if let Some(existing) = order_rows.iter_mut().find(|r| r.uid == row.uid) {
            *existing = row;
        } else {
            order_rows.push(row);
        }
    }
}

/// Indexing the last duplicate base row, sorting rows, or keeping the first event loses parity.
#[test]
fn overlay_matches_reference_over_synthetic_streams() {
    let mut seed = 0x1234_abcd_u64;
    for case in 0..500 {
        let size = [0, 1, 50, 5000][case % 4];
        let base: Vec<_> = (0..size).map(|uid| overlay_row(uid, 1)).collect();
        let mut captured = Vec::new();
        if case % 10 != 0 {
            for revision in 0..100 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let uid = seed % (size + 20);
                captured.push(overlay_row(uid, revision));
            }
        }
        let mut expected = base.clone();
        reference_overlay(&mut expected, captured.clone());
        let mut actual = base.clone();
        overlay_captured_rows(&mut actual, captured.clone());
        assert_eq!(
            format!("{actual:?}"),
            format!("{expected:?}"),
            "case {case}"
        );
        let mut last: HashMap<_, _> = base.iter().map(|row| (row.uid, row)).collect();
        last.extend(captured.iter().map(|row| (row.uid, row)));
        assert_eq!(actual.len(), last.len());
        let mut actual_by_uid = HashMap::new();
        for row in &actual {
            assert!(actual_by_uid.insert(row.uid, row).is_none());
        }
        for (uid, row) in last {
            assert_eq!(format!("{:?}", actual_by_uid[&uid]), format!("{row:?}"));
        }
    }
    // Duplicate base rows remain duplicated, and only the first is replaced.
    let mut actual = vec![overlay_row(7, 1), overlay_row(7, 2)];
    let mut expected = actual.clone();
    reference_overlay(&mut expected, [overlay_row(7, 3), overlay_row(8, 4)]);
    overlay_captured_rows(&mut actual, [overlay_row(7, 3), overlay_row(8, 4)]);
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
}

/// Table publication must drain every pending turn, including a terminal UID absent from snapshot.
#[test]
fn pending_turns_overlay_in_order_and_preserve_removed_terminal_uid() {
    let turns = vec![
        vec![overlay_row(7, 1)],
        vec![overlay_row(7, 2)],
        vec![{
            let mut row = overlay_row(8, 3);
            row.status = "Cancel".into();
            row
        }],
    ];
    let mut rows = vec![overlay_row(7, 0)];
    overlay_captured_rows(&mut rows, turns.into_iter().flatten());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].status, "revision-2");
    assert_eq!(rows[1].uid, 8);
    assert_eq!(rows[1].status, "Cancel");
    assert!(rows[1].job_is_done);
}

/// Measures overlay work independently of input cloning over 50 synthetic batches.
#[test]
#[ignore]
fn bench_captured_overlay_5k() {
    let base: Vec<_> = (0..5000).map(|uid| overlay_row(uid, 1)).collect();
    let captured: Vec<_> = (0..2000)
        .map(|i| {
            let uid = if i < 1000 {
                i * 5
            } else {
                5000 + (i - 1000) % 900
            };
            overlay_row(uid, i + 2)
        })
        .collect();
    let mut samples = Vec::new();
    for _ in 0..50 {
        let mut rows = base.clone();
        let events = captured.clone();
        let start = std::time::Instant::now();
        overlay_captured_rows(
            std::hint::black_box(&mut rows),
            std::hint::black_box(events),
        );
        samples.push(start.elapsed().as_micros());
        std::hint::black_box(rows);
    }
    samples.sort_unstable();
    println!(
        "[bench] B1 captured_overlay 5k + 2k: median {} us",
        samples[25]
    );
}

/// Distinct values prove every physical UDP diagnostic crosses the MoonProto boundary without a
/// current/previous or sent/received swap.
#[test]
fn startup_status_maps_local_port_and_physical_packet_fields() {
    let mut proto = moonproto::StartupStatus::default();
    proto.current_local_udp_port = Some(31_000);
    proto.current_port_sent_packets = 17;
    proto.current_port_received_packets = 23;
    proto.previous_local_udp_port = Some(30_999);
    proto.sent_packets_before_last_port_change = 11;
    proto.received_packets_before_last_port_change = 13;
    proto.local_port_change_count = 1;
    let startup = startup_status_from_proto(proto);

    assert_eq!(startup.current_local_udp_port, Some(31_000));
    assert_eq!(startup.current_port_sent_packets, 17);
    assert_eq!(startup.current_port_received_packets, 23);
    assert_eq!(startup.previous_local_udp_port, Some(30_999));
    assert_eq!(startup.sent_packets_before_last_port_change, 11);
    assert_eq!(startup.received_packets_before_last_port_change, 13);
    assert_eq!(startup.local_port_change_count, 1);
}

/// moonproto reports a received zero RTT as `Some(0)`; the terminal must keep it as "no reading",
/// or connect-time zeros dilute the ping-warning baseline. Reddens if the boundary filter goes.
#[test]
// `..Default::default()` keeps this compiling when `KernelHealth` grows a field the converter ignores.
#[allow(clippy::needless_update)]
fn zero_round_trip_is_not_a_measurement() {
    let h = moonproto::state::KernelHealth {
        core_round_trip_ms: Some(0),
        extreme_memory_mode: Some(false),
        ..Default::default()
    };
    assert_eq!(sys_status_from_proto(h, 0).unwrap().round_trip_ms, None);

    let mut proto = moonproto::StartupStatus::default();
    proto.round_trip_ms = Some(0);
    assert_eq!(startup_status_from_proto(proto).round_trip_ms, None);
}

/// A future edit that wires machine-wide `system_cpu_percent` into the
/// process-CPU field, swaps process/system, or feeds `used_memory_mb` from
/// `free_physical_memory_mb` — the scope-vs-average confusion the panel must
/// never render — reddens here. Oracle independent of the converter: distinct
/// hand-chosen values per field can only land in the correctly-named one.
///
/// The literal names only the fields this converter reads and defaults the rest.
/// `moonproto` is tracked as a branch dependency, so upstream adds fields to
/// `KernelHealth` between releases; an exhaustive literal here turns every such
/// addition into a red CI run on a commit that touched nothing near it.
#[test]
// `..Default::default()` keeps this compiling when `KernelHealth` grows a field the converter ignores.
#[allow(clippy::needless_update)]
fn kernel_health_maps_each_field_by_scope() {
    let h = moonproto::state::KernelHealth {
        process_cpu_percent: 12,
        system_cpu_percent: 77,
        used_memory_mb: Some(345),
        free_physical_memory_mb: Some(678),
        logical_cpu_count: Some(16),
        core_round_trip_ms: Some(250),
        order_api_latency_ms: Some(90),
        extreme_memory_mode: Some(true),
        ..Default::default()
    };
    let sys = sys_status_from_proto(h, 1_780_000_000_000).unwrap();
    // The Compact badge on every core list reads this one field.
    assert_eq!(sys.extreme_memory_mode, Some(true));
    assert!(sys.is_compact());
    assert_eq!(sys.process_cpu_percent, Some(12));
    assert_eq!(sys.system_cpu_percent, Some(77));
    assert_eq!(sys.used_memory_mb, Some(345));
    assert_eq!(sys.free_physical_memory_mb, Some(678));
    assert_eq!(sys.logical_cpu_count, Some(16));
    assert_eq!(sys.round_trip_ms, Some(250));
    assert_eq!(sys.order_api_latency_ms, Some(90));
    assert_eq!(sys.updated_ms, 1_780_000_000_000);
}

#[test]
fn kernel_health_token_change_is_not_a_ping() {
    let mut h = moonproto::state::KernelHealth {
        extreme_memory_mode: Some(true),
        system_cpu_percent: 93,
        core_round_trip_ms: Some(400),
        ..Default::default()
    };
    assert!(sys_status_from_proto(h, 1000).unwrap().is_compact());
    // A reconnect publishes a reset health snapshot with the old measurements.
    h.extreme_memory_mode = None;
    assert!(sys_status_from_proto(h, 2000).is_none());
    h.extreme_memory_mode = Some(false);
    h.system_cpu_percent = 15;
    h.core_round_trip_ms = Some(50);
    let sys = sys_status_from_proto(h, 3000).unwrap();
    assert_eq!(sys.system_cpu_percent, Some(15));
    assert_eq!(sys.round_trip_ms, Some(50));
    assert!(!sys.is_compact());
}

/// Memory / CPU-count Options stay `None` until the lower-rate profile arrives —
/// the converter must not fabricate a value on a CPU-only ping.
#[test]
fn kernel_health_preserves_absent_memory() {
    let h = moonproto::state::KernelHealth {
        process_cpu_percent: 5,
        system_cpu_percent: 9,
        extreme_memory_mode: Some(false),
        used_memory_mb: None,
        free_physical_memory_mb: None,
        logical_cpu_count: None,
        ..Default::default()
    };
    let sys = sys_status_from_proto(h, 42).unwrap();
    assert!(!sys.is_compact());
    assert_eq!(sys.process_cpu_percent, Some(5));
    assert_eq!(sys.system_cpu_percent, Some(9));
    assert_eq!(sys.used_memory_mb, None);
    assert_eq!(sys.free_physical_memory_mb, None);
    assert_eq!(sys.logical_cpu_count, None);
}

/// A percentage stop set from the terminal must not be drawn as an absolute price.
///
/// Live case, BB1 2026-08-11 17:18: a manual 10kSATS order filled at 0.00010458, the stop was
/// switched on from the table, and the level came from the core settings (`price_drop=-10.65`), so
/// `with_stop_loss_percent(10.65)` went out and the core kept the percent (`OrderCommand op=3
/// applied`, no `StopLoss applied` recalculation). Read as a price, 10.65 put the line at
/// `+10183491%` and took the auto-Y range with it.
///
/// Mutation: believe `sl_level` whenever `sl_fixed` is false. The line leaves the chart again and
/// flattens every other price on the pane.
///
/// Returns:
///     Nothing; the percent resolves to the price the core would compute.
#[test]
fn a_percentage_stop_level_is_not_drawn_as_a_price() {
    let entry = 0.000_104_58;
    let price = stop_loss_line_price(entry, false, false, 10.65, true).expect("percent resolves");
    assert!(
        (price - entry * (1.0 - 0.1065)).abs() < 1e-12,
        "expected the core's own -10.65% price, got {price}"
    );
    // Same field, same flag, on a five-figure market: the percent is far BELOW a plausible price.
    let btc = stop_loss_line_price(100_000.0, false, false, 10.65, true).expect("percent resolves");
    assert!((btc - 100_000.0 * (1.0 - 0.1065)).abs() < 1e-6);
    // And on the mid-priced markets in between, where the percent happens to sit near the entry:
    // above a long's entry it cannot be that long's stop price.
    let mid = stop_loss_line_price(2.0, false, false, 10.65, true).expect("percent resolves");
    assert!((mid - 2.0 * (1.0 - 0.1065)).abs() < 1e-9, "got {mid}");
    // A short takes the percent to the other side of the entry by the core's division,
    // `entry / (1 - p/100)`, on both price scales. The mirrored product `entry * 1.1065`
    // is the price this must not draw.
    let short = stop_loss_line_price(entry, true, false, 10.65, true).expect("percent resolves");
    assert!(
        (short - entry / (1.0 - 0.1065)).abs() < 1e-12,
        "got {short}"
    );
    let short_mid =
        stop_loss_line_price(100.0, true, false, 10.65, true).expect("percent resolves");
    assert!(
        (short_mid - 100.0 / (1.0 - 0.1065)).abs() < 1e-9,
        "got {short_mid}"
    );
}

/// Before the fill the level is a percent whatever it looks like, with no plausibility test.
///
/// The core resolves a stop into a price at the fill and not before, which the 2026-08-11
/// diagnostic showed across every unfilled order carrying one: the field held a plain 10.65 against
/// entries from 0.0049 to 0.22. The heuristic below is only needed for orders that HAVE filled and
/// then had a stop switched on from the terminal.
///
/// Mutation: run the plausibility band on unfilled orders too. A working order priced near the
/// percent — a $10 coin with a 10.65% stop — draws its stop at 10.65 instead of 8.94.
///
/// Returns:
///     Nothing; an unfilled order always reads its level as a percent.
#[test]
fn an_unfilled_order_reads_its_stop_level_as_a_percent() {
    // A price that would pass every plausibility test: 9.0 sits just under a $10 entry.
    let price = stop_loss_line_price(10.0, false, false, 9.0, false).expect("percent resolves");
    assert!((price - 10.0 * (1.0 - 0.09)).abs() < 1e-9, "got {price}");
    // Once the same order fills, that value IS a plausible price and is drawn as one.
    assert_eq!(
        stop_loss_line_price(10.0, false, false, 9.0, true),
        Some(9.0)
    );
}

/// A stop price the CORE resolved is drawn exactly where the core put it.
///
/// `BEAT: [4] StopLoss applied (buyPrice 0.89100 stop -3.00% => 0.91856)` — a short whose stop the
/// core computed as a price. Values like this sit beside the entry and must survive untouched,
/// including a stop deliberately far away (a -90% catastrophe stop is still a price).
///
/// Mutation: treat a resolved price as a percent. Every core-applied stop collapses to a fraction
/// of the entry, silently moving lines that were correct.
///
/// Returns:
///     Nothing; plausible prices pass through, fixed levels always do.
#[test]
fn a_core_resolved_stop_price_is_drawn_as_reported() {
    assert_eq!(
        stop_loss_line_price(0.891, true, false, 0.918_56, true),
        Some(0.918_56)
    );
    // Measured live on BB1: a filled short at mean 139.76 with the core's own stop price 140.03952,
    // which is exactly -0.2% and must survive untouched.
    assert_eq!(
        stop_loss_line_price(139.76, true, false, 140.039_52, true),
        Some(140.039_52)
    );
    // Long, stop 90% below entry: distant but still on the protective side, and inside the band.
    assert_eq!(
        stop_loss_line_price(2.0, false, false, 0.2, true),
        Some(0.2)
    );
    // A fixed level is an absolute price the trader chose, on either side.
    assert_eq!(
        stop_loss_line_price(2.0, false, true, 55.0, true),
        Some(55.0)
    );
    // No entry to reason against: draw the enabled stop where the core reported it rather than
    // dropping the line (a listing-sell before its position price arrives).
    assert_eq!(
        stop_loss_line_price(0.0, false, false, 0.918_56, true),
        Some(0.918_56)
    );
    // No usable level at all.
    assert_eq!(stop_loss_line_price(2.0, false, false, 0.0, true), None);
}

/// The diagnostic's percentage must read like the chart label, or it cannot settle which base the
/// label should use.
///
/// The chart flips the sign for a short so that a protective stop always reads negative
/// (`data_state::orders::signed_pct`); a diagnostic that skipped the flip would show a short's stop
/// as +6% and look like the wrong base rather than the same one.
///
/// Mutation: drop the short flip or the base guard. The comparison prints a sign that does not
/// match the label, or divides by a zero base on an order that has no entry yet.
///
/// Returns:
///     Nothing; signs match the label and an unusable base yields nothing.
#[test]
fn the_price_diagnostic_measures_like_the_chart_label() {
    // Long: stop 6% below the base reads -6%.
    let long = stop_distance_pct(Some(94.0), 100.0, false).expect("long distance");
    assert!((long + 6.0).abs() < 1e-9, "got {long}");
    // Short: stop 6% above the base also reads -6%.
    let short = stop_distance_pct(Some(106.0), 100.0, true).expect("short distance");
    assert!((short + 6.0).abs() < 1e-9, "got {short}");
    // The same stop measured from two bases is exactly the mismatch being chased.
    let from_other = stop_distance_pct(Some(94.0), 99.8, false).expect("other base");
    assert!((from_other + 5.81).abs() < 0.01, "got {from_other}");
    assert_eq!(stop_distance_pct(Some(94.0), 0.0, false), None);
    assert_eq!(stop_distance_pct(None, 100.0, false), None);
}

/// A short's percentage stop reported with the long formula is restated with the core's division.
///
/// The 2026-07-17 report: a market short drew its stop on the take-profit side while Moonbot showed
/// it above the entry, and the core's own `StopLoss applied` line confirmed the higher trigger.
/// 97 under an entry of 100 is the long formula at -3%. The core's short for that percent is
/// `100 / 0.97`, not the symmetric mirror 103.
///
/// Mutation: restore `2 * entry - level`, or drop the restatement. The line lands on 103, or back
/// on the profit side, where it reads as a protective level that would never trigger.
///
/// Returns:
///     Nothing; a short's stop price stays above its entry, on the division.
#[test]
fn a_short_stop_reported_below_entry_is_restated_with_the_division() {
    let price = stop_loss_line_price(100.0, true, false, 97.0, true).expect("restated");
    assert!((price - 100.0 / 0.97).abs() < 1e-9, "got {price}");
    // Fixed levels are left alone: a dragged stop may sit anywhere on purpose.
    assert_eq!(
        stop_loss_line_price(100.0, true, true, 97.0, true),
        Some(97.0)
    );
}

/// A short's percentage stop is the core's division at the distances the logs disagree on.
///
/// `StopLoss applied (buyPrice 0.22650 stop -2.50% => 0.23231)` is `0.22650 / 0.975`. The
/// mirrored product is `0.22650 * 1.025`, and the same gap at -5% and -10% is what a manual
/// order and the chart line were both sending. A long stays `entry * (1 - pct/100)`. A price
/// the core has already resolved with the division sits above the entry and is drawn as reported.
///
/// Mutation: multiply a short by `(1 + pct/100)`. The three distances go red and the chart line
/// sits inside the trigger the core arms.
///
/// Returns:
///     Nothing; each distance matches the division, and a long is unchanged.
#[test]
fn a_short_percentage_stop_uses_the_cores_division() {
    let entry = 100.0;
    for (pct, keep) in [(2.5_f64, 0.975), (5.0, 0.95), (10.0, 0.9)] {
        let short = stop_loss_line_price(entry, true, false, pct, false).expect("unfilled short");
        let long = stop_loss_line_price(entry, false, false, pct, false).expect("unfilled long");
        assert!((short - entry / keep).abs() < 1e-9, "short -{pct}% {short}");
        assert!((long - entry * keep).abs() < 1e-9, "long -{pct}% {long}");
        // Filled, but the percent is not a plausible price beside this entry, so the same
        // conversion runs.
        let filled = stop_loss_line_price(entry, true, false, pct, true).expect("filled short");
        assert!(
            (filled - short).abs() < 1e-12,
            "filled short -{pct}% {filled}"
        );
        let helper = percentage_stop_price(entry, -pct, true).expect("helper");
        assert!(
            (helper - entry / keep).abs() < 1e-9,
            "helper -{pct}% {helper}"
        );
    }
    // The logged core line, rounded to five decimals, is the division and not the mirror.
    let logged = percentage_stop_price(0.22650, 2.5, true).expect("logged short");
    assert!((logged - 0.22650 / 0.975).abs() < 1e-12, "{logged}");
    assert!((logged - 0.23231).abs() < 5e-6, "{logged}");
    let resolved = 0.22650 / 0.975;
    assert_eq!(
        stop_loss_line_price(0.22650, true, false, resolved, true),
        Some(resolved)
    );
    // A short of 100% has no positive divisor.
    assert_eq!(stop_loss_line_price(entry, true, false, 100.0, false), None);
}

/// A key the exchange reports NO expiration for answers successfully with `is_known() == false`,
/// and the wire carries `Some(0)` days beside it. Letting that zero through would put every
/// perpetual key one day from expiry and light a permanent warning on it.
///
/// Oracle independent of the converter: the input is built through moonproto's own constructor for
/// the "no known time" case, and the assertion is on the absence of a number, not on a value the
/// converter chose.
#[test]
fn a_key_without_an_expiration_reports_no_day_count() {
    // "No known time" is a zero day-count on MoonProto's Delphi scale, whose epoch is 25 569 days
    // before the Unix one. The assertion below re-checks that this input really is the unknown
    // case, so a moved epoch fails loudly here instead of quietly testing nothing.
    let delphi_epoch_unix_seconds = -25_569.0 * 86_400.0;
    let unknown = moonproto::ApiExpirationTime::from_time(
        moonproto::MoonTime::from_unix_seconds(delphi_epoch_unix_seconds)
            .expect("the Delphi epoch is representable"),
    );
    assert!(!unknown.is_known(), "a zero day-count means no expiry");

    let expiry = api_key_expiry_from_proto(unknown, std::time::UNIX_EPOCH, None).unwrap();

    assert!(!expiry.known);
    assert_eq!(expiry.days_left, None, "no expiry is not zero days left");
    assert_eq!(expiry.at_unix, None);
}

/// A LEGACY answer (no `reported_days_left`) keeps a day count but NO absolute date: its timestamp
/// is the core's own local time, which nothing normalizes. Keeping it would make the un-normalized
/// value the preferred source in `days_left_at` and put a core in another time zone a day out; the
/// day count is aged from the receipt stamp instead.
#[test]
fn a_legacy_answer_keeps_a_count_but_no_date() {
    let in_ten_days = std::time::UNIX_EPOCH + std::time::Duration::from_secs(10 * 86_400);
    let legacy = moonproto::ApiExpirationTime::from_time(
        moonproto::MoonTime::from_system_time(in_ten_days).expect("representable"),
    );
    assert!(legacy.is_known());
    assert_eq!(
        legacy.reported_days_left(),
        None,
        "this constructor builds the legacy shape, which is the point of the test"
    );

    let expiry = api_key_expiry_from_proto(legacy, std::time::UNIX_EPOCH, None).unwrap();

    assert!(expiry.known);
    assert_eq!(expiry.days_left, Some(10), "derived from the date");
    assert_eq!(expiry.at_unix, None, "the un-normalized date is not kept");
    // With no date, the reader ages the count from the receipt stamp.
    assert_eq!(expiry.days_left_at(4 * 86_400_000), Some(6));
}

/// A connected core cannot be trading on a key that expired years ago, so a large negative count is
/// a core-side placeholder, not a fact. Observed live: two connected cores answer `-1000` while the
/// rest of the terminal's cores report no expiry at all. Accepting it would paint a red "expired"
/// warning on two healthy cores.
///
/// A recently-expired key is a REAL state and must survive, so the guard only rejects the far side.
#[test]
fn an_implausible_negative_count_is_not_taken_as_expired() {
    let placeholder = moonproto::ApiExpirationTime::from_time(
        moonproto::MoonTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(365 * 86_400),
        )
        .expect("representable"),
    );
    // Read a thousand days after that date: the derived count is about -1000.
    let long_after = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_365 * 86_400);

    assert!(api_key_expiry_from_proto(placeholder, long_after, None).is_none());
    let bybit = api_key_expiry_from_proto(
        placeholder,
        long_after,
        Some(moonproto::ExchangeCode::FBybit),
    )
    .unwrap();
    assert!(bybit.unlimited);
    assert_eq!(bybit.days_left_at(0), None);

    // Ten days past its date is an ordinary expired key and must be preserved.
    let recent = std::time::UNIX_EPOCH + std::time::Duration::from_secs(375 * 86_400);
    let expired = api_key_expiry_from_proto(placeholder, recent, None).unwrap();
    assert_eq!(expired.days_left, Some(-10));
}

/// The parser zeroes the expiration DATE whenever the core's timestamp is unusable, but still
/// returns the day count that came beside it. Gating the count on the date would turn "no date,
/// but 42 days left" into an unlimited key — an infinity glyph over a key with six weeks to live.
#[test]
fn a_count_survives_an_unusable_date() {
    let (days, unlimited) = api_days_and_unlimited(false, Some(42), None, false);

    assert!(!unlimited, "42 days is not an unlimited key");
    assert_eq!(days, Some(42));
}

/// The same answer with a ZERO count is the unlimited key: no date, nothing counting down. The
/// wire always puts that zero there, so reading it as a countdown would warn on every such key.
#[test]
fn no_date_and_no_count_is_an_unlimited_key() {
    let (days, unlimited) = api_days_and_unlimited(false, Some(0), None, false);

    assert!(unlimited);
    assert_eq!(days, None, "the zero is not a countdown");

    // A legacy answer carries no count field at all; an empty date still means unlimited.
    let (days, unlimited) = api_days_and_unlimited(false, None, None, false);
    assert!(unlimited);
    assert_eq!(days, None);
}

/// A dated answer is never unlimited, and a zero count on it is a real "less than a day left".
#[test]
fn a_dated_answer_keeps_its_count_including_zero() {
    let (days, unlimited) = api_days_and_unlimited(true, Some(0), None, false);
    assert!(!unlimited, "the date exists, so the key expires");
    assert_eq!(days, Some(0), "zero days left, not 'no expiry'");

    // No count field: the date-derived fallback supplies it.
    let (days, unlimited) = api_days_and_unlimited(true, None, Some(10), false);
    assert!(!unlimited);
    assert_eq!(days, Some(10));
}

/// Implausible counts are dropped on both paths, and dropping the count of an answer that HAS a
/// date must not turn it into an unlimited key — it is simply unusable.
#[test]
fn an_implausible_count_never_becomes_unlimited() {
    let (days, unlimited) = api_days_and_unlimited(true, Some(-1000), None, false);
    assert_eq!(days, None);
    assert!(
        !unlimited,
        "a dated answer stays dated even when its count is junk"
    );
}

/// Seconds in one day, matching the converter's own unit for the backwards-date check.
const DAY_SECS: i64 = 86_400;

#[test]
fn an_expired_binance_key_does_not_become_valid_again() {
    let now = 1_700_000_000;
    let expired = now - DAY_SECS / 2 - 1;
    let expiry = ApiKeyExpiry {
        at_unix: kept_at_unix(now, 1, expired, false),
        days_left: Some(1),
        checked_ms: now * 1_000,
        known: true,
        unlimited: false,
    };
    assert_eq!(expiry.days_left_at((expired - 1) * 1_000), Some(0));
    assert_eq!(expiry.days_left_at((expired + 1) * 1_000), Some(-1));
    assert_eq!(expiry.days_left_at(now * 1_000), Some(-1));
    assert_eq!(expiry.days_left_at((now + DAY_SECS) * 1_000), Some(-2));
}

/// A Bybit expiry mirrored into the past counts down from the receipt.
#[test]
fn a_backwards_date_is_anchored_on_the_day_count() {
    let now = 1_700_000_000;
    let days = 30;
    let published = now - i64::from(days) * DAY_SECS;

    let kept = kept_at_unix(now, days, published, true);

    assert_eq!(kept, Some(now + i64::from(days) * DAY_SECS));
}

/// The same stored answer, read five days later, shows N−5. Aging has to follow the forwarded
/// expiry: a frozen count would keep saying 30 while the key runs down during an outage, which
/// is why the date is stored at all.
#[test]
fn a_forwarded_expiry_ages_from_the_receipt() {
    let now = 1_700_000_000;
    let days = 30i32;
    let checked_ms = now * 1_000;
    let at_unix = kept_at_unix(now, days, now - i64::from(days) * DAY_SECS, true);
    let stored = ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(days),
        at_unix,
        checked_ms,
    };

    assert_eq!(stored.days_left_at(checked_ms), Some(days));
    assert_eq!(
        stored.days_left_at(checked_ms + 5 * DAY_SECS * 1_000),
        Some(days - 5)
    );
}

/// One day of skew still counts as the mirrored shape (a timezone, or the core rounding to a
/// calendar date). One second past that day does not: the date then wins, including when that
/// leaves the key in the past.
#[test]
fn a_backwards_date_tolerates_one_day_and_no_more() {
    let now = 1_700_000_000;
    let days = 30i32;
    let mirrored = now - i64::from(days) * DAY_SECS;
    let forward = now + i64::from(days) * DAY_SECS;

    assert_eq!(
        kept_at_unix(now, days, mirrored + DAY_SECS, true),
        Some(forward),
        "one day toward the present"
    );
    assert_eq!(
        kept_at_unix(now, days, mirrored - DAY_SECS, true),
        Some(forward),
        "one day further into the past"
    );
    assert_eq!(
        kept_at_unix(now, days, mirrored + DAY_SECS + 1, true),
        Some(mirrored + DAY_SECS + 1),
        "a second beyond one day keeps the published date"
    );
    assert_eq!(
        kept_at_unix(now, days, mirrored - DAY_SECS - 1, true),
        Some(mirrored - DAY_SECS - 1)
    );
}

/// A mirrored Bybit date can lie beyond the warning horizon.
#[test]
fn positive_bybit_counts_are_forwarded_only_when_mirrored() {
    let now = 1_700_000_000;
    for days in [1i32, 90, 91] {
        let published = now - i64::from(days) * DAY_SECS;
        assert_eq!(
            kept_at_unix(now, days, published, true),
            Some(now + i64::from(days) * DAY_SECS),
            "{days}"
        );
    }
    for days in [0i32, 91, -10] {
        let published = now - 10 * DAY_SECS;
        assert_eq!(
            kept_at_unix(now, days, published, true),
            Some(published),
            "{days} keeps the published date"
        );
    }
}

/// A date that already agrees with the count is a normal key. Rewriting it to `now + N days`
/// would drop the hour the exchange actually named.
#[test]
fn an_agreeing_future_date_is_kept() {
    let now = 1_700_000_000;
    let published = now + 30 * DAY_SECS + 3_600;

    assert_eq!(kept_at_unix(now, 30, published, true), Some(published));
}

/// A genuinely past date with a matching non-positive count is a key that has expired. The date
/// wins, and the aged count stays negative — that is what the column spells as expired and what
/// opens the warning. Forwarding it would hide a real expiry.
#[test]
fn a_past_date_with_a_matching_non_positive_count_stays_past() {
    let now = 1_700_000_000;
    let days = -10i32;
    let published = now + i64::from(days) * DAY_SECS;
    let checked_ms = now * 1_000;
    let at_unix = kept_at_unix(now, days, published, true);
    let stored = ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(days),
        at_unix,
        checked_ms,
    };

    assert_eq!(at_unix, Some(published));
    assert_eq!(stored.days_left_at(checked_ms), Some(days));
}

#[test]
fn only_bybit_uses_a_thousand_days_as_a_perpetual_marker() {
    assert_eq!(
        api_days_and_unlimited(true, Some(1000), Some(-1000), true),
        (None, true)
    );
    assert_eq!(
        api_days_and_unlimited(true, Some(1000), Some(1000), false),
        (Some(1000), false)
    );
}

/// A count the plausibility range REJECTS still proves the core was talking about a lifetime, so
/// the answer must not fall through to "unlimited". Deciding that flag after the filter would put
/// an infinity glyph on a key whose only number we just threw away.
#[test]
fn a_rejected_count_does_not_become_unlimited() {
    let (days, unlimited) = api_days_and_unlimited(false, Some(-1000), None, false);

    assert_eq!(days, None, "the junk count is not shown");
    assert!(
        !unlimited,
        "and it is not evidence of an unlimited key either"
    );
}

/// Wire text is stripped of what would let a core draw outside its own row, and bounded.
///
/// Regression target: the first version of the core-diagnostics projection kept these strings
/// verbatim. `venue::is_invisible_format` is public precisely so every display path filters the
/// same set — a bidi override inside a message reverses the text drawn after it, including text the
/// row never supplied — and the wire allows 65535 bytes per string on a value retained per core.
#[test]
fn wire_text_strips_invisible_marks_and_bounds_length() {
    // U+202E RIGHT-TO-LEFT OVERRIDE and U+200B ZERO WIDTH SPACE must not survive.
    assert_eq!(super::wire_text("a\u{202e}b\u{200b}c", 64), "abc");
    // Newlines and tabs would break a fixed-height table cell.
    assert_eq!(super::wire_text("one\ntwo\tthree", 64), "onetwothree");
    // Surrounding whitespace is not content.
    assert_eq!(super::wire_text("  padded  ", 64), "padded");

    // The clamp counts CHARACTERS, not bytes: a byte clamp would split a multi-byte character.
    assert_eq!(super::wire_text("привет", 3), "при");
    assert_eq!(
        super::wire_text(&"x".repeat(5_000), 2_000).chars().count(),
        2_000
    );

    // Nothing printable leaves nothing, rather than whitespace pretending to be a value.
    assert_eq!(super::wire_text("\u{200b}\u{feff}", 64), "");
}

/// A delivered finding proves the core can report, even before its first complete list.
///
/// Regression target: reading only `snapshot_received` counted a core as silent while its own row
/// was on screen. MoonProto's `apply_notification` pushes an item WITHOUT setting that flag, so the
/// case is reachable rather than hypothetical.
#[test]
fn a_delivered_finding_counts_as_support_before_the_first_list() {
    assert!(
        !super::problems_supported(false, 0),
        "nothing delivered yet"
    );
    assert!(
        super::problems_supported(false, 1),
        "a core that delivered a finding is not silent"
    );
    assert!(
        super::problems_supported(true, 0),
        "an answered core with no findings is not silent either"
    );
}

/// The publish gate is the ONLY way a reorder echo reaches the window: the tree draws a sent
/// arrangement until the core answers, and it recognises the answer by the strategy set arriving
/// again. A commutative fold here — the shape a sibling signature in `tree::cache` uses on purpose
/// — would make an order-only change invisible and strand that overlay for its whole window.
#[test]
fn a_reordered_set_is_a_different_signature() {
    let rows = [(1u64, 1i32, 100u64, true), (2, 1, 200, false)];
    let forward = super::strategies_publish_sig(rows.iter().copied());
    let reversed = super::strategies_publish_sig(rows.iter().rev().copied());
    assert_ne!(forward, reversed);
    // ... while the same set in the same order still says nothing changed.
    assert_eq!(forward, super::strategies_publish_sig(rows.iter().copied()));
}

/// The contents still matter as much as the sequence: one flag or one edit date moving on its own
/// must republish, which is what every non-order change relies on. Only that — the fold sums its
/// four per-row fields, so two changes that cancel out numerically are not separated, which is the
/// ordinary trade of a cheap signature and not something this asserts otherwise.
#[test]
fn a_changed_field_is_a_different_signature() {
    let base = [(1u64, 1i32, 100u64, true)];
    let checked_off = [(1u64, 1i32, 100u64, false)];
    let edited = [(1u64, 1i32, 101u64, true)];
    let sig = super::strategies_publish_sig(base.iter().copied());
    assert_ne!(
        sig,
        super::strategies_publish_sig(checked_off.iter().copied())
    );
    assert_ne!(sig, super::strategies_publish_sig(edited.iter().copied()));
}

/// Encoded folder paths are identities (MoonBot 7.74 F6+): a trailing space or a quoted slash is
/// kept exactly, and only what the library refuses is dropped.
#[test]
fn folder_projection_keeps_encoded_paths_exactly() {
    let raw = [
        "Group ",
        "Group",
        r#""EMA/USDT""#,
        "Group/Empty",
        "Group",
        "A//B",
        r#""broken"#,
    ];
    assert_eq!(
        super::display_folder_paths(raw.into_iter()),
        [r#""EMA/USDT""#, "Group", "Group ", "Group/Empty"]
    );
}

fn conn_fault(error: moonproto::ConnectError, info: Option<moonproto::ServerInfo>) -> ConnFault {
    super::conn_fault_from_proto(error, info, moonproto::StartupStatus::default())
}

/// The strategy-schema step announces itself by its wire command, not by the enum variant.
///
/// Both spellings are one step. A different case, or a name this build has never seen, stays
/// unnamed: guessing `BaseCheck` would put a "wrong core build" verdict on a step the terminal
/// simply does not know yet. The raw name is kept either way, so the panel can still show what
/// the core said.
#[test]
fn conn_fault_names_both_schema_spellings_and_leaves_an_unknown_step_unnamed() {
    let named = |raw: &'static str| {
        let fault = conn_fault(
            moonproto::ConnectError::Init(moonproto::InitError::CriticalStepTimedOut(raw)),
            None,
        );
        match fault.kind {
            ConnFaultKind::InitStepTimedOut { step, raw_step } => (step, raw_step),
            other => panic!("a timed-out step was stored as {other:?}"),
        }
    };

    assert_eq!(
        named("StrategySchema"),
        (
            Some(CoreInitStep::StrategySchema),
            "StrategySchema".to_string()
        )
    );
    assert_eq!(
        named("TStratSchemaRequest"),
        (
            Some(CoreInitStep::StrategySchema),
            "TStratSchemaRequest".to_string()
        )
    );
    assert_eq!(
        named("CoreStartupState"),
        (
            Some(CoreInitStep::CoreStartupState),
            "CoreStartupState".to_string()
        )
    );
    assert_eq!(named("NotARealStep"), (None, "NotARealStep".to_string()));
    assert_eq!(named("basecheck"), (None, "basecheck".to_string()));
}

/// Stopping the attempt ourselves is not a verdict about the core, and missing the handshake
/// keeps the deadline that actually expired.
///
/// `Canceled` and a closed send channel are both "we stopped". Folding `NotAuthenticated` into
/// that same arm would hide a core that never authorized. The deadline is stored in milliseconds:
/// a second and a half reported as one second, or as nanoseconds, is a different failure than the
/// one the transport hit.
#[test]
fn conn_fault_stopped_attempt_is_aborted_and_a_timeout_keeps_milliseconds() {
    let kind = |error| conn_fault(error, None).kind;
    assert_eq!(
        kind(moonproto::ConnectError::Canceled),
        ConnFaultKind::Aborted
    );
    assert_eq!(
        kind(moonproto::ConnectError::Init(
            moonproto::InitError::SendChannelClosed
        )),
        ConnFaultKind::Aborted
    );
    assert_eq!(
        kind(moonproto::ConnectError::Init(
            moonproto::InitError::NotAuthenticated
        )),
        ConnFaultKind::NotAuthenticated
    );
    assert_eq!(
        kind(moonproto::ConnectError::ConnectTimedOut {
            timeout: std::time::Duration::from_millis(1_500),
        }),
        ConnFaultKind::ConnectTimedOut { timeout_ms: 1_500 }
    );
}

/// A step the core rejected keeps the core's own text, and an unrecognised step is not renamed.
///
/// Dropping the message leaves the panel with a stage and no reason. Mapping an unknown name onto
/// `AuthCheck` would accuse the account of a failure that happened somewhere else.
#[test]
fn conn_fault_failed_step_keeps_the_cores_text_and_does_not_guess() {
    let failed = |step: &'static str, message: &str| {
        conn_fault(
            moonproto::ConnectError::Init(moonproto::InitError::CriticalStepFailed {
                step,
                message: message.to_string(),
            }),
            None,
        )
        .kind
    };
    assert_eq!(
        failed("AuthCheck", "account refused"),
        ConnFaultKind::InitStepFailed {
            step: Some(CoreInitStep::AuthCheck),
            raw_step: "AuthCheck".to_string(),
            message: "account refused".to_string(),
        }
    );
    assert_eq!(
        failed("FutureStep", "nope"),
        ConnFaultKind::InitStepFailed {
            step: None,
            raw_step: "FutureStep".to_string(),
            message: "nope".to_string(),
        }
    );
}

/// A blank key and a key that is not an export are different faults, and neither invents a core.
///
/// No client was built, so there is no identity and no startup to carry. Collapsing the two onto
/// one `empty` flag would tell the user they left the field blank when they pasted garbage, or
/// the reverse.
#[test]
fn conn_fault_blank_key_differs_from_a_pasted_key() {
    let blank = super::key_fault(true);
    let pasted = super::key_fault(false);
    assert_eq!(blank.kind, ConnFaultKind::KeyUnparsable { empty: true });
    assert_eq!(pasted.kind, ConnFaultKind::KeyUnparsable { empty: false });
    assert!(!blank.identity.has_identity);
    assert_eq!(blank.identity.server_version, None);
    assert_eq!(blank.identity.moonproto_version, None);
    assert_eq!(blank.startup, CoreStartupStatus::default());
    assert_eq!(pasted.identity, blank.identity);
    assert_eq!(pasted.startup, blank.startup);
}

/// A version number with no bot id is not proof the core answered, and a stall is not a step timeout.
///
/// The payload and the startup mask are published on different paths. Treating "some version
/// arrived" as `has_identity` manufactures an answer out of a payload that never identified the
/// core, and swapping the two version fields puts the protocol number where the core build goes.
/// A stall stored as `InitStepTimedOut` would then read that same snapshot as evidence about the
/// core.
#[test]
fn conn_fault_stall_does_not_invent_an_identity_from_a_version() {
    let info = moonproto::ServerInfo {
        server_version: Some(42),
        moonproto_version: Some(9),
        ..moonproto::ServerInfo::default()
    };
    let startup = CoreStartupStatus {
        current_step: Some(CoreInitStep::AuthCheck),
        elapsed_ms: 42_000,
        ..CoreStartupStatus::default()
    };
    let fault = super::stall_fault(Some(info), startup);
    assert_eq!(fault.kind, ConnFaultKind::StartupStalled);
    assert!(!fault.identity.has_identity);
    assert_eq!(fault.identity.server_version, Some(42));
    assert_eq!(fault.identity.moonproto_version, Some(9));
    assert_eq!(fault.startup.current_step, Some(CoreInitStep::AuthCheck));
    assert_eq!(fault.startup.elapsed_ms, 42_000);
}

/// A local bind failure counts the sweeps and freezes the startup it was detected on.
///
/// The count is how many complete 200-port sweeps failed. Hard-coding it, or dropping the
/// snapshot, would show either "never tried" or a startup from a different moment. Sent and
/// received packet counts are different numbers so a swap in the frozen snapshot is visible.
#[test]
fn conn_fault_bind_failure_counts_sweeps_and_keeps_its_startup() {
    let mut startup = moonproto::StartupStatus::default();
    startup.current_local_udp_port = Some(31_111);
    startup.current_port_sent_packets = 4;
    startup.current_port_received_packets = 7;
    let fault = super::bind_fault(3, None, startup);
    assert_eq!(
        fault.kind,
        ConnFaultKind::LocalBindFailed {
            consecutive_failures: 3
        }
    );
    assert!(!fault.identity.has_identity);
    assert_eq!(fault.startup.current_local_udp_port, Some(31_111));
    assert_eq!(fault.startup.current_port_sent_packets, 4);
    assert_eq!(fault.startup.current_port_received_packets, 7);
}

#[test]
fn a_short_percentage_take_uses_the_cores_division() {
    let entry = 100.0;
    for pct in [1.0_f64, 2.5, 10.0] {
        let gain = 1.0 + pct / 100.0;
        let short = percentage_take_price(entry, pct, true).expect("short");
        let long = percentage_take_price(entry, pct, false).expect("long");
        assert!((short - entry / gain).abs() < 1e-9, "short +{pct}% {short}");
        assert!((long - entry * gain).abs() < 1e-9, "long +{pct}% {long}");
    }
    // The site's example: a short's take of +50 % at 100 stands at 66.6.
    let site = percentage_take_price(100.0, 50.0, true).expect("site");
    assert!((site - 200.0 / 3.0).abs() < 1e-9, "{site}");
    assert_eq!(percentage_take_price(entry, 0.0, true), None);
    assert_eq!(percentage_take_price(0.0, 2.0, false), None);
    assert_eq!(percentage_take_price(entry, f64::NAN, true), None);
}

/// The core sends the hours-window pair first and the last-N-trades pair second (#863): a trade
/// count above the N the trades stop is capped at can only belong to the hours window. Distinct
/// hand-chosen values per wire field can land only in the counter they belong to.
#[test]
#[allow(clippy::field_reassign_with_default)] // a literal cannot name moonproto's feature-gated `uid`
fn profit_state_puts_the_first_wire_pair_on_the_hours_stop() {
    let mut proto = moonproto::ProfitStateCommand::default();
    proto.rep_total_profit = -177.24;
    proto.rep_total_trades = 103;
    proto.rep_trades_total = 4.5;
    proto.rep_count_trades = 7;
    let state = profit_state_from_proto(&proto);

    assert_eq!(state.hourly_profit, -177.24);
    assert_eq!(state.hourly_trades, 103);
    assert_eq!(state.total_profit, 4.5);
    assert_eq!(state.total_trades, 7);
}

/// Regression target (BB1 FIGHTUSDT, 2026-12-01): a manual order's unfixed stop arrives as a
/// placeholder priced from the CLICK with the long's formula, while the core arms its trigger from
/// the average fill and the general -3.6%. The short below was drawn at 0.016037 (-6.5% of the
/// entry) and the long at -3.21%; the core held both at exactly -3.6% of the fill.
///
/// Mutation: draw the wire level, or measure from anything but `entry`, and both sides go red.
#[test]
fn an_unfixed_stop_is_drawn_where_the_core_arms_it() {
    // The live short: fill 0.015052806, placeholder 0.014129348 = click 0.014657 * 0.964.
    let fill = 0.015_052_806_167_400_882;
    let short =
        armed_unfixed_stop_price(fill, true, false, true, false, Some(-3.6)).expect("armed stop");
    assert!((short - fill / 0.964).abs() < 1e-9, "short stop {short}");
    // The live long: fill 0.014996713, placeholder 0.014514948.
    let fill = 0.014_996_713_423_831_071;
    let long =
        armed_unfixed_stop_price(fill, false, false, true, false, Some(-3.6)).expect("armed stop");
    assert!((long - fill * 0.964).abs() < 1e-9, "long stop {long}");
    // After the fill the core arms EVERY unfixed stop this way, a strategy order's included.
    // `price_drop_level` is an f32 on the wire, so -3.6 arrives as -3.5999999.
    let strategy =
        armed_unfixed_stop_price(100.0, false, false, true, true, Some(-3.6)).expect("armed stop");
    assert!(
        (strategy - 96.4).abs() < 1e-6,
        "strategy order stop {strategy}"
    );
}

/// What stays on the wire's reading: a fixed price, a strategy that will fix the stop at the fill
/// (before that fill), and a drop level that is unknown, zero or positive.
///
/// Mutation: drop the `!filled` condition and a strategy order's pending stop is drawn at the
/// general level its strategy is about to replace.
#[test]
fn a_fixed_or_strategy_owned_stop_keeps_the_wire_reading() {
    assert_eq!(
        armed_unfixed_stop_price(100.0, true, true, true, false, Some(-3.6)),
        None
    );
    assert_eq!(
        armed_unfixed_stop_price(100.0, true, false, false, true, Some(-3.6)),
        None
    );
    assert_eq!(
        armed_unfixed_stop_price(100.0, true, false, true, false, None),
        None
    );
    assert_eq!(
        armed_unfixed_stop_price(100.0, true, false, true, false, Some(0.0)),
        None
    );
    assert_eq!(
        armed_unfixed_stop_price(100.0, false, false, true, false, Some(3.6)),
        None
    );
    // A manual order before its fill is measured from its limit, where it will fill.
    let pending = armed_unfixed_stop_price(100.0, false, false, false, false, Some(-3.6))
        .expect("armed stop");
    assert!((pending - 96.4).abs() < 1e-6, "unfilled stop {pending}");
}

/// Regression target (#1593): on a coin-margined market the open-order PnL disagreed with the
/// Assets panel by the factor entry / take-profit. The remaining exit leg was converted from
/// contracts into coins at the take-profit price, while the entry leg and Assets convert at the
/// entry. Ten BTCUSD contracts ($100 each) long from 100 000 with the take at 110 000 earn
/// `10 × 100 × (110 000 / 100 000 − 1)` = $100 at the take: the inverse PnL formula, which owes
/// nothing to this code.
///
/// Mutation: make `exit_leg_conversion_price` prefer the take-profit again and PNL TP reads $90.91.
/// The test covers that helper and `order_math`, not `build_order_row`'s call to it.
#[test]
fn an_inverse_exit_leg_converts_at_the_entry_like_assets() {
    let (entry, take, contracts, contract_usd) = (100_000.0, 110_000.0, 10.0, 100.0);
    let mut row = overlay_row(1, 0);
    row.is_short = false;
    row.filled = true;
    row.fill_pct = 100.0;
    row.buy_price = entry;
    row.sell_price = take;
    row.size = contract_qty_in_coins(contracts, entry, contract_usd, true);
    row.remaining_size = contract_qty_in_coins(
        contracts,
        exit_leg_conversion_price(entry, take),
        contract_usd,
        true,
    );
    let pnl_tp = crate::feed::order_math::order_pnl_at_tp(&row).expect("a position with a take");
    let inverse_pnl = contracts * contract_usd * (take / entry - 1.0);
    assert!(
        (pnl_tp - inverse_pnl).abs() < 1e-9,
        "PNL TP {pnl_tp}, inverse formula {inverse_pnl}"
    );
}

/// Only a coin-margined market converts contracts: a Gate quanto contract names its quote and the
/// core already counts it in coins, and a Hyperliquid linear market reports no quote but a contract
/// size of one. An exit leg whose entry is not known yet still converts at the take-profit.
///
/// Mutation: drop the empty-quote or the `contract_size != 1` test, or the take-profit fallback.
#[test]
fn only_an_inverse_market_converts_contracts() {
    assert_eq!(contract_qty_in_coins(3.0, 0.0001, 10_000.0, false), 3.0);
    assert_eq!(contract_qty_in_coins(3.0, 50.0, 1.0, true), 3.0);
    assert_eq!(exit_leg_conversion_price(0.0, 110.0), 110.0);
    assert_eq!(exit_leg_conversion_price(f64::NAN, 110.0), 110.0);
}

/// The three answers a core gives about its name stay apart through the projection: no such
/// setting, no prefix, a prefix.
///
/// Mutation: default a missing name to an empty one. The window would then offer to edit a name on
/// a core that ignores the request.
#[test]
fn a_missing_bot_name_is_not_an_empty_one() {
    let name = |raw: serde_json::Value| {
        let state: moonproto::state::TelegramState =
            serde_json::from_value(raw).expect("valid state");
        telegram_from_proto(&state).bot_name
    };
    assert_eq!(
        name(serde_json::json!({ "settings_supported": true })),
        None
    );
    assert_eq!(
        name(serde_json::json!({ "bot_name": "" })),
        Some(String::new())
    );
    assert_eq!(
        name(serde_json::json!({ "bot_name": "Desk-1" })),
        Some("Desk-1".to_string())
    );
}

#[test]
fn legacy_bybit_dates_age_as_counts_in_either_direction() {
    let check = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100 * 86400);
    for expiry in [97, 103] {
        let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(expiry * 86400);
        let legacy = moonproto::ApiExpirationTime::from_time(
            moonproto::MoonTime::from_system_time(date).unwrap(),
        );
        let stored =
            api_key_expiry_from_proto(legacy, check, Some(moonproto::ExchangeCode::ByBit)).unwrap();
        assert_eq!(stored.at_unix, None);
        assert_eq!(stored.days_left, Some(3));
        assert_eq!(stored.days_left_at(stored.checked_ms + 86400000), Some(2));
    }
}
