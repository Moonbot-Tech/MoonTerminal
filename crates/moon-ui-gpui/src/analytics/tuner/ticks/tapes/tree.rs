//! The list as a tree of two levels: a coin of an exchange, and in it the stretches of its tape
//! inside the period.
//!
//! The tree is how the page is read; the calculation knows nothing of it and stays by stretch,
//! strategy and settings. What it decides is which stretches are listed (the filters), which of them
//! are played (the boxes), in what order the coins stand, and which rows are left out after a count:
//! a stretch nobody entered on is hidden with the last count, stays checked, and is played again by
//! the next one, since another V1 may enter there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use moon_backtest::tuner::tapes::TapeKey;
use moon_core::config::ExchangePick;
use moon_core::db::tuner::ticks::tapes::Badge;
use moon_core::symbol::coin_match_key;
use moon_ui::MoonVirtualListScrollHandle;

use super::state::{Listed, Made, TapesState};

/// A market of an exchange: what a coin's row is of.
pub(super) type CoinKey = (Arc<str>, Arc<str>);

/// Where a stretch begins: its exchange, market and first moment.
pub(super) type Start = (Arc<str>, Arc<str>, i64);

pub(super) fn coin_of(key: &TapeKey) -> CoinKey {
    (Arc::clone(&key.exchange_key), Arc::clone(&key.market))
}

pub(super) fn start_of(key: &TapeKey) -> Start {
    let (exchange, market) = coin_of(key);
    (exchange, market, key.from_ms)
}

/// Exchanges the user picked in place of the ones the list is of by itself ([`TapesState::own`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Venues {
    pub(super) picked: BTreeSet<Arc<str>>,
    /// The ones the list was of by itself then.
    pub(super) beside: BTreeSet<Arc<str>>,
}

/// The filters over the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Filter {
    /// The kinds of strategy that fired on the stretch; empty is any.
    pub(super) kinds: BTreeSet<u8>,
    /// The exchanges the user picked last, in force or not ([`TapesState::picked`]).
    pub(super) exchanges: Option<Venues>,
    /// Those of the chosen saved set, whose own they are whatever is selected.
    pub(super) of_set: Option<BTreeSet<Arc<str>>>,
    pub(super) coin: String,
    /// Only the stretches a run has every candle it looks back on for.
    pub(super) whole: bool,
}

/// What is not played although it is listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Off {
    /// Whole coins: a stretch that comes to one later is off too.
    pub(super) coins: HashSet<CoinKey>,
    /// Stretches of the others, by where they begin: a tape still being written is the same one
    /// when it has grown.
    pub(super) stretches: HashSet<Start>,
}

/// A row the user points at, whatever the list does around it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Picked {
    Coin(CoinKey),
    Stretch(TapeKey),
}

/// How a click picks: this row alone, one more or one less, or everything up to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pick {
    One,
    Toggle,
    Range,
}

/// The highlighted rows. They have nothing to do with the boxes: a box says "is played", a
/// highlight "something is to be done with it".
#[derive(Clone, Debug, Default)]
pub(super) struct Selection {
    pub(super) rows: HashSet<Picked>,
    /// The last one clicked, which the chart under the list shows.
    pub(super) last: Option<Picked>,
    /// Where a range begins.
    anchor: Option<Picked>,
}

/// Which candles a run over a stretch looks back on are held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LookBack {
    /// The coin's own, for the 25 hours before.
    pub(super) coin: bool,
    /// BTC's, for as long and along the tape.
    pub(super) btc: bool,
}

impl LookBack {
    pub(super) fn is_whole(self) -> bool {
        self.coin && self.btc
    }
}

/// What the user did to the tree.
#[derive(Default)]
pub(super) struct TreeState {
    pub(super) filter: Filter,
    pub(super) off: Off,
    sort: Option<(String, bool)>,
    open: HashSet<CoinKey>,
    pub(super) selection: Selection,
    /// The stretches of the last count that nobody entered on.
    pub(super) idle: HashSet<TapeKey>,
    /// Whether they are shown all the same: everywhere, or in some coins.
    show_idle: bool,
    show_idle_in: HashSet<CoinKey>,
    pub(super) scroll: MoonVirtualListScrollHandle,
    /// What each tape of the store has of the candles before it, as far as it is known.
    pub(super) fives: HashMap<Start, LookBack>,
}

/// One coin with its stretches, as listed.
#[derive(Clone, Debug)]
pub(super) struct Ticker {
    pub(super) key: CoinKey,
    pub(super) coin: Arc<str>,
    /// Its stretches by their places in the list, latest first.
    pub(super) at: Vec<usize>,
    /// How many of them the store still holds.
    pub(super) held: usize,
    /// How many of those are checked, and how many are idle.
    pub(super) checked: usize,
    pub(super) idle: usize,
    /// How much of the period they cover, milliseconds.
    pub(super) covered_ms: i64,
    /// How many have the whole look-back, of how many it is known of; those that go
    /// without the candles from before the coin's listing alone are not among them.
    pub(super) fives: (usize, usize),
    /// How many those are, and when it came, Unix ms.
    pub(super) fresh: Option<(usize, i64)>,
    /// What traded there in life, and how many trades that was.
    pub(super) badges: Vec<Badge>,
    pub(super) trades: usize,
    /// The stretches its figures are of: the checked ones, or all of them when none is.
    pub(super) counted: Vec<usize>,
    /// What the strategies made on those, as they stand and as V1.
    pub(super) made: [Option<Made>; 2],
}

/// One row on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    /// A coin, by its place in [`Shown::tickers`].
    Coin(usize),
    /// A stretch of that coin, by its place in the list.
    Stretch(usize, usize),
    /// How many stretches of that coin are hidden.
    Rest(usize),
}

/// The list as it stands on screen, worked out once per change of anything it depends on.
#[derive(Debug, Default)]
pub(super) struct Shown {
    /// The rows, top to bottom.
    pub(super) rows: Vec<Row>,
    /// The coins that are on screen, as sorted.
    pub(super) tickers: Vec<Ticker>,
    /// The stretches the filters leave, hidden ones among them, in the list's order.
    pub(super) order: Vec<usize>,
    /// The checked ones of them: the tapes that are played.
    pub(super) played: Vec<usize>,
    /// How many runs they are: a tape is run once per strategy that plays on it.
    pub(super) runs: usize,
    /// The played tapes with the trades known by them, which tell the costs, as one number.
    pub(super) sig: u64,
    /// How many coins the filters leave, and how many of them are played.
    pub(super) coins: usize,
    pub(super) coins_played: usize,
    /// How many coins nobody entered on, shown or not.
    pub(super) coins_idle: usize,
    /// The exchanges on the list, with their coins.
    pub(super) exchanges: Vec<(Arc<str>, usize)>,
    /// The kinds that fired on the tapes of the exchanges shown, with their coins.
    pub(super) kinds: Vec<(u8, usize)>,
}

impl Shown {
    /// A row as something to point at; `None` for the one that says how many are hidden.
    pub(super) fn picked_at(&self, listed: &Listed, row: usize) -> Option<Picked> {
        match *self.rows.get(row)? {
            Row::Coin(place) => Some(Picked::Coin(self.tickers[place].key.clone())),
            Row::Stretch(_, at) => Some(Picked::Stretch(listed.keys[at].clone())),
            Row::Rest(_) => None,
        }
    }

    /// Where on screen a row is.
    pub(super) fn place_of(&self, listed: &Listed, picked: &Picked) -> Option<usize> {
        (0..self.rows.len()).find(|&row| self.picked_at(listed, row).as_ref() == Some(picked))
    }
}

/// The sort keys of the list.
pub(super) const SORT_COIN: &str = "coin";
pub(super) const SORT_EXCHANGE: &str = "exchange";
pub(super) const SORT_HELD: &str = "held";
pub(super) const SORT_FIVES: &str = "fives";
pub(super) const SORT_FIRED: &str = "fired";
pub(super) const SORT_NOW: &str = "now";
pub(super) const SORT_V1: &str = "v1";

/// Sort the coins. They come by their latest stretch, and coins equal under the key stay so.
fn sort(tickers: &mut [Ticker], sort: &Option<(String, bool)>) {
    let Some((key, descending)) = sort else {
        return;
    };
    let figure = |ticker: &Ticker| -> Option<f64> {
        let made = |side: usize| {
            let made = ticker.made[side].as_ref().filter(|made| made.closed > 0);
            made.map(|made| made.sum)
        };
        match key.as_str() {
            SORT_HELD => Some(ticker.covered_ms as f64),
            SORT_FIVES => {
                (ticker.fives.1 > 0).then(|| ticker.fives.0 as f64 / ticker.fives.1 as f64)
            }
            SORT_FIRED => Some(ticker.trades as f64),
            SORT_NOW => made(0),
            _ => made(1),
        }
    };
    let turn = |order: std::cmp::Ordering| {
        if *descending { order.reverse() } else { order }
    };
    match key.as_str() {
        SORT_COIN => tickers.sort_by(|a, b| turn(a.coin.cmp(&b.coin))),
        SORT_EXCHANGE => tickers.sort_by(|a, b| turn(a.key.0.cmp(&b.key.0))),
        _ => tickers.sort_by(|a, b| match (figure(a), figure(b)) {
            (Some(a), Some(b)) => turn(a.total_cmp(&b)),
            // A coin with no figure is last whichever way they run.
            (a, b) => b.is_some().cmp(&a.is_some()),
        }),
    }
}

impl TreeState {
    pub(super) fn sort(&self) -> &Option<(String, bool)> {
        &self.sort
    }

    pub(super) fn is_open(&self, coin: &CoinKey) -> bool {
        self.open.contains(coin)
    }

    /// Whether the idle stretches are shown everywhere.
    pub(super) fn shows_idle(&self) -> bool {
        self.show_idle
    }

    /// The rows of the coins, those of an open one under it.
    fn rows(&self, tickers: &[Ticker], listed: &Listed) -> Vec<Row> {
        let mut rows = Vec::with_capacity(tickers.len());
        for (place, ticker) in tickers.iter().enumerate() {
            rows.push(Row::Coin(place));
            if !self.is_open(&ticker.key) {
                continue;
            }
            let all = self.show_idle || self.show_idle_in.contains(&ticker.key);
            let seen = |&&at: &&usize| all || !self.idle.contains(&listed.keys[at]);
            rows.extend((ticker.at.iter().filter(seen)).map(|&at| Row::Stretch(place, at)));
            if !all && ticker.idle > 0 {
                rows.push(Row::Rest(place));
            }
        }
        rows
    }
}

impl TapesState {
    pub(super) fn filter(&self) -> &Filter {
        &self.tree.filter
    }

    /// Change the filters. The tapes they leave out are not played.
    pub(super) fn set_filter(&mut self, change: impl FnOnce(&mut Filter)) {
        change(&mut self.tree.filter);
        self.touch();
    }

    pub(super) fn sort_by(&mut self, key: &str) {
        super::super::super::toggle_sort_key(&mut self.tree.sort, key);
        self.touch();
    }

    /// Open a coin or fold it.
    pub(super) fn set_open(&mut self, coin: &CoinKey, open: bool) {
        if open {
            self.tree.open.insert(coin.clone());
        } else {
            self.tree.open.remove(coin);
        }
        let previous = self.rev;
        self.touch();
        // Expanding a coin only changes rows. Other owners keep their previous view.
        if let Some((rev, shown)) = self.shown.get_mut()
            && *rev == previous
            && let Some(shown) = Arc::get_mut(shown)
            && let Some(listed) = self.listed.data()
        {
            shown.rows = self.tree.rows(&shown.tickers, listed);
            *rev = self.rev;
        }
    }

    /// Show the stretches nobody entered on, or hide them again.
    pub(super) fn set_idle_shown(&mut self, shown: bool) {
        self.tree.show_idle = shown;
        self.tree.show_idle_in.clear();
        self.touch();
    }

    /// Show those of one coin.
    pub(super) fn show_idle_of(&mut self, coin: &CoinKey) {
        self.tree.show_idle_in.insert(coin.clone());
        self.touch();
    }

    /// A count is over: hide what nobody entered on. A stretch it did not finish, or could not run,
    /// is not hidden; one it did not play stays as the count before left it.
    ///
    /// Args:
    ///     played: The stretches it was over.
    ///     sigs: The settings it was made under ([`Self::sigs`]).
    ///     sides: How many columns it had.
    pub(super) fn hide_idle(&mut self, played: &[TapeKey], sigs: &[[u64; 2]], sides: usize) {
        let home = self.home();
        for key in played {
            let pairs = self.pairs(key).unwrap_or_default();
            let quiet = |play: usize, side: usize| {
                let cell = pairs.get(play).and_then(|pair| pair[side].as_ref());
                let sig = sigs.get(play).map(|sigs| sigs[side]);
                cell.filter(|cell| Some(cell.sig) == sig)
                    .is_some_and(|cell| {
                        (cell.answer.as_ref().as_ref()).is_ok_and(|answer| answer.trades.is_empty())
                    })
            };
            let nobody = (self.plays_on(&key.exchange_key, &home))
                .all(|play| (0..sides).all(|side| quiet(play, side)));
            if nobody {
                self.tree.idle.insert(key.clone());
            } else {
                self.tree.idle.remove(key);
            }
        }
        self.tree.show_idle_in.clear();
        self.touch();
    }

    /// The exchanges the strategies are at home on.
    pub(super) fn home(&self) -> BTreeSet<Arc<str>> {
        (self.plays.iter())
            .filter_map(|play| play.exchange.clone())
            .collect()
    }

    /// The exchanges the list is of by itself: the strategies' own, or those of the cores the window
    /// is filtered to while no strategy is selected. Empty where nothing names one.
    pub(super) fn own(&self) -> BTreeSet<Arc<str>> {
        if self.plays.is_empty() {
            self.scope.clone()
        } else {
            self.home()
        }
    }

    /// The exchanges the user picked, where the pick is in force. One made beside other exchanges
    /// than the list is of now is no word on these and waits, as it does under a saved set; where no
    /// strategy and no core is picked it is the only word there is.
    fn by_hand(&self, own: &BTreeSet<Arc<str>>) -> Option<&Venues> {
        let nothing = self.plays.is_empty() && self.scope.is_empty() && self.unnamed.is_empty();
        let stands = |venues: &&Venues| nothing || venues.beside == *own;
        let hand = self.tree.filter.exchanges.as_ref().filter(stands);
        hand.filter(|_| !self.sets.is_set())
    }

    /// The exchanges listed in place of the list's own: the chosen set's, or the user's.
    pub(super) fn picked(&self, own: &BTreeSet<Arc<str>>) -> Option<&BTreeSet<Arc<str>>> {
        if self.sets.is_set() {
            return self.tree.filter.of_set.as_ref();
        }
        self.by_hand(own).map(|venues| &venues.picked)
    }

    /// Whether tapes of an exchange are listed: the user's pick, else the list's own; every one
    /// while nothing says which.
    /// A collection is listed whole: its stretches were picked one by one.
    pub(super) fn exchange_shown(&self, exchange: &str, own: &BTreeSet<Arc<str>>) -> bool {
        self.exchange_under(self.picked(own), exchange, own)
    }

    /// [`Self::exchange_shown`] under a pick of exchanges.
    fn exchange_under(
        &self,
        pick: Option<&BTreeSet<Arc<str>>>,
        exchange: &str,
        own: &BTreeSet<Arc<str>>,
    ) -> bool {
        match pick {
            Some(picked) => picked.contains(exchange),
            None if self.collection().is_some() => true,
            None => own.is_empty() || own.contains(exchange),
        }
    }

    /// The filters that bring rows back to an emptied list: none at all, or the user's exchanges
    /// alone where the list's own have no tape. `None` where no tape would come back. A pick that is
    /// not in force took nothing off the list, and stays.
    pub(super) fn reset_filter(&self) -> Option<Filter> {
        let (own, shown) = (self.own(), self.shown());
        let brings = |pick: Option<&BTreeSet<Arc<str>>>| {
            (shown.exchanges.iter()).any(|(exchange, _)| self.exchange_under(pick, exchange, &own))
        };
        let picked = self.picked(&own);
        let own_ones = brings(None);
        (own_ones || brings(picked)).then(|| {
            let filter = &self.tree.filter;
            let hand = filter.exchanges.clone();
            Filter {
                exchanges: hand.filter(|_| !own_ones || self.by_hand(&own).is_none()),
                of_set: filter.of_set.clone().filter(|_| !own_ones),
                ..Filter::default()
            }
        })
    }

    /// Pick an exchange or let it go. What was shown by itself stays with the first pick.
    pub(super) fn toggle_exchange(&mut self, exchange: &Arc<str>) {
        let (own, listed) = (self.own(), self.shown());
        let shown = |(known, _): &(Arc<str>, usize)| {
            (self.exchange_shown(known, &own)).then(|| Arc::clone(known))
        };
        let mut picked = match self.picked(&own) {
            // One of them may have no tape in the period, and is still picked.
            Some(picked) => picked.clone(),
            None => listed.exchanges.iter().filter_map(shown).collect(),
        };
        if !picked.remove(exchange) {
            picked.insert(Arc::clone(exchange));
        }
        let is_set = self.sets.is_set();
        self.set_filter(|filter| {
            if is_set {
                filter.of_set = Some(picked);
            } else {
                let beside = own;
                filter.exchanges = Some(Venues { picked, beside });
            }
        });
    }

    /// The user's pick of exchanges as the layout keeps it, in force or not.
    pub(in crate::analytics::tuner::ticks) fn saved_exchanges(&self) -> Option<ExchangePick> {
        let venues = self.tree.filter.exchanges.as_ref()?;
        let names = |of: &BTreeSet<Arc<str>>| of.iter().map(|of| of.to_string()).collect();
        Some(ExchangePick {
            picked: names(&venues.picked),
            beside: names(&venues.beside),
        })
    }

    /// Take the pick the layout kept.
    pub(in crate::analytics::tuner::ticks) fn restore_exchanges(
        &mut self,
        saved: Option<&ExchangePick>,
    ) {
        let keys = |of: &[String]| of.iter().map(|of| of.as_str().into()).collect();
        self.set_filter(|filter| {
            filter.exchanges = saved.map(|saved| Venues {
                picked: keys(&saved.picked),
                beside: keys(&saved.beside),
            });
        });
    }

    /// The strategies that play on a tape, by their place: each on its own exchange, and all of them
    /// on one that is home to none, which only the user's pick brings here.
    pub(super) fn plays_on<'a>(
        &'a self,
        exchange: &'a str,
        home: &'a BTreeSet<Arc<str>>,
    ) -> impl Iterator<Item = usize> + 'a {
        let foreign = !home.contains(exchange);
        (self.plays.iter().enumerate())
            .filter(move |(_, play)| foreign || play.exchange.as_deref() == Some(exchange))
            .map(|(at, _)| at)
    }

    /// Highlight rows. The one clicked is the last one, except that a row let go is not.
    pub(super) fn pick(&mut self, picked: Picked, how: Pick) {
        let Some(listed) = self.data().cloned() else {
            return;
        };
        let shown = self.shown();
        let selection = &mut self.tree.selection;
        match how {
            Pick::Toggle if selection.rows.remove(&picked) => {
                // The chart stays with what is still highlighted, when anything is.
                if selection.last.as_ref() == Some(&picked) && !selection.rows.is_empty() {
                    selection.last = selection.rows.iter().next().cloned();
                }
                selection.anchor = Some(picked);
                return;
            }
            Pick::Toggle => {
                selection.rows.insert(picked.clone());
                selection.anchor = Some(picked.clone());
            }
            Pick::Range => {
                let from = selection.anchor.as_ref();
                let from = from.and_then(|anchor| shown.place_of(&listed, anchor));
                let to = shown.place_of(&listed, &picked);
                if let (Some(from), Some(to)) = (from, to) {
                    selection.rows = (from.min(to)..=from.max(to))
                        .filter_map(|row| shown.picked_at(&listed, row))
                        .collect();
                } else {
                    selection.rows = [picked.clone()].into();
                    selection.anchor = Some(picked.clone());
                }
            }
            Pick::One => {
                selection.rows = [picked.clone()].into();
                selection.anchor = Some(picked.clone());
            }
        }
        selection.last = Some(picked);
    }

    /// The stretches the user means when something is to be done with a part of the list, by their
    /// places: those highlighted when more than one row is, a coin standing for every stretch of it
    /// the filters leave; else the checked ones. In the list's order, each once.
    pub(super) fn meant_places(&self) -> impl Iterator<Item = usize> + '_ {
        let rows = &self.tree.selection.rows;
        self.places_of((rows.len() > 1).then_some(rows))
    }

    /// The stretches of some rows, or the checked ones where no rows are named.
    fn places_of<'a>(
        &'a self,
        rows: Option<&'a HashSet<Picked>>,
    ) -> impl Iterator<Item = usize> + 'a {
        let named = || rows.into_iter().flatten();
        let coins: HashSet<&CoinKey> = named()
            .filter_map(|row| match row {
                Picked::Coin(coin) => Some(coin),
                Picked::Stretch(_) => None,
            })
            .collect();
        let stretches: HashSet<&TapeKey> = named()
            .filter_map(|row| match row {
                Picked::Stretch(key) => Some(key),
                Picked::Coin(_) => None,
            })
            .collect();
        let shown = self.shown();
        let is_meant = move |listed: &Listed, at: usize| {
            let key = &listed.keys[at];
            if rows.is_some() {
                stretches.contains(key) || coins.contains(&coin_of(key))
            } else {
                !listed.is_gone(at) && self.is_checked(key)
            }
        };
        let listed = self.data();
        (0..shown.order.len())
            .map(move |place| shown.order[place])
            .filter(move |&at| listed.is_some_and(|listed| is_meant(listed, at)))
    }

    /// [`Self::meant_places`] by exchange, market and both ends.
    pub(super) fn meant(&self) -> Vec<TapeKey> {
        self.keys_at(self.meant_places())
    }

    /// The same for something asked of a row itself, by its menu: the highlighted rows when it is one
    /// of them, however many there are, else the row alone.
    pub(super) fn meant_by(&self, row: &Picked) -> Vec<TapeKey> {
        let rows = &self.tree.selection.rows;
        if rows.contains(row) {
            return self.keys_at(self.places_of(Some(rows)));
        }
        let alone = HashSet::from([row.clone()]);
        self.keys_at(self.places_of(Some(&alone)))
    }

    fn keys_at(&self, places: impl Iterator<Item = usize>) -> Vec<TapeKey> {
        let listed = self.data();
        places
            .filter_map(|at| Some(listed?.keys[at].clone()))
            .collect()
    }

    /// What is held of the candles a run over a stretch looks back on; `None` while it is not known.
    /// A part of a tape is run up to from the tape's own beginning.
    pub(super) fn look_back(&self, listed: &Listed, at: usize) -> Option<LookBack> {
        let tape = start_of(&super::state::key_of(&listed.list.tapes[at]));
        self.tree.fives.get(&tape).copied()
    }

    /// When the coin of a stretch came to its exchange, Unix ms, where the candles from before that
    /// are all a run over the stretch goes without.
    pub(super) fn new_since(&self, listed: &Listed, at: usize) -> Option<i64> {
        let tape = start_of(&super::state::key_of(&listed.list.tapes[at]));
        self.fives.new_since(&tape)
    }

    pub(super) fn is_checked(&self, key: &TapeKey) -> bool {
        !self.tree.off.coins.contains(&coin_of(key))
            && !self.tree.off.stretches.contains(&start_of(key))
    }

    /// Check or uncheck stretches. A coin that was off as a whole and gets one of them back keeps
    /// the others off.
    pub(super) fn check<'a>(&mut self, keys: impl Iterator<Item = &'a TapeKey>, on: bool) {
        let listed = self.data().cloned();
        let off = &mut self.tree.off;
        for key in keys {
            if !on {
                off.stretches.insert(start_of(key));
                continue;
            }
            let coin = coin_of(key);
            if off.coins.remove(&coin) {
                let all = listed.iter().flat_map(|listed| &listed.keys);
                off.stretches
                    .extend(all.filter(|of| coin_of(of) == coin).map(start_of));
            }
            off.stretches.remove(&start_of(key));
        }
        self.touch();
    }

    /// Check or uncheck whole coins, with whatever comes to them later.
    pub(super) fn check_coins<'a>(&mut self, coins: impl Iterator<Item = &'a CoinKey>, on: bool) {
        let coins: HashSet<CoinKey> = coins.cloned().collect();
        let off = &mut self.tree.off;
        off.stretches.retain(|(exchange, market, _)| {
            !coins.contains(&(Arc::clone(exchange), Arc::clone(market)))
        });
        if on {
            off.coins.retain(|coin| !coins.contains(coin));
        } else {
            off.coins.extend(coins);
        }
        self.touch();
    }

    /// The list as it stands.
    pub(super) fn shown(&self) -> Arc<Shown> {
        if let Some((rev, shown)) = &*self.shown.borrow()
            && *rev == self.rev
        {
            return Arc::clone(shown);
        }
        let shown = Arc::new(self.work_out());
        *self.shown.borrow_mut() = Some((self.rev, Arc::clone(&shown)));
        shown
    }

    fn work_out(&self) -> Shown {
        let Some(listed) = self.data() else {
            return Shown::default();
        };
        let (home, own) = (self.home(), self.own());
        let coin = coin_match_key(&self.tree.filter.coin);
        let mut exchanges: BTreeMap<&Arc<str>, HashSet<&str>> = BTreeMap::new();
        let mut kinds: BTreeMap<u8, HashSet<(&str, &str)>> = BTreeMap::new();
        let mut order = Vec::new();
        for (at, tape) in listed.list.tapes.iter().enumerate() {
            let (exchange, market) = (&tape.exchange_key, &*tape.market);
            exchanges.entry(exchange).or_default().insert(market);
            if !self.exchange_shown(exchange, &own) {
                continue;
            }
            let fired = || listed.badges[at].iter().map(|badge| badge.kind);
            for kind in fired() {
                kinds.entry(kind).or_default().insert((exchange, market));
            }
            let wanted = &self.tree.filter.kinds;
            let kept = (wanted.is_empty() || fired().any(|kind| wanted.contains(&kind)))
                && (coin.is_empty() || coin_match_key(&tape.coin).contains(&coin))
                && (!self.tree.filter.whole
                    || self.look_back(listed, at).is_some_and(LookBack::is_whole));
            if kept {
                order.push(at);
            }
        }
        let played: Vec<usize> = (order.iter().copied())
            .filter(|&at| !listed.is_gone(at) && self.is_checked(&listed.keys[at]))
            .collect();
        let mut hasher = DefaultHasher::new();
        listed.costs.hash(&mut hasher);
        for &at in &played {
            listed.keys[at].hash(&mut hasher);
        }
        let runs = (played.iter())
            .map(|&at| self.plays_on(&listed.keys[at].exchange_key, &home).count())
            .sum();
        let mut tickers = self.tickers(listed, &order);
        let coins = tickers.len();
        let coins_played = tickers.iter().filter(|coin| coin.checked > 0).count();
        let nobody = |ticker: &Ticker| ticker.idle == ticker.at.len();
        let coins_idle = tickers.iter().filter(|ticker| nobody(ticker)).count();
        if !self.tree.show_idle {
            tickers.retain(|ticker| !nobody(ticker));
        }
        sort(&mut tickers, &self.tree.sort);
        let mut kinds: Vec<(u8, usize)> = (kinds.into_iter())
            .map(|(kind, coins)| (kind, coins.len()))
            .collect();
        kinds.sort_by_key(|&(kind, coins)| (std::cmp::Reverse(coins), kind));
        Shown {
            rows: self.tree.rows(&tickers, listed),
            tickers,
            order,
            played,
            runs,
            sig: hasher.finish(),
            coins,
            coins_played,
            coins_idle,
            exchanges: (exchanges.into_iter())
                .map(|(exchange, coins)| (Arc::clone(exchange), coins.len()))
                .collect(),
            kinds,
        }
    }

    /// The coins of the stretches `order`, by their latest one.
    fn tickers(&self, listed: &Listed, order: &[usize]) -> Vec<Ticker> {
        let mut places: HashMap<CoinKey, usize> = HashMap::new();
        let mut members: Vec<Vec<usize>> = Vec::new();
        for &at in order {
            let place = *(places.entry(coin_of(&listed.keys[at]))).or_insert(members.len());
            if place == members.len() {
                members.push(Vec::new());
            }
            members[place].push(at);
        }
        let of = |at: Vec<usize>| {
            let held = || at.iter().copied().filter(|&at| !listed.is_gone(at));
            let count = |test: &dyn Fn(&TapeKey) -> bool| {
                held().filter(|&at| test(&listed.keys[at])).count()
            };
            let since: Vec<i64> = (at.iter())
                .filter_map(|&at| self.new_since(listed, at))
                .collect();
            let known: Vec<LookBack> = (at.iter())
                .filter(|&&at| self.new_since(listed, at).is_none())
                .filter_map(|&at| self.look_back(listed, at))
                .collect();
            // A trade that entered on one stretch and closed on another is one trade.
            let mut marks: Vec<usize> = (at.iter())
                .flat_map(|&at| listed.list.tapes[at].marks.iter().copied())
                .collect();
            marks.sort_unstable();
            marks.dedup();
            // A coin's figure is of what is played of it, as the totals are; one that is off keeps
            // what it was counted at.
            let checked = count(&|key| self.is_checked(key));
            let counted: Vec<usize> = (at.iter().copied())
                .filter(|&at| checked == 0 || self.is_checked(&listed.keys[at]))
                .collect();
            let made = |side: usize| {
                let pairs = (counted.iter()).filter_map(|&at| self.pairs(&listed.keys[at]));
                let cells = pairs.flatten().filter_map(|pair| pair[side].as_ref());
                Made::of(cells, self.percent)
            };
            Ticker {
                key: coin_of(&listed.keys[at[0]]),
                coin: Arc::clone(&listed.list.tapes[at[0]].coin),
                checked,
                idle: count(&|key| self.tree.idle.contains(key)),
                held: held().count(),
                covered_ms: held().map(|at| listed.covered_ms(at)).sum(),
                fives: (
                    known.iter().filter(|held| held.is_whole()).count(),
                    known.len(),
                ),
                fresh: since.first().map(|&ms| (since.len(), ms)),
                trades: marks.len(),
                badges: listed.list.badges_of(marks),
                made: [made(0), made(1)],
                counted,
                at,
            }
        };
        members.into_iter().map(of).collect()
    }

    /// The list was read again: a highlighted row that is not on it any more is no longer one.
    pub(super) fn drop_gone_picks(&mut self) {
        let Some(listed) = self.data().cloned() else {
            return;
        };
        let keys: HashSet<&TapeKey> = listed.keys.iter().collect();
        let coins: HashSet<CoinKey> = listed.keys.iter().map(coin_of).collect();
        let there = |picked: &Picked| match picked {
            Picked::Stretch(key) => keys.contains(key),
            Picked::Coin(coin) => coins.contains(coin),
        };
        let selection = &mut self.tree.selection;
        selection.rows.retain(&there);
        for one in [&mut selection.last, &mut selection.anchor] {
            *one = one.take().filter(&there);
        }
    }
}

#[cfg(test)]
mod tests;
