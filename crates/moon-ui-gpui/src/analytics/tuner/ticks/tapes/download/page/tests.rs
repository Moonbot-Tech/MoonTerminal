use std::sync::Arc;

use moon_core::db::backtest_downloads::Order;
use moon_core::market::cut::Conditions;
use moon_core::market::tape_download::{
    Coin, CoinState, Flowing, JobView, Reason, Snapshot, Stage,
};

use super::{Kind, filled, grown, line};

fn job(set: i64, stage: Stage, speed: Option<u64>, coins: &[CoinState]) -> Arc<JobView> {
    let coins = coins.iter().enumerate().map(|(at, state)| Coin {
        market: format!("C{at}USDT").into(),
        state: state.clone(),
    });
    Arc::new(JobView {
        id: set,
        set,
        order: Order {
            exchange: "4:00000000".into(),
            from_ms: 0,
            to_ms: 1,
            conditions: Conditions::default(),
        },
        stage,
        done: 0.374,
        flowing: speed.map(|speed| Flowing {
            speed,
            ..Flowing::default()
        }),
        coins: coins.collect(),
    })
}

fn snapshot(jobs: Vec<Arc<JobView>>) -> Snapshot {
    Snapshot { jobs, unread: None }
}

/// The page is painted by another line, and the speed moves four times a second.
///
/// Mutation: put the speed or the coin being read into the line, and the page with its chart and its
/// tree is painted four times a second for as long as something is downloaded.
#[test]
fn the_line_moves_by_whole_per_cents_only() {
    let at = |speed, read| {
        let coins = [CoinState::Reading(read)];
        line(&snapshot(vec![job(7, Stage::Reading, Some(speed), &coins)]))
    };
    assert_eq!(at(1, 0.1), at(900, 0.4));
    assert_eq!(at(1, 0.1).map(|of| (of.set, of.percent)), Some((7, 37)));
}

/// One that stands is told of too, the one under way before it, and one that is over is not.
#[test]
fn a_paused_download_is_told_of_until_it_is_over() {
    let paused = job(1, Stage::Paused(None), None, &[]);
    let going = job(2, Stage::Reading, Some(1), &[]);
    let of = |jobs| line(&snapshot(jobs)).map(|of| (of.set, of.kind));
    assert_eq!(of(vec![paused.clone(), going]), Some((2, Kind::Going)));
    assert_eq!(of(vec![paused]), Some((1, Kind::Paused)));
    assert_eq!(of(vec![job(1, Stage::Done, None, &[])]), None);
}

/// The page reads its list again with a coin that is over and with the end of the job, and with
/// nothing in between.
///
/// Mutation: count the coin being read, and the list is read four times a second.
#[test]
fn a_set_has_more_in_it_with_every_coin_that_is_over() {
    let of =
        |stage: Stage, coins: &[CoinState]| filled(&snapshot(vec![job(3, stage, Some(1), coins)]));
    let begun = [CoinState::Reading(0.1), CoinState::Waiting];
    let first = of(Stage::Reading, &begun);
    let further = [CoinState::Reading(0.9), CoinState::Waiting];
    let later = of(Stage::Reading, &further);
    let one = of(Stage::Reading, &[CoinState::Done, CoinState::Waiting]);
    let both = of(Stage::Candles, &[CoinState::Done, CoinState::Done]);
    let over = of(Stage::Done, &[CoinState::Done, CoinState::Done]);
    assert!(grown(&first, &later).is_empty());
    for (before, now) in [(&later, &one), (&one, &both), (&both, &over)] {
        assert_eq!(grown(before, now), [3]);
    }
    // Paused in the middle of a coin, it has filed a part of it; one that only waited has not.
    assert_eq!(grown(&later, &of(Stage::Paused(None), &begun)), [3]);
}

/// An order just given, a set brought back and a job tried again have brought nothing.
///
/// Mutation: take any change for tapes, and the page offers a refresh the moment an order is given.
#[test]
fn a_job_that_only_begins_brings_nothing() {
    let failed = [CoinState::Failed(Reason::NotYet)];
    let done = filled(&snapshot(vec![job(3, Stage::Done, None, &failed)]));
    let waits = [CoinState::Waiting];
    let again = filled(&snapshot(vec![job(3, Stage::Queued, None, &waits)]));
    assert!(grown(&done, &again).is_empty());
    assert!(grown(&Default::default(), &done).is_empty());
}
