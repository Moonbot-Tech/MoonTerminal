use super::*;

const ENTRY_MS: i64 = 1_791_000_000_000;

fn tick(ms: i64, price: f32, side: Side) -> Tick {
    Tick {
        time_ms: ms as f64,
        price,
        qty: 1_000.0,
        side,
    }
}

/// Ten seconds of run-up, a dip at the entry and a climb to the exit 35 s later.
fn tape(n: usize) -> Vec<Tick> {
    let from = ENTRY_MS - 10_000;
    let span = 48_000.0;
    (0..n)
        .map(|i| {
            let ms = from + (span * i as f64 / n as f64) as i64;
            let wobble = ((i * 7919) % 100) as f32 / 100.0 - 0.5;
            let base = if ms < ENTRY_MS {
                0.0430 - 0.0006 * ((ms - from) as f32 / 10_000.0)
            } else {
                0.0424 + 0.0005 * ((ms - ENTRY_MS) as f32 / 38_000.0)
            };
            let side = if i % 3 == 0 { Side::Sell } else { Side::Buy };
            tick(ms, base * (1.0 + wobble * 0.004), side)
        })
        .collect()
}

fn chart<'a>(market: &'a str, ticks: &'a [Tick], lines: &'a [(i64, f64)]) -> DealChart<'a> {
    DealChart {
        market,
        base: "ACE",
        short: false,
        entry: (ENTRY_MS, 0.04236),
        exit: (ENTRY_MS + 35_000, 0.04282),
        stop: Some(0.04152),
        entry_line: lines,
        exit_line: &[],
        caption: "+2.17 USDT (+1.08%)  Auto Price Down",
        won: true,
        money: Money::Usdt,
        spent: Some(200.0),
        day: Some(15.39),
        ticks,
        window: (ENTRY_MS - 11_667, ENTRY_MS + 38_000),
        zone: jiff::tz::TimeZone::get("Europe/Moscow").unwrap(),
    }
}

#[test]
fn a_trade_draws_a_png_of_the_frame_size() {
    let ticks = tape(1_500);
    let lines = [(ENTRY_MS - 9_000, 0.0428), (ENTRY_MS - 4_000, 0.04236)];
    let png = render(&chart("币安人生USDT", &ticks, &lines)).expect("drawn");
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']
    );
    assert_eq!(&png[16..20], &(WIDTH as u32).to_be_bytes());
    assert_eq!(&png[20..24], &(HEIGHT as u32).to_be_bytes());
    assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    // The developer's eyes on the frame: `MOON_DEAL_CHART_OUT=path cargo test …`.
    if let Ok(path) = std::env::var("MOON_DEAL_CHART_OUT") {
        std::fs::write(path, &png).expect("write the picture");
    }
}

/// A market that did not print in the window still gets its trade drawn: the frame is the
/// trade's, the fills give the prices.
#[test]
fn a_silent_market_still_draws_the_trade() {
    assert!(render(&chart("LRCUSDT", &[], &[])).is_some());
}

#[test]
fn an_empty_window_or_no_price_draws_nothing() {
    let mut c = chart("ACEUSDT", &[], &[]);
    c.window = (ENTRY_MS, ENTRY_MS);
    assert!(render(&c).is_none());
    let mut c = chart("ACEUSDT", &[], &[]);
    (c.entry, c.exit, c.stop) = ((ENTRY_MS, 0.0), (ENTRY_MS, 0.0), None);
    assert!(render(&c).is_none());
}

#[test]
fn the_price_scale_steps_round_and_holds_every_price() {
    let s = PriceScale::fit([0.01054, 0.01055, 0.01108].into_iter()).unwrap();
    assert!(s.low <= 0.01054 && s.high >= 0.01108);
    let intervals = (s.high - s.low) / s.step;
    assert!((intervals - intervals.round()).abs() < 1e-6);
    assert!((5.0..=14.0).contains(&intervals.round()), "{intervals}");
    let mantissa = s.step / 10f64.powf(s.step.log10().floor());
    assert!(
        [1.0, 2.0, 2.5, 5.0]
            .iter()
            .any(|m| (mantissa - m).abs() < 1e-6),
        "{}",
        s.step
    );
    // One flat price still gets a band.
    let flat = PriceScale::fit([2.5].into_iter()).unwrap();
    assert!(flat.high > flat.low);
    assert!(PriceScale::fit(std::iter::empty()).is_none());
}

#[test]
fn a_hot_tape_is_cut_to_four_prints_a_column() {
    let ticks = tape(200_000);
    let refs: Vec<&Tick> = ticks.iter().collect();
    let plot = Plot {
        t0: ticks[0].time_ms as i64,
        t1: ticks[ticks.len() - 1].time_ms as i64,
        low: 0.0,
        high: 1.0,
    };
    let kept = column_extremes(&refs, &plot);
    let columns = (PLOT_RIGHT - PLOT_LEFT).ceil() as usize + 1;
    assert!(kept.len() <= columns * 4, "{} crosses", kept.len());
    assert!(std::ptr::eq(kept[0], refs[0]));
    assert!(std::ptr::eq(*kept.last().unwrap(), *refs.last().unwrap()));
    let lowest = refs.iter().map(|t| t.price).fold(f32::MAX, f32::min);
    assert!(kept.iter().any(|t| t.price == lowest));
}

#[test]
fn an_order_line_starts_where_it_rested_when_the_window_opened() {
    let moves = [(10, 1.0), (20, 2.0), (50, 3.0), (90, 4.0)];
    assert_eq!(clip_line(&moves, 30, 60), vec![(30, 2.0), (50, 3.0)]);
}

#[test]
fn numbers_read_as_written() {
    assert_eq!(format::signed_money(-0.004), "0.00");
    assert_eq!(format::signed_money(3.581), "+3.58");
    assert_eq!(format::signed_money(-150.4), "-150");
    assert_eq!(format::signed_percent(-0.001), "0.00");
    assert_eq!(format::volume(999_960.0), "1.0M");
    assert_eq!(format::volume(5_700.0), "5.7K");
    assert_eq!(format::volume(950.0), "950");
    assert_eq!(format::volume(0.3), "0.300");
    assert_eq!(format::volume(0.0312), "0.0312");
    assert_eq!(format::volume(4.25), "4.25");
    assert_eq!(format::volume(99.96), "100");
    assert_eq!(format::volume(0.9996), "1.00");
    assert_eq!(format::exact_price(64_123.45, 1), "64123.45");
    assert_eq!(format::exact_price(0.00001234, 5), "0.00001234");
    assert_eq!(format::signed_money(99.996), "+100");
    assert_eq!(format::money(99.994), "99.99");
    assert_eq!(format::step_decimals(0.0001), 5);
    assert_eq!(format::step_decimals(0.5), 2);
    assert_eq!(format::exact_price(0.01055, 5), "0.01055");
    assert_eq!(format::exact_price(0.0105, 5), "0.01050");
    assert_eq!(format::exact_price(0.0123456, 4), "0.0123456");
}

#[test]
fn the_caption_and_its_colour_follow_one_rounding() {
    let usdt = Money::Usdt;
    assert_eq!(
        caption(2.17, Some(1.08), "Auto Price Down", usdt),
        "2.17 USDT (+1.08%)  Auto Price Down"
    );
    assert_eq!(caption(-0.004, Some(-0.001), "", usdt), "0.00 USDT (0.00%)");
    assert_eq!(caption(-150.4, None, "Manual", usdt), "-150 USDT  Manual");
    assert!(won(-0.004, usdt));
    assert!(!won(-0.006, usdt));
}

/// A picture of a trade nothing values is captioned in the trade's own currency, at that
/// currency's precision: writing its rubles as USDT, or a BTC result at the dollar's two places,
/// would print a wrong number.
#[test]
fn an_unvalued_trade_is_captioned_in_its_own_currency() {
    use moon_core::db::QuoteCurrency;
    let rub = Money::Quote(QuoteCurrency::from_ticker("RUB").unwrap());
    assert_eq!(
        caption(27.45, Some(0.55), "strike", rub),
        "27.45 RUB (+0.55%)  strike"
    );
    assert_eq!(caption(-1200.0, None, "", rub), "-1200 RUB");
    assert!(!won(-0.006, rub));
    let btc = Money::Quote(QuoteCurrency::btc());
    assert_eq!(caption(0.00012, None, "", btc), "0.00012 BTC");
    assert!(
        won(-0.000_000_001, btc),
        "a result that rounds to zero is not a loss"
    );
}

/// A pump of many times its low keeps the axis above zero, and the range names what was drawn.
#[test]
fn the_axis_stays_above_zero_and_the_range_is_the_markets() {
    let s = PriceScale::fit([0.01, 0.2].into_iter()).unwrap();
    assert!(s.low >= 0.0);
    assert!((s.range_percent() - 1_900.0).abs() < 1e-6);
}

/// Two chips a tick apart stand a chip's height apart, and never leave the plot.
#[test]
fn chips_stay_apart_and_inside() {
    let half = CHIP_HEIGHT / 2.0;
    assert_eq!(chip_place(500.0, Some(510.0)), 510.0 - CHIP_HEIGHT);
    assert_eq!(
        chip_place(PLOT_BOTTOM, Some(PLOT_BOTTOM - half)),
        PLOT_BOTTOM - half - CHIP_HEIGHT
    );
    assert_eq!(chip_place(PLOT_TOP - 100.0, None), PLOT_TOP + half);
    // A price past the edge is first brought inside, then kept off its neighbour.
    let other = PLOT_BOTTOM - half;
    assert_eq!(
        chip_place(PLOT_BOTTOM + 50.0, Some(other)),
        other - CHIP_HEIGHT
    );
}

/// The volume's scale label sits on the peak line at the left end, and moves to the next free
/// place when the stop, an order or a fill is there; with every place taken it keeps the first.
#[test]
fn the_volume_scale_label_sits_on_the_peak_and_steps_aside() {
    let line = peak_y();
    let free = scale_label_place(120.0, 16.0, &[]).unwrap();
    assert_eq!(free.0, PLOT_LEFT + 8.0);
    assert!(free.3 <= line && free.3 > line - 4.0, "{free:?} vs {line}");
    // An order step along the left end, just above the line.
    let step = (PLOT_LEFT, line - 10.0, PLOT_LEFT + 300.0, line - 7.0);
    let right = scale_label_place(120.0, 16.0, &[step]).unwrap();
    assert!(
        right.2 <= PLOT_RIGHT && right.0 > PLOT_LEFT + 300.0,
        "{right:?}"
    );
    assert!(right.3 <= line);
    // A stop line across the whole plot just above the line: under it.
    let stop = (PLOT_LEFT, line - 10.0, PLOT_RIGHT, line - 8.0);
    let under = scale_label_place(120.0, 16.0, &[stop]).unwrap();
    assert!(under.1 >= line, "{under:?}");
    // Nowhere free: the place that covers least — here the thin stop line above, not the order
    // resting across the whole band under it.
    let rest = (PLOT_LEFT, line, PLOT_RIGHT, PLOT_BOTTOM);
    assert_eq!(scale_label_place(120.0, 16.0, &[stop, rest]), Some(free));
    // Everything equally covered: the first place, not none.
    let all = (PLOT_LEFT, PLOT_TOP, PLOT_RIGHT, PLOT_BOTTOM);
    assert_eq!(scale_label_place(120.0, 16.0, &[all]), Some(free));
}

/// The stop and the orders tell the volume scale where they are drawn: a stop or an order step at
/// the label's height must push it aside, which it can only do if their boxes were recorded.
#[test]
fn the_stop_and_the_orders_record_where_they_are_drawn() {
    let plot = Plot {
        t0: 0,
        t1: 1_000,
        low: 0.0,
        high: 100.0,
    };
    let scale = PriceScale::fit([0.0, 100.0].into_iter()).unwrap();
    let mut canvas = Canvas::new(WIDTH, HEIGHT, PANEL);
    let mut text = Text::default();
    let mut taken = Vec::new();
    stop_level(&mut canvas, &mut text, &plot, &scale, 20.0, &mut taken);
    let y = plot.y(20.0);
    assert!(
        taken
            .iter()
            .any(|r| r.1 <= y && r.3 >= y && r.2 - r.0 > 1_000.0)
    );
    let at_label = scale_label_place(120.0, 16.0, &[]).unwrap();
    let price = plot.low
        + (PLOT_BOTTOM - at_label.3 + 6.0) as f64 / (PLOT_BOTTOM - PLOT_TOP) as f64
            * (plot.high - plot.low);
    let mut steps = Vec::new();
    order_steps(
        &mut canvas,
        &plot,
        &[(0, price)],
        (500, 50.0),
        INK,
        &mut steps,
    );
    assert!(
        steps.iter().any(|r| overlap_area(at_label, *r) > 0.0),
        "{steps:?} vs {at_label:?}"
    );
    assert!(
        steps.iter().any(|r| r.3 - r.1 > 100.0),
        "the riser: {steps:?}"
    );
}

/// A window that traded nothing writes no volume scale: a "0" over an empty band is no scale.
#[test]
fn an_empty_volume_band_writes_no_scale() {
    let mut canvas = Canvas::new(WIDTH, HEIGHT, PANEL);
    let mut text = Text::default();
    volume_scale(&mut canvas, &mut text, 0.0, "ACE", &[]);
    assert!(canvas.px == Canvas::new(WIDTH, HEIGHT, PANEL).px);
    volume_scale(&mut canvas, &mut text, 1_200.0, "ACE", &[]);
    assert!(canvas.px != Canvas::new(WIDTH, HEIGHT, PANEL).px);
}

/// A day-long trade still draws, and its clock names the date.
#[test]
fn a_long_window_draws() {
    assert_eq!(clock_pattern(21_600), "%m-%d %H:%M");
    assert_eq!(clock_pattern(300), "%H:%M");
    assert_eq!(clock_pattern(5), "%H:%M:%S");
    let ticks = tape(500);
    let mut c = chart("ACEUSDT", &ticks, &[]);
    c.window = (ENTRY_MS - 600_000, ENTRY_MS + 2 * 86_400_000);
    c.exit.0 = ENTRY_MS + 2 * 86_400_000 - 3_000;
    assert!(render(&c).is_some());
}
