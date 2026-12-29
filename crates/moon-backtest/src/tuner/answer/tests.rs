use moon_tape_model::ticks::fixtures;

use super::*;
use crate::reply::{DealExit, RunEvent, Summary};
use moon_tape_model::tape::Side;

/// A long trade of the run: its number, its entry and its exit, moments in ms.
pub(in crate::tuner) fn run(id: u64, entry: (i64, f64), exit: Option<(i64, f64)>) -> RunDeal {
    RunDeal {
        id,
        strategy_id: 1,
        tape_id: 1,
        entry_order: 10 * id,
        exit_order: 10 * id + 1,
        market: 0,
        short: false,
        closed: exit.is_some(),
        entry_at: UnixUs::from_ms(entry.0),
        entry_price: entry.1,
        exit: exit.map(|(at, price)| DealExit {
            at: UnixUs::from_ms(at),
            price,
        }),
        entered_qty: 1.0,
        exited_qty: 1.0,
        fees: 0.0,
        realized: 0.0,
        mark_price: 98.0,
        unrealized: 0.0,
        exit_code: None,
        snapshot: None,
    }
}

/// A run of these trades that ends at 900 seconds.
pub(in crate::tuner) fn report(deals: Vec<RunDeal>) -> Report {
    Report {
        summary: Summary {
            seed: 42,
            from: UnixUs::from_ms(0),
            to: UnixUs::from_ms(900_000),
            prints: 1,
            start_balance: 0.0,
            free: 0.0,
            reserved: 0.0,
            realized: 0.0,
            unrealized: 0.0,
            fees: 0.0,
            end_equity: 0.0,
            max_drawdown: 0.0,
            open_orders: 0,
            open_positions: 0,
            pending_commands: 0,
            rules: String::new(),
            notes: vec!["remark".into()],
        },
        deals,
        events: Vec::new(),
    }
}

/// A real trade: 300 s to 400 s, bought at 99, sold at 100.
fn real(uid: i64, buy_ms: i64, close_ms: i64) -> Deal {
    Deal {
        report_uid: uid,
        buy_ms,
        close_ms,
        ..fixtures::deal()
    }
}

/// The entry of the run's trade taken for a deal.
fn entry(deal: &Deal, report: &Report, place: Place) -> Option<i64> {
    trade_of(deal, report, place).map(|run| ms(run.entry_at))
}

#[test]
fn a_deal_is_the_entry_nearest_to_the_real_one() {
    let deal = real(1, 300_000, 400_000);
    let alone = Place::alone(&deal);
    // Long before; a minute before; in the trade's time; after it.
    let long_ago = run(1, (100_000, 99.0), Some((330_000, 90.0)));
    let earlier = run(2, (240_000, 99.0), Some((280_000, 100.0)));
    let later = run(3, (350_000, 99.0), Some((500_000, 100.0)));
    let after = run(4, (400_001, 99.0), Some((500_000, 100.0)));
    let all = vec![
        long_ago.clone(),
        earlier.clone(),
        later.clone(),
        after.clone(),
    ];
    assert_eq!(entry(&deal, &report(all), alone), Some(350_000));
    let gone = vec![long_ago.clone(), earlier, after.clone()];
    assert_eq!(entry(&deal, &report(gone), alone), Some(240_000));
    assert_eq!(entry(&deal, &report(vec![long_ago, after]), alone), None);
    let short = RunDeal {
        short: true,
        ..later
    };
    assert_eq!(entry(&deal, &report(vec![short]), alone), None);
}

#[test]
fn two_real_trades_never_take_one_trade_of_the_run() {
    // Two orders of one signal, the second filled deeper; and a trade forty seconds after.
    let mut first = real(1, 300_000, 400_000);
    let mut second = real(2, 300_000, 410_000);
    (first.buy_price, second.buy_price) = (99.0, 97.0);
    let third = real(3, 340_000, 500_000);
    let elsewhere = Deal {
        coin: "BTC".into(),
        ..real(4, 300_000, 400_000)
    };
    let places = places([&third, &second, &first, &elsewhere]);
    let of = |deal: &Deal, trades: &[RunDeal]| {
        entry(deal, &report(trades.to_vec()), places[&deal.key()])
    };
    let ladder = [
        run(1, (299_000, 98.0), Some((420_000, 99.0))),
        run(2, (299_500, 96.0), Some((405_000, 99.0))),
        run(3, (321_000, 98.0), Some((450_000, 99.0))),
    ];
    assert_eq!(of(&first, &ladder), Some(299_000));
    assert_eq!(of(&second, &ladder), Some(299_500));
    assert_eq!(of(&third, &ladder), Some(321_000));
    // One order of the core against two of the run: the one at its price.
    assert_eq!(of(&elsewhere, &ladder), Some(299_000));
    // A run with one order has none for the second, nor for the trade after.
    let single = &ladder[..1];
    assert_eq!((of(&second, single), of(&third, single)), (None, None));
    let repeated = |deal: &Deal| repeats(deal, &report(single.to_vec()), places[&deal.key()]).entry;
    assert_eq!((repeated(&first), repeated(&second)), (true, false));
}

#[test]
fn every_order_of_a_chain_is_inside_its_own_bounds() {
    let chain = [0, 1_400, 2_800, 4_400].map(|at| real(10 + at, 300_000 + at, 400_000));
    let places = places(&chain);
    for deal in &chain {
        let (from, to) = places[&deal.key()].entries;
        assert!((from..=to).contains(&deal.buy_ms), "{}", deal.buy_ms);
    }
}

#[test]
fn the_orders_of_one_signal_look_among_the_same_entries() {
    // The first order takes its profit at once, the second is held; the variant has one order and
    // comes back later, at a better price.
    let first = real(1, 300_000, 305_000);
    let second = Deal {
        buy_price: 97.0,
        ..real(2, 300_003, 400_000)
    };
    let places = places([&first, &second]);
    let run = report(vec![
        run(1, (300_000, 98.0), Some((304_000, 99.0))),
        run(2, (350_000, 98.5), Some((390_000, 99.0))),
    ]);
    assert_eq!(entry(&first, &run, places[&first.key()]), Some(300_000));
    assert_eq!(entry(&second, &run, places[&second.key()]), Some(350_000));
}

#[test]
fn a_late_entry_repeats_a_trade_shorter_than_the_delay() {
    let deal = real(1, 300_000, 300_400);
    let late = report(vec![run(1, (300_900, 99.0), Some((301_500, 100.0)))]);
    let both = Repeats {
        entry: true,
        exit: true,
    };
    assert_eq!(repeats(&deal, &late, Place::alone(&deal)), both);
}

#[test]
fn a_repeat_holds_the_moment_and_the_result() {
    let deal = real(1, 300_000, 400_000);
    let seen = |deals| {
        let seen = repeats(&deal, &report(deals), Place::alone(&deal));
        (seen.entry, seen.exit)
    };
    // Of two orders of the signal the nearest by price: the other one's result is far off.
    let two = vec![
        run(1, (299_900, 97.0), Some((400_000, 100.0))),
        run(2, (301_500, 99.1), Some((402_000, 100.0))),
    ];
    assert_eq!(seen(two), (true, true));
    let closed = |at, price| vec![run(1, (300_000, 99.0), Some((at, price)))];
    assert_eq!(seen(closed(402_001, 100.0)), (true, false), "late");
    assert_eq!(
        seen(closed(400_000, 100.31)),
        (true, false),
        "another price"
    );
    assert_eq!(seen(vec![run(1, (300_000, 99.0), None)]), (true, false));
    let elsewhen = vec![run(1, (301_501, 99.0), Some((400_000, 100.0)))];
    assert_eq!(seen(elsewhen), (false, false));
    assert_eq!(seen(Vec::new()), (false, false));
}

#[test]
fn a_path_is_every_level_the_order_stood_at() {
    let event = |at, kind, order_id, deal_id, price| RunEvent {
        at: UnixUs::from_ms(at),
        id: at as u64,
        cause: 0,
        strategy_id: 1,
        tape_id: 1,
        order_id,
        deal_id,
        market: 0,
        kind: Some(kind),
        side: Some(Side::Buy),
        reason_code: 0,
        trigger_key: 0,
        price,
        qty: 1.0,
        remaining: 1.0,
    };
    let mut report = report(vec![run(1, (300_000, 99.0), Some((400_000, 100.0)))]);
    report.events = vec![
        event(200_000, EventKind::Placed, 10, 0, 98.0),
        event(200_000, EventKind::Placed, 30, 0, 97.0),
        event(250_000, EventKind::MoveSent, 10, 0, 99.0),
        event(250_010, EventKind::Moved, 10, 0, 99.0),
        event(300_100, EventKind::Placed, 11, 1, 103.0),
        event(350_000, EventKind::Moved, 11, 1, 100.0),
        event(400_050, EventKind::Moved, 11, 1, 99.5),
    ];
    let run = &report.deals[0];
    let entry = order_path(&report, run, true);
    assert_eq!(entry, [(200_000, 98.0), (250_010, 99.0)]);
    let exit = order_path(&report, run, false);
    assert_eq!(exit, [(300_100, 103.0), (350_000, 100.0)]);
}
