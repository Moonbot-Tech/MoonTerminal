use super::super::sets::Chosen;
use super::super::state::tests::{answer, made, page, tape};
use super::super::state::{Answer, Cut, Play};
use super::*;
use moon_backtest::tuner::tapes::TapeAnswer;
use moon_backtest::tuner::{Missing, Refused};
use moon_core::db::tuner::ticks::tapes::TapeList;

/// Three tapes of BTC and one of ETH on the strategy's exchange, the latest first.
fn coins() -> TapesState {
    let mut state = page();
    let tapes = [
        ("BTC", 400_000),
        ("ETH", 300_000),
        ("BTC", 200_000),
        ("BTC", 100_000),
    ];
    let tapes = tapes.map(|(coin, from_ms)| tape("a", coin, from_ms));
    state
        .listed
        .apply(Ok(Listed::new(TapeList::unmarked(tapes.into()))));
    state.touch();
    state
}

fn idle() -> Answer {
    Arc::new(Ok(TapeAnswer::default()))
}

fn keys(state: &TapesState) -> Vec<TapeKey> {
    state.data().unwrap().keys.clone()
}

fn names(state: &TapesState) -> Vec<String> {
    let shown = state.shown();
    shown.tickers.iter().map(|of| of.coin.to_string()).collect()
}

/// A coin is told by all of its tapes, and one nobody counted is last whichever way the list runs.
///
/// Mutation: reverse the whole order for a descending sort.
#[test]
fn coins_are_sorted_by_what_all_their_tapes_made() {
    let mut state = coins();
    assert_eq!(names(&state), ["BTC", "ETH"], "by the latest tape");
    answer(&mut state, 0, 0, &Vec::new(), made(1.0));
    for _ in 0..2 {
        state.sort_by(SORT_NOW);
        assert_eq!(names(&state), ["BTC", "ETH"]);
    }
    answer(&mut state, 2, 0, &Vec::new(), made(-3.0));
    answer(&mut state, 1, 0, &Vec::new(), made(-1.0));
    let of = state.shown().tickers[0].made[0].clone().expect("counted");
    assert_eq!((of.closed, of.sum), (2, -2.0));
    state.sort_by(SORT_NOW);
    assert_eq!(names(&state), ["ETH", "BTC"], "the best first");
}

/// What nobody entered on is hidden with the count, on both levels, and is played by the next one
/// all the same. A tape the count did not finish stays in sight.
///
/// Mutation: leave the hidden ones out of the played set, and another V1 is never tried on them.
#[test]
fn idle_tapes_are_hidden_and_still_played() {
    let mut state = coins();
    for (at, of) in [(0, made(1.0)), (1, idle()), (2, idle())] {
        answer(&mut state, at, 0, &Vec::new(), of);
    }
    let played = keys(&state);
    assert_eq!(
        state.shown().coins_idle,
        0,
        "nothing is hidden before a count is over"
    );
    let sigs = state.sigs(&[]);
    state.hide_idle(&played, &sigs, 1);
    let shown = state.shown();
    assert_eq!(
        (names(&state), shown.coins, shown.coins_idle),
        (vec!["BTC".into()], 2, 1)
    );
    assert_eq!(shown.played.len(), 4);
    let btc = shown.tickers[0].key.clone();
    state.set_open(&btc, true);
    let open = [
        Row::Coin(0),
        Row::Stretch(0, 0),
        Row::Stretch(0, 3),
        Row::Rest(0),
    ];
    assert_eq!(state.shown().rows, open);
    state.show_idle_of(&btc);
    assert_eq!(
        state.shown().rows.len(),
        4,
        "the hidden one in place of the row about it"
    );
    assert_eq!(state.shown().rows[2], Row::Stretch(0, 2));
    state.set_idle_shown(true);
    assert_eq!(names(&state), ["BTC", "ETH"]);
}

/// A tape that could not be run is no tape nobody entered on, and neither is one that has only the
/// answers of other settings.
///
/// Mutation: ask whether anything was entered, and a strategy the backtest cannot run hides the
/// whole list as "no entries".
#[test]
fn a_tape_without_an_answer_is_not_idle() {
    let mut state = coins();
    let refused = Refused::Missing(Missing::PriceStep);
    answer(&mut state, 0, 0, &Vec::new(), Arc::new(Err(refused)));
    let older = vec![("StopLoss".to_string(), "-9".to_string())];
    answer(&mut state, 1, 0, &older, idle());
    answer(&mut state, 2, 0, &Vec::new(), idle());
    let (played, sigs) = (keys(&state), state.sigs(&[]));
    state.hide_idle(&played, &sigs, 1);
    assert_eq!(state.tree.idle, [played[2].clone()].into());
}

/// A coin's figure is of what is played of it, as the totals beside the list are.
///
/// Mutation: add every tape up, and unchecking a losing tape changes the total and not the coin.
#[test]
fn a_coins_figure_leaves_its_unchecked_tapes_out() {
    let mut state = coins();
    answer(&mut state, 0, 0, &Vec::new(), made(1.0));
    answer(&mut state, 2, 0, &Vec::new(), made(-3.0));
    let sum = |state: &TapesState| state.shown().tickers[0].made[0].as_ref().unwrap().sum;
    let of = keys(&state);
    state.check([&of[2]].into_iter(), false);
    assert_eq!(sum(&state), 1.0);
    state.check_coins([&coin_of(&of[0])].into_iter(), false);
    assert_eq!(sum(&state), -2.0, "a coin that is off keeps its figure");
}

/// A coin is off with whatever comes to it later; a tape taken back from it leaves the others off.
///
/// Mutation: drop the coin's own mark when one tape is checked, and all of them are played again.
#[test]
fn one_tape_back_of_a_coin_that_is_off_is_one_tape() {
    let mut state = coins();
    let of = keys(&state);
    let btc = coin_of(&of[0]);
    state.check_coins([&btc].into_iter(), false);
    assert_eq!(state.shown().played, [1]);
    let mut later = of[0].clone();
    later.from_ms = 900_000;
    assert!(!state.is_checked(&later));
    state.check([&of[2]].into_iter(), true);
    assert_eq!(state.shown().played, [1, 2]);
    assert_eq!(
        (state.shown().tickers[0].checked, state.shown().coins_played),
        (1, 2)
    );
    state.check_coins([&btc].into_iter(), true);
    assert_eq!(state.shown().played.len(), 4);
}

/// Something is done with the highlighted rows when several are, with the checked ones otherwise; a
/// coin stands for all of its tapes, and none is meant twice.
///
/// Mutation: take the highlight of one row, and a click on a coin saves it alone in place of the
/// checked ones.
#[test]
fn the_rows_meant_are_the_highlighted_or_the_checked() {
    let mut state = coins();
    let of = keys(&state);
    let (btc, eth) = (coin_of(&of[0]), coin_of(&of[1]));
    state.check([&of[3]].into_iter(), false);
    state.pick(Picked::Coin(eth.clone()), Pick::One);
    assert_eq!(state.meant(), of[..3]);
    state.set_open(&btc, true);
    state.pick(Picked::Stretch(of[3].clone()), Pick::Toggle);
    assert_eq!(state.meant(), [of[1].clone(), of[3].clone()]);
    state.pick(Picked::Coin(btc.clone()), Pick::One);
    state.pick(Picked::Stretch(of[2].clone()), Pick::Range);
    assert_eq!(state.tree.selection.rows.len(), 3);
    assert_eq!(state.meant(), [of[0].clone(), of[2].clone(), of[3].clone()]);
    // A row let go is no longer meant, and the chart stays with one that is.
    state.pick(Picked::Stretch(of[2].clone()), Pick::Toggle);
    assert!(
        state
            .tree
            .selection
            .last
            .as_ref()
            .is_some_and(|last| *last != Picked::Stretch(of[2].clone()))
    );
}

/// What a coin's tapes cover is of the period: a tape that reaches out of it counts inside alone, and
/// a stretch the store lost is not played.
///
/// Mutation: add the lengths up whole, and a day's share passes a hundred per cent.
#[test]
fn a_coin_covers_what_is_inside_the_period() {
    let mut state = coins();
    let base = state
        .data()
        .unwrap()
        .as_ref()
        .clone()
        .over((Some(100_000), 430_000));
    let one = vec![base.list.tapes[0].clone(), base.list.tapes[3].clone()];
    state.listed.apply(Ok(base.clone()));
    state.touch();
    // Two whole minutes and the half of the last that is over.
    assert_eq!(state.shown().tickers[0].covered_ms, 150_000);
    let cut = Cut {
        parts: vec![(410_000, 419_999), (100_000, 159_999)],
        gone: vec![false, true],
    };
    state.listed.apply(Ok(base.part(one, cut)));
    state.touch();
    // The part that is gone covers nothing.
    let of = state.shown().tickers[0].clone();
    assert_eq!((of.covered_ms, of.held, of.checked), (10_000, 1, 1));
    assert_eq!(state.meant().len(), 1);
    assert_eq!(state.shown().played, [0]);
}

/// The user's pick goes through the layout and waits for the exchanges it was made beside, whatever
/// the opening page is of until then. Under a saved set it waits too, and comes back after it.
///
/// Mutation: write the pick in force, and a page left on another core or on a set forgets it.
#[test]
fn a_pick_is_kept_in_the_layout() {
    use crate::analytics::tuner::ticks::axis::TicksAxis;
    use crate::analytics::tuner::ticks::state::TicksState;
    let mut state = TicksState::new(TicksAxis::Backtest);
    state.tapes = page();
    state.tapes.toggle_exchange(&"b".into());
    let mut next = TicksState::new(TicksAxis::Backtest);
    next.tapes = page();
    next.tapes.take_plays(Vec::new().into(), Vec::new().into());
    next.restore(&state.saved());
    let all = next.tapes.shown().order.len();
    next.tapes.scope = ["b".into()].into();
    next.tapes.touch();
    assert_eq!(
        (all, next.tapes.shown().order.len()),
        (3, 1),
        "another core"
    );
    assert_eq!(next.saved().exchanges, state.saved().exchanges);
    next.tapes.scope = ["a".into()].into();
    next.tapes.touch();
    assert_eq!(next.tapes.shown().order.len(), 3);
    next.tapes.choose(Chosen::Set(1));
    next.tapes.toggle_exchange(&"b".into());
    assert_eq!(next.tapes.shown().order.len(), 3);
    next.tapes.toggle_exchange(&"b".into());
    assert_eq!(next.tapes.shown().order.len(), 2, "the set's own");
    assert_eq!(next.saved().exchanges, state.saved().exchanges);
    next.tapes.choose(Chosen::All);
    assert_eq!(next.tapes.shown().order.len(), 3);
    next.tapes.choose(Chosen::All);
    assert_eq!(next.saved().exchanges, None, "everything was asked for");
}

/// A reset is offered only where it brings rows back: a strategy whose exchange has no tape has
/// nothing under it, and the exchanges the user picked instead stay picked.
///
/// Mutation: reset to the defaults alone, and the button leaves the list as empty as it was.
#[test]
fn a_reset_is_offered_where_it_brings_rows_back() {
    let mut state = page();
    state.set_filter(|filter| filter.coin = "none".into());
    assert_eq!(state.reset_filter(), Some(Filter::default()));
    let home = Arc::clone(&state.plays);
    let away: Vec<Play> = (state.plays.iter())
        .map(|play| Play {
            exchange: Some("c".into()),
            ..play.clone()
        })
        .collect();
    state.take_plays(away.into(), Vec::new().into());
    assert!(state.shown().order.is_empty());
    assert_eq!(state.reset_filter(), None);
    let picked = Filter {
        exchanges: Some(Venues {
            picked: [Arc::from("b")].into(),
            beside: [Arc::from("c")].into(),
        }),
        ..Filter::default()
    };
    state.set_filter(|filter| filter.exchanges = picked.exchanges.clone());
    assert_eq!(
        state.reset_filter(),
        Some(picked),
        "the coin alone is let go"
    );
    // One that waits beside another exchange is not what emptied the list.
    state.take_plays(home, Vec::new().into());
    assert_eq!(
        state.reset_filter().map(|filter| filter.exchanges),
        Some(state.filter().exchanges.clone())
    );
}
