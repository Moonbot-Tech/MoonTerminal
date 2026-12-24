//! Pins for deal chart decisions and the picture's numbers.

use moon_core::feed::ArchivedOrderTrace;
use moon_core::telegram::notify::{ChartLedger, ChartRule};

use super::*;
use crate::notify::trades::{HOLD_SECS, decide_charts};

const NOW: i64 = 1_700_000_000;

fn trade(rec_id: i64, profit_usd: Option<f64>) -> ClosedTrade {
    ClosedTrade {
        core: 1,
        rec_id,
        close_utc: NOW - 5,
        coin: "ACE".to_string(),
        profit_usd,
        profit_native: Some(0.0001),
        ..ClosedTrade::default()
    }
}

fn rule(profit: Option<f64>, loss: Option<f64>) -> ChartRule {
    ChartRule {
        on: true,
        profit_at_least_usd: profit,
        loss_at_least_usd: loss,
        ..ChartRule::default()
    }
}

fn enabled() -> ChartLedger {
    ChartLedger {
        enabled_utc: Some(NOW - 1_000),
        ..ChartLedger::default()
    }
}

fn ids(trades: &[ClosedTrade]) -> Vec<i64> {
    trades.iter().map(|t| t.rec_id).collect()
}

/// An unlisted exchange's recorded tape must draw without a directory venue or logo.
#[test]
fn unlisted_tape_draws_a_deal_picture() {
    use moon_core::feed::{Side, Tick};
    use moon_core::fixture::unlisted;
    let source = unlisted::source(200);
    let address = source.replay_address(200).unwrap();
    assert!(address.venue.is_none());
    let trade = ClosedTrade {
        core: 200,
        rec_id: 901,
        coin: "XALPHA".into(),
        buy_price: Some(10.0),
        sell_price: Some(12.0),
        profit_usd: Some(2.0),
        ..ClosedTrade::default()
    };
    let tape = TradeTape {
        exchange: address.exchange_key,
        market: "XALPHA".into(),
        open_ms: 100_000,
        close_ms: 150_000,
        settled: true,
        covered: vec![(90_000, 153_000)],
        sized: true,
        ticks: vec![
            Tick {
                time_ms: 100_000.0,
                price: 10.0,
                qty: 1.0,
                side: Side::Buy,
            },
            Tick {
                time_ms: 150_000.0,
                price: 12.0,
                qty: 1.0,
                side: Side::Sell,
            },
        ],
    };
    let spool = std::env::temp_dir().join(format!(
        "unlisted-picture-{}-{}",
        std::process::id(),
        moon_core::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&spool).unwrap();
    let file = draw_one(
        &trade,
        &tape,
        &Lines::default(),
        &Figures::of(&trade).unwrap(),
        None,
        &jiff::tz::TimeZone::UTC,
        &spool,
    )
    .expect("unlisted tape must draw");
    let path = spool.join(file);
    let png = std::fs::read(&path).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(spool).unwrap();
}

/// LinKvo's example, profit at least 100 or a loss of at least 12: either threshold sends, a
/// result between them does not.
#[test]
fn either_threshold_sends_a_picture() {
    let rows = [
        trade(1, Some(150.0)),
        trade(2, Some(50.0)),
        trade(3, Some(-13.0)),
        trade(4, Some(-5.0)),
    ];
    let mut ledger = enabled();
    let due = decide_charts(
        &rule(Some(100.0), Some(12.0)),
        &mut ledger,
        &[1],
        &rows,
        NOW,
    );
    assert_eq!(ids(&due), vec![1, 3]);
    assert_eq!(
        ledger.seen[&1].len(),
        4,
        "the turned-down trades are not judged again"
    );
}

/// The picture's caption is in dollars, so a trade waits for its dollar value even with no
/// threshold set, and is drawn once it comes.
#[test]
fn a_picture_waits_for_the_dollar_value() {
    let mut ledger = enabled();
    let all = rule(None, None);
    assert!(decide_charts(&all, &mut ledger, &[1], &[trade(7, None)], NOW).is_empty());
    assert!(ledger.held[&1].contains_key(&7));
    let due = decide_charts(&all, &mut ledger, &[1], &[trade(7, Some(2.0))], NOW + 10);
    assert_eq!(ids(&due), vec![7]);
    assert!(ledger.held.is_empty());
}

/// A trade whose dollar value never comes gets no picture — the card rule would send it
/// unchecked, a picture would draw a number it does not have.
#[test]
fn a_trade_never_valued_gets_no_picture() {
    let mut ledger = enabled();
    let all = rule(None, None);
    let rows = [trade(8, None)];
    decide_charts(&all, &mut ledger, &[1], &rows, NOW);
    let due = decide_charts(&all, &mut ledger, &[1], &rows, NOW + HOLD_SECS);
    assert!(due.is_empty());
    assert!(ledger.seen[&1].contains_key(&8));
}

/// The chart rule keeps its own ledger: a card rule switched off does not stop the pictures.
#[test]
fn the_chart_rule_needs_no_card_rule() {
    let mut ledger = enabled();
    let due = decide_charts(
        &rule(None, None),
        &mut ledger,
        &[1],
        &[trade(9, Some(1.0))],
        NOW,
    );
    assert_eq!(ids(&due), vec![9]);
}

/// A core the chat cannot see sends no picture of its trades.
#[test]
fn an_invisible_core_sends_nothing() {
    let mut ledger = enabled();
    let due = decide_charts(
        &rule(None, None),
        &mut ledger,
        &[2],
        &[trade(9, Some(1.0))],
        NOW,
    );
    assert!(due.is_empty());
}

/// A core's day is a sum only while every trade in it has a dollar value, and holds the trades
/// of the trade's own day up to its close — not a later one, not another core's.
#[test]
fn the_day_counts_the_core_up_to_the_trade() {
    let closed = |rec_id, close_utc, profit| ClosedTrade {
        close_utc,
        ..trade(rec_id, profit)
    };
    let mut other = closed(3, 150, Some(4.0));
    other.core = 2;
    let trades = [
        closed(1, 50, Some(9.0)),
        closed(2, 120, Some(2.5)),
        closed(4, 130, Some(-1.0)),
        closed(5, 140, Some(7.0)),
        other,
    ];
    assert_eq!(day_sum(&trades, 1, 100, 130, Money::Usdt), Some(1.5));
    assert_eq!(day_sum(&trades, 2, 100, 200, Money::Usdt), Some(4.0));
    let unvalued = [closed(1, 120, Some(2.5)), closed(2, 125, None)];
    assert_eq!(day_sum(&unvalued, 1, 100, 130, Money::Usdt), None);
}

/// A day in a currency of its own adds that currency's amounts and nothing else: a trade of the
/// core in another currency, or without its own profit, makes the sum unknown rather than wrong.
#[test]
fn a_day_in_a_currency_adds_only_that_currency() {
    use moon_core::db::QuoteCurrency;
    let rub = QuoteCurrency::from_ticker("RUB").unwrap();
    let native = |rec_id, close_utc, quote, profit| ClosedTrade {
        close_utc,
        quote: Some(quote),
        profit_native: profit,
        ..trade(rec_id, None)
    };
    let day = [
        native(1, 110, rub, Some(100.0)),
        native(2, 120, rub, Some(-30.0)),
    ];
    assert_eq!(day_sum(&day, 1, 100, 130, Money::Quote(rub)), Some(70.0));
    let mixed = [
        native(1, 110, rub, Some(100.0)),
        native(2, 120, QuoteCurrency::usdt(), Some(5.0)),
    ];
    assert_eq!(day_sum(&mixed, 1, 100, 130, Money::Quote(rub)), None);
    let missing = [native(1, 110, rub, Some(100.0)), native(2, 120, rub, None)];
    assert_eq!(day_sum(&missing, 1, 100, 130, Money::Quote(rub)), None);
}

/// The day is the close's own day in the zone: a trade at 23:58 drawn after midnight still
/// counts in the day it closed.
#[test]
fn the_day_starts_at_the_closes_midnight() {
    let zone = jiff::tz::TimeZone::get("Europe/Moscow").unwrap();
    // 2026-10-03 23:58 MSK.
    let close = 1_791_061_080;
    assert_eq!(midnight_utc(&zone, close), Some(1_790_974_800));
    assert_eq!(midnight_utc(&zone, close + 180), Some(1_791_061_200));
}

/// LinKvo 04.10: at least ten seconds before the entry and three after the exit; a long trade
/// shows a third of its length before it, but no more than the recorder keeps.
#[test]
fn the_window_frames_the_trade() {
    // The two-second LRCUSDT trade of 04.10, the recorder keeping its default 30 s.
    assert_eq!(window(1_000_000, 1_002_172, 30_000), (990_000, 1_005_172));
    // A minute: twenty seconds of run-up.
    assert_eq!(window(1_000_000, 1_060_000, 30_000), (980_000, 1_063_000));
    // Five minutes: the run-up stops at the recorder's 30 s; a 5-minute margin gives 100 s.
    assert_eq!(window(1_000_000, 1_300_000, 30_000).0, 970_000);
    assert_eq!(window(1_000_000, 1_300_000, 300_000).0, 900_000);
    // A margin below the floor still shows ten seconds.
    assert_eq!(window(1_000_000, 1_002_000, 5_000).0, 990_000);
}

/// The lines are the trade's own, not an ancestor's inherited through a join; the stop is the
/// exit's.
#[test]
fn the_lines_are_the_trades_own() {
    let trace = |own, kind, stop: Option<f64>, price: f64| ArchivedOrderTrace {
        own,
        kind,
        stop_price: stop,
        stop_time_ms: None,
        points: vec![(1_000.0, price), (2_000.0, price + 1.0)],
    };
    let traces = [
        trace(false, ArchivedLineKind::Entry, None, 50.0),
        trace(true, ArchivedLineKind::Entry, Some(9.0), 10.0),
        trace(true, ArchivedLineKind::Exit, Some(8.0), 20.0),
    ];
    let lines = Lines::of(&traces);
    assert_eq!(lines.entry, vec![(1_000, 10.0), (2_000, 11.0)]);
    assert_eq!(lines.exit, vec![(1_000, 20.0), (2_000, 21.0)]);
    assert_eq!(lines.stop, Some(8.0));
}

/// A trade in a currency with a row of its own is due at once, unvalued, and judged in that
/// currency: before the rows a RUB core never got a picture, its trades waiting for a valuation
/// no source has. A result under the row's floor sends none, and a trade in a currency without a
/// row still waits for its dollars.
#[test]
fn a_currency_row_sends_an_unvalued_picture_at_once() {
    use moon_core::db::QuoteCurrency;
    use moon_core::telegram::notify::QuoteThresholds;
    let rub = QuoteCurrency::from_ticker("RUB").unwrap();
    let mut by_rub = rule(Some(1.0), None);
    by_rub.by_quote = vec![QuoteThresholds {
        quote: "RUB".to_string(),
        profit_at_least: Some(100.0),
        ..QuoteThresholds::default()
    }];
    let rub_trade = |rec_id, profit| ClosedTrade {
        quote: Some(rub),
        profit_native: Some(profit),
        ..trade(rec_id, None)
    };
    let eur = ClosedTrade {
        quote: QuoteCurrency::from_ticker("EUR"),
        profit_native: Some(500.0),
        ..trade(3, None)
    };
    let mut ledger = enabled();
    let rows = [rub_trade(1, 150.0), rub_trade(2, 27.45), eur];
    let due = decide_charts(&by_rub, &mut ledger, &[1], &rows, NOW);
    assert_eq!(ids(&due), vec![1]);
    assert!(
        ledger.seen[&1].contains_key(&2),
        "a judged trade is not reconsidered"
    );
    assert!(
        ledger.held[&1].contains_key(&3),
        "a currency without a row waits for dollars"
    );
}

/// Scale probe: 20 pictures each summing a day of 2 000 closes across 10 cores. Ignored by
/// default; run with `--ignored --nocapture` to print the timing. Dropping a matching close
/// would understate a picture's day result and fail the independently counted per-core sum.
#[test]
#[ignore = "scale probe"]
fn probe_day_sums_of_a_busy_day() {
    let trades: Vec<ClosedTrade> = (0..2_000_i64)
        .map(|n| ClosedTrade {
            core: (n % 10 + 1) as u64,
            rec_id: n,
            close_utc: NOW - 86_000 + n * 40,
            profit_usd: Some(1.0),
            ..ClosedTrade::default()
        })
        .collect();
    let rounds = 50_u32;
    let start = std::time::Instant::now();
    let mut total = 0.0;
    for _ in 0..rounds {
        for picture in 0..20_i64 {
            let core = (picture % 10 + 1) as u64;
            let sum = day_sum(&trades, core, NOW - 86_400, NOW - picture, Money::Usdt);
            assert_eq!(sum, Some(200.0), "every core contributes its 200 closes");
            total += sum.unwrap();
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(rounds);
    eprintln!("probe day sums: 20 pictures over 2000 closes, {ms:.3} ms per batch ({total})");
}

/// A tape of one trade from 100 s to 150 s holding `prints` inside it, recorded over `covered`.
fn tape_of(prints: &[f64], covered: Vec<(i64, i64)>, settled: bool) -> TradeTape {
    use moon_core::feed::{Side, Tick};
    TradeTape {
        exchange: "1:00000000".into(),
        market: "ACEUSDT".into(),
        open_ms: 100_000,
        close_ms: 150_000,
        settled,
        covered,
        sized: true,
        ticks: prints
            .iter()
            .map(|&time_ms| Tick {
                time_ms,
                price: 10.0,
                qty: 1.0,
                side: Side::Buy,
            })
            .collect(),
    }
}

/// The reported empty picture: the recorder calls the window settled — a donor that never had
/// the pair's ring still pulsed past it — yet holds no print. Past the wait it is given up, not
/// drawn as a frame of order lines with no market under them.
#[test]
fn a_settled_tape_without_prints_draws_no_picture() {
    let tape = tape_of(&[], vec![(90_000, 153_000)], true);
    assert_eq!(readiness(&tape, true, WAIT), Readiness::Empty);
}

/// Before the wait runs out an empty tape is asked again: catch-up may still file the stretch.
#[test]
fn an_empty_tape_is_waited_for_while_the_wait_lasts() {
    let tape = tape_of(&[], Vec::new(), true);
    assert_eq!(
        readiness(&tape, true, Duration::from_secs(5)),
        Readiness::Wait
    );
}

/// Prints the tape holds outside the picture's frame (it ends 3 s past the exit, and starts at
/// most a third of the trade plus the run-up cap before the entry) draw nothing, nor does a
/// print with no real price: the frame would still be empty.
#[test]
fn prints_outside_the_frame_draw_no_picture() {
    let mut tape = tape_of(&[400_000.0, 99_000.0], vec![(0, 500_000)], true);
    tape.ticks[1].price = f32::NAN;
    assert_eq!(readiness(&tape, true, WAIT), Readiness::Empty);
}

/// A recorded trade with its prints is drawn as soon as it settles and its lines are due.
#[test]
fn a_recorded_trade_is_drawn_once_settled() {
    let tape = tape_of(&[120_000.0], vec![(90_000, 153_000)], true);
    assert_eq!(
        readiness(&tape, true, Duration::from_secs(5)),
        Readiness::Draw
    );
}

/// A long trade is recorded only around its entry and its exit: two stretches with the middle
/// left out. Its prints are drawn — a hole is not an empty picture.
#[test]
fn a_long_trade_recorded_at_both_ends_is_drawn() {
    let mut tape = tape_of(&[], vec![(70_000, 130_000), (3_570_000, 3_630_000)], true);
    tape.close_ms = 3_600_000;
    tape.ticks = tape_of(&[100_000.0, 3_600_000.0], Vec::new(), true).ticks;
    assert_eq!(
        readiness(&tape, true, Duration::from_secs(5)),
        Readiness::Draw
    );
}

/// A tape with prints still waits while the stream has not passed its end or the order lines
/// are not due, and past the wait it is drawn with what it has.
#[test]
fn prints_wait_for_the_stream_and_the_lines_then_draw() {
    let early = Duration::from_secs(5);
    let unsettled = tape_of(&[120_000.0], vec![(90_000, 130_000)], false);
    assert_eq!(readiness(&unsettled, true, early), Readiness::Wait);
    assert_eq!(readiness(&unsettled, true, WAIT), Readiness::Draw);
    let settled = tape_of(&[120_000.0], vec![(90_000, 153_000)], true);
    assert_eq!(readiness(&settled, false, early), Readiness::Wait);
}
