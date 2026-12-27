use std::sync::Arc;

use moon_backtest::tuner::tapes::{TapeAnswer, TapeTrade, Terms, Tested};
use moon_backtest::tuner::{Missing, Refused};
use moon_core::db::tuner::ticks::tapes::{Tape, TapeList};
use moon_core::db::tuner::ticks::{Exit, ExitKind, Fill};

use super::*;

const TERMS: Terms = Terms {
    cost: 0.001,
    booked: 1.0,
    known: true,
};

/// A tape of a minute on an exchange.
pub(in super::super) fn tape(exchange: &str, coin: &str, from_ms: i64) -> Tape {
    Tape {
        exchange_key: exchange.into(),
        market: format!("{coin}USDT").into(),
        coin: coin.into(),
        from_ms,
        to_ms: from_ms + 59_999,
        marks: Vec::new(),
    }
}

/// A strategy whose core is on an exchange, holding one value.
fn play(strategy_id: i64, exchange: &str, value: &str) -> Play {
    let tested = Arc::new(Tested {
        kind: "MoonShot".into(),
        own: Arc::new([("StopLoss".to_string(), value.to_string())].into()),
    });
    Play {
        strategy_id,
        core_uid: 7,
        kind: 1,
        exchange: Some(exchange.into()),
        sig: settings_sig(&tested),
        tested,
    }
}

/// Three tapes, the latest first: two on the strategy's exchange and one elsewhere.
pub(in super::super) fn page() -> TapesState {
    let mut state = TapesState::default();
    state.listed.apply(Ok(Listed::new(TapeList::unmarked(vec![
        tape("a", "BTC", 300_000),
        tape("b", "BTC", 200_000),
        tape("a", "ETH", 100_000),
    ]))));
    state.take_plays(vec![play(1, "a", "-2")].into(), Vec::new().into());
    state
}

pub(in super::super) fn made(percent: f64) -> Answer {
    Arc::new(Ok(TapeAnswer {
        trades: vec![TapeTrade {
            is_short: false,
            entry: Fill {
                t_ms: 1,
                price: 10.0,
            },
            exit: Exit {
                t_ms: 2,
                price: 11.0,
                kind: ExitKind::Take,
            },
            reason: None,
            spent: 100.0,
            money: percent,
            percent,
        }],
        ..TapeAnswer::default()
    }))
}

pub(in super::super) fn answer(
    state: &mut TapesState,
    at: usize,
    side: usize,
    changes: &Changes,
    answer: Answer,
) {
    let key = state.data().unwrap().keys[at].clone();
    let sig = state.plays[0].sig_of(changes);
    let cell = Cell {
        sig,
        terms: TERMS,
        answer,
    };
    state.answer(key, 0, side, cell);
    state.touch();
}

pub(in super::super) type Changes = Vec<(String, String)>;

fn v1() -> Changes {
    vec![("StopLoss".into(), "-1".into())]
}

/// A strategy is run on its own exchange until the user picks others; on one that is home to none
/// of the selected strategies every one of them plays.
///
/// Mutation: list every exchange by default, and the strategy is run where it never traded.
#[test]
fn only_the_strategys_own_exchange_is_played_until_another_is_picked() {
    let mut state = page();
    assert_eq!(state.shown().played, [0, 2]);
    assert_eq!(state.shown().exchanges.len(), 2, "the other one is offered");
    state.toggle_exchange(&"b".into());
    assert_eq!(state.shown().played, [0, 1, 2]);
    assert_eq!(state.shown().runs, 3);
    // Two strategies at home on different exchanges: each stays at its own.
    state.take_plays(
        vec![play(1, "a", "-2"), play(2, "b", "-2")].into(),
        Vec::new().into(),
    );
    assert_eq!(state.shown().runs, 3);
}

/// The exchanges on the list.
fn listed_on(state: &TapesState) -> Vec<String> {
    let listed = state.data().unwrap();
    let on = |&at: &usize| listed.keys[at].exchange_key.to_string();
    let on: BTreeSet<String> = state.shown().order.iter().map(on).collect();
    on.into_iter().collect()
}

fn select(state: &mut TapesState, exchanges: &[&str]) {
    let plays: Vec<Play> = (exchanges.iter().zip(1..))
        .map(|(exchange, id)| play(id, exchange, "-2"))
        .collect();
    state.take_plays(plays.into(), Vec::new().into());
}

/// While no strategy is selected the list is of the cores the window is filtered to, and of every
/// exchange where it is filtered to none.
///
/// Mutation: ask the strategies alone, and a window of one core lists and downloads every exchange.
#[test]
fn without_a_strategy_the_picked_cores_exchanges_are_listed() {
    let mut state = page();
    select(&mut state, &[]);
    assert_eq!(listed_on(&state), ["a", "b"]);
    state.scope = ["b".into()].into();
    state.touch();
    assert_eq!(listed_on(&state), ["b"]);
    select(&mut state, &["a"]);
    assert_eq!(
        listed_on(&state),
        ["a"],
        "a strategy says it before the cores"
    );
}

/// A pick made by hand is not in the way of another exchange's core or strategy, and stands again
/// beside the exchanges it was made beside. Where nothing names one it is the only word there is.
///
/// Mutation: drop the pick when the exchanges change, and the window opening — its cores and
/// strategies come one after another — opens without it.
#[test]
fn a_pick_stands_beside_the_exchanges_it_was_made_beside() {
    let mut state = page();
    state.toggle_exchange(&"b".into());
    state.toggle_exchange(&"a".into());
    assert_eq!(listed_on(&state), ["b"]);
    select(&mut state, &["a", "b"]);
    assert_eq!(listed_on(&state), ["a", "b"]);
    select(&mut state, &[]);
    assert_eq!(listed_on(&state), ["b"]);
    state.scope = ["a".into()].into();
    state.touch();
    assert_eq!(
        listed_on(&state),
        ["b"],
        "the core is on the strategy's exchange"
    );
}

/// A core that has not named its exchange may be on any of them.
///
/// Mutation: keep the pick in force while the core is silent, and its tapes are off the list.
#[test]
fn a_pick_waits_while_the_core_has_not_named_its_exchange() {
    let mut state = page();
    state.toggle_exchange(&"a".into());
    select(&mut state, &[]);
    assert!(listed_on(&state).is_empty(), "nothing else is picked");
    state.unnamed = vec![7];
    state.touch();
    assert_eq!(listed_on(&state), ["a", "b"]);
}

/// What the filters hide and what is unchecked is not played, and the set is another one.
///
/// Mutation: leave the coin filter out of the played set, and the figures are of unseen tapes.
#[test]
fn hidden_and_unchecked_tapes_are_not_played() {
    let mut state = page();
    let whole = state.shown().sig;
    let key = state.data().unwrap().keys[2].clone();
    state.check([&key].into_iter(), false);
    assert_eq!(state.shown().played, [0]);
    assert_eq!(state.shown().order.len(), 2, "still on the list");
    assert_ne!(state.shown().sig, whole);
    state.check([&key].into_iter(), true);
    assert_eq!(state.shown().sig, whole);
    state.set_filter(|filter| filter.coin = "eth".into());
    assert_eq!(state.shown().played, [2]);
}

/// A tape still being written stays unchecked when it is read again longer.
///
/// Mutation: remember the unchecked tapes by both ends, and the tape is played again.
#[test]
fn an_unchecked_tape_stays_so_when_it_has_grown() {
    let mut state = page();
    let mut key = state.data().unwrap().keys[0].clone();
    state.check([&key].into_iter(), false);
    key.to_ms += 60_000;
    assert!(!state.is_checked(&key));
}

/// A list being read again is nothing to run over, and one that could not be read is.
///
/// Mutation: ask for the marks alone, and a press runs the tapes of the period before.
#[test]
fn a_list_being_read_is_not_settled() {
    let mut state = page();
    assert!(!state.settled(), "the trades are still to be laid");
    state.marked = true;
    assert!(state.settled());
    state.listed.begin();
    assert!(!state.settled());
}

/// What a busy store and a core that was not there refused is asked about again by the next press;
/// any other refusal stands.
///
/// Mutation: keep every refusal, and the tape stays out of the figures until the settings change.
#[test]
fn what_may_be_told_later_is_asked_again() {
    let mut state = page();
    let refused = |cause| Arc::new(Err(Refused::Missing(cause)));
    answer(&mut state, 0, 0, &Vec::new(), refused(Missing::Candles));
    answer(&mut state, 2, 0, &Vec::new(), refused(Missing::PriceStep));
    assert_eq!(*state.lacking(&Vec::new()), [[1, 0]]);
    answer(&mut state, 0, 0, &Vec::new(), refused(Missing::PriceStep));
    assert_eq!(*state.lacking(&Vec::new()), [[0, 0]]);
    answer(
        &mut state,
        2,
        0,
        &Vec::new(),
        refused(Missing::ContractSize),
    );
    assert_eq!(*state.lacking(&Vec::new()), [[1, 0]], "no core told it yet");
}

/// A press runs what has no answer for the settings on screen: V1 alone after an edit of V1, and
/// nothing twice.
///
/// Mutation: key the answers by the tape alone, and an edited V1 shows the old one's figures as its
/// own.
#[test]
fn an_answer_is_of_the_settings_it_was_made_under() {
    let mut state = page();
    assert_eq!(*state.lacking(&v1()), [[0, 2]]);
    for at in [0, 2] {
        answer(&mut state, at, 0, &Vec::new(), made(1.0));
        answer(&mut state, at, 1, &v1(), made(2.0));
    }
    assert_eq!(*state.lacking(&v1()), [[0, 0]]);
    let other = vec![("StopLoss".to_string(), "-3".to_string())];
    assert_eq!(*state.lacking(&other), [[2, 0]], "only V1 is to be run");
    let key = state.data().unwrap().keys[0].clone();
    let (sum, pairs) = state.made(&key, 1).expect("the old figure stays");
    assert_eq!(sum.sum, 2.0);
    let fresh = |changes: &Changes| state.is_fresh(pairs, 1, &state.sigs(changes));
    assert!(fresh(&v1()) && !fresh(&other));
    // The same strategy written: its answers go pale. Another one: they are nobody's.
    state.take_plays(vec![play(1, "a", "-5")].into(), Vec::new().into());
    assert!(state.made(&key, 0).is_some());
    assert_eq!(*state.lacking(&Vec::new()), [[2, 0]]);
    state.take_plays(vec![play(9, "a", "-2")].into(), Vec::new().into());
    assert!(state.made(&key, 0).is_none());
}

/// A tape that could not be run is told apart from one the strategy did not enter on.
#[test]
fn a_refusal_is_no_quiet_tape() {
    let mut state = page();
    let refused = Arc::new(Err(Refused::Missing(Missing::PriceStep)));
    answer(&mut state, 0, 0, &Vec::new(), refused);
    answer(
        &mut state,
        2,
        0,
        &Vec::new(),
        Arc::new(Ok(TapeAnswer::default())),
    );
    let keys = state.data().unwrap().keys.clone();
    let made = |at: usize| state.made(&keys[at], 0).expect("answered").0;
    assert_eq!((made(0).refused.len(), made(0).idle), (1, 0));
    assert_eq!((made(2).refused.len(), made(2).idle), (0, 1));
}

/// The result without its best coin is of the coins, not of the tapes: two good tapes of one coin are
/// one lucky coin.
///
/// Mutation: take the best tape out, and a coin that made everything on two of them stays in.
#[test]
fn the_result_without_the_best_coin_loses_the_whole_of_it() {
    let task = |coin: &str, from_ms: i64| {
        let key = key_of(&tape("a", coin, from_ms));
        TapeTask {
            trade: (key.from_ms, key.to_ms),
            key,
            coin: coin.into(),
            strategy: Arc::default(),
            terms: TERMS,
            percent: true,
        }
    };
    let tasks = [task("ACE", 0), task("ACE", 100_000), task("BTC", 0)];
    let summarize =
        |answers: &[Answer]| column_of(tasks.iter().zip(answers.iter().map(Arc::as_ref)));
    let column = summarize(&[made(5.0), made(4.0), made(-1.0)]);
    // What the strip over time is drawn from.
    assert_eq!(*column.closes, [(2, 5.0), (2, 4.0), (2, -1.0)]);
    let mut left = (*made(9.0)).clone().unwrap();
    left.trades[0].exit.kind = ExitKind::OpenAtWindowEnd;
    let with_open = summarize(&[made(5.0), Arc::new(Ok(left)), made(-1.0)]);
    let sum: f64 = with_open.closes.iter().map(|&(_, made)| made).sum();
    assert_eq!((sum, with_open.open), (with_open.stats.profit, 1));
    assert_eq!(
        (column.stats.profit, column.without_best),
        (8.0, Some(-1.0))
    );
    assert_eq!(summarize(&[made(5.0), made(4.0)]).without_best, None);
}

/// A full store lets some old tape go with every new one. One that is not on the page's list is
/// nothing to it, and is asked about once; one that is has the list read again.
///
/// Mutation: go by the store's count alone, and the page reads and counts its list anew with every
/// tape recorded.
#[test]
fn only_a_listed_tape_that_went_puts_the_page_behind() {
    use moon_core::market::trade_replay::TileSource;
    use moon_core::market::trade_replay::trade_cache::TradeCache;
    let folder = std::env::temp_dir().join(format!("moon-behind-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // No room at all: a tape goes as soon as it is written.
    let path = folder.join("trades.sqlite");
    let store = TradeCache::open_with_ceiling(path, || Some(0)).unwrap();
    let let_go = |market: &str, from_ms: i64| {
        let tick = moon_core::feed::types::Tick {
            time_ms: from_ms as f64,
            price: 1.0,
            qty: 1.0,
            side: moon_core::feed::types::Side::Buy,
        };
        let source = TileSource::Core;
        store.insert("a", market, from_ms, from_ms + 9, vec![tick], source);
        store.sync(Duration::from_secs(10)).unwrap();
    };
    let mut state = page();
    state.base = state.data().cloned().map(|listed| (listed, true));
    state.read_after = cleanings();
    let_go("SOLUSDT", 300_000);
    let_go("BTCUSDT", 900_000);
    assert!(!state.is_behind_store());
    assert_eq!(state.read_after, cleanings(), "and is not asked again");
    let_go("BTCUSDT", 310_000);
    assert!(state.is_behind_store());
    drop(store);
    let _ = std::fs::remove_dir_all(&folder);
}
