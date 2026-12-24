use std::collections::HashSet;
use std::sync::Arc;

use moon_backtest::tuner::tapes::{TapeAnswer, TapeTrade, Terms, Tested};
use moon_core::db::tuner::ticks::tapes::{Tape, TapeList};
use moon_core::db::tuner::ticks::{DealId, Deltas, Exit, ExitKind, Fill};

use super::super::super::state::{Cell, Cut, Play, key_of, settings_sig};
use super::*;

const TERMS: Terms = Terms {
    cost: 0.001,
    booked: 1.0,
    known: true,
};

fn tape(market: &str, from_ms: i64) -> Tape {
    Tape {
        exchange_key: "a".into(),
        market: market.into(),
        coin: market.into(),
        from_ms,
        to_ms: from_ms + 59_999,
        marks: Vec::new(),
    }
}

fn play(strategy_id: i64) -> Play {
    let tested = Arc::new(Tested {
        kind: "MoonShot".into(),
        own: Arc::new([("StopLoss".to_string(), strategy_id.to_string())].into()),
    });
    Play {
        strategy_id,
        core_uid: 7,
        kind: 1,
        exchange: Some("a".into()),
        sig: settings_sig(&tested),
        tested,
    }
}

fn bought(t_ms: i64, percent: f64) -> TapeTrade {
    TapeTrade {
        is_short: false,
        entry: Fill { t_ms, price: 10.0 },
        exit: Exit {
            t_ms: t_ms + 10,
            price: 11.0,
            kind: ExitKind::Take,
        },
        reason: None,
        spent: 100.0,
        money: percent,
        percent,
    }
}

fn cell(sig: u64, trades: Vec<TapeTrade>) -> Cell {
    Cell {
        sig,
        terms: TERMS,
        answer: Arc::new(Ok(TapeAnswer {
            trades,
            ..TapeAnswer::default()
        })),
    }
}

/// Two strategies over two tapes of one market, with another market's beside them; V1 was counted
/// for `changes` on the first tape and for something else on the second.
fn page(changes: &[(String, String)]) -> TapesState {
    let mut state = TapesState::default();
    let tapes = vec![tape("X", 500_000), tape("Y", 300_000), tape("X", 100_000)];
    let keys: Vec<_> = tapes.iter().map(key_of).collect();
    state
        .listed
        .apply(Ok(Listed::new(TapeList::unmarked(tapes))));
    let plays = [play(1), play(2)];
    let sigs = plays.clone().map(|of| [of.sig_of(&[]), of.sig_of(changes)]);
    state.take_plays(plays.to_vec().into(), Vec::new().into());
    let now = |at: i64| vec![bought(at + 5, 1.0), bought(at + 50, -1.0)];
    state.answer(keys[0].clone(), 0, 0, cell(sigs[0][0], now(500_000)));
    state.answer(
        keys[0].clone(),
        1,
        0,
        cell(sigs[1][0], vec![bought(500_005, 2.0)]),
    );
    state.answer(
        keys[0].clone(),
        0,
        1,
        cell(sigs[0][1], vec![bought(500_001, 3.0)]),
    );
    state.answer(keys[1].clone(), 0, 0, cell(sigs[0][0], now(300_000)));
    state.answer(keys[2].clone(), 0, 0, cell(sigs[0][0], now(100_000)));
    state.answer(keys[2].clone(), 0, 1, cell(7, vec![bought(100_001, 9.0)]));
    state
}

fn ticker() -> (Arc<str>, Arc<str>) {
    ("a".into(), "X".into())
}

/// Every tape of the ticker gives its trades and no other does, by time, each strategy's; an
/// answer for other settings than those on screen gives none.
#[test]
fn trades_of_all_tapes_are_one_list() {
    let changes = [("StopLoss".to_string(), "-9".to_string())];
    let state = page(&changes);
    let found = found(&state, &ticker(), &changes, |id, _| id.to_string().into());
    let at: Vec<i64> = found.trades.iter().map(|trade| trade.entry.0).collect();
    assert_eq!(at, [100_005, 100_050, 500_001, 500_005, 500_005, 500_050]);
    assert_eq!(found.trades[2].side, Side::V1);
    assert_eq!(found.is_told, [true, true]);
    assert_eq!((found.tapes, found.counted, found.refused), (2, 2, 0));
    assert_eq!(found.says(), None);
    let ids: HashSet<TradeId> = found.trades.iter().map(|trade| trade.id).collect();
    assert_eq!(ids.len(), found.trades.len(), "each is told apart");
}

/// Without changes there is no V1, whatever was counted for it before.
#[test]
fn an_untouched_v1_has_no_trades() {
    let changes = [("StopLoss".to_string(), "-9".to_string())];
    let state = page(&changes);
    let found = found(&state, &ticker(), &[], |_, _| "s".into());
    assert!(found.trades.iter().all(|trade| trade.side == Side::Now));
    assert_eq!(found.is_told, [true, false]);
}

/// The kinds of the filter over the coins go before those of the selected strategies, and a trade
/// carries the kind it is judged by.
#[test]
fn the_kinds_above_are_the_filters_first() {
    let mut state = page(&[]);
    assert_eq!(kinds_above(&state), BTreeSet::from([1]));
    let trades = found(&state, &ticker(), &[], |_, _| "s".into()).trades;
    assert!(trades.iter().all(|trade| trade.kind == 1));
    state.set_filter(|filter| filter.kinds = [6, 20].into());
    assert_eq!(kinds_above(&state), BTreeSet::from([6, 20]));
    assert!(kinds_above(&TapesState::default()).is_empty());
}

/// The box of the types takes away real trades of other strategies and nothing the selected ones made,
/// in a count or in life: the coins above may be filtered by a type that is not theirs.
///
/// Mutation: judge a made trade by its type, and coins filtered by another type leave a counted
/// strategy without a trade on the chart.
#[test]
fn the_box_of_the_types_keeps_what_the_selected_strategies_made() {
    let state = page(&[]);
    let mut trades = found(&state, &ticker(), &[], |_, _| "".into()).trades;
    let mut real = trades[0].clone();
    real.side = Side::Real;
    let deal = |strategy: i64| TradeId::Real {
        strategy: (strategy, 7),
        key: (7, DealId::RecordId(strategy)),
    };
    real.id = deal(1);
    trades.push(real.clone());
    real.id = deal(9);
    let of_other = BTreeSet::from([20]);
    assert!(
        trades
            .iter()
            .all(|trade| trade.is_kept(&of_other, &state.plays))
    );
    assert!(!real.is_kept(&of_other, &state.plays));
    assert!(real.is_kept(&BTreeSet::from([real.kind]), &state.plays));
}

/// A side has one ink whatever its trades made. Only the trade in focus carries the way of its
/// orders; the other one of its row stands beside it and the rest stand back.
#[test]
fn the_chart_tells_the_sides_by_ink() {
    let changes = [("StopLoss".to_string(), "-9".to_string())];
    let state = page(&changes);
    let trades = found(&state, &ticker(), &changes, |id, _| id.to_string().into()).trades;
    let rows = super::super::rows::rows_of(&trades);
    let row = rows.iter().find(|row| row.trades().count() == 2);
    let row = row.expect("a trade both ways");
    let [now, v1] = [Side::Now, Side::V1].map(|side| row.of(side).expect("both"));
    let paths: Paths = [vec![(1.0, 2.0)], Vec::new()];
    let (p, none) = (MoonPalette::LIGHT, BTreeSet::new());
    let focus = |paths| {
        Some(Focus {
            at: v1,
            row: Some(row),
            paths,
        })
    };
    let drawn = overlays(&trades, &none, focus(Some(&paths)), p);
    assert_eq!(drawn.len(), trades.len());
    let color = |hex: u32| [16, 8, 0].map(|by| (hex >> by) as u8);
    let of = |side: Side| {
        let ink =
            move |trade: &&OverlayTrade| trade.ink.map(|ink| ink.color) == Some(color(side.ink(p)));
        drawn.iter().filter(ink).collect::<Vec<_>>()
    };
    assert_eq!(of(Side::V1).len(), 1);
    assert_eq!(of(Side::Now).len(), trades.len() - 1, "plus or minus alike");
    assert_eq!(drawn.iter().filter(|of| !of.path.is_empty()).count(), 1);
    // Last over the others, the smaller arrow over the larger.
    let [.., under, over] = &drawn[..] else {
        panic!("several trades");
    };
    assert_eq!(under.fill_ms as i64, trades[v1].entry.0);
    assert_eq!(over.fill_ms as i64, trades[now].entry.0);
    let ink = |of: &OverlayTrade| of.ink.expect("an ink");
    assert!(ink(over).arrow < ink(under).arrow);
    assert!(ink(&drawn[0]).alpha < ink(over).alpha);
    let hidden = overlays(&trades, &BTreeSet::from([Side::Now]), focus(None), p);
    assert_eq!(hidden.len(), 1);
}

/// "Never entered" is said of tapes that were run. A refused run is told as one, and settings
/// nothing was counted for are told as not counted.
#[test]
fn no_trades_are_told_by_their_cause() {
    let mut state = page(&[]);
    let elsewhere = [("StopLoss".to_string(), "-9".to_string())];
    let nothing = TapesState::default();
    assert_eq!(
        found(&nothing, &ticker(), &[], |_, _| "s".into()).says(),
        Some("backtest_chart.not_counted")
    );
    let keys: Vec<_> = state.data().expect("a list").keys.clone();
    let sig = state.plays[0].sig_of(&[]);
    state.drop_answers();
    state.answer(keys[0].clone(), 0, 0, cell(sig, Vec::new()));
    let idle = found(&state, &ticker(), &elsewhere, |_, _| "s".into());
    assert_eq!(idle.says(), Some("backtest_chart.no_trades"));
    assert_eq!((idle.counted, idle.tapes), (1, 2));
    state.drop_answers();
    let unlisted = TapeAnswer {
        unlisted: true,
        ..TapeAnswer::default()
    };
    let unlisted = Cell {
        answer: Arc::new(Ok(unlisted)),
        ..cell(sig, Vec::new())
    };
    state.answer(keys[0].clone(), 0, 0, unlisted);
    let kept_off = found(&state, &ticker(), &[], |_, _| "s".into());
    assert_eq!(kept_off.says(), Some("analytics.backtest.row.unlisted_tip"));
    state.drop_answers();
    let refused = Cell {
        answer: Arc::new(Err(moon_backtest::tuner::Missing::WholeTape.into())),
        ..cell(sig, Vec::new())
    };
    state.answer(keys[0].clone(), 0, 0, refused);
    let refused = found(&state, &ticker(), &[], |_, _| "s".into());
    assert_eq!(refused.says(), Some("backtest_chart.refused"));
}

/// A stretch whose prints are gone is on the list and is not held: the chart would be refused the
/// prints of all the others with it, and the strip would show it as there.
///
/// Mutation: take every row for held.
#[test]
fn a_gone_stretch_is_not_held() {
    let tapes = vec![tape("X", 500_000), tape("Y", 300_000), tape("X", 100_000)];
    let parts = (tapes.iter().map(|tape| (tape.from_ms, tape.to_ms))).collect();
    let of = |gone: [bool; 3]| {
        let cut = Cut {
            parts,
            gone: gone.to_vec(),
        };
        Listed::default().part(tapes, cut)
    };
    let listed = of([false, false, true]);
    let (held, rows) = held_of(&listed, &ticker()).expect("on the list");
    assert_eq!(held.spans(), [(500_000, 559_999)]);
    assert_eq!(rows, (100_000, 559_999), "its days are still shown");
}

/// Of a tape the page knows whether a selected strategy was run there in each column, and why not:
/// only a run says that it did not enter.
///
/// Mutation: take every answer for a run, and a coin off the strategy's list reads as a tape it
/// did not enter on.
#[test]
fn a_side_without_a_trade_says_why() {
    let of = |answer| {
        let cell = |sig| Cell {
            sig,
            terms: TERMS,
            answer: Arc::new(answer),
        };
        Ran::of(Some(&[Some(cell(1)), None]), [Some(1), None])
    };
    let ran = |unlisted| {
        Ok(TapeAnswer {
            unlisted,
            ..TapeAnswer::default()
        })
    };
    assert_eq!(of(ran(false)), [Ran::Whole, Ran::NoV1]);
    assert_eq!(of(ran(true))[0], Ran::Unlisted);
    let why = Refused::Cancelled;
    assert_eq!(of(Err(why.clone()))[0], Ran::Refused(why));
    let changes = [("StopLoss".to_string(), "-9".to_string())];
    let found = found(&page(&changes), &ticker(), &changes, |_, _| "s".into());
    let first = |strategy: i64, tape_ms: i64| {
        let mut trades = found.trades.iter();
        let of = |trade: &&Trade| {
            trade.id.strategy() == (strategy, 7) && trade.id.tape() == Some(tape_ms)
        };
        trades.find(of).map(|trade| trade.ran.clone())
    };
    assert_eq!(first(1, 500_000), Some([Ran::Whole, Ran::Whole]));
    // V1 was counted for other settings there, and not at all for the second strategy.
    assert_eq!(first(1, 100_000), Some([Ran::Whole, Ran::Uncounted]));
    assert_eq!(first(2, 500_000), Some([Ran::Whole, Ran::Uncounted]));
}

fn deal(strategy_id: i64) -> Deal {
    Deal {
        report_uid: strategy_id,
        record_id: 0,
        core_uid: 7,
        core_name: String::new(),
        strategy_id,
        kind: "Spread".into(),
        coin: "XALPHA".into(),
        buy_ms: 610_000,
        close_ms: 620_000,
        buy_price: 1.0,
        sell_price: 1.01,
        spent: 100.0,
        is_short: false,
        sell_reason: String::new(),
        fact_pnl: 0.0,
        sizing: None,
        pnl_pct: false,
        profit: None,
        deltas: Deltas::default(),
        tick: None,
        pre_spike_ask: None,
        archived_take: None,
        fact_modifier: None,
        hook_depth_pct: None,
        drops_detect: None,
        hook_stated_take_pct: None,
        strike_detect: None,
        step_lag_ms: 0.0,
        ticker_phase: None,
        round_trip_ms: None,
        leverage: None,
        stop_anchor: None,
        delta_track: None,
        quotes: None,
        bars: None,
        own_entry: None,
        buy_set_ms: None,
        corridor: None,
        entry_placed: None,
        gap: None,
    }
}

/// A real trade is told by the tape it entered on; that of a strategy nobody selected says so.
///
/// Mutation: keep what the first of its tapes says, and a trade that only ended there is told by it.
#[test]
fn a_real_trade_is_told_by_the_tape_it_entered_on() {
    let mut state = page(&[]);
    let mut tapes = vec![tape("X", 500_000), tape("X", 600_000)];
    for tape in &mut tapes {
        tape.marks = vec![0, 1];
    }
    let mut list = TapeList::unmarked(tapes);
    list.deals.deals = vec![deal(1), deal(9)];
    state.listed.apply(Ok(Listed::new(list)));
    let trades = found(&state, &ticker(), &[], |_, _| "s".into()).trades;
    let real = |strategy: i64| {
        let mut real = trades.iter().filter(|trade| trade.side == Side::Real);
        let ran = real.find(|trade| trade.id.strategy() == (strategy, 7));
        ran.map(|trade| trade.ran.clone())
    };
    assert_eq!(real(1), Some([Ran::Uncounted, Ran::NoV1]));
    assert_eq!(real(9), Some([Ran::Unselected, Ran::Unselected]));
}
