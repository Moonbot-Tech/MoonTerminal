use std::ops::ControlFlow;
use std::sync::Mutex;

use super::*;
use crate::fetch::bulk::tests::{Fake, Pages, line, tick, venue};
use crate::fetch::bulk::{Bulk, Event, Plan, Source};
use crate::fetch::paging::{FetchError, TradeCursor, TradePage};
use crate::venue::{Brand, MarketKind};

const ROUTE: TradeRoute = TradeRoute::BinanceSpotAggTrades;

/// Read a time of an exchange, and return the trades, the end of each part and the gaps.
fn read_all(to_ms: i64, pages: Box<Pages>) -> (Vec<i64>, Vec<i64>, Vec<Gap>) {
    let fake = Fake {
        pages: Some(pages),
        ..Fake::default()
    };
    let bulk = Bulk { line: line(fake).0 };
    let plan = Plan {
        venue: venue(Brand::Binance, MarketKind::Spot),
        market: "SYNUSDT".into(),
        pieces: vec![Piece {
            from_ms: 0,
            to_ms,
            source: Source::Pages(ROUTE),
        }],
    };
    let (mut times, mut ends, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
    let (stop, temp) = (AtomicBool::new(false), std::path::Path::new("unused"));
    bulk.read(&plan, temp, &Default::default(), &stop, &mut |event| {
        match event {
            Event::Prints { ticks, through_ms } => {
                times.extend(ticks.iter().map(|tick| tick.time_ms as i64));
                ends.push(through_ms);
            }
            Event::Gap(gap) => gaps.push(gap),
        }
        ControlFlow::Continue(())
    })
    .unwrap();
    (times, ends, gaps)
}

/// A quiet market is asked for longer and longer stretches, and a newest-first answer turned around.
#[test]
fn a_quiet_market_takes_few_requests() {
    let pages = |(from, to), _: Option<TradeCursor>| {
        Ok(TradePage {
            ticks: vec![tick(to), tick(from)],
            next: None,
        })
    };
    let (times, ends, gaps) = read_all(10 * LONGEST_MS, Box::new(pages));
    assert!(times.is_sorted() && gaps.is_empty());
    assert_eq!(ends[..3], [599_999, 1_799_999, 4_199_999]);
    assert_eq!(ends.last(), Some(&(10 * LONGEST_MS)));
    assert!(ends.len() < 20, "{}", ends.len());
}

/// A crowded stretch is asked for again in halves until it fits, and every trade comes once.
#[test]
fn a_crowded_market_is_asked_in_halves() {
    // One trade a page, a trade every second.
    let pages = |(from, to): (i64, i64), cursor: Option<TradeCursor>| {
        let at = match cursor {
            Some(TradeCursor::FromId(id)) => id as i64,
            _ => (from + 999) / 1_000,
        };
        let next = ((at + 1) * 1_000 <= to).then_some(TradeCursor::FromId(at as u64 + 1));
        Ok(TradePage {
            ticks: vec![tick(at * 1_000)],
            next,
        })
    };
    let (times, _, gaps) = read_all(12_000, Box::new(pages));
    assert!(gaps.is_empty());
    assert_eq!(times, (0..=12).map(|n| n * 1_000).collect::<Vec<_>>());
}

/// What the exchange says it no longer has is a gap of that stretch; a market it does not know is
/// not asked about again.
#[test]
fn an_exchange_that_refuses_leaves_a_named_gap() {
    let pages = |(from, _): (i64, i64), _: Option<TradeCursor>| match from {
        0 => Err(FetchError::OutOfRetention),
        _ => Ok(TradePage {
            ticks: vec![tick(from)],
            next: None,
        }),
    };
    let (times, _, gaps) = read_all(700_000, Box::new(pages));
    assert_eq!(times, [600_000]);
    let gone = Gap {
        from_ms: 0,
        to_ms: 599_999,
        cause: Cause::OutOfRetention,
    };
    assert_eq!(gaps, [gone]);
    let asked = std::sync::Arc::new(Mutex::new(0));
    let count = asked.clone();
    let pages = move |_: (i64, i64), _: Option<TradeCursor>| {
        *count.lock().unwrap() += 1;
        Err(FetchError::UnknownSymbol)
    };
    let (_, _, gaps) = read_all(700_000, Box::new(pages));
    let unknown = Gap {
        from_ms: 0,
        to_ms: 700_000,
        cause: Cause::Refused("unknown symbol".into()),
    };
    assert_eq!((gaps, *asked.lock().unwrap()), (vec![unknown], 1));
}
