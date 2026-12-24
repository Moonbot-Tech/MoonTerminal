//! Resolve the chart shown and the eligible venues, own their subscriptions and sample the retained books.

use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::ops::RangeInclusive;
use std::rc::Rc;

use moon_core::data::OrderBookModel;
use moon_core::feed::ConnStatus;
use moon_core::market::{MarketDataSource, MarketLabel, MarketRevisions};
use moon_core::session::core_order::CoreOrder;
use moon_core::session::store::CoreData;
use moon_core::session::{CoreId, CoreStore};
use moon_core::util::now_unix_ms_i64;
use moon_core::venue::CoreVenue;

use super::access::CoreAccess;
use super::alignment::Band;
use super::columns::{
    self, ChartMarket, ColumnSpec, CoreFacts, Exclusion, Listing, PanelState, VenueKey,
};
use super::depth::Depth;
use super::grid::{self, BookLevel, GridRow};
use super::lifecycle::{Candidate, OrderStatus};
use super::venues::{self, Chooser, VenueRow};
use crate::Backend;
use crate::controls::{coin_search::COIN_MATCH_LIMIT, core_menu_sections};

/// Refcounts belong to a consumer core and canonical market, even for a shared provider.
type Pair = (CoreId, String);

/// The book subscription must always be a subset of the candle subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    RetainMarket,
    RetainBook,
    ReleaseBook,
    ReleaseMarket,
}

/// Exactly the pairs held by this panel instance.
#[derive(Default)]
pub(super) struct Ledger {
    held: HashSet<Pair>,
}

impl Ledger {
    /// Diff the complete desired set, including a new exclusion when the chart core changes.
    fn reconcile(&mut self, desired: HashSet<Pair>) -> (Vec<Pair>, Vec<Pair>) {
        let retain = desired.difference(&self.held).cloned().collect();
        let release = self.held.difference(&desired).cloned().collect();
        self.held = desired;
        (retain, release)
    }

    /// Keep a shared provider subscribed while moving a book to another consumer.
    fn apply(&mut self, desired: HashSet<Pair>, mut change: impl FnMut(Change, CoreId, &str)) {
        let (retain, release) = self.reconcile(desired);
        for (core, market) in retain {
            change(Change::RetainMarket, core, &market);
            change(Change::RetainBook, core, &market);
        }
        for (core, market) in release {
            change(Change::ReleaseBook, core, &market);
            change(Change::ReleaseMarket, core, &market);
        }
    }

    /// Apply both halves of each change in one backend update, including on panel release.
    pub(super) fn sync(&mut self, b: &mut Backend, desired: HashSet<Pair>) {
        self.apply(desired, |change, core, market| match change {
            Change::RetainMarket => b.retain_chart_market(core, market),
            Change::RetainBook => b.retain_chart_orderbook(core, market),
            Change::ReleaseBook => b.release_chart_orderbook(core, market),
            Change::ReleaseMarket => b.release_chart_market(core, market),
        });
    }
}

/// The chart address and its raw tokens must both agree before reusing a grid.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Instrument {
    pub(super) chart: ChartMarket,
    pub(super) market: String,
}

/// Use the platform ordinal and DEX discriminator as identity, independent of the UI language.
pub(super) fn venue_key(venue: &CoreVenue) -> VenueKey {
    VenueKey {
        exchange: format!("{}:{}", venue.id.code, venue.id.dex),
        spot: venue.resolved().is_some_and(|entry| entry.is_spot()),
    }
}

/// Read the same account readiness that the connection indicator reports.
fn connected(store: &CoreStore, core: CoreId) -> bool {
    store
        .core(core)
        .is_some_and(|data| data.status == ConnStatus::Ready)
}

/// Provider, client installation and catalog revision. Price updates leave these alone.
type Revision = (CoreId, u64, u64);

/// A chart's book with its last known venue and raw coin, which survive a reconnect.
struct OpenBook {
    pair: Pair,
    venue: Option<VenueKey>,
    coin: String,
}

/// Only a chart reassignment, routing or catalog change needs the source's label lookup.
#[derive(Default)]
pub(super) struct Catalog {
    target: Option<Pair>,
    venue: Option<VenueKey>,
    label: MarketLabel,
    revision: Option<Revision>,
    listings: HashMap<CoreId, (Revision, Listing)>,
    books: Vec<OpenBook>,
}

impl Catalog {
    /// Recheck memberships and routes. A Main label, including an empty result, remains valid
    /// until its own target, venue or provider revision changes.
    pub(super) fn invalidate(&mut self) {
        self.listings.clear();
    }

    /// Main can switch without publishing a backend notification. Compare only its address on
    /// quiet ticks, including while its first usable label is still missing.
    pub(super) fn target_changed(&self, target: Option<(CoreId, &str)>) -> bool {
        self.target.as_ref().map(|(id, name)| (*id, name.as_str())) != target
    }

    /// A tab, a chart or its book setting can change without a backend notification either.
    pub(super) fn books_changed(&self, open: &[Pair]) -> bool {
        !self.books.iter().map(|book| &book.pair).eq(open)
    }

    /// Follow the published books. An unavailable venue or label keeps the previous one.
    fn read_books(
        &mut self,
        open: &[Pair],
        venue: impl Fn(CoreId) -> Option<VenueKey>,
        coin: impl Fn(CoreId, &str) -> Option<String>,
    ) {
        let mut old = std::mem::take(&mut self.books);
        self.books = open
            .iter()
            .map(|pair| {
                let known = old
                    .iter()
                    .position(|book| &book.pair == pair)
                    .map(|i| old.swap_remove(i));
                let (old_venue, old_coin) =
                    known.map_or((None, String::new()), |book| (book.venue, book.coin));
                OpenBook {
                    pair: pair.clone(),
                    venue: venue(pair.0).or(old_venue),
                    coin: coin(pair.0, &pair.1).unwrap_or(old_coin),
                }
            })
            .collect();
    }

    /// Venues whose book of this coin the window already draws beside a chart.
    fn at_charts(&self, coin: &str) -> HashSet<VenueKey> {
        self.books
            .iter()
            .filter(|book| book.coin == coin)
            .filter_map(|book| book.venue.clone())
            .collect()
    }

    /// Cache an empty answer from a ready catalog too. A missing provider during reconnect
    /// leaves the previous label and its grid usable.
    fn update_label(&mut self, revision: Revision, read: impl FnOnce() -> Option<MarketLabel>) {
        if self.revision != Some(revision)
            && let Some(label) = read()
        {
            self.invalidate();
            self.revision = Some(revision);
            self.label = label;
        }
    }

    /// A disconnected Main may lose its provider. Never replace its raw token with a name guess.
    fn main(
        &mut self,
        b: &Backend,
        source: &MarketDataSource,
        group: &str,
    ) -> Result<Instrument, PanelState> {
        let target = b
            .books_target_ref(group)
            .map(|(core, market)| (core, market.to_owned()));
        if self.target != target {
            *self = Self {
                target: target.clone(),
                books: std::mem::take(&mut self.books),
                ..Default::default()
            };
        }
        let Some((core, market)) =
            target.filter(|(core, _)| b.workspace_action_allows_core(Some(group), *core))
        else {
            return Err(PanelState::NoChart);
        };
        if let Some(venue) = b.session.core_venues().get(&core).map(venue_key)
            && self.venue.as_ref() != Some(&venue)
        {
            self.venue = Some(venue);
            self.revision = None;
            self.label = MarketLabel::default();
            self.invalidate();
        }
        let venue = self.venue.clone().ok_or(PanelState::Loading)?;
        if let Some(revision) = source.catalog_revision(core) {
            self.update_label(revision, || {
                source
                    .catalog_lookup(core)
                    .is_some_and(|lookup| lookup.markets_version() != 0)
                    .then(|| source.market_label(core, &market))
            });
        }
        if self.label.coin.is_empty() || self.label.quote.is_empty() {
            return Err(PanelState::Loading);
        }
        Ok(Instrument {
            chart: ChartMarket {
                core,
                venue,
                coin: self.label.coin.clone(),
                quote: self.label.quote.clone(),
            },
            market,
        })
    }

    /// Several consumers of a provider share one search. A missing catalog is never a delisting.
    fn listing(&mut self, source: &MarketDataSource, core: CoreId) -> Listing {
        let Some(revision) = source.catalog_revision(core) else {
            return Listing::Loading;
        };
        let provider = revision.0;
        if let Some((cached, listing)) = self.listings.get(&provider)
            && *cached == revision
        {
            return listing.clone();
        }
        let listing = resolve_listing(source, core, &self.label);
        self.listings.insert(provider, (revision, listing.clone()));
        listing
    }

    /// Read the ordered fleet independently of connectivity. An unknown venue cannot take orders.
    pub(super) fn resolve(
        &mut self,
        b: &Backend,
        source: &MarketDataSource,
        group: &str,
    ) -> BooksViewModel {
        let instrument = self.main(b, source, group);
        let chart = instrument.as_ref().ok().map(|i| &i.chart);
        // Even without a target, so a quiet poll sees the published set as already read.
        self.read_books(
            b.chart_books(group),
            |core| b.session.core_venues().get(&core).map(venue_key),
            |core, market| {
                source
                    .catalog_lookup(core)
                    .is_some_and(|lookup| lookup.markets_version() != 0)
                    .then(|| source.market_label(core, market).coin)
            },
        );
        let at_charts = chart.map_or_else(HashSet::new, |chart| self.at_charts(&chart.coin));
        let mut ordered: Vec<_> = b
            .config
            .servers
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        CoreOrder::new(&b.config).sort_by(&mut ordered, |(core, _)| *core);
        let venues = b.session.core_venues();
        let mut facts = Vec::with_capacity(ordered.len());
        let mut awaiting_venue = false;
        let mut outside = Vec::new();
        for (_, members) in core_menu_sections(&ordered, venues) {
            for (core, name) in members {
                let access = CoreAccess::of(b, group, core);
                let allowed = access != CoreAccess::None;
                let Some(venue) = venues.get(&core).map(venue_key) else {
                    if chart.is_some_and(|chart| core != chart.core) {
                        if allowed {
                            awaiting_venue |= venue_pending(
                                b.session.store().core(core).map(|data| &data.status),
                            );
                        } else {
                            outside.push((name.to_owned(), Exclusion::Workspace));
                        }
                    }
                    continue;
                };
                let wanted = allowed && !at_charts.contains(&venue);
                let listing = if let Some(chart) = chart.filter(|_| wanted) {
                    let listing = self.listing(source, core);
                    // Catalogs may be shared by provider. A Compact core's own whitelist is
                    // consumer-specific, just as it is for the manual-order guard.
                    if let Listing::Listed {
                        market,
                        coin,
                        quote,
                    } = &listing
                        && coin == &chart.coin
                        && quote == &chart.quote
                        && source
                            .compact_catalog_with(
                                core,
                                b.session
                                    .store()
                                    .core(core)
                                    .and_then(|data| data.sys.extreme_memory_mode),
                            )
                            .is_some_and(|own| !own.carries(market))
                    {
                        Listing::NotListed
                    } else {
                        listing
                    }
                } else {
                    Listing::Loading
                };
                facts.push(CoreFacts {
                    core,
                    name: name.to_owned(),
                    order: facts.len(),
                    venue,
                    connected: connected(b.session.store(), core),
                    access,
                    listing,
                    size_usdt: if access == CoreAccess::Trade {
                        b.prospective_order_usd(core)
                    } else {
                        None
                    },
                });
            }
        }
        let rows = |chart: Option<&ChartMarket>, specs: &[ColumnSpec]| {
            venues::roster(chart, &facts, specs, &at_charts, venues, |id| {
                b.config
                    .servers
                    .iter()
                    .any(|s| s.id == id && s.group == group)
                    && hidden_by_mode(b, group, id)
            })
        };
        let instrument = match instrument {
            Ok(instrument) => instrument,
            Err(state) => {
                let mut model = BooksViewModel {
                    state,
                    venues: rows(None, &[]),
                    ..Default::default()
                };
                model.project(b.layout.book_venues.as_ref());
                return model;
            }
        };
        let chart = &instrument.chart;
        let (specs, mut state) = columns::build_columns(chart, &facts, &at_charts);
        let roster = rows(Some(chart), &specs);
        // Unlisted placeholders are menu-only. Their presence cannot mask loading,
        // a workspace remedy or a more specific exclusion on another venue.
        if state != PanelState::Columns {
            if awaiting_venue {
                state = PanelState::Loading;
            } else if has_hidden_book(
                chart,
                &at_charts,
                venues,
                b.session.store(),
                group,
                b.session
                    .sessions()
                    .iter()
                    .map(|s| (s.id, s.group.as_str())),
                |core| hidden_by_mode(b, group, core),
            ) {
                state = PanelState::HiddenByMode;
            } else if !outside.is_empty()
                && !(state == PanelState::AllAtCharts
                    && columns::beside_other_charts(chart, &at_charts))
            {
                if let PanelState::NoneFit { excluded } = &mut state {
                    excluded.append(&mut outside);
                } else {
                    state = PanelState::NoneFit { excluded: outside };
                }
            } else if ordered.len() == 1 {
                state = PanelState::OneCore;
            }
        }
        let picks = venues::picks(b.layout.book_cores(group), &b.config.servers);
        let columns = select_columns(&specs, &facts, &picks, venues);
        let mut model = BooksViewModel {
            state,
            venues: roster,
            chooser: Chooser::default(),
            pair: self.label.pair(),
            depth_theme: None,
            size: b.prospective_order_usd(chart.core),
            instrument: Some(instrument),
            grid: None,
            columns,
        };
        // A press-time resolve must use exactly the same ordered grid inputs as a poll.
        model.project(b.layout.book_venues.as_ref());
        model
    }
}

/// Read the current membership for a core whose book is missing from the panel.
fn hidden_by_mode(b: &Backend, group: &str, core: CoreId) -> bool {
    CoreAccess::of(b, group, core).hides(b.core_displayed_in_group(group, core))
}

/// Only a connected core in this group can be restored by changing visibility.
/// A venue already beside a chart would still be excluded even if every core were visible.
fn has_hidden_book<'a>(
    chart: &ChartMarket,
    at_charts: &HashSet<VenueKey>,
    venues: &HashMap<CoreId, CoreVenue>,
    store: &CoreStore,
    group: &str,
    mut sessions: impl Iterator<Item = (CoreId, &'a str)>,
    hidden: impl Fn(CoreId) -> bool,
) -> bool {
    sessions.any(|(core, owner)| {
        owner == group
            && core != chart.core
            && connected(store, core)
            && hidden(core)
            && venues
                .get(&core)
                .is_none_or(|venue| !at_charts.contains(&venue_key(venue)))
    })
}

/// A never-identified offline core has no book to wait for. A reconnect with a known venue
/// takes the normal retained-column path instead.
fn venue_pending(status: Option<&ConnStatus>) -> bool {
    matches!(
        status,
        Some(ConnStatus::Ready | ConnStatus::Stage(_) | ConnStatus::Connecting)
    )
}

/// Only an exact raw pair from the complete catalog authorizes a column. Bounded suggestions
/// can explain a different quote or scale but cannot decide whether the pair exists.
fn resolve_listing(source: &MarketDataSource, core: CoreId, chart: &MarketLabel) -> Listing {
    let Some(lookup) = source
        .catalog_lookup(core)
        .filter(|lookup| lookup.markets_version() != 0)
    else {
        return Listing::Loading;
    };
    if let Some(name) = lookup.exact_pair(&chart.coin, &chart.quote) {
        return listed(&name, chart);
    }
    let identity = chart.identity();
    let mut hits = source.labelled_search(core, &chart.coin, COIN_MATCH_LIMIT);
    if !identity.is_empty() && !identity.eq_ignore_ascii_case(&chart.coin) {
        hits.extend(source.labelled_search(core, &identity, COIN_MATCH_LIMIT));
    }
    if let Some((name, label)) = hits
        .iter()
        .find(|(_, label)| label.coin == chart.coin && label.quote != chart.quote)
        .or_else(|| {
            hits.iter().find(|(_, label)| {
                label.coin != chart.coin
                    && (label.identity() == identity
                        || columns::different_coin(&label.coin, &chart.coin) == Exclusion::Scale)
            })
        })
    {
        return listed(name, label);
    }
    Listing::NotListed
}

/// Keep both raw tokens alongside the canonical key for the final eligibility check.
fn listed(name: &str, label: &MarketLabel) -> Listing {
    Listing::Listed {
        market: name.to_owned(),
        coin: label.coin.clone(),
        quote: label.quote.clone(),
    }
}

/// Respect an explicit choice while its core lists the instrument or may still turn out to.
/// Otherwise prefer the first listed consumer in core order, keeping a placeholder only if no
/// member of this venue lists the instrument. The choice itself stays saved for the other coins.
pub(super) fn select_columns(
    specs: &[ColumnSpec],
    facts: &[CoreFacts],
    picks: &HashMap<VenueKey, CoreId>,
    venues: &HashMap<CoreId, CoreVenue>,
) -> Vec<BookColumn> {
    specs
        .iter()
        .filter_map(|spec| {
            let listing = |id: CoreId| facts.iter().find(|f| f.core == id).map(|f| &f.listing);
            let picked = picks.get(&spec.venue).filter(|id| spec.cores.contains(id));
            let core = picked
                .filter(|&&id| listing(id) != Some(&Listing::NotListed))
                .or_else(|| {
                    spec.cores
                        .iter()
                        .find(|&&id| matches!(listing(id), Some(Listing::Listed { .. })))
                })
                .or(picked)
                .or_else(|| spec.cores.first())?;
            let selected = facts.iter().find(|facts| facts.core == *core)?;
            Some(BookColumn {
                venue: venues.get(core)?.clone(),
                selected: selected.clone(),
                cores: spec.cores.clone(),
                rows: Vec::new(),
                depth: Depth::default(),
                binding: None,
                revision: None,
                book_rev: None,
                sampled_grid: None,
                book: BookState::Loading,
                feedback: Feedback::Idle,
                confirmed_row: None,
            })
        })
        .collect()
}

/// Stable price window shared by every column in one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    pub(super) tick: f64,
    pub(super) band: Option<Band>,
    pub(super) step: i64,
    center: i64,
    half_rows: i64,
}

impl Grid {
    /// Carry a quiet chart's anchor only across reads of the same instrument and tick.
    pub(super) fn resolve(
        instrument: &Instrument,
        previous: Option<&(Instrument, Grid)>,
        tick: Option<f64>,
        mid: Option<f64>,
        half_rows: i64,
    ) -> Option<Self> {
        let old = previous
            .filter(|(key, _)| key == instrument)
            .map(|(_, grid)| *grid);
        let tick = tick.or_else(|| old.map(|grid| grid.tick))?;
        let center = old
            .filter(|grid| grid.tick == tick && grid.band.is_none())
            .map(|grid| grid.center);
        let now = mid
            .map(|price| (price / tick).round())
            .filter(|value| (1.0..i64::MAX as f64).contains(value))
            .map(|value| value as i64);
        Some(Self {
            tick,
            band: None,
            step: 1,
            center: grid::anchor(now.or(center)?, half_rows * 2 + 1, center),
            half_rows,
        })
    }

    /// Keep the number of display rows bounded by the plot height at every zoom.
    fn aligned(band: Band, tick: f64) -> Option<Self> {
        let step = i64::from(moon_chart::ladder::row_step(
            tick,
            band.axis.price_to_px,
            band.min_row_px,
        )?);
        let unit = tick * step as f64;
        let (lo, hi) = band.range();
        let center = (f64::midpoint(lo, hi) / unit).round();
        if !(hi > 0. && hi / tick < 9e15 && center.is_finite()) {
            return None;
        }
        Some(Self {
            tick,
            step,
            band: Some(band),
            center: center as i64,
            half_rows: ((hi - lo) / (2. * unit)).ceil() as i64 + 1,
        })
    }

    /// Display rows are buckets, but all feedback and orders retain native chart ticks.
    pub(super) fn unit(self) -> f64 {
        self.tick * self.step as f64
    }

    /// A ladder cell is only clickable when both edges fit inside the chart plot.
    pub(super) fn full_row(self, ticks: i64) -> bool {
        let Some(band) = self.band else { return true };
        let center = band.y(ticks as f64 * self.tick);
        let half = (self.unit() * f64::from(band.axis.price_to_px)) as f32 / (2. * band.scale);
        let bottom = (band.axis.bottom - band.axis.top) / band.scale + band.bottom.min(0.);
        center >= half + (-band.top).max(0.) && center + half <= bottom
    }

    /// Keep a full window even for instruments only a few ticks above zero.
    pub(super) fn rows(self) -> RangeInclusive<i64> {
        let first = (self.center - self.half_rows).max(1);
        first..=first.saturating_add(self.half_rows * 2)
    }
}

/// Match the Mini App's 10 s book cutoff. The store timestamp is UTC, unlike the panel timer.
fn book_fresh(at_ms: i64, now_ms: i64) -> bool {
    at_ms > 0 && now_ms.saturating_sub(at_ms) <= 10_000
}

/// Read the spread and age atomically. Frozen depth remains useful for display only.
fn timed_midpoint(source: &MarketDataSource, core: CoreId, market: &str) -> Option<(f64, i64)> {
    source.with_timed_orderbook_view(core, market, |view| {
        let (book, _, at_ms) = view?;
        let (bid, ask) = book.best_bid_ask()?;
        Some(((f64::from(bid) + f64::from(ask)) * 0.5, at_ms))
    })
}

/// A price used for dispatch must still come from a current provider.
fn fresh_midpoint(
    source: &MarketDataSource,
    core: CoreId,
    market: &str,
    now_ms: i64,
) -> Option<f64> {
    let (mid, at_ms) = timed_midpoint(source, core, market)?;
    book_fresh(at_ms, now_ms).then_some(mid)
}

/// One sampling instant. Price precision comes from client metadata, independently
/// of the routed depth store, so the latter can also be replayed with fixture ticks.
pub(super) struct BookFeed<'a> {
    store: &'a CoreStore,
    source: &'a MarketDataSource,
    price_tick: fn(&MarketDataSource, CoreId, &str) -> Option<f64>,
    now: i64,
}

impl<'a> BookFeed<'a> {
    /// Bind one set of live readers for a poll or a dispatch recheck.
    pub(super) fn live(b: &'a Backend, source: &'a MarketDataSource) -> Self {
        Self {
            store: b.session.store(),
            source,
            price_tick: MarketDataSource::price_tick,
            now: now_unix_ms_i64(),
        }
    }
}

/// Main supplies the tick. Fit nearby visible spreads in the user's display order.
/// A quiet venue keeps its own depth in view until a live book replaces it.
fn chart_grid<'a>(
    feed: &BookFeed<'_>,
    instrument: &Instrument,
    columns: impl Iterator<Item = &'a BookColumn>,
    previous: Option<&(Instrument, Grid)>,
    half_rows: i64,
    band: Option<Band>,
) -> Option<Grid> {
    let core = instrument.chart.core;
    let market = &instrument.market;
    if !connected(feed.store, core) {
        if let Some((key, old)) = previous
            && key == instrument
            && let Some(band) = band
        {
            return Grid::aligned(band, old.tick);
        }
        return Grid::resolve(instrument, previous, None, None, half_rows);
    }
    let tick = (feed.price_tick)(feed.source, core, market);
    if let Some(grid) = band.and_then(|band| Grid::aligned(band, tick?)) {
        return Some(grid);
    }
    let mut frozen = None;
    let mut range: Option<(f64, f64)> = None;
    for column in columns {
        let Some((mid, at)) = column
            .market()
            .and_then(|market| timed_midpoint(feed.source, column.selected.core, market))
        else {
            continue;
        };
        if !column.selected.connected || !book_fresh(at, feed.now) {
            frozen.get_or_insert(mid);
            continue;
        }
        let (lo, hi) = range.get_or_insert((mid, mid));
        let span = hi.max(mid) - lo.min(mid);
        if tick.is_some_and(|tick| span <= 2.0 * (half_rows - 1).max(0) as f64 * tick) {
            *lo = lo.min(mid);
            *hi = hi.max(mid);
        }
    }
    let mid = range
        .map(|(lo, hi)| f64::midpoint(lo, hi))
        .or(frozen)
        .or_else(|| fresh_midpoint(feed.source, core, market, feed.now))
        .or_else(|| feed.source.latest_price(core, market).ok().map(f64::from));
    let mut grid = Grid::resolve(instrument, previous, tick, mid, half_rows)?;
    if let Some((lo, hi)) = range {
        // Keep both outer spreads within the visible rows as the anchor moves.
        let margin = (half_rows - 1).max(0);
        let min = (hi / grid.tick).round() as i64 - margin;
        let max = ((lo / grid.tick).round() as i64).saturating_add(margin);
        grid.center = grid.center.max(min).min(max);
    }
    Some(grid)
}

/// What the trader saw for this market. Volume changes alone do not invalidate a price.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OrderTarget {
    instrument: Instrument,
    pub(super) venue: VenueKey,
    pub(super) core: CoreId,
    pub(super) market: String,
    incarnation: u64,
    route: (CoreId, u64),
    size: Option<f64>,
    local_center: Option<i64>,
    pub(super) band: Option<Band>,
    pub(super) grid_tick: f64,
    pub(super) col_tick: f64,
}

/// The exact clicked price, shared market address and side eligibility of a rendered cell.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowBinding {
    pub(super) target: Rc<OrderTarget>,
    pub(super) price_ticks: i64,
    buy: bool,
    sell: bool,
}

impl RowBinding {
    /// Depth is continuous. Snap the pointer to the native chart tick even at coarse zoom.
    pub(super) fn at_y(target: &Rc<OrderTarget>, band: Band, y: f32) -> Option<Self> {
        let y = y * band.scale;
        if !(band.axis.top..band.axis.bottom).contains(&y) {
            return None;
        }
        let ticks = (band.axis.price_at(y) / target.grid_tick).round() as i64;
        let accepts =
            |short| grid::passive_price(ticks, target.grid_tick, target.col_tick, short).is_some();
        let (buy, sell) = (accepts(false), accepts(true));
        (buy || sell).then(|| Self {
            target: target.clone(),
            price_ticks: ticks,
            buy,
            sell,
        })
    }

    /// Certify the painted price, account, route and size together before either order path.
    pub(super) fn stale_target(&self, current: Option<&OrderTarget>) -> bool {
        current != Some(self.target.as_ref())
    }

    /// A changed destination or tick must never reinterpret a press on a previous render.
    fn checked_target(&self, current: Option<&OrderTarget>, short: bool) -> Option<&OrderTarget> {
        let allowed = if short { self.sell } else { self.buy };
        (allowed && !self.stale_target(current)).then_some(self.target.as_ref())
    }

    /// Limit and pending orders take their price from the clicked row.
    pub(super) fn price(&self, current: Option<&OrderTarget>, short: bool) -> Option<f64> {
        let target = self.checked_target(current, short)?;
        grid::passive_price(self.price_ticks, target.grid_tick, target.col_tick, short)
    }

    /// A market gesture identifies a column, never a row price. Only a successful enqueue
    /// returns the crossing price used to recognize the order on this core.
    pub(super) fn submit_market(
        &self,
        current: Option<&OrderTarget>,
        group: &str,
        short: bool,
        enqueue: impl FnOnce((CoreId, String), &str, bool) -> Option<f64>,
    ) -> Option<f64> {
        let target = self.checked_target(current, short)?;
        enqueue((target.core, target.market.clone()), group, short)
    }
}

/// Only the visible part of an order observation, without cloning its potentially large UID set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Feedback {
    Idle,
    Placing(i64),
    Placed,
    NotPlaced,
}

impl Feedback {
    /// Final outcomes are informational. Only the in-flight click locks the market.
    pub(super) fn locked(self) -> bool {
        matches!(self, Self::Placing(_))
    }
}

/// Why a column shows its book as it does. Each state without fresh orders has its own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum BookState {
    /// The core is not connected.
    Offline,
    /// No book has arrived yet.
    Loading,
    /// The book arrived without orders. It stays so however long nothing changes.
    Empty,
    /// The last book is older than the cutoff.
    Quiet,
    Live,
}

impl BookState {
    /// Read a stored book of a connected core. A zero time means that none has arrived.
    fn of(book: Option<(&OrderBookModel, i64)>, now_ms: i64) -> Self {
        match book {
            Some((book, at_ms)) if at_ms > 0 => {
                if book.best_bid_ask().is_none() {
                    Self::Empty
                } else {
                    Self::aged(at_ms, now_ms)
                }
            }
            _ => Self::Loading,
        }
    }

    /// Tell a current book with orders from one that has stopped changing.
    fn aged(at_ms: i64, now_ms: i64) -> Self {
        if book_fresh(at_ms, now_ms) {
            Self::Live
        } else {
            Self::Quiet
        }
    }
}

/// A single market as displayed, with the selected consumer's own catalog and size.
pub(super) struct BookColumn {
    pub(super) venue: CoreVenue,
    pub(super) selected: CoreFacts,
    pub(super) cores: Vec<CoreId>,
    pub(super) rows: Vec<GridRow>,
    pub(super) depth: Depth,
    pub(super) feedback: Feedback,
    /// The highlighted entry is a price on this grid, never an index into a scrolling book.
    pub(super) confirmed_row: Option<i64>,
    binding: Option<Rc<OrderTarget>>,
    revision: Option<MarketRevisions>,
    book_rev: Option<u64>,
    sampled_grid: Option<Grid>,
    /// The last sample, never `Offline`: read it through [`Self::state`].
    book: BookState,
}

impl BookColumn {
    /// Depth binds the column now and checks tick eligibility at the pointer later.
    pub(super) fn depth_binding(&self) -> Option<Rc<OrderTarget>> {
        if self.frozen() || self.feedback.locked() {
            return None;
        }
        self.binding.clone()
    }

    /// The connection outranks whatever the last sample found.
    pub(super) fn state(&self) -> BookState {
        if self.selected.connected {
            self.book
        } else {
            BookState::Offline
        }
    }

    /// The retained depth is only context: its prices take no click.
    pub(super) fn frozen(&self) -> bool {
        matches!(self.state(), BookState::Offline | BookState::Quiet)
    }

    /// This core takes no orders here, so its book has neither a click target nor an amount.
    pub(super) fn view_only(&self) -> bool {
        self.selected.access != CoreAccess::Trade
    }

    /// The amount is worth a label only on a core that trades with another size than the chart's.
    pub(super) fn own_size(&self, chart: Option<f64>) -> bool {
        !self.view_only() && self.selected.size_usdt != chart
    }

    /// Never borrow another picker's market when the selected catalog is still unresolved.
    fn market(&self) -> Option<&str> {
        match &self.selected.listing {
            Listing::Listed { market, .. } => Some(market),
            Listing::Loading | Listing::NotListed => None,
        }
    }

    /// Identify the consumer whose live market rows may be reused or observed.
    fn same_book(&self, other: &Self) -> bool {
        self.selected.core == other.selected.core
            && self.selected.venue == other.selected.venue
            && self.market() == other.market()
    }

    /// A coarse gap, a locked column and a frozen snapshot have no mouse handler.
    pub(super) fn bind(&self, row: &GridRow) -> Option<RowBinding> {
        if self.frozen() || self.feedback.locked() || !(row.buy || row.sell) {
            return None;
        }
        Some(RowBinding {
            target: self.binding.clone()?,
            price_ticks: row.price_ticks,
            buy: row.buy,
            sell: row.sell,
        })
    }

    /// Capture the address and exact sizing and precision inputs at render or dispatch time.
    /// A view-only core has none, which removes every handler and fails the check of a press
    /// painted while the core could still trade.
    fn target(
        &self,
        store: &CoreStore,
        instrument: &Instrument,
        grid: Grid,
        col_tick: f64,
        revision: MarketRevisions,
    ) -> Option<OrderTarget> {
        if self.view_only() {
            return None;
        }
        let core = self.selected.core;
        let data = store.core(core)?;
        if data.status != ConnStatus::Ready {
            return None;
        }
        Some(OrderTarget {
            instrument: instrument.clone(),
            venue: self.selected.venue.clone(),
            core,
            market: self.market()?.to_owned(),
            incarnation: data.operation_incarnation(),
            route: (revision.provider, revision.generation),
            size: self.selected.size_usdt,
            local_center: grid.band.is_none().then_some(grid.center),
            band: grid.band,
            grid_tick: grid.tick,
            col_tick,
        })
    }

    /// Retry empty or expired views even when the wake preceded installation of the store slot.
    fn needs_pull(&self, revision: Option<MarketRevisions>, dirty: bool) -> bool {
        self.selected.connected
            && (dirty
                || self.revision != revision
                || self.rows.is_empty()
                || self.book == BookState::Quiet)
    }

    /// Retain the depth of a stalled provider for context, but never its action target.
    fn install_depth(
        &mut self,
        rows: Vec<GridRow>,
        revision: u64,
        at_ms: i64,
        now_ms: i64,
        target: Option<OrderTarget>,
    ) {
        self.rows = rows;
        self.book_rev = Some(revision);
        self.book = BookState::aged(at_ms, now_ms);
        self.binding = target.filter(|_| !self.frozen()).map(Rc::new);
    }

    /// Pull on changes or missing depth. Always reevaluate age and drop the previous binding
    /// before a missing view or a stalled provider can leave an old price clickable.
    fn sample(
        &mut self,
        feed: &BookFeed<'_>,
        instrument: &Instrument,
        grid: Option<Grid>,
        dirty: bool,
    ) {
        self.binding = None;
        self.book_rev = None;
        self.sampled_grid = grid;
        let Some(market) = self.market().map(str::to_owned) else {
            return;
        };
        let core = self.selected.core;
        let source = feed.source;
        let revision = source.market_revisions(core, &market);
        if self.needs_pull(revision, dirty) {
            source.refresh_market(core, &market);
        }
        self.revision = revision;
        self.rows.clear();
        self.depth = Depth::default();
        // Known even while there is no price grid to draw the levels on.
        self.book = source.with_timed_orderbook_view(core, &market, |view| {
            BookState::of(view.map(|(book, _, at_ms)| (book, at_ms)), feed.now)
        });
        let (Some(grid), Some(tick), Some(revision)) =
            (grid, (feed.price_tick)(source, core, &market), revision)
        else {
            return;
        };
        let Some((book_rev, at_ms, levels)) =
            read_levels(source, core, &market, grid, tick, &mut self.depth)
        else {
            return;
        };
        let rate = source.quote_usd_rate(core, &market);
        let rows = grid::align(&levels, tick, grid.tick, grid.step, grid.rows(), rate);
        self.install_depth(
            rows,
            book_rev,
            at_ms,
            feed.now,
            self.target(feed.store, instrument, grid, tick, revision),
        );
    }
}

/// Copy the revision, update time and visible levels together under the same store lock.
fn read_levels(
    source: &MarketDataSource,
    core: CoreId,
    market: &str,
    grid: Grid,
    tick: f64,
    depth: &mut Depth,
) -> Option<(u64, i64, Vec<BookLevel>)> {
    let rows = grid.rows();
    let margin = tick.max(grid.unit());
    let lo = (*rows.start() as f64 * grid.unit() - margin) as f32;
    let hi = (*rows.end() as f64 * grid.unit() + margin) as f32;
    let (rev, at_ms, points) = source.with_timed_orderbook_view(core, market, |view| {
        let (book, rev, at_ms) = view?;
        let edges = book.best_bid_ask()?;
        depth.sample(book, edges, grid);
        let mut points = Vec::new();
        book.collect_visible_depth(lo, hi, &mut points);
        Some((rev, at_ms, points))
    })?;
    let levels = points
        .into_iter()
        .map(|point| BookLevel {
            price: f64::from(point.price),
            qty: f64::from(point.qty),
            ask: point.is_ask,
        })
        .collect();
    Some((rev, at_ms, levels))
}

/// A render never reads the backend or takes the source lock.
#[derive(Default)]
pub(super) struct BooksViewModel {
    pub(super) venues: Vec<VenueRow>,
    pub(super) chooser: Chooser,
    pub(super) depth_theme: Option<moon_core::config::ChartTheme>,
    pub(super) state: PanelState,
    pub(super) pair: String,
    pub(super) size: Option<f64>,
    pub(super) instrument: Option<Instrument>,
    pub(super) grid: Option<Grid>,
    pub(super) columns: Vec<BookColumn>,
}

impl BooksViewModel {
    /// Keep hidden columns in the feedback ledger so a toggle cannot release an order lock.
    pub fn project(&mut self, saved: Option<&moon_core::config::layout::BookVenues>) {
        self.chooser = Chooser::project(&self.venues, saved);
        // A selected core can lack the coin while its sibling carries it. In that case
        // retain the column and its picker. Only a wholly absent market disappears.
        self.columns.retain(|col| {
            self.venues
                .iter()
                .any(|row| row.key == col.selected.venue && row.available())
        });
        let order = &self.chooser.prefs.order;
        self.columns
            .sort_by_key(|col| order.iter().position(|key| key == &col.selected.venue));
        if self.state == PanelState::Columns && self.visible().next().is_none() {
            self.state = if self.columns.is_empty() {
                PanelState::Nowhere
            } else {
                PanelState::AllOff
            };
        }
    }

    /// Reflect the selected consumer and its sampled feed, even if a sibling is healthy.
    pub(super) fn sync_availability(&mut self) -> bool {
        let mut changed = false;
        for column in &self.columns {
            let Some(row) = self
                .chooser
                .rows
                .iter_mut()
                .find(|r| r.key == column.selected.venue)
            else {
                continue;
            };
            let state = match column.state() {
                BookState::Offline => venues::Availability::Offline,
                BookState::Quiet => venues::Availability::Quiet,
                BookState::Loading | BookState::Empty | BookState::Live => {
                    venues::Availability::Available
                }
            };
            if row.available() && row.availability != state {
                row.availability = state;
                changed = true;
            }
        }
        changed
    }

    /// The view and subscriptions always see the same visible venues.
    pub fn visible(&self) -> impl Iterator<Item = &BookColumn> {
        self.columns
            .iter()
            .filter(|col| !self.chooser.prefs.off.contains(&col.selected.venue))
    }

    /// Only depth uses the chart's wall palette. An unpinned panel follows the chart.
    pub(super) fn apply_kind(
        &mut self,
        kind: moon_core::config::BookKind,
        theme: &moon_core::config::ChartTheme,
    ) {
        self.depth_theme = (kind == moon_core::config::BookKind::Bars).then(|| theme.clone());
    }

    /// Keep a disconnected venue's last verified key while the source elects a provider again.
    /// A reconnected core must supply a fresh listing before it becomes clickable.
    pub(super) fn retain_offline(&mut self, previous: &Self) {
        if self.instrument != previous.instrument {
            return;
        }
        for column in &mut self.columns {
            let selected = &mut column.selected;
            if !selected.connected
                && matches!(selected.listing, Listing::Loading)
                && let Some(old) = previous.columns.iter().find(|old| {
                    old.selected.core == selected.core && old.selected.venue == selected.venue
                })
            {
                selected.listing = old.selected.listing.clone();
            }
        }
    }

    /// Carry depth only across identical market bindings on the same instrument. The next
    /// visible sample always derives a fresh action target from the new consumer facts.
    pub(super) fn take_depth(&mut self, previous: &mut Self) {
        self.grid = previous.grid;
        for column in &mut self.columns {
            if let Some(old) = previous
                .columns
                .iter_mut()
                .find(|old| column.same_book(old))
            {
                column.rows = std::mem::take(&mut old.rows);
                column.depth = std::mem::take(&mut old.depth);
                column.book_rev = old.book_rev;
                column.sampled_grid = old.sampled_grid;
                column.book = old.book;
                if old.selected.connected {
                    column.revision = old.revision;
                }
            }
        }
    }

    /// The registry of desired pairs is independent of whether the tab may repaint.
    pub(super) fn desired(&self) -> HashSet<Pair> {
        self.visible()
            .filter_map(|column| Some((column.selected.core, column.market()?.to_owned())))
            .collect()
    }

    /// Resolve the click's current venue choice without substituting a new market for a stale one.
    pub(super) fn current_target(
        &self,
        b: &Backend,
        source: &MarketDataSource,
        previous: Option<&(Instrument, Grid)>,
        press: &RowBinding,
        band: Option<Band>,
    ) -> Option<OrderTarget> {
        let instrument = self.instrument.as_ref()?;
        let column = self
            .visible()
            .find(|c| c.selected.venue == press.target.venue)?;
        let core = column.selected.core;
        let market = column.market()?;
        let grid = chart_grid(
            &BookFeed::live(b, source),
            instrument,
            self.visible(),
            previous,
            previous?.1.half_rows,
            band,
        )?;
        if !grid
            .rows()
            .contains(&press.price_ticks.div_euclid(grid.step))
        {
            return None;
        }
        let tick = source.price_tick(core, market)?;
        let revision = source.market_revisions(core, market)?;
        fresh_midpoint(source, core, market, now_unix_ms_i64())?;
        column.target(b.session.store(), instrument, grid, tick, revision)
    }

    /// Refresh only visible depth. Hold the chart scale on a transient disconnection.
    pub(super) fn sample(
        &mut self,
        feed: &BookFeed<'_>,
        last_grid: &mut Option<(Instrument, Grid)>,
        half_rows: i64,
        dirty: bool,
        band: Option<Band>,
    ) {
        let Some(instrument) = self.instrument.as_ref() else {
            *last_grid = None;
            return;
        };
        let grid = chart_grid(
            feed,
            instrument,
            self.visible(),
            last_grid.as_ref(),
            half_rows,
            band,
        );
        self.grid = grid;
        *last_grid = self.grid.map(|grid| (instrument.clone(), grid));
        for column in &mut self.columns {
            if self.chooser.prefs.off.contains(&column.selected.venue)
                || (!column.selected.connected && self.grid == column.sampled_grid)
            {
                column.binding = None;
                continue;
            }
            column.sample(feed, instrument, self.grid, dirty);
        }
    }

    /// Drop feedback when the instrument or the selected consumer changes.
    pub(super) fn reconcile_feedback(
        &self,
        previous: &Self,
        status: &mut HashMap<VenueKey, OrderStatus>,
    ) {
        if self.instrument != previous.instrument {
            status.clear();
            return;
        }
        status.retain(|venue, _| {
            let Some(column) = self.columns.iter().find(|c| c.selected.venue == *venue) else {
                return false;
            };
            previous.columns.iter().any(|old| {
                old.selected.venue == *venue
                    && old.selected.core == column.selected.core
                    && !matches!((old.market(), column.market()), (Some(a), Some(b)) if a != b)
            })
        });
    }

    /// Derive feedback from the selected consumer's orders even on a hidden tab. The submitted
    /// row belongs to its original price scale, independent of the last painted frame.
    pub(super) fn observe(
        &mut self,
        store: &CoreStore,
        status: &mut HashMap<VenueKey, OrderStatus>,
        now: u64,
    ) {
        status.retain(|venue, state| {
            let Some(column) = self.columns.iter_mut().find(|c| c.selected.venue == *venue) else {
                return false;
            };
            if state.is_locked()
                && let Some(market) = column.market()
                && let Some(data) = store.core(column.selected.core)
            {
                state.observe(now, candidates(data, market));
            }
            state.tick(now);
            column.confirmed_row = None;
            column.feedback = match state {
                OrderStatus::Idle => Feedback::Idle,
                OrderStatus::Placing {
                    row_price_ticks, ..
                } => Feedback::Placing(*row_price_ticks),
                OrderStatus::Placed {
                    row_price_ticks,
                    grid_tick,
                    ..
                } => {
                    if self.grid.is_none_or(|grid| grid.tick == *grid_tick) {
                        column.confirmed_row = Some(*row_price_ticks);
                    }
                    Feedback::Placed
                }
                OrderStatus::NotPlaced { .. } => Feedback::NotPlaced,
            };
            column.feedback != Feedback::Idle
        });
    }

    /// Include the effective order size and quote conversion even when the book itself is quiet.
    pub(super) fn signature(&self, b: &Backend) -> u64 {
        let mut sig = DefaultHasher::new();
        self.state.hash(&mut sig);
        self.chooser.prefs.off.hash(&mut sig);
        self.instrument.hash(&mut sig);
        self.pair.hash(&mut sig);
        self.size.map(f64::to_bits).hash(&mut sig);
        self.grid
            .map(|g| (g.tick.to_bits(), g.center, g.half_rows))
            .hash(&mut sig);
        for column in &self.columns {
            let selected = &column.selected;
            selected.core.hash(&mut sig);
            column.cores.hash(&mut sig);
            selected.name.hash(&mut sig);
            selected.venue.hash(&mut sig);
            selected.connected.hash(&mut sig);
            selected.access.hash(&mut sig);
            selected.listing.hash(&mut sig);
            selected.size_usdt.map(f64::to_bits).hash(&mut sig);
            b.session
                .store()
                .core(selected.core)
                .map(|data| data.orders_table_rev)
                .hash(&mut sig);
            column.book_rev.hash(&mut sig);
            column.book.hash(&mut sig);
            column.feedback.hash(&mut sig);
            column.confirmed_row.hash(&mut sig);
            column
                .binding
                .as_ref()
                .map(|target| (target.route, target.incarnation, target.col_tick.to_bits()))
                .hash(&mut sig);
            for row in &column.rows {
                row.bid_value.to_bits().hash(&mut sig);
                row.ask_value.to_bits().hash(&mut sig);
                row.in_usd.hash(&mut sig);
            }
        }
        sig.finish()
    }
}

/// Snapshot table and retained event IDs together immediately before the shared send.
pub(super) fn known_uids(data: &CoreData, market: &str) -> HashSet<u64> {
    data.orders
        .iter()
        .filter(|row| row.market == market)
        .map(|row| row.uid)
        .chain(data.order_lines.iter_market(market).map(|order| order.uid))
        .collect()
}

/// The entry leg is buy_order for either position side. SellSet alone can also mean a spot
/// disposal without an entry, so use actual entry execution for the price-improvement rule.
fn candidates<'a>(data: &'a CoreData, market: &'a str) -> impl Iterator<Item = Candidate> + 'a {
    data.orders
        .iter()
        .filter(move |row| row.market == market)
        .filter_map(|row| {
            Some(Candidate {
                uid: row.uid,
                short: row.is_short,
                pending: row.pending,
                entry_filled: row.fill_pct > 0.0,
                price: if row.pending {
                    row.pending_cond?
                } else {
                    row.buy_price
                },
            })
        })
}

#[cfg(test)]
mod tests;
