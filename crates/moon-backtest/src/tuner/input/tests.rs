use super::super::history::Btc;
use super::*;
use moon_market_record::venue::venue;
use moon_tape_model::ticks::fixtures;

/// Twelve minutes past the hour of some day.
const START: i64 = 1_797_845_520_000;

fn candle(t_open_ms: i64, close: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: t_open_ms as f64,
        open: 100.0,
        high: 110.0,
        low: 90.0,
        close,
        volume: 8.0,
        quote_volume: 800.0,
    }
}

fn tick(t_ms: i64, price: f32, qty: f32) -> Tick {
    Tick {
        time_ms: t_ms as f64,
        price,
        qty,
        side: Side::Sell,
    }
}

/// A deal bought a minute into the tape and sold a minute later.
fn deal() -> Deal {
    Deal {
        buy_ms: START + 60_000,
        close_ms: START + 120_000,
        ..fixtures::deal()
    }
}

/// The deal's run over these stretches of tape, with `history` before it.
fn make(covered: &[(i64, i64)], ticks: &[Tick], history: &History) -> Result<DealRun, Missing> {
    DealRun::new(&Inputs {
        deal: &deal(),
        venue: venue(4),
        ticks,
        covered: &Coverage::from_spans(covered.iter().copied()),
        history,
        profile: &Profile::default(),
    })
}

#[test]
fn the_market_starts_at_the_boundary_and_the_trading_with_the_tape() {
    let boundary = START - 120_000;
    let ticks = [tick(START, 100.5, 3.0), tick(START + 90_000, 100.4, 5.0)];
    let history = History {
        // The last one closes inside the run and is what the run must not know yet.
        coin: vec![candle(boundary - 300_000, 101.0), candle(boundary, 105.0)],
        btc: None,
    };
    let run = make(&[(START, START + 180_000)], &ticks, &history).unwrap();
    let setup = &run.run.setup;
    assert_eq!(setup.warmup, UnixUs::from_ms(boundary));
    assert_eq!(setup.trade, Period::covering_ms((START, START + 180_000)));
    assert_eq!(setup.markets[0].candles, history.coin[..1]);
    let added = tick(boundary, 101.0, ADDED_QTY);
    let mut prints = vec![Tick {
        side: Side::Buy,
        ..added
    }];
    prints.extend(ticks);
    assert_eq!(run.run.sources[0], Source::prints(&prints));
    let short = Note::ShortHistory { candles: 1 };
    // A candle that closed earlier is no price at the boundary: the tape's own first is.
    let stale = History {
        coin: vec![candle(boundary - 600_000, 101.0)],
        btc: None,
    };
    let stale = make(&[(START, START + 180_000)], &ticks, &stale).unwrap();
    prints[0].price = 100.5;
    assert_eq!(stale.run.sources[0], Source::prints(&prints));
    let settings = Variant::text("", Vec::new());
    assert_eq!(
        run.run.remarks[..],
        [
            Remark::Run(short),
            Remark::NoRoundTrip,
            Remark::Run(Note::NoBtc)
        ]
    );
    crate::request::encode_one(setup, &settings).expect("a request");
}

#[test]
fn a_tape_with_a_hole_inside_the_trade_is_not_run() {
    let ticks = [tick(START, 100.5, 3.0), tick(START + 150_000, 100.4, 5.0)];
    let none = History::default();
    let ends = [(START, START + 80_000), (START + 100_000, START + 180_000)];
    assert_eq!(make(&ends, &ticks, &none).unwrap_err(), Missing::WholeTape);
    // A hole before the trade only cuts what is before it off.
    let before = [(START - 90_000, START - 60_000), (START, START + 180_000)];
    let run = make(&before, &ticks, &none).unwrap();
    assert_eq!(run.run.setup.trade.from, UnixUs::from_ms(START));
    let bare = ticks.map(|t| Tick { qty: 0.0, ..t });
    let whole = [(START, START + 180_000)];
    assert_eq!(make(&whole, &bare, &none).unwrap_err(), Missing::Quantities);
}

#[test]
fn btc_is_its_minutes_and_five_minute_candles_where_none_is_held() {
    let from = START - 120_000;
    let btc = Btc {
        fives: vec![
            candle(from - 300_000, 99.0),
            candle(from, 95.0),
            candle(from + 300_000, 120.0),
        ],
        minutes: vec![candle(from, 102.0)],
    };
    let prints = btc_prints(&btc, from, from + 400_000);
    let seen: Vec<_> = prints
        .iter()
        .map(|p| (p.time_ms as i64 - from, p.price))
        .collect();
    // A rising candle turns away from its low; the five-minute one of a held minute is not told.
    assert_eq!(
        seen,
        [
            (0, 100.0),
            (15_000, 90.0),
            (30_000, 110.0),
            (45_000, 102.0),
            (300_000, 100.0),
            (375_000, 90.0)
        ]
    );
    let quiet = Btc {
        fives: vec![candle(from - 300_000, 99.0)],
        minutes: Vec::new(),
    };
    let held = btc_prints(&quiet, from, from + 400_000);
    assert_eq!((held.len(), held[0].price), (1, 99.0));
}

#[test]
fn a_coin_margined_market_is_counted_in_contracts() {
    // One contract, three and seven, of 10 dollars, in coins.
    let ticks = [
        tick(START, 5_000.0, 0.002),
        tick(START + 90_000, 4_612.34, 30.0 / 4_612.34),
        tick(START + 91_000, 4_612.34, 70.0 / 4_612.34),
    ];
    let run = DealRun::new(&Inputs {
        deal: &deal(),
        venue: venue(6),
        ticks: &ticks,
        covered: &Coverage::one((START, START + 180_000)),
        history: &History::default(),
        profile: &Profile::default(),
    });
    let run = run.unwrap();
    let market = &run.run.setup.markets[0];
    assert!(market.inverse && market.futures);
    assert_eq!((market.contract_size, market.qty_step), (10.0, 1.0));
    let mut prints = vec![Tick {
        side: Side::Buy,
        ..tick(START - 120_000, 5_000.0, ADDED_QTY)
    }];
    prints.extend(
        ticks
            .iter()
            .zip([1.0, 3.0, 7.0])
            .map(|(t, qty)| Tick { qty, ..*t }),
    );
    assert_eq!(run.run.sources[0], Source::prints(&prints));
}

/// Whole coins at a round price are contracts by their worth like any others: read as a count they
/// would fill an order of five hundred contracts by two.
#[test]
fn whole_coins_are_counted_by_their_worth() {
    let counted = |price: f32, coins: &[f32]| -> Vec<f32> {
        let ticks: Vec<Tick> = coins.iter().map(|&qty| tick(START, price, qty)).collect();
        contracts(&ticks, 100.0).map(|t| t.qty).collect()
    };
    assert_eq!(counted(50_000.0, &[0.002, 2.0, 0.004]), [1.0, 1_000.0, 2.0]);
    // To an `f32`: 57 000 contracts at 87 000.
    assert_eq!(counted(87_000.0, &[65.517_24]), [57_000.0]);
}

#[test]
fn a_btc_deal_reads_btc_off_its_own_market_when_no_other_is_held() {
    let ticks = [
        tick(START, 50_000.0, 0.5),
        tick(START + 90_000, 50_000.1, 0.25),
    ];
    let run = |btc| {
        let deal = Deal {
            coin: "BTC".into(),
            ..deal()
        };
        let history = History {
            coin: Vec::new(),
            btc,
        };
        let run = DealRun::new(&Inputs {
            deal: &deal,
            venue: venue(4),
            ticks: &ticks,
            covered: &Coverage::one((START, START + 180_000)),
            history: &history,
            profile: &Profile::default(),
        });
        let run = run.unwrap();
        run.run
            .setup
            .markets
            .iter()
            .map(|market| market.btc)
            .collect::<Vec<_>>()
    };
    let held = Btc {
        fives: vec![candle(START - 120_000, 101.0)],
        minutes: Vec::new(),
    };
    assert_eq!(run(None), [true]);
    assert_eq!(run(Some(Btc::default())), [true]);
    assert_eq!(run(Some(held)), [false, true]);
}

#[test]
fn the_core_is_as_far_from_the_exchange_as_its_orders_say() {
    let half = DelayUs {
        min: 300_000,
        max: 500_000,
    };
    let measured = Delays {
        command: half,
        reply: half,
        ..DELAYS
    };
    assert_eq!(delays(Some(800.0)), measured);
    // The way there and back takes what it took.
    assert_eq!((half.min + half.max) / 1000, 800);
    assert_eq!(
        (delays(None), delays(Some(f64::NAN)), delays(Some(31.0))),
        (DELAYS, DELAYS, DELAYS)
    );
}

#[test]
fn the_recorded_ticker_is_told_where_it_is_the_better_book() {
    use moon_tape_model::prices::{PriceSample, PriceSpan};
    use moon_tape_model::ticks::quotes::{LIST_DELAY_MS, QuoteTrack};
    // Stamped on arrival, a second after the core held it.
    let sample = |held_ms: i64, bid, ask| PriceSample {
        t_ms: held_ms + LIST_DELAY_MS,
        bid,
        ask,
        mark: 0.0,
        funding: None,
    };
    // One recorded from before the run, a hole of three seconds, and one that ends before the run.
    let spans = [
        PriceSpan {
            from_ms: START - 200_000,
            to_ms: START + 80_000 + LIST_DELAY_MS,
            samples: vec![
                sample(START - 200_000, 80.0, 82.0),
                sample(START + 60_000, 90.0, 92.0),
            ],
        },
        PriceSpan {
            from_ms: START + 83_000 + LIST_DELAY_MS,
            to_ms: START + 176_000 + LIST_DELAY_MS,
            samples: vec![sample(START + 83_000, 94.0, 96.0)],
        },
    ];
    let bare = deal();
    let recorded = |spans: &[PriceSpan]| Deal {
        quotes: QuoteTrack::new(spans, &bare).map(std::sync::Arc::new),
        ..deal()
    };
    let deal = recorded(&spans);
    let prints = [
        tick(START, 100.5, 3.0),
        tick(START + 81_000, 93.0, 1.0),
        tick(START + 90_000, 100.4, 5.0),
    ];
    let run = (START, START + 180_000);
    let told =
        |deal: &Deal, code| ticker(deal.quotes.as_deref(), venue(code).unwrap(), &prints, run);
    let at = |ms: i64, price| ((START + ms) as f64, price);
    // What stood when the run began, its change, the print in the hole and after the recording's
    // end, each until the recording answers again.
    let mut whole = [
        at(0, 81.0),
        at(60_000, 91.0),
        at(82_000, 93.0),
        at(83_000, 95.0),
        at(178_000, 100.4),
        at(180_000, 100.4),
    ];
    assert_eq!(told(&deal, 9), whole);
    assert_eq!(told(&deal, 13), whole);
    assert_eq!(told(&deal, 15), whole);
    assert!([2, 4, 6].iter().all(|&code| told(&deal, code).is_empty()));
    // Nothing recorded of the run: the library is left to make its own.
    let before = recorded(&[PriceSpan {
        from_ms: START - 200_000,
        to_ms: START - 100_000,
        samples: vec![sample(START - 200_000, 80.0, 82.0)],
    }]);
    assert!(told(&before, 9).is_empty());

    let run = DealRun::new(&Inputs {
        deal: &deal,
        venue: venue(13),
        ticks: &prints,
        covered: &Coverage::one((START, START + 180_000)),
        history: &History::default(),
        profile: &Profile::default(),
    })
    .unwrap();
    let mut tapes = run.run.setup.tapes.iter();
    let role = tapes.find(|tape| tape.role == Role::Ticker).unwrap();
    // The whole run starts at the five minutes the tape's first print is in.
    whole[0].0 = (START - START % 300_000) as f64;
    assert_eq!(run.run.sources[role.source], Source::values(whole));
}

/// Where the library is tried on real trades, a shot begins with the order that was filled and
/// watches before it; a strategy that waits for a signal, a trade whose order's creation is not
/// filed and one created before the tape begin with the tape. The market of the run is the whole
/// tape every time.
#[test]
fn a_shot_is_tried_from_the_order_that_was_filled() {
    let ticks = [tick(START, 100.5, 3.0), tick(START + 90_000, 100.4, 5.0)];
    let run = make(&[(START, START + 180_000)], &ticks, &History::default()).unwrap();
    let begins = |kind: &str, created: Option<i64>| {
        let run = run.clone().begun_with_its_order(&Deal {
            kind: kind.into(),
            buy_set_ms: created.map(|ms| START + ms),
            ..deal()
        });
        assert_eq!(run.run.setup.warmup, UnixUs::from_ms(boundary_ms(START)));
        run.run.setup.trade.from
    };
    let after = |ms: i64| UnixUs::from_ms(START + ms);
    assert_eq!(begins(KIND_MOONSHOT, Some(20_000)), after(20_000));
    assert_eq!(begins("MoonHook", Some(20_000)), after(0));
    assert_eq!(begins(KIND_MOONSHOT, None), after(0));
    assert_eq!(begins(KIND_MOONSHOT, Some(-5_000)), after(0));
}
