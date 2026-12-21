//! Which markets the grid may show, and in which order: the listing of the chosen exchanges turned
//! into offers, and the offers ranked. Decisions over plain values: no market lookup, no view.
//!
//! The near-a-level order is `moon_chart::auto_figures::rank`'s, and so is the rule that keeps a
//! chart in its cell; what is here is what the grid asks before it, and the orders that read no
//! level.

use std::collections::{HashMap, HashSet};

use moon_chart::auto_figures::rank::{Candidate, fill_cells, nearest_tf, sort_by_distance};
use moon_core::config::auto_figures::TfId;
use moon_core::feed::ExchangeId;
use moon_core::market::{MarketLabel, ScreenerRow};
use moon_core::session::CoreId;

use super::prefs::{CellTf, Prefs, SortBy};

/// One market of one exchange. Ordered, so equal ranks always come out the same way.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct MarketId {
    code: u8,
    dex: u32,
    pub(super) market: String,
}

impl MarketId {
    pub(super) fn new(exchange: ExchangeId, market: String) -> Self {
        Self {
            code: exchange.code,
            dex: exchange.dex,
            market,
        }
    }

    pub(super) fn exchange(&self) -> ExchangeId {
        ExchangeId {
            code: self.code,
            dex: self.dex,
        }
    }
}

/// A market the grid may show.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Offer {
    pub(super) id: MarketId,
    /// The core a click opens it on, and its data is read through.
    pub(super) core: CoreId,
    /// The coin as this exchange spells it.
    pub(super) coin: String,
    /// The coin across exchanges (`ScreenerRow::identity`): one of these is on the grid once.
    pub(super) identity: String,
    /// 24-hour turnover, USD; zero when it cannot be valued.
    pub(super) volume: f64,
    /// Range of the last 24 hours and of the last hour, percent.
    pub(super) range_24h: f64,
    pub(super) range_1h: f64,
    /// The market's ask, when it has one.
    pub(super) price: Option<f64>,
}

impl Offer {
    /// The offer `row` makes on `exchange`, or `None` for a market the grid never shows: one that
    /// expires, or that trades less than `min_volume` USD a day.
    ///
    /// An expiry is the contract's own, read as the terminal reads it everywhere
    /// ([`MarketLabel::expiry`]): an underscore in a name says nothing — Gate writes every one of its
    /// perpetuals with one.
    ///
    /// Args:
    ///     usd: What one unit of the market's quote currency is worth, `None` when unknown.
    pub(super) fn of(
        row: ScreenerRow,
        exchange: ExchangeId,
        core: CoreId,
        usd: Option<f64>,
        min_volume: f64,
    ) -> Option<Self> {
        let label = MarketLabel {
            coin: row.coin,
            canonic: String::new(),
            quote: String::new(),
            contract: None,
        };
        let volume = Some(row.vol_24h * usd.unwrap_or(0.0))
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        if label.expiry().is_some() || volume < min_volume {
            return None;
        }
        Some(Self {
            id: MarketId::new(exchange, row.market),
            core,
            coin: label.display_coin().to_string(),
            identity: row.identity,
            volume,
            range_24h: row.d_24h,
            range_1h: row.d_1h,
            price: Some(row.ask).filter(|p| p.is_finite() && *p > 0.0),
        })
    }

    /// What `sort` ranks the market by, larger first; `None` for the order that reads levels.
    fn weight(&self, sort: SortBy) -> Option<f64> {
        match sort {
            SortBy::Level => None,
            SortBy::Volume => Some(self.volume),
            SortBy::Range24h => Some(self.range_24h),
            SortBy::Range1h => Some(self.range_1h),
        }
    }
}

/// What the scan of one market says about its levels. Where coins are picked by an event, only the
/// lines that show it count: a market without one has no distance.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Near {
    /// The distance to the nearest line of all, in ATRs.
    pub(super) distance: Option<f64>,
    /// Per timeframe judged, the nearest line that speaks for it (`TfRows::places`).
    pub(super) by_tf: Vec<(TfId, Option<f64>)>,
    /// Whether the market had the history to look for lines in, up to now.
    pub(super) judged: bool,
    /// Found by the ranking before this one, for a market that could not be read this time. It
    /// stands in for one failed read and goes no further.
    pub(super) held: bool,
}

/// The offers best first, and what is known of their levels.
#[derive(Clone, Debug, Default)]
pub(super) struct Ranking {
    pub(super) order: Vec<Candidate<MarketId, String>>,
    offers: HashMap<MarketId, Offer>,
    near: HashMap<MarketId, Near>,
    /// Whether the exchanges listed any market at all. An empty order without it is a listing that
    /// has not arrived, not a filter nothing passes.
    pub(super) listed: bool,
}

impl Ranking {
    /// Rank `offers` by `sort`. `near` holds the markets that were scanned: all of them for the
    /// order by level, at most the ones about to be shown for the others.
    ///
    /// A market whose level is not known comes after every one whose is, the most traded first —
    /// four-hour levels need two weeks of history, and a fresh installation has none for any coin:
    /// its grid shows the largest ones while their history is on its way.
    ///
    /// Args:
    ///     by_event: Coins are picked by an event, which `near` was scanned for: a market without a
    ///         distance shows none and is not ranked at all.
    pub(super) fn new(
        mut offers: Vec<Offer>,
        near: HashMap<MarketId, Near>,
        sort: SortBy,
        by_event: bool,
    ) -> Self {
        offers.sort_by(|a, b| {
            let by = |o: &Offer| o.weight(sort).unwrap_or(o.volume);
            by(b).total_cmp(&by(a)).then_with(|| a.id.cmp(&b.id))
        });
        let candidate = |offer: &Offer| Candidate {
            market: offer.id.clone(),
            coin: offer.identity.clone(),
            distance_atr: near.get(&offer.id).and_then(|n| n.distance),
        };
        let mut order: Vec<_> = offers
            .iter()
            .map(candidate)
            .filter(|c| !by_event || c.distance_atr.is_some())
            .collect();
        if sort == SortBy::Level {
            let (mut known, unknown): (Vec<_>, Vec<_>) =
                order.into_iter().partition(|c| c.distance_atr.is_some());
            sort_by_distance(&mut known);
            known.extend(unknown);
            order = known;
        }
        Self {
            order,
            offers: offers.into_iter().map(|o| (o.id.clone(), o)).collect(),
            near,
            listed: true,
        }
    }

    /// `of` markets, the best ranked first and those not ranked last.
    pub(super) fn best_first<T>(&self, mut of: Vec<(MarketId, T)>) -> Vec<T> {
        let places: HashMap<&MarketId, usize> = self
            .order
            .iter()
            .enumerate()
            .map(|(place, candidate)| (&candidate.market, place))
            .collect();
        of.sort_by_key(|(id, _)| places.get(id).copied().unwrap_or(usize::MAX));
        of.into_iter().map(|(_, of)| of).collect()
    }

    /// What this ranking itself found of the levels of `ids`, to be held over by the next one.
    pub(super) fn held_over(&self, ids: &[MarketId]) -> HashMap<MarketId, Near> {
        ids.iter()
            .filter_map(|id| Some((id, self.near.get(id).filter(|near| !near.held)?)))
            .map(|(id, near)| {
                let near = Near {
                    held: true,
                    ..near.clone()
                };
                (id.clone(), near)
            })
            .collect()
    }

    /// Other figures or other timeframes are judged from now on: what was found says nothing of
    /// them. The order stays until the next ranking, and so does every cell's timeframe under Auto.
    pub(super) fn forget_levels(&mut self) {
        self.near.clear();
    }

    pub(super) fn offer(&self, id: &MarketId) -> Option<&Offer> {
        self.offers.get(id)
    }

    /// Whether any market was there to choose from. An empty order with some is an event that has
    /// happened nowhere.
    pub(super) fn has_offers(&self) -> bool {
        !self.offers.is_empty()
    }

    /// Whether any market had the history to be judged by.
    pub(super) fn has_history(&self) -> bool {
        self.near.values().any(|near| near.judged)
    }

    /// What each of `cells` cells shows, and on which timeframe.
    ///
    /// Args:
    ///     held: What the cells show now, which they keep while it still ranks high enough
    ///         ([`fill_cells`]). Empty to start the grid over: the best coin in the first cell.
    ///     tf: The timeframe chosen for the grid.
    pub(super) fn lay_out(
        &self,
        held: &[Option<(MarketId, TfId)>],
        tf: CellTf,
        cells: usize,
    ) -> Vec<Option<(&Offer, TfId)>> {
        let shown: Vec<Option<MarketId>> = held
            .iter()
            .map(|held| held.as_ref().map(|(id, _)| id.clone()))
            .collect();
        fill_cells(&self.order, &shown, cells)
            .into_iter()
            .enumerate()
            .map(|(cell, pick)| {
                let offer = self.offer(&self.order[pick?].market)?;
                let held_tf = held
                    .get(cell)
                    .and_then(Option::as_ref)
                    .filter(|(id, _)| *id == offer.id)
                    .map(|(_, tf)| *tf);
                Some((offer, self.tf(&offer.id, tf, held_tf)))
            })
            .collect()
    }

    /// The timeframe `id` is shown on: the chosen one, or under Auto the one its level is nearest
    /// on, `held` keeping its place against a slightly nearer one. Fifteen minutes for a market
    /// nothing is known of: the timeframe a fresh installation has the most history for.
    pub(super) fn tf(&self, id: &MarketId, tf: CellTf, held: Option<TfId>) -> TfId {
        match tf {
            CellTf::One(tf) => tf,
            CellTf::Auto => {
                let by_tf = self.near.get(id).map_or(&[][..], |n| &n.by_tf);
                nearest_tf(by_tf, held).unwrap_or(TfId::M15)
            }
        }
    }
}

/// The offers of the `coins` most volatile coins, by the range of the last 24 hours; all of them for
/// zero.
///
/// Counted in coins, like the places of the grid: a coin that is in keeps every listing, and which
/// one is shown stays the order's to say. Its range is the widest of them. Of two alike the first by
/// name is in, so the same market data always gives the same coins.
pub(super) fn most_volatile(mut offers: Vec<Offer>, coins: usize) -> Vec<Offer> {
    if coins == 0 {
        return offers;
    }
    let mut ranges: HashMap<String, f64> = HashMap::new();
    for offer in &offers {
        let range = Some(offer.range_24h)
            .filter(|r| r.is_finite())
            .unwrap_or(0.0);
        let widest = ranges.entry(offer.identity.clone()).or_insert(range);
        *widest = widest.max(range);
    }
    let mut ranked: Vec<_> = ranges.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let chosen: HashSet<String> = ranked
        .into_iter()
        .take(coins)
        .map(|(coin, _)| coin)
        .collect();
    offers.retain(|offer| chosen.contains(&offer.identity));
    offers
}

/// The most coins whose history is topped up for the ranking, however many it chooses from: each is
/// on several exchanges and asked for once per kind its rows are made of, four as shipped.
const TOP_UP_COINS: usize = 100;

/// The markets among `offers` whose missing history is asked for: those of the most volatile coins
/// chosen from, up to [`TOP_UP_COINS`] — and none when all coins are, which are thousands.
///
/// Args:
///     offers: What is left of the listing under `prefs`.
pub(super) fn to_top_up(offers: &[Offer], prefs: &Prefs) -> HashSet<MarketId> {
    let offers = match prefs.most_volatile {
        0 => return HashSet::new(),
        coins => most_volatile(offers.to_vec(), coins.min(TOP_UP_COINS)),
    };
    offers.into_iter().map(|offer| offer.id).collect()
}

/// The offers whose levels have to be read before they are ranked and shown as `prefs` say: all of
/// them for the order by level and where coins are picked by an event; otherwise only those that can
/// end up on the grid — `shown` are there now — and only when a timeframe has to be found for each.
pub(super) fn to_scan(offers: &[Offer], prefs: &Prefs, shown: &[MarketId]) -> Vec<Offer> {
    if prefs.sort == SortBy::Level || prefs.event.is_some() {
        return offers.to_vec();
    }
    if prefs.tf != CellTf::Auto {
        return Vec::new();
    }
    let cells = prefs.grid.cells();
    let ranking = Ranking::new(offers.to_vec(), HashMap::new(), prefs.sort, false);
    // Two places per cell: a coin on two exchanges takes two of them and one cell.
    let ahead = ranking.order.iter().take(2 * cells).map(|c| &c.market);
    let mut seen = HashSet::new();
    ahead
        .chain(shown)
        .filter(|id| seen.insert(*id))
        .filter_map(|id| ranking.offer(id).cloned())
        .collect()
}

#[cfg(test)]
mod tests;
