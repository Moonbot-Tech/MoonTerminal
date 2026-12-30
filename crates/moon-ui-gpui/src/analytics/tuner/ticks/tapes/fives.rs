//! The five-minute candles a run looks back on: which tapes lack some of them, and "Download 5m",
//! which brings what an exchange still has.
//!
//! Everything goes through the charts' own top-up ([`kline_fill`]): its queues, its share of each
//! exchange's limit, its memory of what was asked. This side decides only what to ask for
//! ([`windows`]), hands it over a few requests at a time, so that a stop has little to take back
//! ([`Load`]), and reads the shares again as candles land.
//!
//! A coin that came to its exchange less than 25 hours before a tape has no more candles than it has.
//! Such a tape lacks nothing, and the moment of the listing is kept in the page's layout
//! ([`listing_by`]): the top-up's memory ends with the process.

use crate::problem_report::covers;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div,
};
use moon_backtest::tuner::history::lacking_candles;
use moon_core::automation::candles::venue_of_key;
use moon_core::config::Listings;
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::kline_fill::{self, FillWindow, Priority, RETRY_AFTER, clamp_to_depth};
use moon_core::market::mini_bars::pause_after;
use moon_core::market::trade_replay::venue_caps::{KlineRoute, kline_route};
use moon_core::util::now_unix_ms_i64;
use moon_core::venue::Venue;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::super::estimate::duration_text;
use super::card::exchange_label;
use super::load::interrupted;
use super::state::{TapesState, key_of};
use super::tree::{CoinKey, LookBack, Start, coin_of, start_of};
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;
use crate::chartdx::auto_figures_sync::daily::{DAY_KIND_MIN, archive_reaches_listing};
use crate::design::{self, moon};

/// The bars asked for, minutes and milliseconds.
const KIND_MIN: u32 = 5;
const BAR_MS: i64 = KIND_MIN as i64 * 60_000;

/// How far before a tape its coin's candles are looked for ([`lacking_candles`]).
const LOOK_BACK_MS: i64 = 25 * 3_600_000;

const DAY_MS: i64 = 86_400_000;

/// How many days before a coin's first candle the exchange is asked for, to tell a new coin from one
/// whose trading was halted: fewer than a hundred bars are the lightest request.
const DAYS_BEFORE: i64 = 90;

/// How often a download is looked at.
const TICK: Duration = Duration::from_millis(500);

/// How many requests to one exchange are out at once: more than a host answers in a [`TICK`] at the
/// shortest distance the gate keeps, a tenth of a second, with both its workers.
const OUT: usize = 8;

/// How often the shares are read again while candles land: only of the markets they landed for.
const REREAD: Duration = Duration::from_secs(3);

/// How many names a sentence gives before it says how many more there are.
const NAMES: usize = 8;

/// Stretches of time without a candle: half-open, Unix ms, ascending.
type Spans = Vec<(i64, i64)>;

/// What of a market's candles was found missing, and how many times bars had come for the market by
/// then ([`kline_fill::market_key`]): with more come since, it is not known what is.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    spans: Spans,
    after: u64,
}

/// What a run over a tape goes without; `None` is not read yet.
#[derive(Clone, Debug, Default, PartialEq)]
struct Lacks {
    coin: Option<Found>,
    btc: Option<Found>,
    /// The [`FivesState::rev`] at which it was last found to be other than it was.
    changed: u64,
}

/// What a search was over: whether its answer still stands is told by the candles of these tapes.
#[derive(Clone, Debug)]
pub(in crate::analytics::tuner::ticks) struct Sample {
    tapes: HashSet<Start>,
    /// The [`FivesState::rev`] it began at.
    rev: u64,
}

/// The candles' part of the page's state.
#[derive(Default)]
pub(in crate::analytics::tuner) struct FivesState {
    lacks: HashMap<Start, Lacks>,
    /// BTC's market on each exchange with a core that names it.
    btc: HashMap<Arc<str>, String>,
    /// When a coin came to its exchange, Unix ms, where that is proven.
    listings: HashMap<CoinKey, i64>,
    /// Moves with everything [`Owed`] depends on but the checked tapes.
    rev: u64,
    owed: RefCell<Option<((u64, u64), Arc<Owed>)>>,
    load: Option<Load>,
}

/// One request: a page of an exchange's bars at most.
#[derive(Clone, Debug, PartialEq)]
struct Ask {
    exchange: Arc<str>,
    market: Arc<str>,
    /// What the market is called on the page.
    coin: Arc<str>,
    venue: Venue,
    window: FillWindow,
}

impl Ask {
    fn key(&self) -> CoinKey {
        (Arc::clone(&self.exchange), Arc::clone(&self.market))
    }
}

/// Why candles a tape lacks cannot be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Never {
    /// The exchange was asked and has none, or not all of them.
    Nothing,
    /// It keeps so many days of them, and these are older.
    TooOld(i64),
    /// It serves no candles of the past.
    NoRoute,
    /// They are BTC's, and no core of the exchange is there to name its market.
    NoCore,
    /// It refuses, or does not answer, for now.
    Silent,
}

/// Coins by why their candles are not to be had, exchange by exchange.
type Reasons = BTreeMap<(Arc<str>, Never), BTreeSet<Arc<str>>>;

/// What the checked tapes lack.
#[derive(Debug, Default, PartialEq)]
struct Owed {
    /// What to ask for, BTC of each exchange first: every tape there waits for it.
    asks: Vec<Ask>,
    /// The tapes those are for.
    askable: usize,
    /// The tapes that lack anything, of how many.
    lacking: usize,
    of: usize,
    never: Reasons,
    /// The tapes that go without the candles from before the listing alone, and their coins.
    new: usize,
    fresh: BTreeSet<Arc<str>>,
}

/// A tape to be asked for, with its coin.
type Wanted = (Start, Arc<str>);

/// What a page of `rows` bars costs of the exchange's limit; a request, where it counts those.
fn cost_of(route: KlineRoute, rows: usize) -> u32 {
    route.weight_of(rows).max(1)
}

/// The page that brings the most bars for its cost: the largest an exchange serves, but on Binance
/// futures, where a request weighs by its limit, 499.
fn page_of(route: KlineRoute) -> i64 {
    let worth = |rows: &usize| *rows as f64 / f64::from(cost_of(route, *rows));
    let pages = 1..=route.page_bars(KIND_MIN);
    let best = pages.max_by(|a, b| worth(a).total_cmp(&worth(b)));
    best.unwrap_or(1) as i64
}

/// The requests that bring `holes` of one market for the least of the exchange's limit. Holes that
/// overlap are one; two with bars between them are, where that costs less, or as much in fewer
/// requests.
fn windows(route: KlineRoute, mut holes: Spans) -> Spans {
    let page = page_of(route);
    let cost = |(from, to): (i64, i64)| {
        let bars = (to - from) / BAR_MS;
        let rest = (bars % page) as usize;
        let last = if rest > 0 { cost_of(route, rest) } else { 0 };
        let full = (bars / page) as u32;
        let requests = full + u32::from(rest > 0);
        (full * cost_of(route, page as usize) + last, requests)
    };
    holes.sort_unstable();
    let mut joined = Spans::new();
    for hole in holes {
        if let Some(last) = joined.last_mut() {
            let both = (last.0, last.1.max(hole.1));
            let (one, other) = (cost(*last), cost(hole));
            if hole.0 <= last.1 || cost(both) < (one.0 + other.0, one.1 + other.1) {
                *last = both;
                continue;
            }
        }
        joined.push(hole);
    }
    let paged = |(from, to): (i64, i64)| {
        let starts = (from..to).step_by((page * BAR_MS) as usize);
        starts.map(move |from| (from, to.min(from + page * BAR_MS)))
    };
    joined.into_iter().flat_map(paged).collect()
}

fn window((from_ms, to_ms): (i64, i64)) -> FillWindow {
    FillWindow {
        kind_min: KIND_MIN,
        from_ms,
        to_ms,
        min_ms: BAR_MS,
    }
}

/// How long the requests take: an exchange with the others beside it, so as long as the longest,
/// from when one that refused may be asked again.
fn expected<'a>(asks: impl Iterator<Item = &'a Ask>) -> Duration {
    let mut by_host: HashMap<Option<&str>, i64> = HashMap::new();
    for ask in asks {
        let host = kline_route(ask.venue).map(KlineRoute::host);
        let closed = || {
            let closed = kline_fill::shared().closed_for(ask.venue);
            i64::from(closed.unwrap_or(0)) * 1000
        };
        *by_host.entry(host).or_insert_with(closed) += pause_after(&ask.exchange, ask.window);
    }
    let longest = by_host.into_values().max().unwrap_or(0);
    Duration::from_millis(longest.max(0) as u64)
}

/// Where a coin's candles begin when all it lacks is the beginning of its look-back.
fn first_candle(tape_from_ms: i64, spans: &Spans) -> Option<i64> {
    let boundary = tape_from_ms.div_euclid(BAR_MS) * BAR_MS;
    match spans[..] {
        [(from, to)] if from == boundary - LOOK_BACK_MS => Some(to),
        _ => None,
    }
}

/// The moment a coin looks to have come to its exchange, by one of its tapes: candles run from there
/// to the tape, and the exchange has none for the rest of the look-back. With it go the days before:
/// with a bar in one of them the coin is an old one whose trading was halted, and until the exchange
/// has answered for them too it is not known.
///
/// Args:
///     answered: As the `settled` of [`FivesState::owed_of`].
fn listing_by(
    (exchange, market, from_ms): &Start,
    Found { spans, after }: &Found,
    answered: impl Fn(&str, Venue, &str, FillWindow, u64) -> bool,
) -> Option<(i64, FillWindow)> {
    let listed = first_candle(*from_ms, spans).filter(|ms| ms + BAR_MS <= *from_ms)?;
    let venue = venue_of_key(exchange)?;
    if !kline_route(venue).is_some_and(archive_reaches_listing) {
        return None;
    }
    let answered = |of| answered(exchange, venue, market, of, *after);
    // Of a market the exchange does not know every window counts as answered, one that nobody has
    // asked for among them.
    if !answered(window(spans[0])) || answered(window((0, BAR_MS))) {
        return None;
    }
    let day = listed.div_euclid(DAY_MS) * DAY_MS;
    let days = FillWindow {
        kind_min: DAY_KIND_MIN,
        from_ms: day - DAYS_BEFORE * DAY_MS,
        to_ms: day,
        min_ms: DAY_MS,
    };
    Some((listed, days))
}

/// Whether the exchange has nothing more to say of a market's window found empty when bars had come
/// for the market so many times. With bars come since, what is lacking is not known: asked for, it is
/// read again.
fn answered(exchange: &str, venue: Venue, market: &str, of: FillWindow, after: u64) -> bool {
    let service = kline_fill::shared();
    service.landed(kline_fill::market_key(exchange, market)) == after
        && service.settled(exchange, venue, market, of)
}

/// Whether the cache holds a bar of a market in a window, or cannot tell.
fn holds_any(klines: &KlineCache, (exchange, market): &CoinKey, of: FillWindow) -> bool {
    let (from, to) = (of.from_ms, of.to_ms - 1);
    let rows = klines.read_range(exchange, market, of.kind_min, from, to);
    rows.is_none_or(|rows| !rows.is_empty())
}

impl FivesState {
    /// When a tape's coin came to its exchange, where that is all its candles lack.
    fn listing_of(&self, start: &Start) -> Option<i64> {
        let (exchange, market, from_ms) = start;
        let coin = (Arc::clone(exchange), Arc::clone(market));
        let listed = *self.listings.get(&coin)?;
        let spans = &self.lacks.get(start)?.coin.as_ref()?.spans;
        (first_candle(*from_ms, spans) == Some(listed)).then_some(listed)
    }

    /// The same where BTC's candles are whole too, and the run goes without nothing there is.
    pub(super) fn new_since(&self, start: &Start) -> Option<i64> {
        let listed = self.listing_of(start)?;
        self.look_back(start)?.btc.then_some(listed)
    }

    /// What is held of the candles a run over a tape looks back on; `None` while it is not known.
    fn look_back(&self, start: &Start) -> Option<LookBack> {
        let lacks = self.lacks.get(start)?;
        let btc = match self.btc.get(&start.0) {
            // An exchange nobody speaks for tells of none, and BTC is what it reads itself.
            None => false,
            Some(own) if **own == *start.1 => true,
            Some(_) => lacks.btc.as_ref()?.spans.is_empty(),
        };
        let coin = lacks.coin.as_ref()?.spans.is_empty();
        Some(LookBack { coin, btc })
    }

    /// What `wanted` lack, and what of it can be asked for.
    ///
    /// Args:
    ///     settled: Whether the exchange has nothing more to say of a market's window found empty
    ///         when bars had come for the market so many times.
    fn owed_of(
        &self,
        wanted: &[Wanted],
        now_ms: i64,
        settled: impl Fn(&str, Venue, &str, FillWindow, u64) -> bool,
    ) -> Owed {
        let mut owed = Owed {
            of: wanted.len(),
            ..Owed::default()
        };
        // Told apart so that BTC's come first.
        type Holes = BTreeMap<(Arc<str>, bool, Arc<str>), (Arc<str>, Venue, Spans)>;
        let mut holes: Holes = BTreeMap::new();
        let mut days: Vec<Ask> = Vec::new();
        // The candle just closed is left too: an exchange that has not got it ready would be taken
        // for one that has none.
        let closed = (now_ms - BAR_MS).div_euclid(BAR_MS) * BAR_MS;
        for (start, coin) in wanted {
            let (Some(held), Some(lacks)) = (self.look_back(start), self.lacks.get(start)) else {
                continue;
            };
            if held.is_whole() {
                continue;
            }
            if self.new_since(start).is_some() {
                owed.new += 1;
                owed.fresh.insert(Arc::clone(coin));
                continue;
            }
            owed.lacking += 1;
            let (exchange, market, _) = start;
            let mut never = |why: Never, coin: &Arc<str>| {
                let of = owed.never.entry((Arc::clone(exchange), why));
                of.or_default().insert(Arc::clone(coin));
            };
            let named = self.btc.get(exchange);
            if named.is_none() {
                never(Never::NoCore, &"BTC".into());
            }
            let of_btc = (named.filter(|own| ***own != **market))
                .map(|own| (Arc::from(own.as_str()), Arc::from("BTC"), &lacks.btc));
            let of_coin = (self.listing_of(start).is_none())
                .then(|| (Arc::clone(market), Arc::clone(coin), &lacks.coin));
            let venue = venue_of_key(exchange);
            let mut askable = false;
            for (market, coin, found) in of_coin.into_iter().chain(of_btc) {
                let Some(Found { spans, after }) = found else {
                    continue;
                };
                for &(from, to) in spans.iter().filter(|(from, _)| *from < closed) {
                    let Some((venue, route)) = venue.and_then(|of| Some((of, kline_route(of)?)))
                    else {
                        never(Never::NoRoute, &coin);
                        continue;
                    };
                    let whole = window((from, to.min(closed)));
                    let served = clamp_to_depth(route, whole, now_ms);
                    if served != Some(whole) {
                        let days = route.depth_bars().unwrap_or(0) * BAR_MS / 86_400_000;
                        never(Never::TooOld(days), &coin);
                    }
                    let Some(served) = served else { continue };
                    if settled(exchange, venue, &market, served, *after) {
                        let before = (lacks.coin.as_ref().filter(|_| market == start.1))
                            .and_then(|found| listing_by(start, found, &settled))
                            .map(|(_, before)| before)
                            .filter(|&of| !settled(exchange, venue, &market, of, *after));
                        let Some(window) = before else {
                            never(Never::Nothing, &coin);
                            continue;
                        };
                        askable = true;
                        let ask = Ask {
                            exchange: Arc::clone(exchange),
                            market: Arc::clone(&market),
                            coin: Arc::clone(&coin),
                            venue,
                            window,
                        };
                        if !days.contains(&ask) {
                            days.push(ask);
                        }
                        continue;
                    }
                    askable = true;
                    let is_btc = named.is_some_and(|own| **own == *market);
                    let key = (Arc::clone(exchange), !is_btc, Arc::clone(&market));
                    let of = (holes.entry(key))
                        .or_insert_with(|| (Arc::clone(&coin), venue, Spans::new()));
                    of.2.push((served.from_ms, served.to_ms));
                }
            }
            owed.askable += usize::from(askable);
        }
        for ((exchange, _, market), (coin, venue, spans)) in holes {
            let Some(route) = kline_route(venue) else {
                continue;
            };
            owed.asks
                .extend(windows(route, spans).into_iter().map(|span| Ask {
                    exchange: Arc::clone(&exchange),
                    market: Arc::clone(&market),
                    coin: Arc::clone(&coin),
                    venue,
                    window: window(span),
                }));
        }
        owed.asks.extend(days);
        owed
    }
}

/// What a download needs of the top-up service; the tests put one of their own in its place.
trait Service {
    /// Hand a request over: the stretches of it that were taken.
    fn ask(&self, ask: &Ask) -> Spans;
    /// Whether anything asked for the market waits or is on its way.
    fn is_out(&self, ask: &Ask) -> bool;
    /// Whether the exchange has nothing more to say of it.
    fn is_settled(&self, ask: &Ask) -> bool;
    /// Whether the exchange will not be asked for longer than it is worth waiting.
    fn is_closed(&self, venue: Venue) -> bool;
    /// Take back what is not sent yet; whether that is all of it.
    fn withdraw(&self, sent: &Sent) -> bool;
}

/// The charts' own service, storing into the terminal's cache.
impl Service for KlineCache {
    fn ask(&self, ask: &Ask) -> Spans {
        let of = (&*ask.exchange, ask.venue, &*ask.market);
        let background = Priority::Background;
        kline_fill::shared().request_pieces(self, of.0, of.1, of.2, ask.window, background)
    }

    fn is_out(&self, ask: &Ask) -> bool {
        kline_fill::shared().in_flight(&ask.exchange, &ask.market, ask.window.kind_min)
    }

    fn is_settled(&self, ask: &Ask) -> bool {
        kline_fill::shared().settled(&ask.exchange, ask.venue, &ask.market, ask.window)
    }

    fn is_closed(&self, venue: Venue) -> bool {
        let closed = kline_fill::shared().closed_for(venue);
        closed.is_some_and(|s| u64::from(s) >= RETRY_AFTER.as_secs())
    }

    fn withdraw(&self, Sent { ask, pieces }: &Sent) -> bool {
        let of = (&*ask.exchange, ask.venue, &*ask.market);
        kline_fill::shared().withdraw(of.0, of.1, of.2, ask.window.kind_min, pieces)
    }
}

/// A request handed over, and what the service took of it.
struct Sent {
    ask: Ask,
    pieces: Spans,
}

/// A download under way.
struct Load {
    /// The tapes it is for.
    wanted: Vec<Wanted>,
    /// What is still to be handed over, and what was; of a market one request at a time, so that
    /// the service's word on the market is of that request.
    queue: Vec<Ask>,
    out: Vec<Sent>,
    /// The requests answered or given up, of how many.
    done: usize,
    of: usize,
    /// The markets whose shares are to be read again, and when some last were.
    landed: HashSet<CoinKey>,
    read_at: Instant,
    /// Who was not answered.
    silent: Reasons,
    stopping: bool,
    /// Whether what its answers have led to was asked for as well.
    followed: bool,
}

impl Load {
    fn new(asks: Vec<Ask>, wanted: Vec<Wanted>) -> Self {
        Self {
            wanted,
            of: asks.len(),
            queue: asks,
            out: Vec::new(),
            done: 0,
            landed: HashSet::new(),
            read_at: Instant::now(),
            silent: Reasons::new(),
            stopping: false,
            followed: false,
        }
    }

    fn is_over(&self) -> bool {
        self.queue.is_empty() && self.out.is_empty()
    }

    /// Ask for nothing more. What is on its way ends by itself, and what waits is taken back by the
    /// next pulse.
    fn stop(&mut self) {
        self.stopping = true;
        self.queue.clear();
    }

    fn refused(&mut self, ask: &Ask) {
        let why = (Arc::clone(&ask.exchange), Never::Silent);
        (self.silent.entry(why).or_default()).insert(Arc::clone(&ask.coin));
        self.done += 1;
    }

    /// See what has come and hand over what there is room for.
    fn pulse(&mut self, service: &dyn Service) {
        for sent in std::mem::take(&mut self.out) {
            // One on its way that fails after a stop waits for another attempt, so every time. With
            // all of it back, what is still out of the market is somebody else's.
            let is_vain = self.stopping || service.is_closed(sent.ask.venue);
            if service.is_out(&sent.ask) && !(is_vain && service.withdraw(&sent)) {
                self.out.push(sent);
                continue;
            }
            let ask = sent.ask;
            // Some of it may be there even where the rest was refused.
            self.landed.insert(ask.key());
            if service.is_settled(&ask) {
                self.done += 1;
            } else if !self.stopping {
                self.refused(&ask);
            }
        }
        let mut asked: HashMap<&'static str, usize> = HashMap::new();
        for ask in std::mem::take(&mut self.queue) {
            let host = kline_route(ask.venue).map_or("", KlineRoute::host);
            if service.is_closed(ask.venue) {
                self.refused(&ask);
                continue;
            }
            let of_host =
                |of: &&Sent| kline_route(of.ask.venue).is_some_and(|route| route.host() == host);
            let asked = asked
                .entry(host)
                .or_insert_with(|| self.out.iter().filter(of_host).count());
            if *asked >= OUT || self.out.iter().any(|of| of.ask.key() == ask.key()) {
                self.queue.push(ask);
                continue;
            }
            let pieces = service.ask(&ask);
            if !pieces.is_empty() {
                *asked += 1;
                self.out.push(Sent { ask, pieces });
            } else if service.is_settled(&ask) {
                // Somebody else has asked for it meanwhile.
                self.landed.insert(ask.key());
                self.done += 1;
            } else {
                // No room there, or the wait after a refusal is not over: the next pulse tries it.
                self.queue.push(ask);
            }
        }
    }
}

/// One market to be looked at, with the tapes its candles are for.
struct Look {
    of: CoinKey,
    /// Whether it is as BTC, whose candles are read along the tape too.
    along: bool,
    tapes: Vec<(Start, (i64, i64))>,
}

/// What a look brought: each tape's lack, of BTC or of its own coin.
#[derive(Default)]
struct Seen {
    lacks: Vec<(Start, bool, Found)>,
    /// The coins proven to have come to their exchange then.
    listings: Vec<(CoinKey, i64)>,
    /// How many tapes' candles could not be read.
    unread: usize,
    cut: bool,
}

fn look_at(klines: &KlineCache, looks: &[Look]) -> Seen {
    let began = Instant::now();
    let (mut lacks, mut listings, mut unread) = (Vec::new(), Vec::new(), 0);
    for Look { of, along, tapes } in looks {
        if interrupted() {
            break;
        }
        let spans: Vec<(i64, i64)> = tapes.iter().map(|&(_, span)| span).collect();
        // Before the reading: what comes under it may not be in it.
        let after = kline_fill::shared().landed(kline_fill::market_key(&of.0, &of.1));
        let found = lacking_candles(klines, &of.0, &of.1, &spans, *along);
        for ((start, _), spans) in tapes.iter().zip(found) {
            let Some(spans) = spans else {
                unread += 1;
                continue;
            };
            let found = Found { spans, after };
            if !along {
                let is_first = |days| {
                    let venue = venue_of_key(&of.0);
                    venue.is_some_and(|venue| answered(&of.0, venue, &of.1, days, after))
                        && !holds_any(klines, of, days)
                };
                let listed = listing_by(start, &found, answered);
                let listed = listed.filter(|&(_, days)| is_first(days));
                listings.extend(listed.map(|(ms, _)| (of.clone(), ms)));
            }
            lacks.push((start.clone(), *along, found));
        }
    }
    let is_whole = |(.., found): &&(Start, bool, Found)| found.spans.is_empty();
    let whole = lacks.iter().filter(is_whole).count();
    log::info!(
        target: moon_core::diagnostics::TICKS_AXIS_TARGET,
        "[x] tapes: candles of {} market(s) before {} tape(s) in {} ms, {whole} whole",
        looks.len(),
        lacks.len(),
        began.elapsed().as_millis()
    );
    Seen {
        lacks,
        listings,
        unread,
        cut: interrupted(),
    }
}

impl TapesState {
    /// The markets whose candles the runs over the listed tapes read.
    fn looks(&self) -> Vec<Look> {
        let Some((base, _)) = &self.base else {
            return Vec::new();
        };
        // BTC's before the coins': every tape of the exchange is told by them.
        let mut looks: BTreeMap<(bool, CoinKey), Look> = BTreeMap::new();
        for tape in &base.list.tapes {
            let key = key_of(tape);
            let (start, of) = (start_of(&key), coin_of(&key));
            let btc = self.fives.btc.get(&of.0).filter(|own| ***own != *of.1);
            let btc = btc.map(|own| (true, (Arc::clone(&of.0), Arc::from(own.as_str()))));
            for (along, of) in btc.into_iter().chain([(false, of)]) {
                let look = looks.entry((!along, of.clone())).or_insert_with(|| Look {
                    of,
                    along,
                    tapes: Vec::new(),
                });
                look.tapes.push((start.clone(), (tape.from_ms, tape.to_ms)));
            }
        }
        looks.into_values().collect()
    }

    /// The tapes that lack other candles than they were known to.
    fn changed(&self, seen: &Seen) -> HashSet<Start> {
        let of = seen.lacks.iter().filter(|(start, along, found)| {
            let known = self.fives.lacks.get(start);
            let known = known.and_then(|of| if *along { &of.btc } else { &of.coin }.as_ref());
            known.is_some_and(|known| known.spans != found.spans)
        });
        of.map(|(start, ..)| start.clone()).collect()
    }

    /// Take what a look brought. What was made on the tapes in `changed` is of other candles.
    ///
    /// Returns:
    ///     Whether a coin's listing became known.
    fn take_lacks(&mut self, seen: Seen, changed: &HashSet<Start>) -> bool {
        self.fives.rev = self.fives.rev.wrapping_add(1);
        let mut is_learnt = false;
        for (coin, ms) in seen.listings {
            // It was there at the earlier of two.
            let known = self.fives.listings.entry(coin).or_insert(i64::MAX);
            is_learnt |= ms < *known;
            *known = ms.min(*known);
        }
        let mut starts = HashSet::new();
        for (start, along, found) in seen.lacks {
            let lacks = self.fives.lacks.entry(start.clone()).or_default();
            if changed.contains(&start) {
                lacks.changed = self.fives.rev;
            }
            *(if along {
                &mut lacks.btc
            } else {
                &mut lacks.coin
            }) = Some(found);
            starts.insert(start);
        }
        for start in starts {
            if let Some(held) = self.fives.look_back(&start) {
                self.tree.fives.insert(start, held);
            }
        }
        if !changed.is_empty() {
            let mut came: HashMap<CoinKey, Spans> = HashMap::new();
            let tapes = self.base.iter().flat_map(|(base, _)| &base.list.tapes);
            for key in tapes
                .map(key_of)
                .filter(|key| changed.contains(&start_of(key)))
            {
                (came.entry(coin_of(&key)).or_default()).push((key.from_ms, key.to_ms));
            }
            // A stretch of a collection is a part of its tape.
            self.outdate(|key| {
                let on = |span: &(i64, i64)| (span.0..=span.1).contains(&key.from_ms);
                came.get(&coin_of(key)).is_some_and(|of| of.iter().any(on))
            });
        }
        self.touch();
        is_learnt
    }

    /// The listings as the layout keeps them.
    pub(in crate::analytics::tuner::ticks) fn saved_listings(&self) -> Listings {
        let mut out = Listings::new();
        for ((exchange, market), &ms) in &self.fives.listings {
            let of = out.entry(exchange.to_string()).or_default();
            of.insert(market.to_string(), ms);
        }
        out
    }

    /// Take those the layout kept.
    pub(in crate::analytics::tuner::ticks) fn restore_listings(&mut self, saved: &Listings) {
        let of = |(exchange, coins): (&String, &BTreeMap<String, i64>)| {
            let exchange: Arc<str> = exchange.as_str().into();
            let coins = coins.iter();
            let keyed = |(market, &ms): (&String, &i64)| {
                ((Arc::clone(&exchange), Arc::from(market.as_str())), ms)
            };
            coins.map(keyed).collect::<Vec<_>>()
        };
        self.fives.listings = saved.iter().flat_map(of).collect();
        self.fives.rev = self.fives.rev.wrapping_add(1);
        self.touch();
    }

    /// The checked tapes, for a search over them that begins now.
    pub(in crate::analytics::tuner::ticks) fn sample(&self) -> Sample {
        Sample {
            tapes: (self.checked().into_iter())
                .map(|(start, _)| start)
                .collect(),
            rev: self.fives.rev,
        }
    }

    /// Whether other candles came to some of a sample's tapes since the search over it began.
    pub(in crate::analytics::tuner::ticks) fn is_outdated(&self, sample: &Sample) -> bool {
        let changed =
            |start| (self.fives.lacks.get(start)).is_some_and(|of| of.changed > sample.rev);
        self.fives.rev != sample.rev && sample.tapes.iter().any(changed)
    }

    /// Whether candles are being downloaded. A search does not begin then: its variants would be
    /// judged by different ones.
    pub(in crate::analytics::tuner::ticks) fn is_loading_fives(&self) -> bool {
        self.fives.load.is_some()
    }

    /// What the checked tapes lack.
    fn owed(&self) -> Arc<Owed> {
        let shown = self.shown();
        let key = (shown.sig, self.fives.rev);
        if let Some((known, owed)) = &*self.fives.owed.borrow()
            && *known == key
        {
            return Arc::clone(owed);
        }
        let owed = Arc::new(self.fives.owed_now(&self.checked()));
        *self.fives.owed.borrow_mut() = Some((key, Arc::clone(&owed)));
        owed
    }

    fn checked(&self) -> Vec<Wanted> {
        let Some(listed) = self.data() else {
            return Vec::new();
        };
        let tape = |&at: &usize| &listed.list.tapes[at];
        (self.shown().played.iter().map(tape))
            .map(|tape| (start_of(&key_of(tape)), Arc::clone(&tape.coin)))
            .collect()
    }
}

impl FivesState {
    /// Go on with the daily bars the download's answers have led to; whether there are any.
    fn follow_load(&mut self) -> bool {
        let Some(wanted) = self.load.as_ref().map(|load| load.wanted.clone()) else {
            return false;
        };
        let mut asks = self.owed_now(&wanted).asks;
        asks.retain(|ask| ask.window.kind_min == DAY_KIND_MIN);
        let Some(load) = self.load.as_mut().filter(|_| !asks.is_empty()) else {
            return false;
        };
        load.of += asks.len();
        load.queue = asks;
        true
    }

    fn owed_now(&self, wanted: &[Wanted]) -> Owed {
        self.owed_of(wanted, now_unix_ms_i64(), answered)
    }
}

/// Names as a sentence has them: not more than [`NAMES`].
fn names(of: &BTreeSet<Arc<str>>) -> String {
    let named: Vec<&str> = of.iter().take(NAMES).map(|name| &**name).collect();
    match of.len() - named.len() {
        0 => named.join(", "),
        more => format!("{} +{more}", named.join(", ")),
    }
}

/// The exchanges whose BTC nobody names, together.
fn unnamed(reasons: &Reasons) -> Option<String> {
    let of = |((exchange, why), _): (&(Arc<str>, Never), _)| {
        (*why == Never::NoCore).then(|| Arc::from(exchange_label(exchange)))
    };
    let exchanges: BTreeSet<Arc<str>> = reasons.iter().filter_map(of).collect();
    (!exchanges.is_empty()).then(|| names(&exchanges))
}

/// Why candles are not to be had, a sentence for each exchange and cause.
fn sentences(reasons: &Reasons) -> Vec<String> {
    let mut said: Vec<String> = Vec::new();
    for ((exchange, why), coins) in reasons {
        let (exchange, coins) = (exchange_label(exchange), names(coins));
        let text = match why {
            Never::Nothing => t!("backtest_fives.nothing", exchange = exchange, coins = coins),
            Never::TooOld(days) => t!(
                "backtest_fives.too_old",
                exchange = exchange,
                days = days,
                coins = coins
            ),
            Never::NoRoute => t!(
                "backtest_fives.no_route",
                exchange = exchange,
                coins = coins
            ),
            Never::NoCore => continue,
            Never::Silent => t!("backtest_fives.silent", exchange = exchange, coins = coins),
        };
        said.push(text.to_string());
    }
    let unnamed = unnamed(reasons);
    said.extend(unnamed.map(|exchange| t!("backtest_fives.no_core", exchange = exchange).into()));
    said
}

impl AnalyticsView {
    /// Ask which candles before the tapes of the period are held: each market's once, and BTC's of
    /// each exchange. Once per reading of the list, whole: a tape may have grown since, and a core
    /// come that names BTC's market. What was known stays on screen until the answer is there.
    pub(super) fn read_fives(&mut self, cx: &mut Context<Self>) {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let seq = tapes.list_seq;
        if tapes.fives_reading || tapes.base_behind || tapes.fives_of == Some(seq) {
            return;
        }
        self.ticks[TicksAxis::Backtest].tapes.fives.btc = (self.exchange_cores(cx).into_iter())
            .filter_map(|(exchange, at)| Some((exchange, at.btc?)))
            .collect();
        self.look_at_fives(None, cx);
    }

    /// Look at the candles of the listed tapes off the UI thread.
    ///
    /// Args:
    ///     landed: Only of the markets candles came for; `None` is every market.
    fn look_at_fives(&mut self, landed: Option<HashSet<CoinKey>>, cx: &mut Context<Self>) {
        let klines = self.backend.read(cx).session.market_source().kline_cache();
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let mut looks = tapes.looks();
        if let Some(landed) = &landed {
            looks.retain(|look| landed.contains(&look.of));
        }
        let Some(klines) = klines.filter(|_| !looks.is_empty()) else {
            return;
        };
        let seq = tapes.list_seq;
        tapes.fives_reading = true;
        self.spawn_latest_db(
            &[ReadLane::TapesFives],
            false,
            cx,
            move || look_at(&klines, &looks),
            move |this, seen, cx| {
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                tapes.fives_reading = false;
                let changed = tapes.changed(&seen);
                // A count under way reads the candles as it goes: which of its tapes were run with
                // the new ones nobody knows, so it ends first and is of before as a whole.
                let put_off = seen.cut || (tapes.is_counting() && !changed.is_empty());
                let partial = landed.is_some();
                match landed {
                    Some(landed) => {
                        if put_off && let Some(load) = &mut tapes.fives.load {
                            load.landed.extend(landed);
                        }
                    }
                    // What the cache could not read stays as it was, and the next reload asks again.
                    None => tapes.fives_of = (!put_off && seen.unread == 0).then_some(seq),
                }
                // What was cut, or is of the list before, is still owed; and a list that came while
                // some markets of the one before were looked at waits for its own look.
                let owed = seen.cut || tapes.list_seq != seq || partial;
                let mut is_learnt = false;
                if !put_off {
                    let state = &mut this.ticks[TicksAxis::Backtest];
                    let was_old = state.is_result_outdated();
                    is_learnt = state.tapes.take_lacks(seen, &changed);
                    if !was_old && state.is_result_outdated() {
                        // Asked while the answer was held for proven.
                        state.write_confirm = None;
                    }
                    if !changed.is_empty() {
                        // The chart shows no trade of other candles, as of other settings.
                        this.draw_tape_trades(cx);
                    }
                }
                if is_learnt {
                    this.persist_axis_settings(TicksAxis::Backtest, cx);
                }
                if owed && this.axis_on_screen(TicksAxis::Backtest) {
                    this.read_fives(cx);
                }
                this.start_owed_count(cx);
                this.count_sets(cx);
                cx.notify();
            },
        );
    }

    /// The button: ask the exchanges for what the checked tapes lack.
    fn load_fives(&mut self, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let (owed, wanted) = (tapes.owed(), tapes.checked());
        if tapes.is_loading_fives() || owed.asks.is_empty() {
            return;
        }
        self.hush_files();
        log::info!(
            target: moon_core::diagnostics::TICKS_AXIS_TARGET,
            "[x] tapes: {} request(s) for 5m candles of {} tape(s), {:?} expected",
            owed.asks.len(),
            owed.askable,
            expected(owed.asks.iter())
        );
        self.ticks[TicksAxis::Backtest].tapes.fives.load =
            Some(Load::new(owed.asks.clone(), wanted));
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            while cx
                .update(|cx| (this.update(cx, |this, cx| this.pulse_fives(cx))).unwrap_or(false))
            {
                executor.timer(TICK).await;
            }
        })
        .detach();
        cx.notify();
    }

    /// See to the download; whether it goes on.
    fn pulse_fives(&mut self, cx: &mut Context<Self>) -> bool {
        let klines = self.backend.read(cx).session.market_source().kline_cache();
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let busy = tapes.fives_reading || tapes.is_counting();
        let (Some(load), Some(klines)) = (tapes.fives.load.as_mut(), klines) else {
            return false;
        };
        let done = load.done;
        load.pulse(&klines);
        let moved = load.done != done;
        let due = load.is_over() || load.read_at.elapsed() >= REREAD;
        if !load.landed.is_empty() {
            if due && !busy {
                load.read_at = Instant::now();
                let landed = std::mem::take(&mut load.landed);
                self.look_at_fives(Some(landed), cx);
            }
        } else if load.is_over() && !busy {
            // A coin that has no candles before some moment is asked about once more
            // ([`listing_by`]).
            let follows = !load.stopping && !std::mem::replace(&mut load.followed, true);
            if !follows || !tapes.fives.follow_load() {
                self.end_fives(cx);
                return false;
            }
        }
        if moved && self.axis_on_screen(TicksAxis::Backtest) {
            cx.notify();
        }
        true
    }

    /// The download is over: what it could not bring is told in words.
    fn end_fives(&mut self, cx: &mut Context<Self>) {
        let fives = &mut self.ticks[TicksAxis::Backtest].tapes.fives;
        let Some(load) = fives.load.take() else {
            return;
        };
        // What was answered with nothing is not asked for again.
        fives.rev = fives.rev.wrapping_add(1);
        let Owed {
            mut never, fresh, ..
        } = fives.owed_now(&load.wanted);
        never.extend(load.silent.clone());
        log::info!(
            target: moon_core::diagnostics::TICKS_AXIS_TARGET,
            "[x] tapes: {} of {} request(s) for 5m candles done",
            load.done,
            load.of
        );
        if !load.stopping && never.is_empty() && !fresh.is_empty() {
            let text = t!("backtest_listed.only", coins = names(&fresh));
            self.note_files(text.to_string(), cx);
        } else if !load.stopping && !never.is_empty() {
            let mut said = vec![t!("backtest_fives.not_all").to_string()];
            said.extend(sentences(&never));
            self.tell_files(said.join(" "), cx);
        }
        cx.notify();
    }

    /// "Download 5m" while a checked tape lacks candles that can be had, how far a download is, or
    /// that what is lacking cannot be had.
    pub(super) fn fives_button(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let button = |id: &'static str, label: String| {
            MoonButton::new(id)
                .variant(MoonButtonVariant::Soft)
                .mono(false)
                .label(label)
        };
        let said = |text: String| {
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(text)
        };
        if let Some(load) = &tapes.fives.load {
            let percent = (load.done * 100).checked_div(load.of).unwrap_or(0);
            let out = load.out.iter().map(|sent| &sent.ask);
            let left = expected(load.queue.iter().chain(out));
            let text = if load.stopping {
                t!("backtest_fives.stopping")
            } else {
                t!(
                    "backtest_fives.loading",
                    percent = percent,
                    time = duration_text(left)
                )
            };
            let stop = button("an-tapes-fives-stop", t!("analytics.ticks.sum.stop").into())
                .tooltip(t!("backtest_fives.stop_tip").to_string())
                .disabled(load.stopping)
                .on_click(cx.listener(|this, _, _, cx| {
                    let fives = &mut this.ticks[TicksAxis::Backtest].tapes.fives;
                    if let Some(load) = &mut fives.load {
                        load.stop();
                    }
                    cx.notify();
                }));
            let row = h_flex().flex_none().items_center();
            let row = row.gap(design::ui_px(cx, 6.0)).child(stop.render());
            return Some(row.child(said(text.to_string())).into_any_element());
        }
        let owed = tapes.owed();
        let mut tip = Vec::new();
        if !owed.asks.is_empty() {
            tip.push(t!("backtest_fives.load_tip").to_string());
            // By exchange: the coins, the requests.
            let mut asked: BTreeMap<&str, (BTreeSet<&str>, usize)> = BTreeMap::new();
            for ask in &owed.asks {
                let of = asked.entry(&ask.exchange).or_default();
                of.0.insert(&ask.coin);
                of.1 += 1;
            }
            tip.extend(asked.into_iter().map(|(exchange, (coins, requests))| {
                t!(
                    "backtest_fives.load_from",
                    exchange = exchange_label(exchange),
                    coins = coins.len(),
                    requests = requests
                )
                .to_string()
            }));
            let time = duration_text(expected(owed.asks.iter()));
            tip.push(t!("backtest_fives.load_time", time = time).to_string());
        } else if owed.never.is_empty() {
            return None;
        }
        tip.extend(sentences(&owed.never));
        if owed.asks.is_empty() {
            let text = match unnamed(&owed.never) {
                Some(exchange) => t!("backtest_fives.no_core_short", exchange = exchange),
                None => t!("backtest_fives.none", n = owed.lacking),
            };
            let tip = crate::panels::common::text_tooltip(tip.join("\n"));
            let text = said(text.to_string()).id("an-tapes-fives-none");
            return Some(covers::covered_if(
                covers::active()
                    && owed.never.keys().any(|(key, why)| {
                        *why == Never::NoCore && super::card::private_exchange(key)
                    }),
                text.tooltip(tip),
            ));
        }
        let searching = !self.ticks[TicksAxis::Backtest].search_available();
        if searching {
            tip = vec![t!("backtest_fives.load_waits").to_string()];
        }
        let label = t!("backtest_fives.load", n = owed.askable).to_string();
        Some(
            button("an-tapes-fives", label)
                .tooltip(tip.join("\n"))
                .disabled(searching)
                .on_click(cx.listener(|this, _, _, cx| this.load_fives(cx)))
                .render()
                .into_any_element(),
        )
    }

    /// What stands beside "Count" while some checked tapes are run without their candles.
    pub(super) fn fives_note(&self) -> Option<String> {
        let owed = self.ticks[TicksAxis::Backtest].tapes.owed();
        let note = t!("backtest_fives.short", n = owed.lacking, m = owed.of);
        (owed.lacking > 0).then(|| note.to_string())
    }

    /// Whether every checked tape is a new coin's.
    pub(super) fn is_short_by_listing(&self) -> bool {
        let owed = self.ticks[TicksAxis::Backtest].tapes.owed();
        owed.new > 0 && owed.new == owed.of
    }
}

#[cfg(test)]
mod tests;
