use super::*;

/// A setup with one market and one tape over it, valid as it stands.
fn setup() -> Setup {
    let (from, to) = (
        UnixUs::from_ms(1_800_000_300_000),
        UnixUs::from_ms(1_800_000_600_000),
    );
    let delay = DelayUs { min: 1, max: 2 };
    Setup {
        seed: 7,
        warmup: from,
        trade: Period { from, to },
        events: true,
        delay_prints: false,
        exit_reasons: false,
        entry_snapshots: false,
        fixed_phase: false,
        timezone_minutes: 180,
        balance: 1000.0,
        maker_fee: 0.0002,
        taker_fee: 0.0005,
        delays: Delays {
            market: delay,
            command: delay,
            reply: delay,
            private: delay,
        },
        markets: vec![Market {
            symbol: "币USDT".into(),
            venue: "Binance".into(),
            background: false,
            futures: true,
            inverse: false,
            amends_in_place: true,
            btc: false,
            isolated: false,
            price_step: 0.1,
            qty_step: 0.01,
            min_qty: 0.01,
            min_notional: 5.0,
            contract_size: 1.0,
            leverage: 5.0,
            candles: Vec::new(),
        }],
        tapes: vec![Tape {
            id: 1,
            market: 0,
            source: 0,
            role: Role::Trades,
            bin_zone_minutes: 0,
            period: Period { from, to },
        }],
        options: Vec::new(),
    }
}

/// A candle by its opening time.
fn candle(t_open_ms: i64) -> ChartCandle {
    ChartCandle {
        t_open_ms: t_open_ms as f64,
        open: 1.0,
        high: 4.0,
        low: 0.5,
        close: 2.0,
        volume: 99.0,
        quote_volume: 10.0,
    }
}

/// The flags word: after the seed and three moments.
fn flags(conditions: &[u8]) -> u32 {
    u32::from_le_bytes(conditions[32..36].try_into().unwrap())
}

fn text() -> Variant {
    Variant::text("##Begin_Strategy\n##End_Strategy", vec![5])
}

/// The masks as the protocol's description numbers them.
#[test]
fn every_choice_sets_its_own_flag() {
    let binary = Variant::binary(vec![1].into(), vec![2], Vec::new());
    let one = |change: &dyn Fn(&mut Setup), variant: &Variant| {
        let mut setup = setup();
        change(&mut setup);
        flags(&encode_one(&setup, variant).unwrap())
    };
    assert_eq!(one(&|_| {}, &binary), 0);
    assert_eq!(one(&|s| s.events = false, &binary), 1);
    assert_eq!(one(&|s| s.delay_prints = true, &binary), 2);
    assert_eq!(one(&|s| s.fixed_phase = true, &binary), 4);
    assert_eq!(one(&|_| {}, &text()), 8);
    let candles = |s: &mut Setup| s.markets[0].candles = vec![candle(1_800_000_000_000)];
    assert_eq!(one(&candles, &binary), 32);
    assert_eq!(one(&|s| s.entry_snapshots = true, &binary), 64);
    assert_eq!(one(&|s| s.exit_reasons = true, &binary), 128);
    assert_eq!(flags(&encode_batch(&setup(), &[&binary]).unwrap()), 16);
}

/// Milliseconds of the rows become microseconds everywhere else, and an inclusive span ends after
/// its last millisecond.
#[test]
fn a_coverage_span_is_covered_to_the_end_of_its_last_millisecond() {
    let period = Period::covering_ms((1_800_000_000_000, 1_800_000_000_999));
    assert_eq!(period.from.us(), 1_800_000_000_000_000);
    assert_eq!(period.to.us(), 1_800_000_001_000_000);
    assert_eq!(UnixUs::from_us(1_500).ms(), 1.5);
}

#[test]
fn candles_are_cut_to_those_closed_by_the_warm_up() {
    let step = CANDLE_MS;
    let rows: Vec<_> = (0..600).map(|at| candle(at * step)).collect();
    // 100 s into the candle that opened at 550 steps: the last closed one opened at 549.
    let closed = closed_candles(&rows, UnixUs::from_ms(550 * step + 100_000));
    assert_eq!(closed.len(), MAX_CANDLES);
    assert_eq!(closed.last().unwrap().t_open_ms, (549 * step) as f64);
    // Exactly at a boundary the candle before it is closed.
    let closed = closed_candles(&rows, UnixUs::from_ms(step));
    assert_eq!(closed.len(), 1);
    assert!(closed_candles(&rows, UnixUs::from_ms(step - 1)).is_empty());
}

#[test]
fn a_candle_row_is_28_bytes_with_the_turnover_last() {
    let mut setup = setup();
    setup.markets[0].candles = vec![candle(1_800_000_000_000)];
    let bytes = encode_one(&setup, &text()).unwrap();
    let row = &bytes[bytes.len() - 28..];
    assert_eq!(row[..8], 1_800_000_000_000_i64.to_le_bytes());
    assert_eq!(row[24..], 10.0_f32.to_le_bytes());
    assert_eq!(bytes[bytes.len() - 30..][..2], [1, 0]);
}

#[test]
fn what_the_layout_cannot_carry_is_an_error() {
    let fails = |change: &dyn Fn(&mut Setup)| {
        let mut setup = setup();
        change(&mut setup);
        encode_one(&setup, &text()).unwrap_err()
    };
    let far = UnixUs::from_us(i64::MAX);
    assert_eq!(fails(&|s| s.warmup = far), InputError::Period);
    assert_eq!(fails(&|s| s.trade.to = s.trade.from), InputError::Period);
    assert_eq!(
        fails(&|s| s.tapes[0].period.from = far),
        InputError::EmptyTape
    );
    assert_eq!(fails(&|s| s.tapes[0].market = 1), InputError::NoSuchMarket);
    assert_eq!(
        fails(&|s| s.markets[0].symbol = "x".repeat(65_536)),
        InputError::TooLong("a market name")
    );
    assert_eq!(
        fails(&|s| s.options = vec![Default::default(); 65_536]),
        InputError::TooMany {
            what: "options",
            limit: 65_535
        }
    );
    // Off the 5-minute step, out of order, still open when the warm-up starts, too many.
    let step = CANDLE_MS;
    let first = 1_800_000_000_000;
    let candles = |rows: Vec<ChartCandle>| {
        fails(&move |s: &mut Setup| s.markets[0].candles.clone_from(&rows))
    };
    assert_eq!(candles(vec![candle(first - 1)]), InputError::Candle);
    assert_eq!(
        candles(vec![candle(first - step), candle(first - step)]),
        InputError::Candle
    );
    assert_eq!(
        candles(vec![ChartCandle {
            t_open_ms: f64::NAN,
            ..candle(0)
        }]),
        InputError::Candle
    );
    assert_eq!(candles(vec![candle(first + step)]), InputError::OpenCandle);
    assert!(matches!(
        candles((0..501).map(|at| candle(at * step)).collect()),
        InputError::TooMany { limit: 500, .. }
    ));
}

#[test]
fn a_batch_needs_variants_of_one_form_and_schema() {
    let binary = |schema: u8| Variant::binary(vec![schema].into(), vec![2], Vec::new());
    let batch = |variants: &[&Variant]| encode_batch(&setup(), variants);
    assert_eq!(batch(&[]), Err(InputError::NoVariants));
    assert_eq!(
        batch(&[&binary(1), &binary(2)]),
        Err(InputError::MixedVariants)
    );
    assert_eq!(
        batch(&[&binary(1), &text()]),
        Err(InputError::MixedVariants)
    );
    assert!(batch(&[&binary(1), &binary(1)]).is_ok());
    let text = text();
    assert!(matches!(
        batch(&vec![&text; MAX_VARIANTS + 1]),
        Err(InputError::TooMany { .. })
    ));
}
