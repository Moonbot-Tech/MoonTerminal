//! What a run is given, and its bytes.
//!
//! Three things make a request. The history is a list of [`Source`]s — bare rows of prints or
//! values. The [`Setup`] says what those rows are, which markets they belong to, and the profile
//! the strategies run under. A [`Variant`] is one set of strategies to run. [`encode_one`] and
//! [`encode_batch`] lay the last two out as the V1 protocol asks.
//!
//! **Units.** Rows are stamped in Unix MILLISECONDS, everything else in Unix MICROSECONDS. The
//! rows are taken as the terminal's own types ([`Tick`], [`ChartCandle`]), which are in
//! milliseconds already; every other moment is a [`UnixUs`], which is only made from a value
//! whose unit is named.
//!
//! **What the caller gives before the tape.** The warm-up starts at the 5-minute boundary at or
//! before the first print. The market carries the closed candles up to it ([`closed_candles`]);
//! 300 of them fill the longest window, the 24-hour delta. The prints begin with one the caller
//! adds at the boundary, at the last candle's close, and go on with the tape; trading starts with
//! the tape. Without the added print the minutes between the boundary and the tape are empty, and
//! MoonShot leaves where it really did less often. A BTC market needs prints of its own
//! during the tape: the library refuses it without them.
//!
//! What is checked here is what the byte layout could not carry or would carry as something else.
//! What the values mean — a tape without prints, a value out of its range — the library checks
//! itself and refuses in words ([`crate::reply::Refusal`]).

use std::fmt;
use std::sync::Arc;

use moon_market_record::candles::ChartCandle;
use moon_tape_model::tape::{Side, Tick};
use moon_tape_model::ticks::deltas::CANDLE_MS;

/// Candles one market may carry; the library keeps no more.
pub const MAX_CANDLES: usize = 500;

/// Variants one batch may carry.
pub const MAX_VARIANTS: usize = 4096;

/// Flags of the run, `flags` in the protocol.
mod flag {
    /// No annotated events in the reply.
    pub(super) const NO_EVENTS: u32 = 1;
    /// The market-data delay applies to prints too.
    pub(super) const DELAY_PRINTS: u32 = 2;
    /// The first recalculation comes exactly 250 ms in, and the seed is taken literally.
    pub(super) const FIXED_PHASE: u32 = 4;
    /// Strategies come as MoonBot's text.
    pub(super) const TEXT: u32 = 8;
    /// Several variants in one run.
    pub(super) const BATCH: u32 = 16;
    /// Five-minute candles before the tape.
    pub(super) const CANDLES: u32 = 32;
    /// The market as the entry saw it after each deal.
    pub(super) const ENTRY_SNAPSHOTS: u32 = 64;
    /// What closed it after each deal.
    pub(super) const EXIT_REASONS: u32 = 128;
}

/// Why a request could not be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputError {
    /// More of something than its count field holds.
    TooMany {
        /// What there was too much of.
        what: &'static str,
        /// The most it may be.
        limit: usize,
    },
    /// A name or text longer than its length field holds.
    TooLong(&'static str),
    /// `warmup <= from < to` does not hold.
    Period,
    /// A tape whose end is not after its start.
    EmptyTape,
    /// A tape naming a market the setup does not have.
    NoSuchMarket,
    /// A candle that does not open on a whole 5-minute step, or not after the one before it.
    Candle,
    /// A candle that closes after the warm-up starts: it would count prints of the tape twice,
    /// and tell the strategy what had not happened yet.
    OpenCandle,
    /// No variants in a batch.
    NoVariants,
    /// Variants of one batch that do not share a format and a schema.
    MixedVariants,
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { what, limit } => write!(f, "more than {limit} {what}"),
            Self::TooLong(what) => write!(f, "{what} too long for the request"),
            Self::Period => f.write_str("the run needs warmup <= from < to"),
            Self::EmptyTape => f.write_str("a tape ends before it starts"),
            Self::NoSuchMarket => f.write_str("a tape names a market the setup does not have"),
            Self::Candle => f.write_str("candles must open on ascending 5-minute steps"),
            Self::OpenCandle => f.write_str("a candle closes after the warm-up starts"),
            Self::NoVariants => f.write_str("a batch without variants"),
            Self::MixedVariants => {
                f.write_str("variants of one batch must share their format and schema")
            }
        }
    }
}

impl std::error::Error for InputError {}

/// A moment in Unix microseconds, UTC — the protocol's unit for everything but the rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixUs(i64);

impl UnixUs {
    /// From Unix microseconds.
    pub const fn from_us(us: i64) -> Self {
        Self(us)
    }

    /// From Unix milliseconds, the terminal's unit. A moment past what the type holds stays at
    /// its edge.
    pub const fn from_ms(ms: i64) -> Self {
        Self(ms.saturating_mul(1000))
    }

    /// In Unix microseconds.
    pub const fn us(self) -> i64 {
        self.0
    }

    /// In Unix milliseconds, with the fraction the library's own stamps have.
    pub fn ms(self) -> f64 {
        self.0 as f64 / 1000.0
    }
}

/// A stretch of time, its end left out: `[from, to)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    /// The first moment in it.
    pub from: UnixUs,
    /// The first moment after it.
    pub to: UnixUs,
}

impl Period {
    /// One span of a [`moon_tape_model::coverage::Coverage`]: inclusive milliseconds, so the last
    /// one is covered to its end.
    pub const fn covering_ms((from_ms, to_ms): (i64, i64)) -> Self {
        Self {
            from: UnixUs::from_ms(from_ms),
            to: UnixUs::from_ms(to_ms.saturating_add(1)),
        }
    }
}

/// One series of rows, in the bytes the library reads. The [`Tape`]s of the [`Setup`] say what it
/// is.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    kind: u8,
    bytes: Vec<u8>,
}

impl Source {
    /// A MoonBot `.bin` archive, as the file is.
    pub fn bin(file: Vec<u8>) -> Self {
        Self {
            kind: 1,
            bytes: file,
        }
    }

    /// Prints, in the order they happened; equal stamps keep their order.
    pub fn prints(ticks: &[Tick]) -> Self {
        let mut bytes = Vec::with_capacity(ticks.len() * 16);
        for tick in ticks {
            bytes.extend(tick.time_ms.to_le_bytes());
            bytes.extend(tick.price.to_le_bytes());
            // The protocol carries the side as the sign of the quantity.
            let qty = match tick.side {
                Side::Buy => tick.qty,
                Side::Sell => -tick.qty,
            };
            bytes.extend(qty.to_le_bytes());
        }
        Self { kind: 2, bytes }
    }

    /// Values holding from their moment to the next, as `(Unix ms, value)`: a mark price, a best
    /// bid, an exchange-wide delta.
    pub fn values(rows: impl IntoIterator<Item = (f64, f32)>) -> Self {
        let mut bytes = Vec::new();
        for (time_ms, value) in rows {
            bytes.extend(time_ms.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        Self { kind: 3, bytes }
    }

    /// Its kind in the protocol and its bytes, for a run that is not this process's own
    /// ([`crate::remote`]).
    pub fn wire(&self) -> (u8, &[u8]) {
        (self.kind, &self.bytes)
    }
}

/// What a tape's rows are to its market.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    /// Prints, or a whole `.bin`.
    Trades = 0,
    /// The best bid.
    Bid = 1,
    /// The best ask.
    Ask = 2,
    /// The mark price.
    Mark = 3,
    /// The ticker's last price.
    Ticker = 4,
    /// The funding rate.
    Funding = 5,
    /// Open interest.
    OpenInterest = 6,
    /// Liquidations, as prints.
    Liquidations = 7,
    /// Market makers' orders, as prints.
    MarketMakers = 8,
    /// The exchange-wide hourly delta; belongs to every market.
    ExchangeDelta1h = 9,
    /// The exchange-wide daily delta; belongs to every market.
    ExchangeDelta24h = 10,
}

/// One market of the run.
#[derive(Clone, Debug, PartialEq)]
pub struct Market {
    /// The exchange's own name of the market, `BTCUSDT`.
    pub symbol: String,
    /// The exchange, `Binance`.
    pub venue: String,
    /// Only a background for the others: nothing is bought here.
    pub background: bool,
    /// A futures market.
    pub futures: bool,
    /// An inverse contract, sized in the quote currency.
    pub inverse: bool,
    /// The exchange moves an order in place instead of cancelling and placing it again.
    pub amends_in_place: bool,
    /// The market the BTC deltas are read from.
    pub btc: bool,
    /// Isolated margin.
    pub isolated: bool,
    /// The price step.
    pub price_step: f64,
    /// The quantity step.
    pub qty_step: f64,
    /// The least quantity of an order.
    pub min_qty: f64,
    /// The least cost of an order, quote currency.
    pub min_notional: f64,
    /// What one contract is worth: an amount of the base currency, or of the quote currency on an
    /// [`Self::inverse`] market. 1 on spot.
    pub contract_size: f64,
    /// Leverage; 1 on spot.
    pub leverage: f64,
    /// Closed 5-minute candles before the warm-up, oldest first; see [`closed_candles`].
    pub candles: Vec<ChartCandle>,
}

/// One stretch of a source, given to a market.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tape {
    /// The caller's own number, carried back on the deals made on this tape.
    pub id: u64,
    /// Index into [`Setup::markets`].
    pub market: usize,
    /// Index into the history's sources; the library refuses one that is not there.
    pub source: usize,
    /// What the rows are.
    pub role: Role,
    /// The recording machine's zone, minutes east of UTC; read for a `.bin` only.
    pub bin_zone_minutes: i32,
    /// What the source covers: a quiet stretch inside it is known to be quiet.
    pub period: Period,
}

/// A delay drawn anew each time between two bounds, both in microseconds; equal bounds fix it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelayUs {
    /// The shortest.
    pub min: u32,
    /// The longest.
    pub max: u32,
}

/// The delays between the exchange and the bot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delays {
    /// Market data on its way to the bot; for prints only with [`Setup::delay_prints`].
    pub market: DelayUs,
    /// From a decision to its effect on the exchange.
    pub command: DelayUs,
    /// From the exchange to the answer.
    pub reply: DelayUs,
    /// From the exchange to the private notification.
    pub private: DelayUs,
}

/// Everything of a run but its history and its strategies.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    /// The seed of the delays; 0 draws one, unless [`Self::fixed_phase`] takes it as it is.
    pub seed: u64,
    /// Where market statistics start.
    pub warmup: UnixUs,
    /// The stretch traded in. Nothing trades between `warmup` and its start.
    pub trade: Period,
    /// Answer with the annotated events; without them a run is cheaper and an exit has no reason
    /// but by [`Self::exit_reasons`].
    pub events: bool,
    /// Answer with what closed each deal ([`crate::reply::RunDeal::exit_code`]). The library knows
    /// how from build 20261224191211 on.
    pub exit_reasons: bool,
    /// Answer with the market at each deal's entry ([`crate::reply::RunDeal::snapshot`]). A library
    /// that does not know how refuses the run by its flags.
    pub entry_snapshots: bool,
    /// Apply [`Delays::market`] to prints instead of the delay the library picks by exchange:
    /// for tape stamped when it was received.
    pub delay_prints: bool,
    /// The same clock phase and the literal seed every time, so two runs differ by their settings
    /// alone. Without it each run draws its phase.
    pub fixed_phase: bool,
    /// The zone of the strategies' schedules, minutes east of UTC.
    pub timezone_minutes: i32,
    /// The starting balance, in the account's currency.
    pub balance: f64,
    /// The maker's fee as a fraction of turnover: 0.0002 is 0.02 %.
    pub maker_fee: f64,
    /// The taker's fee, likewise.
    pub taker_fee: f64,
    /// The delays.
    pub delays: Delays,
    /// The markets; tapes name them by index.
    pub markets: Vec<Market>,
    /// What each source is.
    pub tapes: Vec<Tape>,
    /// The profile's shared options by MoonBot's names, `("DeltasByTrades", "True")`. The library
    /// refuses a name it does not know.
    pub options: Vec<(String, String)>,
}

/// Strategies in one of the two forms the library reads.
#[derive(Clone, Debug, PartialEq)]
enum Strategies {
    /// MoonBot's own text, `##Begin_Strategy` … `##End_Strategy`, as copied or exported.
    Text(String),
    /// MoonProto's schema and snapshot, both as received (raw deflate).
    Binary {
        schema: Arc<[u8]>,
        snapshot: Vec<u8>,
    },
}

/// One set of strategies to run, competing for one balance.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    strategies: Strategies,
    active: Vec<u64>,
}

impl Variant {
    /// From MoonBot's text.
    ///
    /// Args:
    ///     text: One or more strategy blocks. A block without `FIntID` is numbered by its place,
    ///         from one.
    ///     active: The IDs to run, in order of admission; empty runs every block marked active.
    pub fn text(text: impl Into<String>, active: Vec<u64>) -> Self {
        Self {
            strategies: Strategies::Text(text.into()),
            active,
        }
    }

    /// From MoonProto's bytes.
    ///
    /// Args:
    ///     schema: The core's strategy schema; every variant of a batch shares it.
    ///     snapshot: The strategies' snapshot.
    ///     active: The IDs to run, in order of admission.
    pub fn binary(schema: Arc<[u8]>, snapshot: Vec<u8>, active: Vec<u64>) -> Self {
        Self {
            strategies: Strategies::Binary { schema, snapshot },
            active,
        }
    }
}

/// The candles a run may be told of: closed by its warm-up, and no more than the library keeps.
///
/// Args:
///     rows: 5-minute candles of one market, ascending.
///     warmup: Where the run's statistics start.
///
/// Returns:
///     The latest [`MAX_CANDLES`] of `rows` that close by `warmup`.
pub fn closed_candles(rows: &[ChartCandle], warmup: UnixUs) -> &[ChartCandle] {
    let closed = rows.partition_point(|row| row.t_open_ms + CANDLE_MS as f64 <= warmup.ms());
    &rows[closed.saturating_sub(MAX_CANDLES)..closed]
}

/// Append the history part of a request, its rows given.
pub fn encode_history(out: &mut Vec<u8>, sources: &[Source]) -> Result<(), InputError> {
    out.reserve(sources.iter().map(|source| source.bytes.len() + 5).sum());
    out.push(0);
    count(out, sources.len(), "sources")?;
    for source in sources {
        out.push(source.kind);
        blob(out, &source.bytes, "a source")?;
    }
    Ok(())
}

/// The conditions part of a request for one variant.
pub fn encode_one(setup: &Setup, variant: &Variant) -> Result<Vec<u8>, InputError> {
    let mut out = Vec::new();
    head(&mut out, setup, variant, 0)?;
    schema(&mut out, variant)?;
    body(&mut out, variant)?;
    tail(&mut out, setup)?;
    Ok(out)
}

/// The conditions part of a request for a batch, answered one report a variant in this order.
pub fn encode_batch(setup: &Setup, variants: &[&Variant]) -> Result<Vec<u8>, InputError> {
    let first = variants.first().ok_or(InputError::NoVariants)?;
    if variants.len() > MAX_VARIANTS {
        return Err(InputError::TooMany {
            what: "variants",
            limit: MAX_VARIANTS,
        });
    }
    let alike = variants
        .iter()
        .all(|variant| match (&variant.strategies, &first.strategies) {
            (Strategies::Text(_), Strategies::Text(_)) => true,
            (Strategies::Binary { schema: a, .. }, Strategies::Binary { schema: b, .. }) => a == b,
            _ => false,
        });
    if !alike {
        return Err(InputError::MixedVariants);
    }
    let mut out = Vec::new();
    head(&mut out, setup, first, flag::BATCH)?;
    schema(&mut out, first)?;
    count(&mut out, variants.len(), "variants")?;
    for variant in variants {
        body(&mut out, variant)?;
    }
    tail(&mut out, setup)?;
    Ok(out)
}

/// Seed, periods, flags, money and delays.
fn head(out: &mut Vec<u8>, setup: &Setup, variant: &Variant, batch: u32) -> Result<(), InputError> {
    let Period { from, to } = setup.trade;
    if !(setup.warmup <= from && from < to) {
        return Err(InputError::Period);
    }
    out.extend(setup.seed.to_le_bytes());
    for moment in [setup.warmup, from, to] {
        out.extend(moment.us().to_le_bytes());
    }
    let when = |on: bool, flag: u32| if on { flag } else { 0 };
    let flags = batch
        | when(!setup.events, flag::NO_EVENTS)
        | when(setup.delay_prints, flag::DELAY_PRINTS)
        | when(setup.fixed_phase, flag::FIXED_PHASE)
        | when(
            matches!(variant.strategies, Strategies::Text(_)),
            flag::TEXT,
        )
        | when(has_candles(setup), flag::CANDLES)
        | when(setup.exit_reasons, flag::EXIT_REASONS)
        | when(setup.entry_snapshots, flag::ENTRY_SNAPSHOTS);
    out.extend(flags.to_le_bytes());
    out.extend(setup.timezone_minutes.to_le_bytes());
    for value in [setup.balance, setup.maker_fee, setup.taker_fee] {
        out.extend(value.to_le_bytes());
    }
    let Delays {
        market,
        command,
        reply,
        private,
    } = setup.delays;
    for delay in [market, command, reply, private] {
        out.extend(delay.min.to_le_bytes());
        out.extend(delay.max.to_le_bytes());
    }
    Ok(())
}

/// The schema, which the binary form carries once and the text form not at all.
fn schema(out: &mut Vec<u8>, variant: &Variant) -> Result<(), InputError> {
    match &variant.strategies {
        Strategies::Text(_) => Ok(()),
        Strategies::Binary { schema, .. } => blob(out, schema, "the strategy schema"),
    }
}

/// One variant's strategies and the IDs to run.
fn body(out: &mut Vec<u8>, variant: &Variant) -> Result<(), InputError> {
    let strategies = match &variant.strategies {
        Strategies::Text(text) => text.as_bytes(),
        Strategies::Binary { snapshot, .. } => snapshot,
    };
    blob(out, strategies, "the strategies")?;
    count(out, variant.active.len(), "active strategies")?;
    for id in &variant.active {
        out.extend(id.to_le_bytes());
    }
    Ok(())
}

/// Markets, tapes, options and candles.
fn tail(out: &mut Vec<u8>, setup: &Setup) -> Result<(), InputError> {
    count(out, setup.markets.len(), "markets")?;
    for market in &setup.markets {
        string(out, &market.symbol, "a market name")?;
        string(out, &market.venue, "an exchange name")?;
        let bits = [
            market.background,
            market.futures,
            market.inverse,
            market.amends_in_place,
            market.btc,
            market.isolated,
        ];
        out.push((0..).zip(bits).map(|(at, on)| u8::from(on) << at).sum());
        for value in [
            market.price_step,
            market.qty_step,
            market.min_qty,
            market.min_notional,
            market.contract_size,
            market.leverage,
        ] {
            out.extend(value.to_le_bytes());
        }
    }
    count(out, setup.tapes.len(), "tapes")?;
    for tape in &setup.tapes {
        if tape.market >= setup.markets.len() {
            return Err(InputError::NoSuchMarket);
        }
        if tape.period.from >= tape.period.to {
            return Err(InputError::EmptyTape);
        }
        out.extend(tape.id.to_le_bytes());
        count(out, tape.market, "markets")?;
        count(out, tape.source, "sources")?;
        out.push(tape.role as u8);
        out.extend(tape.bin_zone_minutes.to_le_bytes());
        out.extend(tape.period.from.us().to_le_bytes());
        out.extend(tape.period.to.us().to_le_bytes());
    }
    count(out, setup.options.len(), "options")?;
    for (name, value) in &setup.options {
        string(out, name, "an option")?;
        string(out, value, "an option")?;
    }
    if has_candles(setup) {
        for market in &setup.markets {
            candles(out, &market.candles, setup.warmup)?;
        }
    }
    Ok(())
}

/// Whether any market brings candles: then every market says how many.
fn has_candles(setup: &Setup) -> bool {
    setup
        .markets
        .iter()
        .any(|market| !market.candles.is_empty())
}

/// One market's candles, 28 bytes a row.
fn candles(out: &mut Vec<u8>, rows: &[ChartCandle], warmup: UnixUs) -> Result<(), InputError> {
    if rows.len() > MAX_CANDLES {
        return Err(InputError::TooMany {
            what: "candles",
            limit: MAX_CANDLES,
        });
    }
    count(out, rows.len(), "candles")?;
    let mut last = i64::MIN;
    for row in rows {
        let open_ms = row.t_open_ms as i64;
        if open_ms as f64 != row.t_open_ms || open_ms % CANDLE_MS != 0 || open_ms <= last {
            return Err(InputError::Candle);
        }
        if UnixUs::from_ms(open_ms.saturating_add(CANDLE_MS)) > warmup {
            return Err(InputError::OpenCandle);
        }
        last = open_ms;
        out.extend(open_ms.to_le_bytes());
        for value in [row.open, row.high, row.low, row.close, row.quote_volume] {
            out.extend(value.to_le_bytes());
        }
    }
    Ok(())
}

/// A count or an index, two bytes.
fn count(out: &mut Vec<u8>, n: usize, what: &'static str) -> Result<(), InputError> {
    let n = u16::try_from(n).map_err(|_| InputError::TooMany {
        what,
        limit: usize::from(u16::MAX),
    })?;
    out.extend(n.to_le_bytes());
    Ok(())
}

/// Bytes after their four-byte length.
fn blob(out: &mut Vec<u8>, bytes: &[u8], what: &'static str) -> Result<(), InputError> {
    let n = u32::try_from(bytes.len()).map_err(|_| InputError::TooLong(what))?;
    out.extend(n.to_le_bytes());
    out.extend(bytes);
    Ok(())
}

/// UTF-8 after its two-byte length.
fn string(out: &mut Vec<u8>, text: &str, what: &'static str) -> Result<(), InputError> {
    let n = u16::try_from(text.len()).map_err(|_| InputError::TooLong(what))?;
    out.extend(n.to_le_bytes());
    out.extend(text.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests;
