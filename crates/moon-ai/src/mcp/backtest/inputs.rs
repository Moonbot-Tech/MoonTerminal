//! What a run is made of, off the host's stores.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use moon_backtest::pool::Job;
use moon_backtest::tuner::history::lacking_candles;
use moon_backtest::tuner::input::tells_ticker;
use moon_backtest::tuner::tapes::{CoreTerms, TapeKey, Terms};
use moon_backtest::tuner::{
    DealRun, History, Inputs as DealInputs, Missing, Profile, Remark, TapeInputs, TapeRun,
};
use moon_core::automation::backtest::{self, Scope};
use moon_core::automation::candles::{STORED_BAR_BYTES, disk_has_room, venue_of_key};
use moon_core::db::tuner::ticks::tapes::{Tape, TapeFacts, TapeList, Unheld, round_trip_ms};
use moon_core::db::tuner::ticks::{Deal, quotes, zone_minutes_at};
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::kline_fill::{self, FillWindow, Priority, RETRY_AFTER};
use moon_core::market::trade_replay::Coverage;

use super::plan::{Piece, Plan};

/// The candles a run looks back on, minutes.
const KIND_MIN: u32 = 5;

/// How long candles are waited for. What has not come by then the runs go without, and say so.
const CANDLES_WAIT: Duration = Duration::from_secs(120);

/// Between two looks at whether they came.
const CANDLES_LOOK: Duration = Duration::from_millis(500);

/// The stores of a host, before anything was read of them.
pub(super) struct Ground {
    file: PathBuf,
    /// The cores whose trades may be read, all of one exchange.
    peers: Vec<u64>,
    klines: Option<KlineCache>,
}

/// What the runs of one plan share.
pub(super) struct Inputs {
    file: PathBuf,
    klines: Option<KlineCache>,
    pub(super) list: TapeList,
    round_trip_ms: Option<f64>,
    terms: Option<CoreTerms>,
}

/// One tape's run and what there is to know of it.
pub(super) struct Made {
    pub(super) job: Job,
    pub(super) remarks: Vec<String>,
    /// What its trades cost, as the Backtest page counts them.
    pub(super) terms: Terms,
    /// What one contract is worth, on a market counted in contracts.
    pub(super) contract: Option<f64>,
}

impl Ground {
    pub(super) fn new(file: PathBuf, peers: Vec<u64>, klines: Option<KlineCache>) -> Self {
        Self {
            file,
            peers,
            klines,
        }
    }

    /// Fetch the five-minute candles the tapes lack, of their coins and of BTC. Blocks until the
    /// exchange has answered for all of them, [`CANDLES_WAIT`] at most.
    pub(super) fn fetch_candles(&self, scope: &Scope, plan: &Plan, go_on: &dyn Fn() -> bool) {
        let (Some(klines), Some(venue)) = (&self.klines, venue_of_key(&scope.exchange_key)) else {
            return;
        };
        let mut spans: std::collections::BTreeMap<&str, Vec<(i64, i64)>> = Default::default();
        for Piece { tape, .. } in &plan.pieces {
            let span = (tape.from_ms, tape.to_ms);
            spans.entry(&tape.market).or_default().push(span);
            if let Some(btc) = &scope.btc {
                spans.entry(btc).or_default().push(span);
            }
        }
        let mut wanted: Vec<(&str, FillWindow)> = Vec::new();
        for (market, spans) in &spans {
            let along = scope.btc.as_deref() == Some(*market);
            let lacking = lacking_candles(klines, &scope.exchange_key, market, spans, along);
            for (from_ms, to_ms) in lacking.into_iter().flatten().flatten() {
                let window = FillWindow {
                    kind_min: KIND_MIN,
                    from_ms,
                    to_ms,
                    min_ms: i64::from(KIND_MIN) * 60_000,
                };
                if !wanted.contains(&(market, window)) {
                    wanted.push((market, window));
                }
            }
        }
        let bars = |window: &FillWindow| (window.to_ms - window.from_ms) / window.min_ms;
        let bars: i64 = wanted.iter().map(|(_, window)| bars(window)).sum();
        if !disk_has_room(bars.max(0) as u64 * STORED_BAR_BYTES) {
            return;
        }
        let (fill, until) = (kline_fill::shared(), Instant::now() + CANDLES_WAIT);
        loop {
            wanted.retain(|&(market, window)| {
                !fill.settled(&scope.exchange_key, venue, market, window)
            });
            // A host that refused is not asked again before all of the wait is over.
            let refused = (fill.closed_for(venue))
                .is_some_and(|seconds| u64::from(seconds) >= RETRY_AFTER.as_secs());
            if wanted.is_empty() || refused || Instant::now() >= until || !go_on() {
                return;
            }
            // What the full queue turned away is taken now; nothing is asked twice.
            for &(market, window) in &wanted {
                let key = &scope.exchange_key;
                fill.request(klines, key, venue, market, window, Priority::Background);
            }
            std::thread::sleep(CANDLES_LOOK);
        }
    }

    /// Read what the runs of a plan share.
    pub(super) fn read(self, scope: &Scope, plan: &Plan) -> anyhow::Result<Inputs> {
        let mut tapes: Vec<Tape> = Vec::new();
        for piece in &plan.pieces {
            if !tapes.contains(&piece.tape) {
                tapes.push(piece.tape.clone());
            }
        }
        let list = backtest::with_trades(tapes, scope, self.peers)?;
        let deals = &list.deals.deals;
        let terms = venue_of_key(&scope.exchange_key).map(|venue| {
            let own = deals.iter().filter(|deal| deal.core_uid == scope.core);
            CoreTerms::of(venue, own)
        });
        Ok(Inputs {
            round_trip_ms: round_trip_ms(scope.core, deals),
            terms,
            file: self.file,
            klines: self.klines,
            list,
        })
    }
}

impl Inputs {
    /// Make one tape's run for every variant of the plan.
    pub(super) fn make(&self, scope: &Scope, plan: &Plan, at: usize) -> Result<Made, Missing> {
        let Piece { tape: asked, trade } = &plan.pieces[at];
        let tape = self.tape_of(asked);
        let terms = self.terms_on(&tape.coin)?;
        // The kinds were checked with the plan, each of them.
        let run = self.tape_run(scope, tape, *trade, &plan.strategies[0].kind, &terms)?;
        let usual = (!terms.known).then_some(Remark::UsualTerms);
        let remarks = run.remarks().iter().chain(&usual).map(told).collect();
        let contract = run.contract();
        let mut job = run.job(false, plan.variants.clone());
        job.setup.exit_reasons = true;
        if let Some(balance) = plan.balance {
            job.setup.balance = balance;
        }
        Ok(Made {
            job,
            remarks,
            terms,
            contract,
        })
    }

    /// The tape as the host's list has it: a trade on it may have told the coin its market is filed
    /// under.
    pub(super) fn tape_of<'a>(&'a self, asked: &'a Tape) -> &'a Tape {
        let span = (asked.from_ms, asked.to_ms);
        (self.list.tapes.iter())
            .find(|tape| tape.market == asked.market && (tape.from_ms, tape.to_ms) == span)
            .unwrap_or(asked)
    }

    /// What a trade on a coin costs.
    pub(super) fn terms_on(&self, coin: &str) -> Result<Terms, Missing> {
        Ok((self.terms.as_ref().ok_or(Missing::Exchange)?).on(coin))
    }

    /// One tape's run by its key.
    pub(super) fn run_of(
        &self,
        scope: &Scope,
        key: &TapeKey,
        trade: (i64, i64),
        kind: &str,
        terms: &Terms,
    ) -> Result<TapeRun, Missing> {
        let tape = (self.list.tapes.iter())
            .find(|tape| tape.market == key.market && tape.from_ms == key.from_ms)
            .ok_or(Missing::WholeTape)?;
        self.tape_run(scope, tape, trade, kind, terms)
    }

    /// The run of a real trade on its tape, to hold the library against it.
    pub(super) fn deal_run(
        &self,
        scope: &Scope,
        piece: &Piece,
        deal: &Deal,
    ) -> Result<DealRun, Missing> {
        let tape = self.tape_of(&piece.tape);
        let (facts, history) = self.read(scope, tape)?;
        let ticker = venue_of_key(&tape.exchange_key).is_some_and(tells_ticker);
        let deal = Deal {
            round_trip_ms: self.round_trip_ms,
            quotes: ticker
                .then(|| quotes::read_for(&tape.exchange_key, &tape.market, deal))
                .flatten(),
            ..deal.clone()
        };
        DealRun::new(&DealInputs {
            deal: &deal,
            venue: venue_of_key(&tape.exchange_key),
            ticks: &facts.ticks,
            covered: &Coverage::one((tape.from_ms, tape.to_ms)),
            history: &history,
            profile: &Profile {
                timezone_minutes: zone_minutes_at(
                    &self.list.deals.axis,
                    deal.core_uid,
                    deal.buy_ms,
                ),
                ..Profile::default()
            },
        })
    }

    /// What the host keeps of a tape: its prints with what stands beside them, and its candles.
    fn read(&self, scope: &Scope, tape: &Tape) -> Result<(TapeFacts, History), Missing> {
        let span = (tape.from_ms, tape.to_ms);
        let venue = venue_of_key(&tape.exchange_key);
        let ticker = venue.is_some_and(tells_ticker);
        let facts = backtest::facts(&self.file, scope, &self.list, tape, ticker);
        let facts = facts.map_err(|why| match why {
            Unheld::Silent => Missing::Candles,
            Unheld::Gone => Missing::WholeTape,
            Unheld::NoContractSize => Missing::ContractSize,
        })?;
        let history = match &self.klines {
            Some(klines) => {
                let (key, btc) = (&tape.exchange_key, scope.btc.as_deref());
                History::read(klines, key, &tape.market, btc, span)?
            }
            None => History::default(),
        };
        Ok((facts, history))
    }

    /// Put one tape's run together.
    fn tape_run(
        &self,
        scope: &Scope,
        tape: &Tape,
        trade: (i64, i64),
        kind: &str,
        terms: &Terms,
    ) -> Result<TapeRun, Missing> {
        let (facts, history) = self.read(scope, tape)?;
        TapeRun::new(&TapeInputs {
            kind,
            coin: &tape.coin,
            venue: venue_of_key(&tape.exchange_key),
            ticks: &facts.ticks,
            tape: (tape.from_ms, tape.to_ms),
            trade,
            leverage: 1.0,
            market_deltas: &facts.market_deltas,
            quotes: facts.quotes.as_deref(),
            round_trip_ms: self.round_trip_ms,
            fee: terms.side_fee(),
            history: &history,
            profile: &Profile {
                timezone_minutes: facts.timezone_minutes,
                ..Profile::default()
            },
        })
    }
}

/// A remark in words.
fn told(remark: &Remark) -> String {
    use moon_backtest::tuner::Note;
    match remark {
        Remark::Run(Note::ShortHistory { .. }) => {
            "fewer five-minute candles before the tape than the 24-hour figures need: long deltas and volumes are read over what there is"
        }
        Remark::Run(Note::NoBtc) => "no BTC candles there: BTC deltas are zero",
        Remark::Run(Note::Library(text)) => text,
        Remark::NoMarketDeltas => {
            "no trade of the exchange tells its market-wide deltas then: they are zero"
        }
        Remark::NoTicker => "the ticker was not recorded: the last trade stands for it",
        Remark::NoRoundTrip => {
            "the core's delay to the exchange is not known: one next to it is taken"
        }
        Remark::UsualTerms => {
            "no trade of the core tells its fees there: the exchange's usual fee is taken"
        }
    }
    .to_owned()
}
