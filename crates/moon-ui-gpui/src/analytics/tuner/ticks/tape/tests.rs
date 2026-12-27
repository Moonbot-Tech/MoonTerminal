use super::*;

fn tick(time_ms: f64, price: f32, qty: f32, side: Side) -> Tick {
    Tick {
        time_ms,
        price,
        qty,
        side,
    }
}

fn as_read(t: &Tick) -> (f64, f32, f32, Side) {
    (t.time_ms, t.price, t.qty, t.side)
}

#[test]
fn a_packed_print_holds_all_four_inputs_in_twelve_bytes() {
    let ticks = vec![
        tick(1_790_129_435_428.0, 2.799, 12.0, Side::Sell),
        tick(1_790_129_435_428.0, 2.799, 3.0, Side::Buy),
        tick(1_790_129_445_561.0, 2.580_848_7, 7.5, Side::Sell),
        tick(1_790_129_805_561.0, 0.000_012_34, 1.0, Side::Buy),
    ];
    let tape = PackedTape::pack(ticks.clone());
    assert!(matches!(tape, PackedTape::Packed { .. }));
    assert_eq!(tape.len(), 4);
    assert_eq!(tape.bytes(), 4 * 12);
    let back = tape.unpack();
    assert_eq!(
        back.iter().map(as_read).collect::<Vec<_>>(),
        ticks.iter().map(as_read).collect::<Vec<_>>()
    );
}

#[test]
fn a_tape_that_would_lose_something_is_kept_as_it_came() {
    let plain = |ticks: Vec<Tick>| {
        let tape = PackedTape::pack(ticks.clone());
        assert!(matches!(tape, PackedTape::Plain(_)), "{ticks:?}");
        assert_eq!(tape.bytes(), ticks.len() * std::mem::size_of::<Tick>());
        assert_eq!(
            tape.unpack().iter().map(as_read).collect::<Vec<_>>(),
            ticks.iter().map(as_read).collect::<Vec<_>>()
        );
    };
    // A fractional millisecond.
    plain(vec![
        tick(1_000.0, 1.0, 1.0, Side::Buy),
        tick(1_000.5, 1.0, 1.0, Side::Buy),
    ]);
    // A span past a u32 of milliseconds.
    plain(vec![
        tick(0.0, 1.0, 1.0, Side::Buy),
        tick(f64::from(u32::MAX) + 1.0, 1.0, 1.0, Side::Buy),
    ]);
    // A print before the first: its offset would be negative. (Order past the first print is
    // kept as it came either way; the worker answers sorted.)
    plain(vec![
        tick(2_000.0, 1.0, 1.0, Side::Buy),
        tick(1_000.0, 1.0, 1.0, Side::Buy),
    ]);
    // A price the sign bit cannot carry.
    plain(vec![tick(1_000.0, 0.0, 1.0, Side::Sell)]);
}

/// Small dips do not move the weighted stop. Large ones do. The volume
/// expression needs the same quantities even when no stop fires.
#[test]
fn packed_variants_keep_weighted_stops_and_volume_exits() {
    use moon_core::db::tuner::ticks::{
        EntryParams, ExitKind, ExitParams, ModelSettings, StopAnchor, custom_ema, simulate,
    };
    let mut deal = crate::test_support::fixtures::deals(1).pop().unwrap();
    deal.buy_ms = 10_000;
    deal.close_ms = 11_000;
    deal.buy_price = 100.0;
    deal.sell_price = 102.0;
    let mut exit = ExitParams {
        sell_price_pct: 2.0,
        stop_loss_pct: -3.0,
        use_market_order: true,
        model: ModelSettings {
            latency_ms: 100.0,
            ..Default::default()
        },
        ..Default::default()
    };
    deal.stop_anchor = Some(StopAnchor::of(&deal, &exit, None));
    let check = |ticks: Vec<Tick>, exit: &ExitParams, expected| {
        let run = |t: &[Tick]| simulate(&deal, t, &EntryParams::Fact, exit, None);
        let original = run(&ticks);
        assert_eq!(original.exit.unwrap().kind, expected);
        assert_eq!(run(&PackedTape::pack(ticks).unpack()), original);
    };
    exit.stop_loss_pct = -1.0;
    for (dip, other, expected) in [(1., 9., ExitKind::Take), (9., 1., ExitKind::Stop)] {
        let prints = [0, 300, 350, 380, 390, 430, 460, 470, 600, 1000].map(|ms| {
            let (price, qty) = match ms {
                380 | 460 => (98., dip),
                1000 => (102., other),
                _ => (100., other),
            };
            tick(10_000. + f64::from(ms), price, qty, Side::Sell)
        });
        check(prints.to_vec(), &exit, expected);
    }
    exit.custom_ema = Some(Arc::new(custom_ema::parse("Vol(0,5s)>100").unwrap()));
    let prints = (5..=12)
        .map(|s| {
            let qty = if s == 10 { 0.5 } else { 0.01 };
            tick(f64::from(s * 1000), 100., qty, Side::Sell)
        })
        .collect();
    check(prints, &exit, ExitKind::CustomEma);
}

#[test]
fn an_empty_tape_holds_nothing() {
    let tape = PackedTape::pack(Vec::new());
    assert_eq!(tape.len(), 0);
    assert_eq!(tape.bytes(), 0);
    assert!(tape.unpack().is_empty());
}

/// A shared cutoff in sample preparation would lose the long row's answered 90 s exit.
/// Preparing the trade picture alone must use the same trail as preparing variant columns.
#[test]
fn samples_and_single_pictures_keep_each_rows_own_exit_horizon() {
    use moon_core::db::tuner::ticks::Deltas;
    use moon_core::db::tuner::ticks::ModelSettings;
    use moon_core::db::tuner::ticks::search::variant_tally;

    let pending = |uid, trail_ms| PendingDeal {
        deal: Deal {
            report_uid: uid,
            record_id: 0,
            core_uid: 1,
            core_name: "CORE_A".into(),
            strategy_id: 1,
            kind: "PumpsDetection".into(),
            coin: "XALPHA".into(),
            buy_ms: 1_000,
            close_ms: 2_000,
            buy_price: 100.0,
            sell_price: 100.2,
            spent: 1_000.0,
            is_short: false,
            sell_reason: String::new(),
            fact_pnl: 2.0,
            sizing: None,
            pnl_pct: false,
            profit: None,
            deltas: Deltas::default(),
            tick: None,
            pre_spike_ask: None,
            archived_take: None,
            fact_modifier: None,
            hook_depth_pct: None,
            drops_detect: None,
            hook_stated_take_pct: None,
            strike_detect: None,
            step_lag_ms: 0.0,
            ticker_phase: None,
            round_trip_ms: None,
            leverage: None,
            stop_anchor: None,
            delta_track: None,
            quotes: None,
            bars: None,
            own_entry: None,
            buy_set_ms: None,
            corridor: None,
            entry_placed: None,
            gap: None,
        },
        tape: PackedTape::pack(vec![
            tick(1_000.0, 100.0, 1.0, Side::Buy),
            tick(2_000.0, 100.2, 1.0, Side::Buy),
            tick(62_000.0, 100.2, 1.0, Side::Buy),
            tick(92_000.0, 101.0, 1.0, Side::Buy),
            tick(182_000.0, 101.0, 1.0, Side::Buy),
            tick(182_001.0, 102.0, 1.0, Side::Buy),
        ]),
        entry_line: None,
        trail_ms,
        own: Arc::new(HashMap::new()),
    };
    let short = pending(1, 60_000);
    let long = pending(2, 180_000);
    let picture = long.clone().prepare();
    let deals = prepare_sample(vec![short, long]);
    assert_eq!(deals[0].ticks.last().expect("short tape").time_ms, 62_000.0);
    assert_eq!(deals[1].ticks.last().expect("long tape").time_ms, 182_000.0);
    assert_eq!(picture.ticks.len(), deals[1].ticks.len());
    let score = variant_tally(
        &deals,
        &HashMap::new(),
        "PumpsDetection",
        &[("SellPrice".into(), "1".into())],
        ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
    );
    assert_eq!((score.tally.n, score.open), (1, 1));
}
