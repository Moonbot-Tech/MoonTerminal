use std::sync::Arc;

use moon_backtest::tuner::tapes::{TapeAnswer, TapeTrade, Terms};
use moon_core::db::tuner::ticks::{Exit, ExitKind, Fill};

use super::*;

/// A run of nothing but its place.
fn placed(at: usize) -> Placed {
    let key = TapeKey {
        exchange_key: "a".into(),
        market: "BTCUSDT".into(),
        from_ms: at as i64 * 1_000,
        to_ms: at as i64 * 1_000 + 999,
    };
    Placed {
        task: TapeTask {
            trade: (key.from_ms, key.to_ms),
            key,
            coin: "BTC".into(),
            strategy: Default::default(),
            terms: Terms {
                cost: 0.0,
                booked: 1.0,
                known: true,
            },
            percent: true,
        },
        tape: at,
        play: 0,
    }
}

/// An answer of one trade, or of a trade left open.
fn made(percent: f64, open: bool, remarks: Vec<Remark>) -> Option<Answer> {
    let kind = if open {
        ExitKind::OpenAtWindowEnd
    } else {
        ExitKind::Take
    };
    let trade = TapeTrade {
        is_short: false,
        entry: Fill {
            t_ms: 1,
            price: 1.0,
        },
        exit: Exit {
            t_ms: 2,
            price: 1.0,
            kind,
        },
        reason: None,
        spent: 1.0,
        money: percent * 2.0,
        percent,
    };
    Some(Arc::new(Ok(TapeAnswer {
        trades: vec![trade],
        unlisted: false,
        remarks,
    })))
}

/// Both columns are of the same tapes: one that has only the first of its answers when the count is
/// stopped is in neither.
///
/// Mutation: fold each column over its own answers, and "now" is held against V1 over more tapes.
#[test]
fn a_stopped_count_compares_the_columns_over_the_same_tapes() {
    let tapes: Vec<Placed> = (0..3).map(placed).collect();
    let answers = [
        [made(1.0, false, Vec::new()), made(-3.0, false, Vec::new())],
        [made(5.0, false, Vec::new()), None],
        [made(2.0, true, Vec::new()), made(-1.0, false, Vec::new())],
    ];
    let seen = figures(&tapes, &answers, 2);
    assert_eq!((seen.seen.done, seen.seen.of), (2, 3));
    assert_eq!((seen.now.stats.n, seen.now.stats.profit), (1, 1.0));
    assert_eq!((seen.now.open, seen.now.open_profit), (1, 2.0));
    let v1 = seen.v1.expect("the second column");
    assert_eq!((v1.stats.n, v1.worst), (2, Some(-3.0)));
}

#[test]
fn one_ready_strategy_contributes_before_the_tape_is_done() {
    use moon_backtest::tuner::Refused;
    let mut runs = [placed(0), placed(0)];
    runs[1].play = 1;
    runs[1].task.percent = false;
    let first = Refused::Missing(Missing::PriceStep);
    let mut answers = [
        [made(4.0, false, vec![]), Some(Arc::new(Err(first.clone())))],
        [made(9.0, false, vec![]), None],
    ];
    let partial = figures(&runs, &answers, 2);
    assert_eq!((partial.seen.done, partial.now.stats.n), (0, 1));
    assert_eq!(partial.v1.unwrap().why.as_ref(), Some(&first));

    let single = figures(&runs, &answers, 1);
    assert!(single.v1.is_none());
    assert_eq!((single.seen.done, single.now.stats.n), (1, 2));
    assert_eq!(single.now.stats.profit, 22.0, "the second run counts money");

    answers[1][1] = Some(Arc::new(Err(Refused::Missing(Missing::Candles))));
    let complete = figures(&runs, &answers, 2);
    assert_eq!((complete.seen.done, complete.seen.refused), (1, 1));
    assert_eq!((complete.now.stats.n, complete.now.stats.profit), (2, 22.0));
    assert_eq!(complete.v1.unwrap().why, Some(first));
}

/// Two strategies on one tape are one tape, and it is done when both have answered.
///
/// Mutation: count the runs, and two strategies over ten tapes "entered on 20 of 20 tapes".
#[test]
fn a_tape_is_counted_once_however_many_strategies_play_on_it() {
    let tapes: Vec<Placed> = [0, 0, 1, 1].map(placed).into();
    let idle = Some(Arc::new(Ok(TapeAnswer::default())));
    let mut answers = [
        [made(1.0, false, Vec::new()), None],
        [idle.clone(), None],
        [idle.clone(), None],
        [None, None],
    ];
    let told = |answers: &[[Option<Answer>; 2]]| {
        let seen = figures(&tapes, answers, 1).seen;
        (seen.entered, seen.done, seen.of)
    };
    assert_eq!(told(&answers), (1, 1, 2));
    answers[3][0] = idle;
    assert_eq!(told(&answers), (1, 2, 2));
}

/// A remark of every tape is told once with the figures; one of some tapes stays with their rows.
#[test]
fn a_remark_of_every_tape_is_told_once() {
    let tapes: Vec<Placed> = (0..2).map(placed).collect();
    let both = Remark::NoRoundTrip;
    let answers = [
        [made(1.0, false, vec![both.clone(), Remark::NoTicker]), None],
        [made(1.0, false, vec![both.clone()]), None],
    ];
    assert_eq!(figures(&tapes, &answers, 1).remarks, [both]);
}

/// The page with everything on it counted, `done` tapes of `of`.
fn counted(done: usize, of: usize) -> TicksState {
    let mut state = TicksState::new(TicksAxis::Backtest);
    state.tapes = super::super::state::tests::page();
    state.tapes.counted = Some(Counted {
        settings: state.tapes.settings(&[]),
        asked: state.tapes.shown().sig,
        period: (0, 1),
        seen: Seen {
            done,
            of,
            ..Seen::default()
        },
        now: Column::default(),
        v1: None,
        remarks: Vec::new(),
    });
    state
}

/// Tapes of a counted list go: what was counted to the end is counted over what is left, and what
/// the user stopped is not started again behind his back.
///
/// Mutation: take a stopped count for a finished one, and a cleaning runs the rest of it.
#[test]
fn a_stopped_count_is_not_owed_when_tapes_go() {
    let mut whole = counted(2, 2);
    whole.owe_recount();
    assert_eq!(whole.tapes.count_owed, Some(whole.owed_count()));
    let mut stopped = counted(1, 2);
    stopped.owe_recount();
    assert_eq!(stopped.tapes.count_owed, None);
}

/// Tapes go again while the list is still being read for a count that waits for it: the figures
/// are gone by then, and the count still waits.
///
/// Mutation: owe only what the figures on screen say, and the count that was pressed never runs.
#[test]
fn a_count_that_waits_is_not_forgotten_when_more_tapes_go() {
    let mut state = counted(2, 2);
    let owed = Some(state.owed_count());
    state.tapes.counted = None;
    state.tapes.count_owed = owed.clone();
    state.owe_recount();
    assert_eq!(state.tapes.count_owed, owed);
}

/// A search leaves a value in V1 while the list or the strategies are being read again: it is counted
/// once they are, and not at all when the user has moved V1 since.
///
/// Mutation: start whatever is owed, and the count runs over a list that is on its way out.
#[test]
fn what_a_search_found_is_counted_once_the_list_is_read() {
    let mut state = counted(2, 2);
    state.set_variant("StopLoss", "-3".into());
    state.tapes.count_owed = Some(state.owed_count());
    state.tapes.marked = false;
    assert!(!state.take_owed_count());
    state.tapes.marked = true;
    state.data.begin();
    assert!(!state.take_owed_count());
    // The strategy holds another value now, and the count is still of the V1 that was found.
    state.data.apply(Ok(Default::default()));
    state.tapes.take_plays(Vec::new().into(), Vec::new().into());
    assert!(state.take_owed_count());
    assert_eq!(state.tapes.count_owed, None);
    state.tapes.count_owed = Some(state.owed_count());
    state.set_variant("StopLoss", "-4".into());
    assert!(!state.take_owed_count());
    assert_eq!(state.tapes.count_owed, None);
}

/// A search that put something into V1 is followed by its count, with no press of "Count"; one that
/// found nothing is not. The landing needs the whole window, so its source is read.
#[test]
fn a_search_that_landed_is_followed_by_its_count() {
    let source = include_str!("../../variants.rs");
    let landed = (source
        .split("last_result.is_some() || candidate.is_some() {")
        .nth(1))
    .and_then(|rest| rest.split("} else if").next())
    .expect("the landing of an answer");
    assert!(landed.contains("this.count_found(cx);"));
    assert_eq!(source.matches("count_found(").count(), 1);
    // A strategy written under the search is read first, and its reading starts the count.
    let read = include_str!("../load.rs")
        .split("fn take_tapes_scope")
        .nth(1);
    assert!(read.is_some_and(|read| read.contains("self.start_owed_count(cx);")));
}
