use moon_market_record::venue::venue;
use moon_tape_model::ticks::fixtures;
use moon_tape_model::ticks::search::purged_train;

use super::super::answer::tests::{report, run};
use super::*;

fn task(own: &[(&str, &str)], tape: (i64, i64)) -> TapeTask {
    let own = own.iter().map(|(k, v)| ((*k).into(), (*v).into()));
    TapeTask {
        key: TapeKey {
            exchange_key: "4:00000000".into(),
            market: "XALPHAUSDT".into(),
            from_ms: tape.0,
            to_ms: tape.1,
        },
        coin: "XALPHA".into(),
        trade: tape,
        strategy: Arc::new(Tested {
            kind: "Spread".into(),
            own: Arc::new(own.collect()),
        }),
        terms: Terms {
            cost: 0.001,
            booked: 5.0,
            known: true,
        },
        percent: true,
    }
}

fn change(key: &str, value: &str) -> Changes {
    vec![(key.into(), value.into())]
}

/// A variant's own list is read over the strategy's, whatever case it is spelled in; a mask is a
/// mask, and the black list has the last word.
#[test]
fn a_coin_is_let_in_by_the_variants_lists() {
    let of = |own: &[(&str, &str)], changes: Changes| task(own, (0, 1)).is_listed(&changes);
    assert!(of(&[], Vec::new()));
    let white = [("CoinsWhiteList", "XBETA, XGAMMA")];
    assert!(!of(&white, Vec::new()));
    assert!(of(&white, change("coinswhitelist", "xalp*;XBETA")));
    assert!(of(&white, change("CoinsWhiteList", "")));
    let black = [
        ("CoinsWhiteList", "XALPHA"),
        ("CoinsBlackList", "XALPHA_RP"),
    ];
    assert!(!of(&black, Vec::new()));
    assert!(of(&black, change("CoinsBlackList", "XBETA")));
}

/// Every trade of the run is told, in the order it entered them, and sized as the report sizes a
/// real one: the move on the whole position, the cost of both sides, the per cent of what was
/// booked for it.
#[test]
fn every_trade_of_the_run_is_told_and_costs() {
    let known = |contract| Known {
        remarks: Some(vec![Remark::NoRoundTrip]),
        contract,
    };
    let task = task(&[], (0, 900_000));
    let mut half = run(3, (500_000, 100.0), None);
    // Four bought, one sold at 104, the last price is 98.
    (half.entered_qty, half.exit) = (4.0, run(0, (0, 0.0), Some((600_000, 104.0))).exit);
    let short = RunDeal {
        short: true,
        entered_qty: 2.0,
        ..run(2, (50_000, 100.0), Some((60_000, 99.0)))
    };
    let first = run(1, (100_000, 100.0), Some((200_000, 101.0)));
    let answer = answer_of(&task, &report(vec![half, first, short]), &known(None));
    let told: Vec<_> = (answer.trades.iter())
        .map(|trade| {
            (
                trade.entry.t_ms,
                trade.exit.t_ms,
                trade.spent,
                trade.is_open(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            (50_000, 60_000, 40.0, false),
            (100_000, 200_000, 20.0, false),
            (500_000, 900_000, 80.0, true)
        ]
    );
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    // 1 % of 200 less 0.1 % of it; of the forty booked.
    near(answer.trades[0].money, 1.8);
    near(answer.trades[0].percent, 4.5);
    near(answer.trades[1].money, 0.9);
    // One sold at 104 and three worth 98: 99.5 for each of four.
    near(answer.trades[2].exit.price, 99.5);
    near(answer.trades[2].money, -2.0 - 0.4);
    let said = Remark::Run(Note::Library("remark".into()));
    assert_eq!(answer.remarks, [Remark::NoRoundTrip, said]);
    // Contracts of ten dollars are worth ten whatever the price.
    let first = run(1, (100_000, 100.0), Some((200_000, 101.0)));
    let answer = answer_of(&task, &report(vec![first]), &known(Some(10.0)));
    near(answer.trades[0].spent, 2.0);
}

/// A column holds the closed trades and tells the open ones apart; the search's own count has them
/// closed where the tape ended. A tape without a trade, one the lists keep the strategy off and one
/// without an answer are three things.
#[test]
fn a_column_tells_the_open_apart_and_marks_them() {
    let tasks: Vec<_> = (0..5).map(|at| task(&[], (at, at + 1))).collect();
    let trade = |exit_ms: i64, percent: f64, kind| TapeTrade {
        is_short: false,
        entry: Fill {
            t_ms: 0,
            price: 1.0,
        },
        exit: Exit {
            t_ms: exit_ms,
            price: 1.0,
            kind,
        },
        reason: None,
        spent: 10.0,
        money: percent / 10.0,
        percent,
    };
    let (closed, open) = (ExitKind::Line, ExitKind::OpenAtWindowEnd);
    let traded = |trades: Vec<TapeTrade>| {
        Ok(TapeAnswer {
            trades,
            ..TapeAnswer::default()
        })
    };
    let column = TapeColumn::of(
        &tasks,
        vec![
            // Over after the other tape's: the curve falls to -3 before it recovers.
            traded(vec![trade(50, 5.0, closed), trade(90, -7.0, open)]),
            traded(vec![trade(20, -3.0, closed)]),
            traded(Vec::new()),
            Ok(TapeAnswer {
                unlisted: true,
                ..TapeAnswer::default()
            }),
            Err(Refused::Missing(Missing::PriceStep)),
        ],
    );
    let score = &column.closed;
    assert_eq!(
        (score.tally.n, score.tally.profit, score.tally.max_dd),
        (2, 2.0, 3.0)
    );
    assert_eq!(
        (score.open, score.open_profit, score.spent),
        (1, -7.0, 20.0)
    );
    assert_eq!((score.untraded, score.unjudged), (2, 1));
    let marked = &column.marked;
    assert_eq!((marked.n, marked.profit, marked.max_dd), (3, -5.0, 7.0));
}

/// The cost is the middle one of the core's trades; the margin is the coin's own where it was
/// traded, the middle one where not; and both are the exchange's usual where no trade tells or none
/// can.
#[test]
fn the_terms_are_those_of_the_cores_own_trades() {
    let deal = |coin: &str, cost: f64, notional: f64| Deal {
        coin: coin.into(),
        spent: 100.0,
        sizing: Some(Sizing {
            notional,
            cost: cost * notional,
        }),
        ..fixtures::deal()
    };
    let futures = venue(4).expect("an exchange");
    let deals = [
        deal("XALPHA", 0.0007, 500.0),
        deal("XBETA_RP", 0.004, 1_000.0),
        deal("XALPHA", 0.0006, 500.0),
    ];
    let terms = CoreTerms::of(futures, &deals);
    let (alpha, beta, other) = (terms.on("XALPHA"), terms.on("xbeta"), terms.on("XGAMMA"));
    assert!((alpha.cost - 0.0007).abs() < 1e-12 && alpha.known);
    assert_eq!(beta.cost, alpha.cost);
    assert_eq!((alpha.booked, beta.booked, other.booked), (5.0, 10.0, 5.0));
    let usual = Terms::usual(futures);
    assert_eq!(CoreTerms::of(futures, &[]).on("XALPHA"), usual);
    // Paid to trade, which no fee is: nothing of such trades is taken.
    let rebate = [deal("XALPHA", -0.001, 500.0)];
    assert_eq!(CoreTerms::of(futures, &rebate).on("XALPHA"), usual);
    // A trade of no known quantity is sized on its spend, and tells of no margin.
    let spent = [deal("XALPHA", 0.0007, 500.0), deal("XALPHA", 0.0007, 100.0)];
    assert_eq!(CoreTerms::of(futures, &spent).on("XALPHA").booked, 5.0);
    let in_coin = venue(6).expect("a coin-settled exchange");
    assert_eq!(
        CoreTerms::of(in_coin, &deals).on("XALPHA"),
        Terms::usual(in_coin)
    );
}

/// The search takes tapes as they were over, and fits on none that ran into the first held back.
#[test]
fn a_tape_is_a_sample_item_by_its_stretch() {
    let mut tasks = vec![
        task(&[], (50, 90)),
        task(&[], (0, 40)),
        task(&[], (60, 100)),
    ];
    tasks[0].trade.1 = 30;
    TapeTask::sort(&mut tasks);
    let over: Vec<_> = tasks
        .iter()
        .map(|task| (task.key.from_ms, task.over_ms()))
        .collect();
    assert_eq!(over, [(50, 30), (0, 40), (60, 100)]);
    assert_eq!(purged_train(&tasks, 2), [0, 1]);
    tasks[2].trade.0 = 60;
    tasks[1].trade.1 = 61;
    tasks[1].key.to_ms = 61;
    assert_eq!(purged_train(&tasks, 2), [0]);
}

/// Two strategies over one tape are two items, and so are two parts of it.
#[test]
fn an_item_is_a_strategy_over_a_part_of_a_tape() {
    let one = task(&[], (0, 100));
    let other = task(&[], (0, 100));
    let mut part = one.clone();
    part.trade.1 = 50;
    assert_eq!(one.key(), one.clone().key());
    assert!(one.key() != other.key() && one.key() != part.key());
}

/// The fewest trades of an answer are half of what the strategy makes, and never under half of the
/// least a search takes.
#[test]
fn an_answer_keeps_half_of_the_trades() {
    let made = |n: usize| {
        let mut tally = Tally::default();
        (0..n).for_each(|_| tally.push(1.0));
        <TapeTask as SampleItem>::least_trades(5_000, Some(&tally))
    };
    assert_eq!((made(300), made(20), made(3)), (150, 10, 10));
}
