//! What a backtest asked for by an AI client takes from the sessions and from the host's stores,
//! and the calculator of a connected core.
//!
//! The tapes are read off the FILE the host names, read-only: the terminal's own store and the
//! station's recorder keep different ones, and [`crate::db::tuner::ticks::tapes`] knows the
//! terminal's alone. Everything beside the prints — the trades on a tape, the exchange's deltas, the
//! recorded ticker, the core's zone — is read as the Backtest page reads it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moonproto::{BacktestError, BacktestId, BacktestInput, BacktestSource, BacktestState};

use super::reports::read_error;
use crate::db::analytics::Query;
use crate::db::tuner::strategy_current_values;
use crate::db::tuner::ticks::tapes::{
    Place, Tape, TapeFacts, TapeList, Unheld, field_names, mark_tapes, tapes_of, worth_among,
};
use crate::db::{ReportAxis, ReportAxisLoad as _};
use crate::market::MarketDataSource;
use crate::market::trade_replay::trade_cache::TapeFile;
use crate::market::trade_replay::venue_caps::TickValue;
use crate::market::trade_replay::{Coverage, TickAnswer, held_in_file};
use crate::session::{CoreId, SessionManager};
use crate::strat_db::stats::{HeadRow, live_heads};
use crate::symbol::{coin_of_market, strip_contract_suffix};
use crate::venue::MarketKind;

/// The core a backtest is asked of, as far as its tapes are concerned: they are its exchange's.
#[derive(Clone)]
pub struct Scope {
    pub core: CoreId,
    /// The exchange as the tape files spell it.
    pub exchange_key: Arc<str>,
    /// BTC's market there, when the core lists one.
    pub btc: Option<String>,
    /// The currency a run's money is in: what the core trades in, and dollars where it trades
    /// contracts worth so many of them.
    pub currency: Option<String>,
    source: MarketDataSource,
}

impl Scope {
    /// A scope with no core behind it: a test's own tapes and names.
    #[cfg(feature = "test-support")]
    pub fn unconnected(core: CoreId, exchange_key: &str, btc: Option<&str>) -> Self {
        Self {
            core,
            exchange_key: exchange_key.into(),
            btc: btc.map(str::to_owned),
            currency: None,
            source: MarketDataSource::new(crate::market::MarketStore::shared(0.0)),
        }
    }

    /// A market's coin, as the strategies' lists name it; `None` for a market in another currency
    /// than the core trades in, whose results are no money of the same account.
    fn coin_of(&self, market: &str) -> Option<String> {
        let label = self.source.market_label(self.core, market);
        let foreign = |own: &String| {
            !label.quote.is_empty() && !label.quote.eq_ignore_ascii_case(own.as_str())
        };
        if self.currency.as_ref().is_some_and(foreign) {
            return None;
        }
        Some(match label.display_coin() {
            "" => strip_contract_suffix(coin_of_market(market)).to_string(),
            coin => coin.to_string(),
        })
    }

    /// The market a coin of the report is filed under: the catalogue's, or for a coin delisted since
    /// the first of its spellings the file holds prints of.
    ///
    /// Args:
    ///     quote: The core's quote setting.
    pub fn market_of(&self, file: &TapeFile, quote: &str, coin: &str) -> Option<String> {
        let held = |market: &String| {
            let spans = file.spans(&self.exchange_key, market, 0, i64::MAX);
            spans.is_ok_and(|mut spans| spans.any(|span| span.is_ok()))
        };
        (self.source.resolve_market(self.core, quote, coin)).or_else(|| {
            let spellings = self.source.unlisted_spellings(self.core, quote, coin);
            spellings.into_iter().find(held)
        })
    }

    /// The prints the file holds of some stretches of a market, sized as the core tells.
    pub(crate) fn held(
        &self,
        file: &TapeFile,
        market: &str,
        spans: &Coverage,
    ) -> rusqlite::Result<TickAnswer> {
        let key = (self.exchange_key.to_string(), market.to_owned());
        held_in_file(
            file,
            &key,
            spans,
            self.source.replay_tick_value(self.core, market),
        )
    }

    /// What a contract of a market is worth, by the core or else by the market's own tapes.
    fn worth_of(&self, file: &TapeFile, market: &str) -> Result<TickValue, Unheld> {
        let told = self.source.replay_tick_value(self.core, market);
        worth_among(&self.exchange_key, told, || {
            let spans = file.spans(&self.exchange_key, market, 0, i64::MAX).ok()?;
            spans.collect::<rusqlite::Result<_>>().ok()
        })
    }
}

impl SessionManager {
    /// Resolve the exchange of a connected core.
    ///
    /// Args:
    ///     quote: The core's quote setting, for the name of BTC's market.
    pub fn automation_backtest_scope(&self, core: CoreId, quote: &str) -> Result<Scope> {
        self.automation_client(core)?;
        let source = self.market_source();
        let address = source
            .replay_address(core)
            .map_err(|_| anyhow::anyhow!("core has no market data yet; retry shortly"))?;
        Ok(Scope {
            core,
            exchange_key: address.exchange_key.as_str().into(),
            btc: source.resolve_market(core, quote, "BTC"),
            currency: match address.venue.map(|venue| venue.kind) {
                Some(MarketKind::Quarterly) => Some("USD".into()),
                _ => source.traded_quote(core),
            },
            source,
        })
    }

    /// Which of `cores` trade on the exchange of `scope`: their trades tell what its deltas were.
    pub fn automation_backtest_peers(&self, scope: &Scope, cores: &[CoreId]) -> Vec<CoreId> {
        let there = |core: &CoreId| {
            let address = scope.source.replay_address(*core);
            address.is_ok_and(|address| address.exchange_key == *scope.exchange_key)
        };
        cores.iter().copied().filter(there).collect()
    }

    /// The calculator of a connected core.
    pub fn automation_calculator(&self, core: CoreId) -> Result<Calculator> {
        let client = self.automation_client(core)?;
        Ok(Calculator {
            api: client.backtest(),
        })
    }
}

/// The recorded tapes of the scope's exchange that reach into a period, latest first. Blocks.
///
/// Args:
///     file: The host's tape file; none is created.
///     period: The first moment and the first one after it, Unix ms.
pub fn tapes(file: &Path, scope: &Scope, period: (i64, i64)) -> Result<Vec<Tape>> {
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    let held = TapeFile::open(file)?.coverage()?;
    Ok(tapes_of(&held, period, |exchange, market| {
        (exchange == &*scope.exchange_key)
            .then(|| scope.coin_of(market))
            .flatten()
    }))
}

/// The tapes with the report's trades on them. Blocks.
///
/// Args:
///     cores: The cores whose trades may be read, all of the scope's exchange.
pub fn with_trades(tapes: Vec<Tape>, scope: &Scope, cores: Vec<CoreId>) -> Result<TapeList> {
    ensure!(!cores.is_empty(), "no core to read trades of");
    let axis = {
        let reader = crate::db::open_reader().map_err(read_error)?;
        let snapshot = crate::db::read_snapshot(&reader).map_err(read_error)?;
        ReportAxis::load(&snapshot, &jiff::tz::TimeZone::UTC).map_err(read_error)?
    };
    let query = Query {
        axis,
        cores,
        ..Query::default()
    };
    let place = |_: &_| {
        Some(Place {
            exchange_key: scope.exchange_key.to_string(),
            // The coin stands for the market: the report files no other name.
            market: None,
        })
    };
    mark_tapes(tapes, &query, place).map_err(read_error)
}

/// What a run of one tape is told beside its candles. Blocks.
///
/// Args:
///     file: The host's tape file.
///     list: The list the tape is of.
///     ticker: Whether the recorded ticker is wanted.
pub fn facts(
    file: &Path,
    scope: &Scope,
    list: &TapeList,
    tape: &Tape,
    ticker: bool,
) -> Result<TapeFacts, Unheld> {
    let key = (tape.exchange_key.to_string(), tape.market.to_string());
    let span = Coverage::one((tape.from_ms, tape.to_ms));
    let unread = |error: rusqlite::Error| {
        log::warn!("[x] backtest: the tape file cannot be read: {error}");
        Unheld::Silent
    };
    let file = TapeFile::open(file).map_err(unread)?;
    let worth = scope.worth_of(&file, &tape.market)?;
    let held = held_in_file(&file, &key, &span, worth).map_err(unread)?;
    if !held.covered.covers(&span) {
        return Err(Unheld::Gone);
    }
    if !held.sized {
        return Err(Unheld::NoContractSize);
    }
    Ok(TapeFacts::beside(
        held.ticks, list, tape, scope.core, ticker,
    ))
}

/// Every field one saved strategy holds or held. Blocks.
pub fn field_names_of(core: CoreId, strategy: u64) -> Vec<String> {
    (field_names([(strategy as i64, core)]).into_iter()).collect()
}

/// The saved strategies of a core by their IDs, each with every field it holds, in the order asked.
/// Blocks.
pub fn strategies(core: CoreId, ids: &[u64]) -> Result<Vec<(HeadRow, HashMap<String, String>)>> {
    let mut heads: HashMap<i64, HeadRow> = (live_heads(core).into_iter())
        .map(|(head, _)| (head.strategy_id, head))
        .collect();
    let names: Vec<String> = field_names(ids.iter().map(|&id| (id as i64, core)))
        .into_iter()
        .collect();
    let one = |&id: &u64| {
        let head = heads.remove(&(id as i64)).with_context(|| {
            format!("core {core} has no saved strategy {id}, or it is repeated")
        })?;
        let own = strategy_current_values(id as i64, Some(core), &names);
        ensure!(
            !own.is_empty(),
            "the settings of strategy {id} are not known"
        );
        Ok((head, own))
    };
    ids.iter().map(one).collect()
}

/// The first wait for a run's answer; each next one is twice as long, up to [`POLL_MOST`].
const POLL_FIRST: Duration = Duration::from_millis(50);

/// The longest wait between two looks, as MoonProto asks.
const POLL_MOST: Duration = Duration::from_secs(1);

/// How long a core that calculates for somebody else is asked again: a run stopped just before this
/// one takes a moment to end.
const BUSY_WAIT: Duration = Duration::from_secs(30);

/// How often a ticket is looked at.
const TICKET_LOOK: Duration = Duration::from_millis(10);

/// MoonBacktest inside a connected core.
#[derive(Clone)]
pub struct Calculator {
    api: moonproto::MoonBacktest,
}

/// Why a core gave no answer.
#[derive(Debug)]
pub enum Fault {
    /// It refused this very request; another may do.
    Refused(String),
    /// It cannot calculate at all, or the connection is gone.
    Unavailable(String),
    Cancelled,
}

impl From<BacktestError> for Fault {
    fn from(error: BacktestError) -> Self {
        match &error {
            // 503 is a calculator that is not there yet, 429 one that is busy with another client.
            BacktestError::Core { code, .. } if !matches!(code, 429 | 503) => {
                Self::Refused(error.to_string())
            }
            BacktestError::InvalidRequest(_) | BacktestError::InvalidResponse => {
                Self::Refused(error.to_string())
            }
            _ => Self::Unavailable(error.to_string()),
        }
    }
}

impl Calculator {
    /// Make one run and wait for it. Blocks.
    ///
    /// Args:
    ///     sources: Kind and bytes of every source, as MoonBacktest numbers them.
    ///     conditions: What follows the history in a request.
    ///     go_on: Asked while the run is awaited; `false` stops it on the core.
    ///
    /// Returns:
    ///     The first section of the reply.
    pub fn run(
        &self,
        sources: &[(u8, &[u8])],
        conditions: &[u8],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<u8>, Fault> {
        let sources: Vec<_> = (sources.iter())
            .map(|&(kind, bytes)| match kind {
                1 => BacktestSource::Bin(bytes),
                2 => BacktestSource::Trades(bytes),
                _ => BacktestSource::Prices(bytes),
            })
            .collect();
        let id = BacktestId::random();
        let answer = self.follow(id, &sources, conditions, go_on);
        if answer.is_err() {
            // The core may have taken the run all the same, and would go on with it for nobody.
            let _ = self.api.stop(id);
        }
        answer
    }

    /// Start the run and wait for its answer.
    fn follow(
        &self,
        id: BacktestId,
        sources: &[BacktestSource<'_>],
        conditions: &[u8],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<u8>, Fault> {
        let busy_until = Instant::now() + BUSY_WAIT;
        loop {
            let started = (self.api).start(id, BacktestInput::Sources(sources), conditions)?;
            match settle(started, go_on) {
                Err(Waited::Core(BacktestError::Core { code: 429, .. }))
                    if Instant::now() < busy_until =>
                {
                    std::thread::sleep(POLL_MOST);
                }
                settled => break settled?,
            }
        }
        let mut pause = POLL_FIRST;
        loop {
            let until = Instant::now() + pause;
            while Instant::now() < until {
                if !go_on() {
                    return Err(Fault::Cancelled);
                }
                std::thread::sleep(TICKET_LOOK);
            }
            pause = (pause * 2).min(POLL_MOST);
            match settle(self.api.get(id)?, go_on)? {
                BacktestState::Running(_) => {}
                BacktestState::Complete(result) => return Ok(result.summary().to_vec()),
                BacktestState::Cancelled => return Err(Fault::Cancelled),
            }
        }
    }
}

/// Why a ticket brought nothing.
enum Waited {
    Core(BacktestError),
    Cancelled,
}

impl From<Waited> for Fault {
    fn from(why: Waited) -> Self {
        match why {
            Waited::Core(error) => error.into(),
            Waited::Cancelled => Self::Cancelled,
        }
    }
}

/// Wait for a ticket.
fn settle<T>(
    mut ticket: moonproto::BacktestTicket<T>,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<T, Waited> {
    loop {
        if let Some(answer) = ticket.try_result().map_err(Waited::Core)? {
            return Ok(answer);
        }
        if !go_on() {
            return Err(Waited::Cancelled);
        }
        std::thread::sleep(TICKET_LOOK);
    }
}

#[cfg(test)]
mod tests;
