use std::cell::{Cell, RefCell};

use moon_core::venue::venue;

use super::super::state::tests::{answer, made, page, tape};
use super::super::state::{Listed, OUTDATED};
use super::*;
use moon_core::db::tuner::ticks::tapes::TapeList;

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;

/// How many bars each request asks for.
fn sizes(route: KlineRoute, holes: &[(i64, i64)]) -> Vec<i64> {
    let asked = windows(route, holes.to_vec());
    asked
        .iter()
        .map(|(from, to)| (to - from) / BAR_MS)
        .collect()
}

/// A long hole goes in the pages an exchange serves, and on Binance futures, where a request weighs
/// by its limit, in those that bring the most for the weight.
///
/// Mutation: page by the largest there is, and Binance futures charge 20 for what costs 12.
#[test]
fn a_long_hole_goes_in_the_cheapest_pages() {
    let ten_days = [(0, 10 * DAY)];
    assert_eq!(
        sizes(KlineRoute::BinanceUsdM, &ten_days),
        [499, 499, 499, 499, 499, 385]
    );
    assert_eq!(sizes(KlineRoute::BinanceSpot, &ten_days), [1000, 1000, 880]);
    assert_eq!(sizes(KlineRoute::GateFutures, &ten_days), [2000, 880]);
    assert_eq!(sizes(KlineRoute::Bybit, &ten_days), [1000, 1000, 880]);
    assert_eq!(sizes(KlineRoute::OkxSwap, &ten_days)[..2], [300, 300]);
    assert_eq!(sizes(KlineRoute::BitgetFutures, &ten_days).len(), 15);
}

/// Holes that overlap are asked for once. Two with bars between them go as one request where that
/// spends less of the limit, and apart where it spends more.
///
/// Mutation: never join, and a coin with a tape a day costs Bybit a request for each.
#[test]
fn holes_are_joined_where_that_is_cheaper() {
    let look_back = 25 * HOUR;
    let apart = [(0, look_back), (2 * DAY, 2 * DAY + look_back)];
    assert_eq!(sizes(KlineRoute::Bybit, &apart), [876]);
    // Two requests either way, and the bars between are held.
    assert_eq!(sizes(KlineRoute::BinanceUsdM, &apart), [300, 300]);
    // One of weight 2 for two of weight 1, and one of weight 1 for them.
    let near = [(6 * HOUR, 10 * HOUR), (0, 4 * HOUR)];
    assert_eq!(sizes(KlineRoute::BinanceUsdM, &near), [120]);
    let closer = [(0, 2 * HOUR), (4 * HOUR, 6 * HOUR)];
    assert_eq!(sizes(KlineRoute::BinanceUsdM, &closer), [72]);
    let far = [(0, look_back), (6 * DAY, 6 * DAY + look_back)];
    assert_eq!(sizes(KlineRoute::BinanceUsdM, &far), [300, 300]);
    let over = [(0, look_back), (HOUR, look_back + HOUR)];
    assert_eq!(sizes(KlineRoute::BinanceUsdM, &over), [312]);
    assert!(windows(KlineRoute::Bybit, Vec::new()).is_empty());
}

/// A lack read before any bars came for its market.
fn found(spans: Spans) -> Found {
    Found { spans, after: 0 }
}

fn start(exchange: &str, market: &str) -> Start {
    (exchange.into(), market.into(), 1)
}

/// What the tapes of these markets lack, each with its hole and BTC's.
fn state_of(of: &[(&str, &str, Spans, Spans)], btc: &[&str]) -> (FivesState, Vec<Wanted>) {
    let mut fives = FivesState::default();
    for exchange in btc {
        fives.btc.insert((*exchange).into(), "BTCUSDT".into());
    }
    let wanted = of.iter().map(|(exchange, market, coin, btc)| {
        let lacks = Lacks {
            coin: Some(found(coin.clone())),
            btc: Some(found(btc.clone())),
            changed: 0,
        };
        fives.lacks.insert(start(exchange, market), lacks);
        (start(exchange, market), Arc::from(*market))
    });
    let wanted = wanted.collect();
    (fives, wanted)
}

/// Every hole is asked for once, BTC's first; what nobody serves, what is too old, what the exchange
/// has answered already and BTC of an exchange without a core are told and not asked.
///
/// Mutation: ask again for what was answered with nothing, and every press asks for it anew.
#[test]
fn only_what_can_be_had_is_asked_for() {
    let now = 100 * DAY;
    let (young, old) = (vec![(99 * DAY, 99 * DAY + HOUR)], vec![(DAY, DAY + HOUR)]);
    let (binance, gate, htx, bybit) = ("4:00000000", "9:00000000", "5:00000000", "2:00000000");
    let none = Spans::new;
    let (fives, wanted) = state_of(
        &[
            (binance, "ACEUSDT", young.clone(), young.clone()),
            (binance, "SOLUSDT", none(), young.clone()),
            (binance, "ADAUSDT", none(), none()),
            (binance, "LITUSDT", old.clone(), none()),
            (gate, "ACE_USDT", old.clone(), none()),
            (htx, "ACE-USDT", young.clone(), none()),
            (bybit, "ACEUSDT", young.clone(), none()),
        ],
        &[binance, gate, htx],
    );
    let answered = |_: &str, _: Venue, market: &str, _: FillWindow, _| market == "LITUSDT";
    let owed = fives.owed_of(&wanted, now, answered);
    let asked: Vec<_> = (owed.asks.iter())
        .map(|ask| (&*ask.exchange, &*ask.market))
        .collect();
    assert_eq!(
        asked,
        [
            (bybit, "ACEUSDT"),
            (binance, "BTCUSDT"),
            (binance, "ACEUSDT")
        ]
    );
    assert_eq!((owed.askable, owed.lacking, owed.of), (3, 6, 7));
    let told: Vec<_> = (owed.never.iter())
        .map(|((exchange, why), coins)| (&**exchange, *why, names(coins)))
        .collect();
    assert_eq!(
        told,
        [
            (bybit, Never::NoCore, "BTC".into()),
            (binance, Never::Nothing, "LITUSDT".into()),
            (htx, Never::NoRoute, "ACE-USDT".into()),
            (gate, Never::TooOld(34), "ACE_USDT".to_string()),
        ]
    );
}

/// Where the look-back of a tape that begins at `from` does.
fn looked_from(from: i64) -> i64 {
    from.div_euclid(BAR_MS) * BAR_MS - LOOK_BACK_MS
}

/// A coin looks new when candles run from some moment on to the tape and its exchange has answered
/// that it has none for the rest of the look-back. Then the days before are asked for, once for all of
/// its tapes, and it is told as a gap until they are answered with nothing.
///
/// Mutation: call the hole answered without asking for the days, or believe an unknown market's
/// answer, and a halted coin's or a delisted one's is never told apart from a new one's.
#[test]
fn a_listing_is_proven_by_the_days_before_it() {
    const FROM: i64 = 99 * DAY + 12 * HOUR + 61_000;
    let (binance, gate) = ("4:00000000", "9:00000000");
    let (began, listed) = (looked_from(FROM), 99 * DAY + 7 * HOUR);
    let start = |exchange: &str| -> Start { (exchange.into(), "IVVUSDT".into(), FROM) };
    let hole = move |of: FillWindow| (of.from_ms, of.to_ms) == (began, listed);
    let hours = move |_: &str, _: Venue, _: &str, of: FillWindow, _: u64| hole(of);
    let lead = found(vec![(began, listed)]);
    let (at, days) = listing_by(&start(binance), &lead, hours).expect("looks new");
    assert_eq!(at, listed);
    assert_eq!(
        (days.kind_min, days.from_ms, days.to_ms),
        (1_440, 9 * DAY, 99 * DAY)
    );
    let by = |exchange: &str, spans: Spans| listing_by(&start(exchange), &found(spans), hours);
    assert_eq!(by(gate, vec![(began, listed)]), None, "bounded depth");
    assert_eq!(by(binance, vec![(began + BAR_MS, listed)]), None);
    let two = vec![(began, listed), (listed + HOUR, listed + 2 * HOUR)];
    assert_eq!(by(binance, two), None);
    let whole = found(vec![(began, began + LOOK_BACK_MS)]);
    let any = |_: &str, _: Venue, _: &str, of: FillWindow, _: u64| of.from_ms > 0;
    assert_eq!(listing_by(&start(binance), &whole, any), None, "no candle");
    let nobody = |_: &str, _: Venue, _: &str, _: FillWindow, _: u64| false;
    assert_eq!(listing_by(&start(binance), &lead, nobody), None);
    let unknown = |_: &str, _: Venue, _: &str, _: FillWindow, _: u64| true;
    assert_eq!(listing_by(&start(binance), &lead, unknown), None);

    let mut fives = FivesState::default();
    fives.btc.insert(binance.into(), "BTCUSDT".into());
    let mut wanted: Vec<Wanted> = Vec::new();
    for later in [0, HOUR] {
        let from = FROM + later;
        let start: Start = (binance.into(), "IVVUSDT".into(), from);
        let lacks = Lacks {
            coin: Some(found(vec![(looked_from(from), listed)])),
            btc: Some(found(Vec::new())),
            changed: 0,
        };
        fives.lacks.insert(start.clone(), lacks);
        wanted.push((start, "IVV".into()));
    }
    let owed = fives.owed_of(&wanted, 100 * DAY, |_, _, _, of, _| {
        of.kind_min == KIND_MIN && of.from_ms > 0
    });
    let asked: Vec<_> = owed.asks.iter().map(|ask| ask.window).collect();
    assert_eq!((asked, owed.askable), (vec![days], 2));
    assert!(owed.never.is_empty());
    let owed = fives.owed_of(&wanted, 100 * DAY, |_, _, _, of, _| of.from_ms > 0);
    assert!(owed.asks.is_empty());
    let told: Vec<_> = owed.never.values().map(names).collect();
    assert_eq!(told, ["IVV"], "answered, and a bar was there");
}

/// A new coin's tape lacks nothing: it is not asked for, not counted and not told of as a gap, in
/// this run of the terminal or, by the layout, in the next. With BTC's candles missing it is a gap,
/// and BTC's alone are asked for; another hole in the coin's is one too.
///
/// Mutation: take the listing for the answer whatever the tape lacks, and BTC is never offered.
#[test]
fn a_new_coin_lacks_nothing_but_btc() {
    let binance = "4:00000000";
    let (now, listed) = (100 * DAY, 99 * DAY);
    let from = listed + 5 * HOUR;
    let lead = (looked_from(from), listed);
    let holes = [
        ("NEW", vec![lead], Spans::new()),
        ("NOBTC", vec![lead], vec![lead]),
        (
            "GAP",
            vec![lead, (listed + HOUR, listed + 2 * HOUR)],
            vec![],
        ),
    ];
    let mut state = page();
    state.fives.btc.insert(binance.into(), "BTCUSDT".into());
    let mut wanted = Vec::new();
    let mut seen = Seen::default();
    for (market, coin, btc) in holes {
        let start: Start = (binance.into(), market.into(), from);
        seen.lacks.push((start.clone(), false, found(coin)));
        seen.lacks.push((start.clone(), true, found(btc)));
        seen.listings.push((coin_of_start(&start), listed));
        wanted.push((start, Arc::from(market)));
    }
    let lacks = |seen: &Seen| Seen {
        lacks: seen.lacks.clone(),
        ..Seen::default()
    };
    let again = lacks(&seen);
    assert!(state.take_lacks(seen, &HashSet::new()));
    let check = |state: &TapesState| {
        let owed = state.fives.owed_of(&wanted, now, |_, _, _, _, _| false);
        let asked: Vec<_> = owed.asks.iter().map(|ask| &*ask.market).collect();
        assert_eq!(asked[0], "BTCUSDT");
        assert!(!asked.contains(&"NEW") && !asked.contains(&"NOBTC"));
        assert!(asked.contains(&"GAP"));
        assert_eq!((owed.lacking, owed.askable, owed.of), (2, 2, 3));
        assert_eq!(names(&owed.fresh), "NEW");
        let since: Vec<_> = (wanted.iter())
            .map(|(start, _)| state.fives.new_since(start))
            .collect();
        assert_eq!(since, [Some(listed), None, None]);
    };
    check(&state);
    let mut next = page();
    next.fives.btc = state.fives.btc.clone();
    next.restore_listings(&state.saved_listings());
    assert!(!next.take_lacks(again, &HashSet::new()), "nothing new");
    check(&next);
}

fn coin_of_start((exchange, market, _): &Start) -> CoinKey {
    (Arc::clone(exchange), Arc::clone(market))
}

/// A coin is told by its other tapes, and by the listing where it has none.
///
/// Mutation: count a new coin's tapes among those that lack candles, and it is amber at 0%.
#[test]
fn a_new_coins_tapes_are_not_in_its_share() {
    let mut state = page();
    // The coin is its exchange's own BTC, so its candles are all there are to look at.
    state.fives.btc.insert("a".into(), "ETHUSDT".into());
    let listed = -HOUR;
    let start: Start = ("a".into(), "ETHUSDT".into(), 100_000);
    let seen = Seen {
        lacks: vec![(
            start.clone(),
            false,
            found(vec![(looked_from(100_000), listed)]),
        )],
        listings: vec![(coin_of_start(&start), listed)],
        ..Seen::default()
    };
    state.take_lacks(seen, &HashSet::new());
    let shown = state.shown();
    let of = |coin: &str| {
        let ticker = shown.tickers.iter().find(|of| &*of.coin == coin).unwrap();
        (ticker.fives, ticker.fresh)
    };
    assert_eq!(of("ETH"), ((0, 0), Some((1, listed))));
    assert_eq!(of("BTC"), ((0, 0), None));
}

/// The candle still forming, or just closed, is not asked for: it would be taken for one the exchange
/// has not.
#[test]
fn the_candle_still_forming_is_not_asked_for() {
    let now = 100 * DAY + BAR_MS + 60_000;
    // One is forming, and one has closed a minute ago.
    let forming = vec![(100 * DAY, 100 * DAY + 2 * BAR_MS)];
    let hole = vec![(100 * DAY - HOUR, 100 * DAY + 2 * BAR_MS)];
    let (fives, wanted) = state_of(
        &[
            ("4:00000000", "ACEUSDT", forming, Vec::new()),
            ("4:00000000", "SOLUSDT", hole, Vec::new()),
        ],
        &["4:00000000"],
    );
    let owed = fives.owed_of(&wanted, now, |_, _, _, _, _| false);
    let asked: Vec<_> = owed.asks.iter().map(|ask| ask.window).collect();
    assert_eq!(asked, [window((100 * DAY - HOUR, 100 * DAY))]);
    assert!(owed.never.is_empty());
}

/// A service of the test's own: what it was given and what came of it.
#[derive(Default)]
struct Fake {
    out: RefCell<HashSet<Arc<str>>>,
    settled: RefCell<HashSet<Arc<str>>>,
    asked: Cell<usize>,
    closed: Cell<bool>,
}

impl Service for Fake {
    fn ask(&self, ask: &Ask) -> Spans {
        self.asked.set(self.asked.get() + 1);
        self.out.borrow_mut().insert(Arc::clone(&ask.market));
        vec![(ask.window.from_ms, ask.window.to_ms)]
    }
    fn is_out(&self, ask: &Ask) -> bool {
        self.out.borrow().contains(&ask.market)
    }
    fn is_settled(&self, ask: &Ask) -> bool {
        self.settled.borrow().contains(&ask.market)
    }
    fn is_closed(&self, _: Venue) -> bool {
        self.closed.get()
    }
    fn withdraw(&self, sent: &Sent) -> bool {
        // Somebody else waits for this market as well: it stays out.
        if &*sent.ask.market != "SHARED" {
            self.out.borrow_mut().remove(&sent.ask.market);
        }
        true
    }
}

impl Fake {
    /// A market's request ends: answered, or given up.
    fn end(&self, market: &str, settled: bool) {
        self.out.borrow_mut().remove(market);
        if settled {
            self.settled.borrow_mut().insert(market.into());
        }
    }
}

fn load(markets: &[&str]) -> Load {
    let asks = markets.iter().enumerate().map(|(at, market)| Ask {
        exchange: "4:00000000".into(),
        market: (*market).into(),
        coin: (*market).into(),
        venue: venue(4).unwrap(),
        window: window((at as i64 * DAY, at as i64 * DAY + HOUR)),
    });
    Load::new(asks.collect(), Vec::new())
}

/// A host is given a few requests at a time and one for a market; the rest follow as those end, and
/// a market is read again when its own has.
///
/// Mutation: hand everything over at once, and a stop has hundreds of requests to take back.
#[test]
fn requests_go_a_few_at_a_time() {
    let service = Fake::default();
    let mut load = load(&["A", "A", "B", "C", "D", "E", "F", "G", "H", "I"]);
    load.pulse(&service);
    assert_eq!((load.out.len(), load.queue.len()), (OUT, 2));
    assert_eq!((load.queue[0].key().1, load.done), ("A".into(), 0));
    service.end("A", true);
    load.pulse(&service);
    assert_eq!((load.done, load.out.len()), (1, OUT));
    assert_eq!(load.queue.len(), 1, "the other of A took its place");
    assert_eq!(
        load.landed,
        HashSet::from([("4:00000000".into(), "A".into())])
    );
    for market in ["B", "C", "D", "E", "F", "G", "H"] {
        service.end(market, market != "B");
    }
    load.pulse(&service);
    let silent: Vec<_> = load.silent.values().map(names).collect();
    assert_eq!((load.done, silent), (8, vec!["B".to_string()]));
    service.end("A", true);
    service.end("I", true);
    load.pulse(&service);
    assert!(load.is_over());
    assert_eq!((load.done, load.of), (10, 10));
}

/// A stop takes back what waits and lets what is on its way end; an exchange that is closed for
/// long is not waited for.
#[test]
fn a_stop_and_a_closed_exchange_end_a_download() {
    let service = Fake::default();
    let mut stopped = load(&["A", "B", "SHARED"]);
    stopped.pulse(&service);
    stopped.stop();
    stopped.pulse(&service);
    assert!(stopped.is_over() && stopped.silent.is_empty());
    assert_eq!(stopped.done, 0);

    let mut closed = load(&["A", "B", "C", "D", "E", "F", "G", "H", "I"]);
    closed.pulse(&service);
    service.closed.set(true);
    let asked = service.asked.get();
    closed.pulse(&service);
    assert!(closed.is_over());
    assert_eq!((closed.done, service.asked.get()), (9, asked));
    let silent: Vec<_> = closed.silent.values().map(names).collect();
    assert_eq!(silent, ["A, B, C, D, E, F, G, H +1"]);
}

/// Candles that come to a tape make what was counted on it old, in its row and in the figures, and
/// owed again; those of a tape nobody had looked at are no change.
///
/// Mutation: leave the answers as they are, and the figures stay bright over other inputs.
#[test]
fn new_candles_make_the_figures_old() {
    let mut state = page();
    state.base = Some((Arc::clone(state.data().unwrap()), true));
    state.fives.btc.insert("a".into(), "BTCUSDT".into());
    let changes = Vec::new();
    answer(&mut state, 0, 0, &changes, made(1.0));
    answer(&mut state, 2, 0, &changes, made(1.0));
    assert_eq!(*state.lacking(&changes), [[0, 0]]);
    let seen = |spans: Spans| Seen {
        lacks: vec![(("a".into(), "ETHUSDT".into(), 100_000), false, found(spans))],
        ..Seen::default()
    };
    let (none, hole) = (Spans::new(), vec![(0, BAR_MS)]);
    assert!(state.changed(&seen(hole.clone())).is_empty());
    state.take_lacks(seen(hole.clone()), &HashSet::new());
    assert!(state.changed(&seen(hole)).is_empty());
    let changed = state.changed(&seen(none.clone()));
    assert_eq!(changed.len(), 1);
    state.take_lacks(seen(none), &changed);
    let sig = |state: &TapesState, at: usize| {
        let key = &state.data().unwrap().keys[at];
        state.pairs(key).unwrap()[0][0].as_ref().unwrap().sig
    };
    assert_eq!(sig(&state, 2), OUTDATED);
    assert_ne!(sig(&state, 0), OUTDATED);
    assert_eq!(*state.lacking(&changes), [[1, 0]]);
}

/// The end of a download blames the exchange only for a hole read after everything that came for the
/// market: a tape that left the list meanwhile keeps the hole it was known by, though its candles
/// are there.
///
/// Mutation: keep one count for the market, and the look at the tape that stayed speaks for both.
#[test]
fn a_tape_not_looked_at_again_is_not_told_to_have_no_candles() {
    let hole = vec![(99 * DAY, 99 * DAY + HOUR)];
    let of = |at: i64| -> Start { ("a".into(), "ETHUSDT".into(), at) };
    let look = |at: &[i64], after| Seen {
        lacks: (at.iter())
            .map(|&at| {
                (
                    of(at),
                    false,
                    Found {
                        spans: hole.clone(),
                        after,
                    },
                )
            })
            .collect(),
        ..Seen::default()
    };
    let mut state = page();
    state.take_lacks(look(&[1, 2], 0), &HashSet::new());
    // Bars came for the market once, and only the second tape was looked at since.
    state.take_lacks(look(&[2], 1), &HashSet::new());
    let after = |at: i64| state.fives.lacks[&of(at)].coin.as_ref().unwrap().after;
    assert_eq!((after(1), after(2)), (0, 1));

    let binance = "4:00000000";
    let (mut fives, wanted) = state_of(
        &[
            (binance, "ACEUSDT", hole.clone(), Vec::new()),
            (binance, "SOLUSDT", hole.clone(), Vec::new()),
        ],
        &[binance],
    );
    let sol = fives.lacks.get_mut(&start(binance, "SOLUSDT")).unwrap();
    sol.coin.as_mut().unwrap().after = 1;
    let landed_once = |_: &str, _: Venue, _: &str, _: FillWindow, after: u64| after == 1;
    let owed = fives.owed_of(&wanted, 100 * DAY, landed_once);
    let blamed: Vec<_> = owed.never.values().map(names).collect();
    assert_eq!(blamed, ["SOLUSDT"]);
}

impl Sample {
    /// One whose tape got other candles, for the tests of what is said of an answer over it.
    pub(in crate::analytics::tuner::ticks) fn outdated(state: &mut TapesState) -> Self {
        let lacks = state.fives.lacks.entry(start("a", "ACEUSDT")).or_default();
        lacks.changed = 1;
        state.fives.rev = 1;
        Self {
            tapes: HashSet::from([start("a", "ACEUSDT")]),
            rev: 0,
        }
    }
}

/// An answer found on other candles than its tapes have now is told so, and not advised; one whose
/// tapes got nothing stands, whatever came to the others.
///
/// Mutation: ask only whether anything changed at all, and a download for another set refuses it.
#[test]
fn a_search_is_of_the_candles_its_tapes_had() {
    let mut state = page();
    let look = |market: &str, from: i64, spans: Spans| Seen {
        lacks: vec![(("a".into(), market.into(), from), false, found(spans))],
        ..Seen::default()
    };
    let hole = vec![(0, BAR_MS)];
    for (market, from) in [("ETHUSDT", 100_000), ("BTCUSDT", 300_000)] {
        state.take_lacks(look(market, from, hole.clone()), &HashSet::new());
    }
    let key = state.data().unwrap().keys[0].clone();
    state.check([&key].into_iter(), false);
    let sample = state.sample();
    assert!(!state.is_outdated(&sample), "nothing came");
    let come = |state: &mut TapesState, market: &str, from| {
        let seen = look(market, from, Spans::new());
        let changed = state.changed(&seen);
        state.take_lacks(seen, &changed);
    };
    come(&mut state, "BTCUSDT", 300_000);
    assert!(!state.is_outdated(&sample), "a tape it was not over");
    come(&mut state, "ETHUSDT", 100_000);
    assert!(state.is_outdated(&sample));
    assert!(!state.is_outdated(&state.sample()), "a search begun now");
}

/// BTC is looked at for every tape of its exchange but its own, before the coins.
#[test]
fn btc_is_looked_at_once_for_an_exchange() {
    let mut state = page();
    let listed = Listed::new(TapeList::unmarked(vec![
        tape("a", "BTC", 300_000),
        tape("b", "ETH", 200_000),
        tape("a", "ETH", 100_000),
        tape("a", "ETH", 500_000),
    ]));
    state.base = Some((Arc::new(listed), true));
    state.fives.btc.insert("a".into(), "BTCUSDT".into());
    let looks: Vec<_> = (state.looks().iter())
        .map(|look| (look.of.1.to_string(), look.along, look.tapes.len()))
        .collect();
    let of = |market: &str, along, tapes| (market.to_string(), along, tapes);
    assert_eq!(
        looks,
        [
            of("BTCUSDT", true, 2),
            of("BTCUSDT", false, 1),
            of("ETHUSDT", false, 2),
            of("ETHUSDT", false, 1),
        ]
    );
}
