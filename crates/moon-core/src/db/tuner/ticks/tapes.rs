//! The tapes a backtest is run over: every unbroken stretch of stored prints, and the trades of the
//! report that lie on it.
//!
//! A tape is one market of one exchange from one moment to another. It is listed once, however many
//! cores and strategies traded on it; its trades are marks on it and decide nothing — a stretch
//! nobody traded on is a tape like any other.
//!
//! What parts two tapes is ground the store does not hold: spans that touch or overlap are one
//! ([`TradeCache::coverage`]), and a hole of a millisecond is a hole, since nobody can say that
//! nothing traded in it. So a tape is held from end to end and its length is what is covered. A
//! stretch the store holds with no print in it — a quiet market — is held ground.
//!
//! Listing them unpacks no print: the stretches come off the store's indexes, the marks off the
//! report. What a run of one tape needs beside them is read when it is run ([`TapeFacts`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::Deal;
use super::calibrate;
use super::deals::{DealsRead, read_traded, zone_minutes_at};
use super::entry::KIND_MOONSHOT;
use super::quotes::{self, QuoteTrack};
use crate::db::ReadResult;
use crate::db::analytics::Query;
use crate::db::order_traces::{TraceEntry, read_many};
use crate::feed::report_traces::ArchivedLineKind;
use crate::feed::types::Tick;
use crate::market::trade_replay::trade_cache::{self, KeepMap};
use crate::market::trade_replay::venue_caps::TickValue;
use crate::market::trade_replay::{Coverage, TickAnswer, held_waiting, units};
use crate::strat_db::stats::{HeadRow, deleted_heads, live_heads};
use crate::symbol::{coin_match_key, strip_contract_suffix};

/// How long after the last tape a trade that entered on it may close and still be read: a day, past
/// which a position is no trade of a tape of minutes.
const HELD_PAST_MS: i64 = 86_400_000;

/// One unbroken stretch of a market's prints.
#[derive(Clone, Debug, PartialEq)]
pub struct Tape {
    /// The exchange as the store spells it (`"{code}:{dex:08x}"`).
    pub exchange_key: Arc<str>,
    /// The market as the store spells it.
    pub market: Arc<str>,
    /// The market's coin, as strategies' lists and the library name it: the core's spelling
    /// (`1kXALPHA`), which the market's name (`1000XALPHAUSDT`) does not always tell.
    pub coin: Arc<str>,
    /// Its first millisecond.
    pub from_ms: i64,
    /// Its last one, held too.
    pub to_ms: i64,
    /// The trades on it: indexes into [`TapeList::deals`], in the order they closed.
    pub marks: Vec<usize>,
}

impl Tape {
    /// How long it is, milliseconds.
    pub fn len_ms(&self) -> i64 {
        self.to_ms - self.from_ms + 1
    }

    /// Whether a moment is on it.
    fn holds(&self, at_ms: i64) -> bool {
        (self.from_ms..=self.to_ms).contains(&at_ms)
    }
}

/// How many trades of one kind of strategy lie on a tape: one badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    /// The strategy kind's ordinal, by which `config::badges` names and colours it; zero, its
    /// "Unknown", for a strategy no longer on record.
    pub kind: u8,
    /// The side: a badge may be drawn apart for a short.
    pub is_short: bool,
    /// The trades.
    pub trades: usize,
}

/// The exchange-wide deltas a core read, as the report keeps them with a trade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarketDeltas {
    /// When: the entry the row was filed with.
    pub at_ms: i64,
    /// Over an hour, per cent.
    pub h1: f64,
    /// Over a day, per cent.
    pub h24: f64,
}

/// The tapes of a period with the trades on them.
#[derive(Clone, Debug, Default)]
pub struct TapeList {
    /// The tapes, latest first.
    pub tapes: Vec<Tape>,
    /// The report's trades around them, by their close. A trade on no tape of the list is here too.
    pub deals: DealsRead,
    /// The strategies of [`Self::deals`] still on record, by strategy and core: names and kinds.
    pub strategies: HashMap<(i64, u64), HeadRow>,
    /// What the cores of each exchange read of the exchange as a whole, ascending by time.
    market_deltas: HashMap<Arc<str>, Vec<MarketDeltas>>,
}

impl TapeList {
    /// The tapes with no trade on them: how a page shows them before the report is read.
    pub fn unmarked(tapes: Vec<Tape>) -> Self {
        Self {
            tapes,
            ..Self::default()
        }
    }

    /// The trades on a tape.
    pub fn deals_on<'a>(&'a self, tape: &'a Tape) -> impl Iterator<Item = &'a Deal> {
        tape.marks.iter().map(|&at| &self.deals.deals[at])
    }

    /// A tape's badges, the kind with most trades first.
    pub fn badges(&self, tape: &Tape) -> Vec<Badge> {
        self.badges_of(tape.marks.iter().copied())
    }

    /// The badges of trades by their places in [`Self::deals`], in the same order.
    pub fn badges_of(&self, marks: impl IntoIterator<Item = usize>) -> Vec<Badge> {
        let mut out: Vec<Badge> = Vec::new();
        for deal in marks.into_iter().map(|at| &self.deals.deals[at]) {
            let head = self.strategies.get(&(deal.strategy_id, deal.core_uid));
            let (kind, is_short) = (head.map_or(0, |head| head.kind_ordinal), deal.is_short);
            match (out.iter_mut()).find(|badge| (badge.kind, badge.is_short) == (kind, is_short)) {
                Some(badge) => badge.trades += 1,
                None => out.push(Badge {
                    kind,
                    is_short,
                    trades: 1,
                }),
            }
        }
        out.sort_by_key(|badge| (std::cmp::Reverse(badge.trades), badge.kind, badge.is_short));
        out
    }

    /// The exchange-wide deltas known along a tape: what the cores of its exchange read while it
    /// ran, whatever market they traded. Two cores of one exchange read the same within minutes of
    /// each other, so any of them speaks for all. Empty where none entered a trade in that time.
    pub fn market_deltas(&self, tape: &Tape) -> &[MarketDeltas] {
        let known = self.market_deltas.get(&tape.exchange_key);
        let known = known.map_or(&[][..], Vec::as_slice);
        let from = known.partition_point(|deltas| deltas.at_ms < tape.from_ms);
        let to = known.partition_point(|deltas| deltas.at_ms <= tape.to_ms);
        &known[from..to]
    }
}

/// What the terminal's stores hold of a tape beside its candles, as a run over it is told.
#[derive(Clone, Debug)]
pub struct TapeFacts {
    /// Its prints with their quantities, ascending, in coins.
    pub ticks: Vec<Tick>,
    /// The exchange-wide deltas known along it: Unix ms, over an hour, over a day.
    pub market_deltas: Vec<(i64, f64, f64)>,
    /// The recorded ticker, where it was asked for and there is one.
    pub quotes: Option<Arc<QuoteTrack>>,
    /// The zone of the strategy's core when the tape starts, minutes east of UTC.
    pub timezone_minutes: i32,
}

impl TapeFacts {
    /// Read them off the stores. Blocks: off the UI thread only.
    ///
    /// Args:
    ///     list: The list the tape is of.
    ///     tape: The tape.
    ///     core_uid: The core of the strategy that is run.
    ///     ticker: Whether the recorded ticker is wanted.
    ///     value: What a contract of its market is worth, for prints held in contracts.
    ///
    /// Returns:
    ///     Why the tape store did not give the prints, when it did not.
    pub fn read(
        list: &TapeList,
        tape: &Tape,
        core_uid: u64,
        ticker: bool,
        value: TickValue,
    ) -> Result<Self, Unheld> {
        let ticks = prints_of(tape, value)?;
        Ok(Self::beside(ticks, list, tape, core_uid, ticker))
    }

    /// The rest of the facts beside prints already read, off whichever file holds the tape. Blocks:
    /// off the UI thread only.
    pub fn beside(
        ticks: Vec<Tick>,
        list: &TapeList,
        tape: &Tape,
        core_uid: u64,
        ticker: bool,
    ) -> Self {
        let span = (tape.from_ms, tape.to_ms);
        let known = list.market_deltas(tape).iter();
        Self {
            ticks,
            market_deltas: known.map(|at| (at.at_ms, at.h1, at.h24)).collect(),
            quotes: ticker
                .then(|| quotes::read_over(&tape.exchange_key, &tape.market, span))
                .flatten(),
            timezone_minutes: zone_minutes_at(&list.deals.axis, core_uid, tape.from_ms),
        }
    }
}

/// Why the prints of a listed tape are not to be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unheld {
    /// The store cannot be read. One that is merely busy is waited for.
    Silent,
    /// The store no longer holds the tape from end to end: a cleaning went over it since the list
    /// was read.
    Gone,
    /// Some of them count contracts, or may, and it is not known what one is worth. No order can be
    /// filled by them.
    NoContractSize,
}

/// What a contract of a market is worth: what the core told, and where it told nothing what the
/// market's own tapes show ([`units::worth_by_tapes`]). Of a size the core told without its
/// quantity step the tapes tell the step alone. Reads every tape of the market in those cases, so
/// it is asked once per market. Blocks: off the UI thread only.
///
/// Returns:
///     [`Unheld::Silent`] when the tapes were needed and could not be read.
pub fn worth_of(exchange_key: &str, market: &str, told: TickValue) -> Result<TickValue, Unheld> {
    worth_among(exchange_key, told, || {
        trade_cache::handle()?.read_waiting(exchange_key, market, 0, i64::MAX)
    })
}

/// [`worth_of`] by the tapes `held` reads, every one of the market; `None` where it could not.
pub fn worth_among(
    exchange_key: &str,
    told: TickValue,
    held: impl FnOnce() -> Option<Vec<trade_cache::StoredSpan>>,
) -> Result<TickValue, Unheld> {
    let told = units::worth_on(exchange_key, told);
    if units::tells_all(told) || !units::tapes_tell(exchange_key) {
        return Ok(told);
    }
    let held = held().ok_or(Unheld::Silent)?;
    let spans = held.iter().map(|span| (span.source, &span.ticks[..]));
    Ok(match (told, units::worth_by_tapes(spans)) {
        (
            TickValue::LinearContracts {
                coins_per_contract, ..
            },
            TickValue::LinearContracts { step, .. },
        ) => TickValue::LinearContracts {
            coins_per_contract,
            step: step.min(coins_per_contract),
        },
        (TickValue::Unknown, shown) => shown,
        (told, _) => told,
    })
}

/// The prints of a tape, ascending, in coins. Waits for a store that is busy: off the UI thread
/// only.
pub fn prints_of(tape: &Tape, value: TickValue) -> Result<Vec<Tick>, Unheld> {
    let span = Coverage::one((tape.from_ms, tape.to_ms));
    let answer = prints_over(&tape.exchange_key, &tape.market, &span, value)?;
    match answer.sized {
        true => Ok(answer.ticks),
        false => Err(Unheld::NoContractSize),
    }
}

/// The prints of a market over several stretches the store holds, ascending. Waits for a store that
/// is busy: off the UI thread only. The answer says whether their quantities are in coins
/// ([`TickAnswer::sized`]).
pub fn prints_over(
    exchange_key: &str,
    market: &str,
    spans: &Coverage,
    value: TickValue,
) -> Result<TickAnswer, Unheld> {
    let answer = held_waiting(exchange_key, market, spans, value);
    if answer.covered.covers(spans) {
        Ok(answer)
    } else if answer.settled {
        Err(Unheld::Gone)
    } else {
        Err(Unheld::Silent)
    }
}

/// Which of the tapes prints went from after the store's count of goings stood at `since`
/// ([`trade_cache::cleanings`]), each by its place.
///
/// Returns:
///     `None` when it is not known row by row: only the store itself can tell ([`lost_since`]).
pub fn touched_since<'a>(tapes: impl Iterator<Item = &'a Tape>, since: u64) -> Option<Vec<usize>> {
    let gone = trade_cache::let_go_since(since).rows?;
    let mut by_market: HashMap<(&str, &str), Vec<(i64, i64)>> = HashMap::new();
    for gone in &gone {
        let of = by_market.entry((&gone.exchange, &gone.market)).or_default();
        of.push((gone.from_ms, gone.to_ms));
    }
    if by_market.is_empty() {
        return Some(Vec::new());
    }
    let touched = |tape: &Tape| {
        let of = by_market.get(&(&*tape.exchange_key, &*tape.market));
        of.is_some_and(|of| {
            of.iter()
                .any(|gone| gone.0 <= tape.to_ms && tape.from_ms <= gone.1)
        })
    };
    let at = tapes.enumerate().filter(|(_, tape)| touched(tape));
    Some(at.map(|(at, _)| at).collect())
}

/// How many of the tapes the store let go of, whole or in part, after its count of goings stood at
/// `since`. May ask the store and wait for it: off the UI thread only.
pub fn lost_since(tapes: &[&Tape], since: u64) -> usize {
    if let Some(touched) = touched_since(tapes.iter().copied(), since) {
        return touched.len();
    }
    let held = trade_cache::handle().and_then(|store| store.coverage());
    let Some(Ok(held)) = held else {
        // A store that cannot be read is told by a read of the tapes themselves.
        return 0;
    };
    not_in(&held, tapes)
}

/// How many of the tapes do not lie whole on what is held.
fn not_in(held: &KeepMap, tapes: &[&Tape]) -> usize {
    let is_held = |tape: &&&Tape| {
        let of = held.get(&(tape.exchange_key.to_string(), tape.market.to_string()));
        of.is_some_and(|of| of.contains((tape.from_ms, tape.to_ms)))
    };
    tapes.len() - tapes.iter().filter(is_held).count()
}

/// How long a core's orders take to the exchange and back, milliseconds: the middle time its
/// MoonShot orders took to move, by the archived lines of its trades. Blocks: off the UI thread
/// only.
///
/// Args:
///     core_uid: The core.
///     deals: The report's trades, any cores' among them.
///
/// Returns:
///     `None` where too few moves are archived to tell.
pub fn round_trip_ms(core_uid: u64, deals: &[Deal]) -> Option<f64> {
    let told = |deal: &&Deal| {
        deal.core_uid == core_uid && deal.kind == KIND_MOONSHOT && deal.report_uid != 0
    };
    let uids: Vec<i64> = (deals.iter().filter(told))
        .map(|deal| deal.report_uid)
        .collect();
    let mut samples: Vec<i64> = Vec::new();
    for entry in read_many(core_uid, &uids).ok()?.into_values() {
        let TraceEntry::Lines(lines) = entry else {
            continue;
        };
        let placed = (lines.iter()).find(|line| line.own && line.kind == ArchivedLineKind::Entry);
        if let Some(line) = placed {
            let points: Vec<(i64, f64)> = (line.points.iter())
                .map(|&(at, price)| (at as i64, price))
                .collect();
            samples.extend(calibrate::replace_round_trip_samples(&points));
        }
    }
    calibrate::median_step_lag(&mut samples)
}

/// Every field name the stored versions of these strategies hold, less the terminal's own marks.
///
/// The library runs a field it is not told of at its own default, and a stored version leaves out
/// what stood at the core's: so the names come off the versions themselves, whatever schema is at
/// hand and whether or not a core is connected.
pub fn field_names(strategies: impl IntoIterator<Item = (i64, u64)>) -> HashSet<String> {
    let mut names = HashSet::new();
    let Some(conn) = crate::strat_db::open_reader() else {
        return names;
    };
    let Ok(mut names_of) = conn.prepare(
        "SELECT DISTINCT f.key FROM strategy_versions v, json_each(v.raw_json) f
         WHERE v.strategy_id = ?1 AND v.core_uid = ?2 AND substr(f.key, 1, 2) <> '__'",
    ) else {
        return names;
    };
    for (strategy, core) in strategies {
        let read = names_of.query_map([strategy, core as i64], |row| row.get::<_, String>(0));
        names.extend(read.into_iter().flatten().flatten());
    }
    names
}

/// Where a trade of the report was made, by the names of the tape store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The exchange of the trade's core.
    pub exchange_key: String,
    /// The market; `None` when the core is not at hand to resolve the coin, which then stands for
    /// every market of the exchange that trades it.
    pub market: Option<String>,
}

/// List the tapes of a period, with no trade on them yet. Reads the store's indexes alone, which
/// takes a fraction of the time the report does: a page can show its rows and mark them after.
/// Blocks: off the UI thread only.
///
/// Args:
///     period: Its first moment and the first one after it, Unix ms. A tape that reaches into it is
///         listed whole.
///     coin_of: The coin of a market, by exchange key and market: what the core's catalog calls it
///         (`market_currency`), or [`crate::symbol::coin_of_market`] where no catalog is at hand,
///         until a trade marked on the market tells it. `None` leaves the market out of the list.
///
/// Returns:
///     The tapes, latest first; `None` when the store did not answer.
pub fn read_tapes(
    period: (i64, i64),
    coin_of: impl Fn(&str, &str) -> Option<String>,
) -> Option<Vec<Tape>> {
    match trade_cache::handle()?.coverage()? {
        Ok(held) => Some(tapes_of(&held, period, coin_of)),
        Err(error) => {
            log::warn!("[x] tapes: the tape store cannot be read: {error}");
            None
        }
    }
}

/// Read the report's trades over the tapes and lay them on. Blocks: off the UI thread only.
///
/// Args:
///     tapes: What [`read_tapes`] listed.
///     q: The report scope the trades are read under: metric, money, emulator. Its period is not
///         read: the trades are those of the tapes.
///     place: Where a trade was made; `None` leaves it on no tape. Asked once per core and coin.
///
/// Returns:
///     The tapes with their trades, or why the report could not be read.
pub fn mark_tapes(
    tapes: Vec<Tape>,
    q: &Query,
    place: impl FnMut(&Deal) -> Option<Place>,
) -> ReadResult<TapeList> {
    // Every trade that closed while some tape ran: one closed after the last of them lies on none
    // by its exit, and by its entry only if it was held past the tape.
    let from = tapes.iter().map(|tape| tape.from_ms).min();
    let to = tapes.iter().map(|tape| tape.to_ms).max();
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(TapeList::default());
    };
    let deals = read_traded(&Query {
        from: from.div_euclid(1000),
        to: to.saturating_add(HELD_PAST_MS).div_euclid(1000) + 1,
        ..q.clone()
    })?;
    let mut list = marked(tapes, deals, place);
    let cores: HashSet<u64> = list.deals.deals.iter().map(|deal| deal.core_uid).collect();
    let live = cores.into_iter().flat_map(live_heads).map(|(head, _)| head);
    list.strategies = (deleted_heads().into_iter().chain(live))
        .map(|head| ((head.strategy_id, head.core_uid), head))
        .collect();
    Ok(list)
}

/// The stretches of `held` that reach into a period, latest first, with no trade on them yet:
/// [`read_tapes`] of a coverage already read.
pub fn tapes_of(
    held: &KeepMap,
    (from_ms, to_ms): (i64, i64),
    coin_of: impl Fn(&str, &str) -> Option<String>,
) -> Vec<Tape> {
    let mut exchanges: HashSet<Arc<str>> = HashSet::new();
    let mut tapes = Vec::new();
    for ((exchange, market), stretches) in held {
        let Some(coin) = coin_of(exchange, market) else {
            continue;
        };
        let exchange_key = match exchanges.get(exchange.as_str()) {
            Some(known) => Arc::clone(known),
            None => {
                let new: Arc<str> = exchange.as_str().into();
                exchanges.insert(Arc::clone(&new));
                new
            }
        };
        let (market, coin): (Arc<str>, Arc<str>) = (market.as_str().into(), coin.into());
        let inside = |&&(from, to): &&(i64, i64)| to >= from_ms && from < to_ms;
        tapes.extend(
            stretches
                .spans()
                .iter()
                .filter(inside)
                .map(|&(from, to)| Tape {
                    exchange_key: Arc::clone(&exchange_key),
                    market: Arc::clone(&market),
                    coin: Arc::clone(&coin),
                    from_ms: from,
                    to_ms: to,
                    marks: Vec::new(),
                }),
        );
    }
    tapes.sort_by(|a, b| {
        let place = |tape: &Tape| (Arc::clone(&tape.exchange_key), Arc::clone(&tape.market));
        (b.from_ms.cmp(&a.from_ms)).then_with(|| place(a).cmp(&place(b)))
    });
    tapes
}

/// Lay the trades on the tapes. A trade lies on the tape its entry or its exit is on: a long
/// position is kept by its two ends, and what is between them is no tape of it.
fn marked(
    mut tapes: Vec<Tape>,
    deals: DealsRead,
    mut place: impl FnMut(&Deal) -> Option<Place>,
) -> TapeList {
    // The tapes of each market and of each coin of an exchange, by their start.
    let mut by_market: HashMap<(Arc<str>, Arc<str>), Vec<usize>> = HashMap::new();
    let mut by_coin: HashMap<(Arc<str>, String), Vec<usize>> = HashMap::new();
    for (at, tape) in tapes.iter().enumerate().rev() {
        let exchange = &tape.exchange_key;
        let market = (Arc::clone(exchange), Arc::clone(&tape.market));
        by_market.entry(market).or_default().push(at);
        let coin = (Arc::clone(exchange), coin_match_key(&tape.coin));
        by_coin.entry(coin).or_default().push(at);
    }
    let mut places: HashMap<(u64, &str), Option<Place>> = HashMap::new();
    let mut market_deltas: HashMap<Arc<str>, Vec<MarketDeltas>> = HashMap::new();
    for (mark, deal) in deals.deals.iter().enumerate() {
        let place = (places.entry((deal.core_uid, &deal.coin))).or_insert_with(|| place(deal));
        let Some(place) = place else { continue };
        let exchange: Arc<str> = place.exchange_key.as_str().into();
        if deal.deltas.market1h != 0.0 || deal.deltas.market24h != 0.0 {
            let known = market_deltas.entry(Arc::clone(&exchange)).or_default();
            known.push(MarketDeltas {
                at_ms: deal.buy_ms,
                h1: deal.deltas.market1h,
                h24: deal.deltas.market24h,
            });
        }
        let coin = coin_match_key(&deal.coin);
        let there = match place.market.as_deref() {
            Some(market) => by_market.get(&(exchange, market.into())),
            None => by_coin.get(&(exchange, coin.clone())),
        };
        let Some(there) = there else { continue };
        // The market is the trade's, so its coin is what the core filed the trade under.
        if coin_match_key(&tapes[there[0]].coin) != coin {
            let coin: Arc<str> = strip_contract_suffix(&deal.coin).into();
            for &at in there {
                tapes[at].coin = Arc::clone(&coin);
            }
        }
        let until = there.partition_point(|&at| tapes[at].from_ms <= deal.close_ms);
        for &at in &there[..until] {
            let tape = &mut tapes[at];
            if tape.holds(deal.buy_ms) || tape.holds(deal.close_ms) {
                tape.marks.push(mark);
            }
        }
    }
    for known in market_deltas.values_mut() {
        known.sort_by_key(|deltas| deltas.at_ms);
    }
    TapeList {
        tapes,
        deals,
        strategies: HashMap::new(),
        market_deltas,
    }
}

#[cfg(test)]
mod tests;
