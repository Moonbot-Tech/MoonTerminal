//! What every run over the tapes is made of: the library, the tapes with the trades on them, the
//! selected strategies, and what the terminal keeps beside the prints. A count, a search, a picture
//! and the check against the real trades take one [`Ground`], so that they answer of the same run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::Context;
use moon_backtest::library::Library;
use moon_backtest::tuner::input::tells_ticker;
use moon_backtest::tuner::tapes::{CoreTerms, TapeKey};
use moon_backtest::tuner::{
    History, Missing, Profile, TapeBacktest, TapeInputs, TapeRun, TapeTask,
};
use moon_core::automation::candles::venue_of_key;
use moon_core::db::tuner::ticks::tapes::{
    Tape, TapeFacts, Unheld, prints_of, round_trip_ms, worth_of,
};
use moon_core::feed::types::Tick;
use moon_core::market::MarketDataSource;
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_core::session::CoreId;

use super::super::axis::TicksAxis;
use super::super::lags;
use super::state::{Listed, Play, key_of};
use crate::analytics::AnalyticsView;

/// Why a run has no prints, as the library's side tells it.
fn unheld(why: Unheld) -> Missing {
    match why {
        Unheld::Silent => Missing::Candles,
        Unheld::Gone => Missing::WholeTape,
        Unheld::NoContractSize => Missing::ContractSize,
    }
}

/// One tape for one strategy, by their places.
#[derive(Clone, Debug)]
pub(super) struct Placed {
    pub(super) task: TapeTask,
    pub(super) tape: usize,
    pub(super) play: usize,
}

/// What a contract of each market is worth, asked once per market of a run or of a saved file.
pub(super) struct Worths {
    source: MarketDataSource,
    /// The connected core that speaks for each exchange.
    cores: HashMap<Arc<str>, CoreId>,
    known: Mutex<HashMap<(String, String), TickValue>>,
}

impl Worths {
    /// Of a market: by its exchange's core, or else by its own tapes. Blocks, the other tapes of the
    /// run too while a market is read: off the UI thread only.
    pub(super) fn of(&self, exchange: &str, market: &str) -> Result<TickValue, Missing> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (exchange.to_owned(), market.to_owned());
        if let Some(&worth) = known.get(&key) {
            return Ok(worth);
        }
        let told = (self.cores.get(exchange)).map_or(TickValue::Unknown, |&core| {
            self.source.replay_tick_value(core, market)
        });
        let worth = worth_of(exchange, market, told).map_err(unheld)?;
        known.insert(key, worth);
        Ok(worth)
    }
}

#[derive(Clone)]
pub(super) struct Ground {
    pub(super) library: Library,
    pub(super) listed: Arc<Listed>,
    pub(super) plays: Arc<[Play]>,
    /// The candles before a tape; `None` where the terminal keeps none.
    pub(super) klines: Option<KlineCache>,
    /// BTC's market on each exchange.
    pub(super) btc: HashMap<Arc<str>, String>,
    /// The cores' ways to the exchange and back, milliseconds, as far as they were looked up.
    pub(super) round_trips: HashMap<u64, Option<f64>>,
    /// What a contract is worth on the markets whose public route counts contracts.
    worths: Arc<Worths>,
    /// Whether results are told in per cent.
    pub(super) percent: bool,
}

impl AnalyticsView {
    /// What contracts are worth, by the cores that are connected now.
    pub(super) fn worths(&self, cx: &Context<Self>) -> Worths {
        Worths {
            source: self.backend.read(cx).session.market_source(),
            cores: (self.exchange_cores(cx).into_iter())
                .map(|(exchange, at)| (exchange, at.core))
                .collect(),
            known: Mutex::default(),
        }
    }

    /// The ground of a run over the page's tapes; `None` without a library or a list.
    pub(super) fn tapes_ground(&self, cx: &Context<Self>) -> Option<Ground> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let source = self.backend.read(cx).session.market_source();
        let listed = Arc::clone(tapes.data()?);
        let worths = self.worths(cx);
        Some(Ground {
            library: super::library::loaded()?,
            listed,
            plays: Arc::clone(&tapes.plays),
            klines: source.kline_cache(),
            btc: (self.exchange_cores(cx).into_iter())
                .filter_map(|(exchange, at)| Some((exchange, at.btc?)))
                .collect(),
            round_trips: tapes.round_trips.clone(),
            worths: Arc::new(worths),
            percent: tapes.percent,
        })
    }
}

impl Ground {
    /// Look up how far the strategies' cores are, where it is not known yet. Off the UI thread.
    pub(super) fn with_round_trips(mut self) -> Self {
        for play in self.plays.iter() {
            let core = play.core_uid;
            self.round_trips.entry(core).or_insert_with(|| {
                // "Entry/Exit" may have found it already.
                lags::round_trip_of(core)
                    .or_else(|| round_trip_ms(core, &self.listed.list.deals.deals))
            });
        }
        self
    }

    /// The runs of the tapes `at`, a run per strategy that plays there, in the order a search takes
    /// them in.
    ///
    /// Args:
    ///     at: The tapes, by their place in the list, each with the strategies that play on it.
    pub(super) fn tasks(&self, at: impl Iterator<Item = (usize, usize)>) -> Vec<Placed> {
        let mut terms: HashMap<(usize, &str), CoreTerms> = HashMap::new();
        let deals = &self.listed.list.deals.deals;
        let mut out: Vec<Placed> = at
            .filter_map(|(tape, play)| {
                let (key, of_tape) = (&self.listed.keys[tape], &self.listed.list.tapes[tape]);
                let exchange = &*key.exchange_key;
                let venue = venue_of_key(exchange)?;
                let of = &self.plays[play];
                let terms = terms.entry((play, exchange)).or_insert_with(|| {
                    // What a trade costs is told by the core's own trades on its own exchange.
                    let at_home = of.exchange.as_deref() == Some(exchange);
                    let own = deals
                        .iter()
                        .filter(|deal| at_home && deal.core_uid == of.core_uid);
                    CoreTerms::of(venue, own)
                });
                let coin = &of_tape.coin;
                let task = TapeTask {
                    // The whole tape, of which the stretch is what is traded: what the tape holds
                    // before it is its run-up.
                    key: key_of(of_tape),
                    coin: Arc::clone(coin),
                    trade: (key.from_ms, key.to_ms),
                    strategy: Arc::clone(&of.tested),
                    terms: terms.on(coin),
                    percent: self.percent,
                };
                Some(Placed { task, tape, play })
            })
            .collect();
        let over = |placed: &Placed| (placed.task.key.to_ms, placed.task.key.from_ms);
        out.sort_by(|a, b| over(a).cmp(&over(b)).then(a.tape.cmp(&b.tape)));
        out
    }

    /// The library over these tapes.
    pub(super) fn backtest(
        self,
    ) -> TapeBacktest<impl Fn(&TapeTask) -> Result<TapeRun, Missing> + Sync + use<>> {
        let tapes = self.listed.list.tapes.iter().enumerate();
        let at: HashMap<TapeKey, usize> = tapes.map(|(at, tape)| (key_of(tape), at)).collect();
        TapeBacktest::new(self.library, move |task: &TapeTask| {
            let tape = *at.get(&task.key).ok_or(Missing::WholeTape)?;
            self.run(tape, task)
        })
    }

    /// One tape's run, off the stores.
    fn run(&self, at: usize, task: &TapeTask) -> Result<TapeRun, Missing> {
        let tape = &self.listed.list.tapes[at];
        let of = |play: &&Play| Arc::ptr_eq(&play.tested, &task.strategy);
        let core = self.plays.iter().find(of).map_or(0, |play| play.core_uid);
        let venue = venue_of_key(&tape.exchange_key);
        let ticker = venue.is_some_and(tells_ticker);
        let worth = self.worth_of(tape)?;
        let facts = TapeFacts::read(&self.listed.list, tape, core, ticker, worth);
        let facts = facts.map_err(unheld)?;
        TapeRun::new(&TapeInputs {
            kind: &task.strategy.kind,
            coin: &task.coin,
            venue,
            ticks: &facts.ticks,
            tape: (tape.from_ms, tape.to_ms),
            trade: task.trade,
            leverage: 1.0,
            market_deltas: &facts.market_deltas,
            quotes: facts.quotes.as_deref(),
            round_trip_ms: self.round_trips.get(&core).copied().flatten(),
            fee: task.terms.side_fee(),
            history: &self.history(&task.key)?,
            profile: &Profile {
                timezone_minutes: facts.timezone_minutes,
                ..Profile::default()
            },
        })
    }

    /// What a contract of a tape's market is worth.
    fn worth_of(&self, tape: &Tape) -> Result<TickValue, Missing> {
        self.worths.of(&tape.exchange_key, &tape.market)
    }

    /// Whether a connected core speaks for an exchange: it may tell what no tape does.
    pub(super) fn has_core(&self, exchange_key: &str) -> bool {
        self.worths.cores.contains_key(exchange_key)
    }

    /// The prints of a tape with their sizes in coins.
    pub(super) fn prints(&self, tape: &Tape) -> Result<Vec<Tick>, Missing> {
        prints_of(tape, self.worth_of(tape)?).map_err(unheld)
    }

    /// The candles before and beside a tape.
    pub(super) fn history(&self, key: &TapeKey) -> Result<History, Missing> {
        let Some(klines) = &self.klines else {
            return Ok(History::default());
        };
        let btc = self.btc.get(&key.exchange_key).map(String::as_str);
        let span = (key.from_ms, key.to_ms);
        History::read(klines, &key.exchange_key, &key.market, btc, span)
    }
}
