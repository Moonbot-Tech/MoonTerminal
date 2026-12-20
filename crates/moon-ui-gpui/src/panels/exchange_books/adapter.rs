//! Resolve Main and the eligible venues, own their subscriptions and sample the retained books.

use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::ops::RangeInclusive;
use std::rc::Rc;

use moon_core::feed::ConnStatus;
use moon_core::market::{MarketDataSource, MarketLabel, MarketRevisions};
use moon_core::session::CoreId;
use moon_core::session::core_order::CoreOrder;
use moon_core::session::store::CoreData;
use moon_core::venue::CoreVenue;

use super::columns::{
    self, ChartMarket, ColumnSpec, CoreFacts, Exclusion, Listing, PanelState, VenueKey,
};
use super::grid::{self, BookLevel, GridRow};
use super::lifecycle::{Candidate, OrderStatus};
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
fn connected(b: &Backend, core: CoreId) -> bool {
    b.session
        .store()
        .core(core)
        .is_some_and(|data| data.status == ConnStatus::Ready)
}

/// Provider, client installation and catalog revision. Price updates leave these alone.
type Revision = (CoreId, u64, u64);

/// Only a chart reassignment, routing or catalog change needs the source's label lookup.
#[derive(Default)]
pub(super) struct Catalog {
    instrument: Option<Instrument>,
    label: MarketLabel,
    revision: Option<Revision>,
    listings: HashMap<CoreId, (Revision, Listing)>,
}

impl Catalog {
    /// Forget lookup results while retaining the last known Main identity during reconnect.
    pub(super) fn invalidate(&mut self) {
        self.revision = None;
        self.listings.clear();
    }

    /// A disconnected Main may lose its provider. Never replace its raw token with a name guess.
    fn main(
        &mut self,
        b: &Backend,
        source: &MarketDataSource,
        group: &str,
    ) -> Result<Instrument, PanelState> {
        let Some((core, market)) = b
            .main_chart_target(group)
            .filter(|(core, _)| b.workspace_action_allows_core(Some(group), *core))
        else {
            *self = Self::default();
            return Err(PanelState::NoChart);
        };
        let venue = b.session.core_venues().get(&core).map(venue_key);
        if self.instrument.as_ref().is_some_and(|old| {
            old.chart.core != core
                || old.market != market
                || venue.as_ref().is_some_and(|key| key != &old.chart.venue)
        }) {
            *self = Self::default();
        }
        let revision = source.catalog_revision(core);
        if self.instrument.is_none() || self.revision != revision {
            self.invalidate();
            self.revision = revision;
            if let Some(venue) = venue
                && source
                    .catalog_lookup(core)
                    .is_some_and(|lookup| lookup.markets_version() != 0)
            {
                let label = source.market_label(core, &market);
                if label.coin.is_empty() || label.quote.is_empty() {
                    self.instrument = None;
                    return Err(PanelState::Loading);
                }
                self.instrument = Some(Instrument {
                    chart: ChartMarket {
                        core,
                        venue,
                        coin: label.coin.clone(),
                        quote: label.quote.clone(),
                    },
                    market,
                });
                self.label = label;
            }
        }
        self.instrument.clone().ok_or(PanelState::Loading)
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
        picks: &HashMap<VenueKey, CoreId>,
    ) -> BooksViewModel {
        let instrument = match self.main(b, source, group) {
            Ok(instrument) => instrument,
            Err(state) => {
                return BooksViewModel {
                    state,
                    ..Default::default()
                };
            }
        };
        let chart = &instrument.chart;
        let mut ordered: Vec<_> = b
            .config
            .servers
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        CoreOrder::new(&b.config).sort_by(&mut ordered, |(core, _)| *core);
        let venues = b.session.core_venues();
        let mut facts = Vec::with_capacity(ordered.len());
        let mut unknown = false;
        let mut outside = Vec::new();
        for (_, members) in core_menu_sections(&ordered, venues) {
            for (core, name) in members {
                let allowed = b.workspace_action_allows_core(Some(group), core);
                let Some(venue) = venues.get(&core).map(venue_key) else {
                    if core != chart.core {
                        if allowed {
                            unknown = true;
                        } else {
                            outside.push((name.to_owned(), Exclusion::Workspace));
                        }
                    }
                    continue;
                };
                let listing = if allowed && core != chart.core && venue != chart.venue {
                    self.listing(source, core)
                } else {
                    Listing::Loading
                };
                facts.push(CoreFacts {
                    core,
                    name: name.to_owned(),
                    order: facts.len(),
                    venue,
                    connected: connected(b, core),
                    workspace_allowed: allowed,
                    listing,
                    size_usdt: if allowed {
                        b.prospective_order_usd(core)
                    } else {
                        None
                    },
                });
            }
        }
        let (specs, mut state) = columns::build_columns(chart, &facts);
        if specs.is_empty() {
            if unknown {
                state = PanelState::Loading;
            } else if !outside.is_empty() {
                if let PanelState::NoneFit { excluded } = &mut state {
                    excluded.append(&mut outside);
                } else {
                    state = PanelState::NoneFit { excluded: outside };
                }
            } else if ordered.len() == 1 {
                state = PanelState::OneCore;
            }
        }
        let columns = select_columns(&specs, &facts, picks, venues);
        BooksViewModel {
            state,
            pair: self.label.pair(),
            size: b.prospective_order_usd(chart.core),
            instrument: Some(instrument),
            grid: None,
            columns,
        }
    }
}

/// Prefer the raw pair even if the core's preferred account quote picked a different twin.
/// A folded identity can explain an exclusion, but cannot authorize a column.
fn resolve_listing(source: &MarketDataSource, core: CoreId, chart: &MarketLabel) -> Listing {
    let resolved = source
        .resolve_market(core, &chart.quote, &chart.coin)
        .map(|name| {
            let label = source.market_label(core, &name);
            (name, label)
        });
    let exact = |label: &MarketLabel| label.coin == chart.coin && label.quote == chart.quote;
    if let Some((name, label)) = resolved.as_ref()
        && exact(label)
    {
        return listed(name, label);
    }
    let identity = chart.identity();
    let mut hits = source.labelled_search(core, &chart.coin, COIN_MATCH_LIMIT);
    if !identity.is_empty() && !identity.eq_ignore_ascii_case(&chart.coin) {
        hits.extend(source.labelled_search(core, &identity, COIN_MATCH_LIMIT));
    }
    if let Some(hit) = resolved {
        hits.push(hit);
    }
    if let Some((name, label)) = hits
        .iter()
        .find(|(_, label)| exact(label))
        .or_else(|| hits.iter().find(|(_, label)| label.coin == chart.coin))
        .or_else(|| {
            hits.iter().find(|(_, label)| {
                label.identity() == identity
                    || columns::different_coin(&label.coin, &chart.coin) == Exclusion::Scale
            })
        })
    {
        return listed(name, label);
    }
    // A snapshot can precede its market list. This reader distinguishes the two on a miss.
    if source.tradable_coins(core).is_none() {
        Listing::Loading
    } else {
        Listing::NotListed
    }
}

/// Keep both raw tokens alongside the canonical key for the final eligibility check.
fn listed(name: &str, label: &MarketLabel) -> Listing {
    Listing::Listed {
        market: name.to_owned(),
        coin: label.coin.clone(),
        quote: label.quote.clone(),
    }
}

/// A missing or no-longer-eligible choice falls back to the first core in user order.
pub(super) fn select_columns(
    specs: &[ColumnSpec],
    facts: &[CoreFacts],
    picks: &HashMap<VenueKey, CoreId>,
    venues: &HashMap<CoreId, CoreVenue>,
) -> Vec<BookColumn> {
    specs
        .iter()
        .filter_map(|spec| {
            let core = picks
                .get(&spec.venue)
                .filter(|id| spec.cores.contains(id))
                .or_else(|| spec.cores.first())?;
            let selected = facts.iter().find(|facts| facts.core == *core)?;
            Some(BookColumn {
                venue: venues.get(core)?.clone(),
                selected: selected.clone(),
                cores: spec.cores.clone(),
                rows: Vec::new(),
                binding: None,
                revision: None,
                book_rev: None,
                feedback: Feedback::Idle,
                confirmed_row: None,
            })
        })
        .collect()
}

/// The mockup shows fourteen ticks on each side of the midpoint.
const HALF_ROWS: i64 = 14;

/// Stable price window shared by every column in one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    pub(super) tick: f64,
    center: i64,
}

impl Grid {
    /// Carry a quiet chart's anchor only across reads of the same instrument and tick.
    pub(super) fn resolve(
        instrument: &Instrument,
        previous: Option<&(Instrument, Grid)>,
        tick: Option<f64>,
        mid: Option<f64>,
    ) -> Option<Self> {
        let old = previous
            .filter(|(key, _)| key == instrument)
            .map(|(_, grid)| *grid);
        let tick = tick.or_else(|| old.map(|grid| grid.tick))?;
        let center = old.filter(|grid| grid.tick == tick).map(|grid| grid.center);
        let now = mid
            .map(|price| (price / tick).round())
            .filter(|value| (1.0..i64::MAX as f64).contains(value))
            .map(|value| value as i64);
        Some(Self {
            tick,
            center: grid::anchor(now.or(center)?, HALF_ROWS * 2 + 1, center).max(HALF_ROWS + 1),
        })
    }

    /// Keep a full window even for instruments only a few ticks above zero.
    pub(super) fn rows(self) -> RangeInclusive<i64> {
        self.center - HALF_ROWS..=self.center.saturating_add(HALF_ROWS)
    }
}

/// Prefer the chart's own spread and fall back to its last trade when its glass is hidden.
fn chart_grid(
    b: &Backend,
    source: &MarketDataSource,
    instrument: &Instrument,
    previous: Option<&(Instrument, Grid)>,
) -> Option<Grid> {
    let core = instrument.chart.core;
    let market = &instrument.market;
    if !connected(b, core) {
        return Grid::resolve(instrument, previous, None, None);
    }
    let tick = source.price_tick(core, market);
    let mid = source
        .with_orderbook_view(core, market, |view| {
            let (bid, ask) = view?.0.best_bid_ask()?;
            Some((f64::from(bid) + f64::from(ask)) * 0.5)
        })
        .or_else(|| source.latest_price(core, market).ok().map(f64::from));
    Grid::resolve(instrument, previous, tick, mid)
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
    grid_tick: f64,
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
    /// A changed destination or tick must never reinterpret a press on a previous render.
    fn checked_target(&self, current: Option<&OrderTarget>, short: bool) -> Option<&OrderTarget> {
        let allowed = if short { self.sell } else { self.buy };
        let target = self.target.as_ref();
        (allowed && current == Some(target)).then_some(target)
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

/// A single market as displayed, with the selected consumer's own catalog and size.
pub(super) struct BookColumn {
    pub(super) venue: CoreVenue,
    pub(super) selected: CoreFacts,
    pub(super) cores: Vec<CoreId>,
    pub(super) rows: Vec<GridRow>,
    pub(super) feedback: Feedback,
    /// The highlighted entry is a price on this grid, never an index into a scrolling book.
    pub(super) confirmed_row: Option<i64>,
    binding: Option<Rc<OrderTarget>>,
    revision: Option<MarketRevisions>,
    book_rev: Option<u64>,
}

impl BookColumn {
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

    /// A coarse gap, a locked column and an offline snapshot have no mouse handler.
    pub(super) fn bind(&self, row: &GridRow) -> Option<RowBinding> {
        if matches!(self.feedback, Feedback::Placing(_)) || !(row.buy || row.sell) {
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
    fn target(
        &self,
        b: &Backend,
        instrument: &Instrument,
        grid: Grid,
        col_tick: f64,
        revision: MarketRevisions,
    ) -> Option<OrderTarget> {
        let core = self.selected.core;
        let data = b.session.store().core(core)?;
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
            grid_tick: grid.tick,
            col_tick,
        })
    }

    /// Retry empty views even when the wake preceded installation of the store slot.
    fn needs_pull(&self, previous: Option<&Self>, dirty: bool) -> bool {
        self.selected.connected
            && (dirty
                || previous.is_none_or(|old| {
                    old.revision != self.revision || old.rows.is_empty() || !old.selected.connected
                }))
    }

    /// Pull a books-only market on its own revisions. Empty views retry even without a new wake.
    fn sample(
        &mut self,
        b: &Backend,
        source: &MarketDataSource,
        instrument: &Instrument,
        grid: Option<Grid>,
        previous: Option<&Self>,
        dirty: bool,
    ) {
        let Some(market) = self.market().map(str::to_owned) else {
            return;
        };
        let core = self.selected.core;
        let revision = source.market_revisions(core, &market);
        self.revision = revision;
        if self.needs_pull(previous, dirty) {
            source.refresh_market(core, &market);
        }
        let (Some(grid), Some(tick), Some(revision)) =
            (grid, source.price_tick(core, &market), revision)
        else {
            return;
        };
        let Some((book_rev, levels)) = read_levels(source, core, &market, grid, tick) else {
            return;
        };
        let rate = source.quote_usd_rate(core, &market);
        self.rows = grid::align(&levels, tick, grid.tick, grid.rows(), rate);
        self.book_rev = Some(book_rev);
        self.binding = self
            .target(b, instrument, grid, tick, revision)
            .map(Rc::new);
    }
}

/// Copy only levels overlapping the visible band plus the rounding margin under the store lock.
fn read_levels(
    source: &MarketDataSource,
    core: CoreId,
    market: &str,
    grid: Grid,
    tick: f64,
) -> Option<(u64, Vec<BookLevel>)> {
    let rows = grid.rows();
    let margin = tick.max(grid.tick);
    let lo = (*rows.start() as f64 * grid.tick - margin) as f32;
    let hi = (*rows.end() as f64 * grid.tick + margin) as f32;
    let (rev, points) = source.with_orderbook_view(core, market, |view| {
        let (book, rev) = view?;
        book.best_bid_ask()?;
        let mut points = Vec::new();
        book.collect_visible_depth(lo, hi, &mut points);
        Some((rev, points))
    })?;
    let levels = points
        .into_iter()
        .map(|point| BookLevel {
            price: f64::from(point.price),
            qty: f64::from(point.qty),
            ask: point.is_ask,
        })
        .collect();
    Some((rev, levels))
}

/// A render never reads the backend or takes the source lock.
#[derive(Default)]
pub(super) struct BooksViewModel {
    pub(super) state: PanelState,
    pub(super) pair: String,
    pub(super) size: Option<f64>,
    pub(super) instrument: Option<Instrument>,
    pub(super) grid: Option<Grid>,
    pub(super) columns: Vec<BookColumn>,
}

impl BooksViewModel {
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

    /// The registry of desired pairs is independent of whether the tab may repaint.
    pub(super) fn desired(&self) -> HashSet<Pair> {
        self.columns
            .iter()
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
    ) -> Option<OrderTarget> {
        let instrument = self.instrument.as_ref()?;
        let column = self
            .columns
            .iter()
            .find(|c| c.selected.venue == press.target.venue)?;
        let core = column.selected.core;
        let market = column.market()?;
        let grid = chart_grid(b, source, instrument, previous)?;
        if !grid.rows().contains(&press.price_ticks) {
            return None;
        }
        let tick = source.price_tick(core, market)?;
        let revision = source.market_revisions(core, market)?;
        source.with_orderbook_view(core, market, |view| view?.0.best_bid_ask())?;
        column.target(b, instrument, grid, tick, revision)
    }

    /// Refresh only visible depth. Hold the chart scale on a transient disconnection.
    pub(super) fn sample(
        &mut self,
        b: &Backend,
        source: &MarketDataSource,
        previous: &Self,
        last_grid: &mut Option<(Instrument, Grid)>,
        dirty: bool,
    ) {
        let Some(instrument) = self.instrument.as_ref() else {
            *last_grid = None;
            return;
        };
        self.grid = chart_grid(b, source, instrument, last_grid.as_ref());
        *last_grid = self.grid.map(|grid| (instrument.clone(), grid));
        for column in &mut self.columns {
            let old = previous.columns.iter().find(|old| {
                previous.instrument.as_ref() == Some(instrument) && column.same_book(old)
            });
            if column.feedback == Feedback::Placed
                && self.grid.map(|grid| grid.tick) == previous.grid.map(|grid| grid.tick)
                && let Some(old) = old
            {
                column.confirmed_row = match old.feedback {
                    Feedback::Placing(ticks) => Some(ticks),
                    Feedback::Placed => old.confirmed_row,
                    _ => None,
                };
            }
            if !column.selected.connected
                && self.grid == previous.grid
                && let Some(old) = old
            {
                column.rows.clone_from(&old.rows);
                column.book_rev = old.book_rev;
                continue;
            }
            column.sample(b, source, instrument, self.grid, old, dirty);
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

    /// Confirm only a new order on the selected consumer, and age feedback even on a quiet feed.
    pub(super) fn observe(
        &mut self,
        b: &Backend,
        status: &mut HashMap<VenueKey, OrderStatus>,
        now: u64,
    ) {
        status.retain(|venue, state| {
            let Some(column) = self.columns.iter_mut().find(|c| c.selected.venue == *venue) else {
                return false;
            };
            if state.is_locked()
                && let Some(market) = column.market()
                && let Some(data) = b.session.store().core(column.selected.core)
            {
                state.observe(now, candidates(data, market));
            }
            state.tick(now);
            column.feedback = match state {
                OrderStatus::Idle => Feedback::Idle,
                OrderStatus::Placing {
                    row_price_ticks, ..
                } => Feedback::Placing(*row_price_ticks),
                OrderStatus::Placed { .. } => Feedback::Placed,
                OrderStatus::NotPlaced { .. } => Feedback::NotPlaced,
            };
            column.feedback != Feedback::Idle
        });
    }

    /// Include the effective order size and quote conversion even when the book itself is quiet.
    pub(super) fn signature(&self, b: &Backend) -> u64 {
        let mut sig = DefaultHasher::new();
        self.state.hash(&mut sig);
        self.instrument.hash(&mut sig);
        self.pair.hash(&mut sig);
        self.size.map(f64::to_bits).hash(&mut sig);
        self.grid
            .map(|g| (g.tick.to_bits(), g.center))
            .hash(&mut sig);
        for column in &self.columns {
            let selected = &column.selected;
            selected.core.hash(&mut sig);
            column.cores.hash(&mut sig);
            selected.name.hash(&mut sig);
            selected.venue.hash(&mut sig);
            selected.connected.hash(&mut sig);
            selected.listing.hash(&mut sig);
            selected.size_usdt.map(f64::to_bits).hash(&mut sig);
            b.session
                .store()
                .core(selected.core)
                .map(|data| data.orders_table_rev)
                .hash(&mut sig);
            column.book_rev.hash(&mut sig);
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

/// Only a pending trigger or the entry price can confirm the corresponding order kind.
fn candidates<'a>(data: &'a CoreData, market: &'a str) -> impl Iterator<Item = Candidate> + 'a {
    data.orders
        .iter()
        .filter(move |row| row.market == market)
        .filter_map(|row| {
            Some(Candidate {
                uid: row.uid,
                short: row.is_short,
                pending: row.pending,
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
