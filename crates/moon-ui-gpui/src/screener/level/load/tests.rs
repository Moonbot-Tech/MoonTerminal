//! In which order, and how fast, the coins the grid chooses from get the history they lack.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use moon_core::market::kline_fill::FillWindow;

use super::{ATTEMPT_MS, Lack, MAX_OUT, PoolTopUp, Service};

/// The charts' service, as a test answers for it.
#[derive(Default)]
struct Fake {
    asked: RefCell<Vec<String>>,
    /// Queued and not settled.
    out: RefCell<HashSet<String>>,
    landed: RefCell<HashMap<String, u64>>,
    /// The service has done all it will for these.
    answered: RefCell<HashSet<String>>,
    /// The queue is full of what the charts asked for.
    full: Cell<bool>,
}

impl Fake {
    /// The request for `market` ends, with bars or without, answered or given up.
    fn settle(&self, market: &str, bars: bool, answered: bool) {
        assert!(self.out.borrow_mut().remove(market), "{market} was out");
        if bars {
            *self.landed.borrow_mut().entry(market.into()).or_default() += 1;
        }
        if answered {
            self.answered.borrow_mut().insert(market.into());
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }
}

impl Service for Fake {
    fn in_flight(&self, lack: &Lack) -> bool {
        self.out.borrow().contains(&lack.market)
    }

    fn answered(&self, lack: &Lack) -> bool {
        self.answered.borrow().contains(&lack.market)
    }

    fn landed(&self, lack: &Lack) -> u64 {
        let landed = self.landed.borrow();
        landed.get(&lack.market).copied().unwrap_or(0)
    }

    fn ask(&self, lack: &Lack) -> bool {
        let taken = !self.answered(lack) && !self.full.get();
        if taken {
            self.asked.borrow_mut().push(lack.market.clone());
            self.out.borrow_mut().insert(lack.market.clone());
        }
        taken
    }
}

/// A thousand 5-minute bars of each of `markets` on Bybit, which counts requests: 0.2 s of pause.
fn lacks(markets: &[&str]) -> Vec<Lack> {
    markets
        .iter()
        .map(|market| Lack {
            exchange: "2:00000000".into(),
            market: market.to_string(),
            window: FillWindow {
                kind_min: 5,
                from_ms: 0,
                to_ms: 1_000 * 300_000,
                min_ms: 300_000,
            },
        })
        .collect()
}

/// One request at a time, in the order given: a chart opened meanwhile waits behind one of them and
/// not behind the list. What a full queue turned away, or was answered already, holds up nobody.
///
/// Breakage: the whole list handed to the service at once — its 64 places are then taken, and the
/// charts and the cells are turned away for minutes.
#[test]
fn one_request_is_out_at_a_time() {
    let service = Fake::default();
    let mut pool = PoolTopUp::default();
    pool.want(lacks(&["A", "B", "C"]));
    for second in 0..5 {
        pool.pulse(&service, second * 1_000);
    }
    assert_eq!(service.asked(), ["A"]);
    assert!(!pool.take_landed());
    service.settle("A", true, true);
    service.answered.borrow_mut().insert("B".into());
    pool.pulse(&service, 5_000);
    assert_eq!(service.asked(), ["A", "C"]);
    assert!(pool.take_landed() && !pool.take_landed());
    // An answer without bars changes no ranking, and is the last one for that market: with nothing
    // known of it the next ranking lacks everything up to now again.
    service.settle("C", false, true);
    pool.pulse(&service, 6_000);
    assert!(!pool.take_landed());
    service.answered.borrow_mut().clear();
    pool.want(lacks(&["C"]));
    pool.pulse(&service, 7_000);
    assert_eq!(service.asked(), ["A", "C"]);
}

/// A full queue is the charts' own work: the list waits for a place and loses nobody.
///
/// Breakage: every coin turned away dropped in one pulse, and nothing asked for until the next ranking.
#[test]
fn a_full_queue_drops_nothing() {
    let service = Fake::default();
    let mut pool = PoolTopUp::default();
    pool.want(lacks(&["A", "B"]));
    service.full.set(true);
    for second in 0..2 {
        pool.pulse(&service, second * 1_000);
    }
    assert!(service.asked().is_empty());
    service.full.set(false);
    pool.pulse(&service, 2_000);
    service.settle("A", true, true);
    pool.pulse(&service, 3_000);
    assert_eq!(service.asked(), ["A", "B"]);
}

/// The next request waits until its host has had the pause the last one costs it.
#[test]
fn a_host_gets_its_pause() {
    let service = Fake::default();
    let mut pool = PoolTopUp::default();
    let mut lacks = lacks(&["A", "B"]);
    // Three pages, 0.2 s each.
    lacks[0].window.to_ms *= 3;
    pool.want(lacks);
    pool.pulse(&service, 0);
    service.settle("A", true, true);
    pool.pulse(&service, 599);
    assert_eq!(service.asked(), ["A"]);
    pool.pulse(&service, 600);
    assert_eq!(service.asked(), ["A", "B"]);
}

/// A host that does not answer costs one request a minute until four of them wait for another
/// attempt, and none after. A market the service gave up on is not asked for again, however many
/// rankings still find it short of history.
///
/// Breakage: the list started over with every ranking — a hundred failing markets asked for
/// again and again for as long as the tab is open; or the first failure ending it for all.
#[test]
fn a_failing_market_is_not_asked_for_again() {
    let service = Fake::default();
    let mut pool = PoolTopUp::default();
    let markets = ["A", "B", "C", "D", "E", "F"];
    for minute in 0..10 {
        pool.want(lacks(&markets));
        pool.pulse(&service, minute * ATTEMPT_MS);
    }
    assert_eq!(service.asked(), ["A", "B", "C", "D"]);
    assert_eq!(service.asked().len(), MAX_OUT);
    service.settle("A", false, false);
    for minute in 10..13 {
        pool.want(lacks(&markets));
        pool.pulse(&service, minute * ATTEMPT_MS);
    }
    assert_eq!(service.asked()[4..], ["E"]);
}

#[test]
fn a_full_host_does_not_hold_up_another_and_dexes_share_one_host() {
    let service = Fake::default();
    let mut pool = PoolTopUp::default();
    pool.want(lacks(&["A", "B", "C", "D"]));
    for minute in 0..4 {
        pool.pulse(&service, minute * ATTEMPT_MS);
    }
    let mut wanted = lacks(&["E", "DEX1", "DEX2"]);
    wanted[1].exchange = "13:00000001".into();
    wanted[2].exchange = "13:00000002".into();
    pool.want(wanted);
    pool.pulse(&service, 5 * ATTEMPT_MS);
    assert_eq!(service.asked(), ["A", "B", "C", "D", "DEX1"]);

    service.settle("A", true, true);
    service.settle("DEX1", true, true);
    pool.want(Vec::new());
    pool.pulse(&service, 6 * ATTEMPT_MS);
    assert!(pool.take_landed() && !pool.take_landed());
    assert_eq!(service.asked().len(), 5);
}
