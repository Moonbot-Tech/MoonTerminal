//! A run over a stretch of tape: what the library is told, and what it had to go without.
//!
//! The strategy trades from the tape's first moment to its last, but where the library is tried on
//! a real shot ([`DealRun::begun_with_its_order`]). Before the tape the market is five minute
//! candles up to the boundary at or before it, one added print at that boundary, and then the tape
//! itself ([`crate::request`] says why that print). BTC during the tape is its candles told as
//! prints. The exchange-wide deltas are what the report filed with the trades made there
//! during the run: for a real trade's run its own one number, for the whole of it.
//!
//! Two things of the core's own the run is told too: its round trip to the exchange, and on the
//! exchanges of [`tells_ticker`] the ticker it read. Without them the library puts the bot next to
//! the exchange and makes a ticker of the last print. For a real trade both are what the tuner
//! fills a [`Deal`] with before any replay.
//!
//! The market's steps are read off the tape and not off a core's catalogue, which needs a connected
//! core and tells today's: two months of tapes show steps the exchange has since cut. The least
//! order the exchange takes is therefore unknown, and a variant below it still trades.

use std::fmt;

use moon_market_record::candles::ChartCandle;
use moon_market_record::units::lot_of;
use moon_market_record::venue::{Brand, MarketKind, Venue};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::{Side, Tick};
use moon_tape_model::ticks::deltas::{CANDLE_MS, MINUTE_MS};
use moon_tape_model::ticks::drops::samples;
use moon_tape_model::ticks::entry::KIND_MOONSHOT;
use moon_tape_model::ticks::quotes::QuoteTrack;
use moon_tape_model::ticks::{Deal, infer_tick};

use super::history::{History, boundary_ms};
use crate::pool::Job;
use crate::request::{
    DelayUs, Delays, Market, Period, Role, Setup, Source, Tape, UnixUs, Variant, closed_candles,
};

/// The candles that fill the longest window a strategy reads, the 24-hour delta's 25 hours.
pub(super) const FULL_HISTORY: usize = 300;

/// The starting balance: more than any strategy asks for. A deal is scored by its prices, so what
/// a balance would limit is not part of the answer.
const BALANCE: f64 = 1_000_000.0;

/// The kinds of the tuner's trades the library refuses on a tape alone (asked of build
/// 20261223014642). The kinds the tuner itself leaves out (`scope::is_tunable`) never get here.
const NOT_FROM_A_TAPE: [&str; 6] = [
    "Combo",
    "Liquidations",
    "MoonNews",
    "Telegram",
    "TopMarket",
    "UDP",
];

/// Whether a strategy of this kind can be run from a tape alone.
pub fn runs_from_tape(kind: &str) -> bool {
    !NOT_FROM_A_TAPE.contains(&kind)
}

/// The size of the print added at the boundary: a price, and no volume to speak of.
const ADDED_QTY: f32 = 1e-3;

/// The way there and back between a bot and an exchange next to it, for a deal whose core's own
/// is not known ([`delays`]).
const DELAYS: Delays = {
    let near = DelayUs {
        min: 5_000,
        max: 20_000,
    };
    Delays {
        market: near,
        command: DelayUs {
            min: 5_000,
            max: 40_000,
        },
        reply: near,
        private: near,
    }
};

/// What is missing for a deal to be run at all. Meant for the page: every reason is a fact about
/// the deal the trader can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The kind of strategy acts on what no tape holds: a message, a news item, liquidations, the
    /// state of other markets.
    Kind,
    /// The strategy's settings of that day are not known.
    Settings,
    /// The tape does not reach from the entry to the exit in one piece: a long position is kept
    /// by its two ends, and what the price did between them nobody holds.
    WholeTape,
    /// The tape has too few prices to show the market's price step.
    PriceStep,
    /// The prints came without their quantities, and the library fills an order by them.
    Quantities,
    /// Some of the prints count contracts, or may, and it is not known what one is worth: an order
    /// filled by them would be filled by a wrong size. A connected core of the exchange tells.
    ContractSize,
    /// The store of the prints or of the candles cannot be read; asked again it may answer.
    Candles,
    /// The exchange is not one the library knows.
    Exchange,
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Kind => "this kind of strategy cannot be run from a tape",
            Self::Settings => "the strategy's settings of that day are not known",
            Self::WholeTape => "the tape does not reach from the entry to the exit in one piece",
            Self::PriceStep => "the tape does not show the price step",
            Self::Quantities => "the prints have no quantities",
            Self::ContractSize => "the size of the market's contract is not known",
            Self::Candles => "the candle store did not answer",
            Self::Exchange => "the library does not know this exchange",
        })
    }
}

impl std::error::Error for Missing {}

/// The stretch of tape a deal is run on: the covered one that holds it from entry to exit.
pub fn tape_of(deal: &Deal, covered: &Coverage) -> Result<(i64, i64), Missing> {
    let whole = |span: &&(i64, i64)| span.0 <= deal.buy_ms && deal.close_ms <= span.1;
    (covered.spans().iter().find(whole).copied()).ok_or(Missing::WholeTape)
}

/// What a run went without, and still answers for. A fact, not a warning by itself: whether it
/// mattered shows in the verdict.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Note {
    /// Fewer closed candles before the tape than the 24-hour delta needs: the long deltas and
    /// volumes are read over what there is.
    ShortHistory {
        /// Five-minute candles there are, of 300.
        candles: usize,
    },
    /// Nothing is known of BTC there: its deltas are zero.
    NoBtc,
    /// The library's own remark, in English.
    Library(String),
}

/// What a run had to go without, or what there is to know of its answer. A fact, not a warning by
/// itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Remark {
    /// As of a real trade's run.
    Run(Note),
    /// No trade of the exchange tells what its exchange-wide deltas were then: they are zero.
    NoMarketDeltas,
    /// The terminal has no recording of the market's ticker over the tape, on an exchange where the
    /// core's stops need it: the last print stands for it.
    NoTicker,
    /// It is not known how far the core is from the exchange: the run's is next to it.
    NoRoundTrip,
    /// No trade tells what the core's trades cost there: the exchange's usual fee is taken, and the
    /// per cent is of the whole position ([`super::tapes::Terms`]).
    UsualTerms,
}

/// The profile the strategies ran under.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// Shared options of the bot by MoonBot's names.
    pub options: Vec<(String, String)>,
    /// The zone of the strategies' schedules, minutes east of UTC.
    pub timezone_minutes: i32,
    /// The seed of the delays. Everything compared is run under one, so that two runs differ by
    /// what they were given and by nothing else; another seed shows what luck there is in it.
    pub seed: u64,
}

impl Default for Profile {
    /// A core on UTC that reads its deltas off the trades, as MoonBot is set up out of the box.
    fn default() -> Self {
        Self {
            options: vec![("DeltasByTrades".into(), "True".into())],
            timezone_minutes: 0,
            seed: 42,
        }
    }
}

/// What a deal's run is made of.
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    /// The deal.
    pub deal: &'a Deal,
    /// Where it was traded; `None` for an exchange the terminal's directory does not name.
    pub venue: Option<Venue>,
    /// Its prints WITH their quantities in coins, ascending. The tuner's table keeps them without
    /// (`PackedTape`); the tape store has them.
    pub ticks: &'a [Tick],
    /// What the prints are exhaustive over.
    pub covered: &'a Coverage,
    /// The candles before and beside it.
    pub history: &'a History,
    /// The profile.
    pub profile: &'a Profile,
}

/// What a run over a stretch of tape is made of, whoever asked for it: a trade of the report
/// ([`DealRun`]) or the tape by itself ([`super::tapes`]).
#[derive(Clone, Copy, Debug)]
pub struct TapeInputs<'a> {
    /// The kind of the strategy, as `strategies.sqlite` spells it.
    pub kind: &'a str,
    /// The market's coin.
    pub coin: &'a str,
    /// Where it trades; `None` for an exchange the terminal's directory does not name.
    pub venue: Option<Venue>,
    /// Its prints WITH their quantities in coins, ascending, from anywhere before the stretch to anywhere
    /// after it.
    pub ticks: &'a [Tick],
    /// The stretch the prints are exhaustive over, both ends included, Unix ms: the market of the
    /// run.
    pub tape: (i64, i64),
    /// The part of it the strategy trades in; before it the strategy only watches. A run ends with
    /// it.
    pub trade: (i64, i64),
    /// The position's leverage. The library reserves margin by it and nothing else, and the
    /// balance is more than any strategy asks for: where it is not known, one.
    pub leverage: f64,
    /// The exchange-wide deltas over an hour and over a day known during the run, ascending by
    /// Unix ms: each holds until the next, and the first of them before it too. Empty when none is.
    pub market_deltas: &'a [(i64, f64, f64)],
    /// The recorded ticker, where there is one; read on the exchanges of [`tells_ticker`].
    pub quotes: Option<&'a QuoteTrack>,
    /// The way of the core's orders to the exchange and back, milliseconds ([`delays`]).
    pub round_trip_ms: Option<f64>,
    /// The fee of one side, as a fraction of turnover ([`usual_fee`] where it is not known).
    pub fee: f64,
    /// The candles before and beside the tape.
    pub history: &'a History,
    /// The profile.
    pub profile: &'a Profile,
}

/// A stretch of tape ready to be run for any variants.
#[derive(Clone, Debug)]
pub struct TapeRun {
    sources: Vec<Source>,
    setup: Setup,
    /// What the run goes without.
    remarks: Vec<Remark>,
}

/// One deal ready to be run for any variants.
#[derive(Clone, Debug)]
pub struct DealRun {
    run: TapeRun,
}

impl DealRun {
    /// Put a deal's run together: the whole stretch of tape it was made on.
    pub fn new(inputs: &Inputs<'_>) -> Result<Self, Missing> {
        let deal = inputs.deal;
        let venue = inputs.venue.ok_or(Missing::Exchange)?;
        if !runs_from_tape(&deal.kind) {
            return Err(Missing::Kind);
        }
        let tape = tape_of(deal, inputs.covered)?;
        let ticks = within(inputs.ticks, tape);
        if ticks.is_empty() {
            return Err(Missing::WholeTape);
        }
        let run = TapeRun::new(&TapeInputs {
            kind: &deal.kind,
            coin: &deal.coin,
            venue: Some(venue),
            ticks,
            tape,
            trade: tape,
            leverage: deal.leverage.unwrap_or(1.0),
            market_deltas: &[(tape.0, deal.deltas.market1h, deal.deltas.market24h)],
            quotes: deal.quotes.as_deref(),
            round_trip_ms: deal.round_trip_ms,
            fee: usual_fee(venue),
            history: inputs.history,
            profile: inputs.profile,
        })?;
        Ok(Self { run })
    }

    /// The run with the strategy starting to trade when the core created the order that was filled,
    /// where that order is one a shot keeps in the market; before it the strategy watches.
    ///
    /// A shot cancels its order every `AutoCancelBuy` seconds and places a new one from the price of
    /// that moment, so where the order stands when the price falls depends on when the cycle began,
    /// and two runs begun half a minute apart keep apart however long they go on. The core's cycle
    /// is known by the order's creation: begun with it, the run repeats noticeably more real exits,
    /// and with the timer off as many as before (measured 2026-12-23). The other kinds place an order
    /// for a signal, which has to be seen first. It is for holding a run against the real trade
    /// alone: a variant would have had its orders before that one too.
    pub(super) fn begun_with_its_order(mut self, deal: &Deal) -> Self {
        let created = (deal.order_open_ms()).filter(|_| deal.kind == KIND_MOONSHOT);
        if let Some(created) = created.map(UnixUs::from_ms) {
            let trade = &mut self.run.setup.trade;
            trade.from = trade.from.max(created);
        }
        self
    }

    /// The run under these settings, with its events.
    pub(super) fn job(self, settings: Variant) -> Job {
        self.run.job(true, vec![settings])
    }
}

/// The prints inside a stretch, both its ends included.
fn within(ticks: &[Tick], (from_ms, to_ms): (i64, i64)) -> &[Tick] {
    let from = ticks.partition_point(|tick| tick.time_ms < from_ms as f64);
    let to = ticks.partition_point(|tick| tick.time_ms <= to_ms as f64);
    ticks.get(from..to).unwrap_or_default()
}

impl TapeRun {
    /// Put a run together.
    pub fn new(inputs: &TapeInputs<'_>) -> Result<Self, Missing> {
        let TapeInputs {
            coin,
            history,
            profile,
            ..
        } = *inputs;
        let venue = inputs.venue.ok_or(Missing::Exchange)?;
        if !runs_from_tape(inputs.kind) {
            return Err(Missing::Kind);
        }
        let span = (inputs.tape.0, inputs.tape.1.min(inputs.trade.1));
        let ticks = within(inputs.ticks, span);
        let first = ticks.first().ok_or(Missing::PriceStep)?;
        let price_step = infer_tick(ticks).ok_or(Missing::PriceStep)?;
        let inverse = venue.kind == MarketKind::Quarterly;
        let quantities = ticks.iter().map(|tick| f64::from(tick.qty));
        let lot = lot_of(quantities).ok_or(Missing::Quantities)?;
        // A market settled in the coin is counted by the library in contracts.
        let contract_size = if inverse { contract_worth(coin) } else { 1.0 };
        let qty_step = if inverse { 1.0 } else { lot };

        let trade = Period::covering_ms((inputs.trade.0.max(span.0), span.1));
        let boundary = boundary_ms(span.0);
        let warmup = UnixUs::from_ms(boundary);
        let candles = closed_candles(&history.coin, warmup);
        let mut remarks = Vec::new();
        if candles.len() < FULL_HISTORY {
            remarks.push(Remark::Run(Note::ShortHistory {
                candles: candles.len(),
            }));
        }

        let own_btc = coin.eq_ignore_ascii_case("BTC");
        let market = Market {
            symbol: symbol(coin),
            venue: venue.brand.display().into(),
            background: false,
            futures: venue.kind != MarketKind::Spot,
            inverse,
            amends_in_place: venue.kind != MarketKind::Spot,
            btc: false,
            isolated: false,
            price_step,
            qty_step,
            min_qty: qty_step,
            min_notional: 0.0,
            contract_size,
            leverage: inputs.leverage.max(1.0),
            candles: candles.to_vec(),
        };

        // An older candle's price would be told as a jump at the boundary.
        let before =
            (candles.last()).filter(|candle| candle.t_open_ms as i64 + CANDLE_MS == boundary);
        let added = Tick {
            time_ms: boundary as f64,
            price: before.map_or(first.price, |candle| candle.close),
            qty: ADDED_QTY,
            side: Side::Buy,
        };
        let mut prints = vec![added];
        if inverse {
            prints.extend(contracts(ticks, contract_size));
        } else {
            prints.extend_from_slice(ticks);
        }
        let whole = Period {
            from: warmup,
            to: trade.to,
        };
        let mut markets = vec![market];
        let mut rows = vec![(0, Role::Trades, Source::prints(&prints))];
        for (role, over_hour) in [
            (Role::ExchangeDelta1h, true),
            (Role::ExchangeDelta24h, false),
        ] {
            let known = (inputs.market_deltas.iter())
                .map(|&(at, h1, h24)| (at, if over_hour { h1 } else { h24 }));
            let held = held_through(known, (boundary, span.1));
            if !held.is_empty() {
                rows.push((0, role, Source::values(held)));
            }
        }
        let ticker = ticker(inputs.quotes, venue, &prints, (boundary, span.1));
        if !ticker.is_empty() {
            rows.push((0, Role::Ticker, Source::values(ticker)));
        } else if tells_ticker(venue) {
            remarks.push(Remark::NoTicker);
        }
        if inputs.market_deltas.is_empty() {
            remarks.push(Remark::NoMarketDeltas);
        }
        if inputs.round_trip_ms.is_none() {
            remarks.push(Remark::NoRoundTrip);
        }
        let btc = (history.btc.as_ref()).map(|btc| (btc, btc_prints(btc, boundary, span.1)));
        match btc {
            Some((btc, prints)) if !prints.is_empty() => {
                markets.push(Market {
                    symbol: symbol("BTC"),
                    background: true,
                    inverse: false,
                    btc: true,
                    price_step: 0.1,
                    qty_step: 0.001,
                    min_qty: 0.001,
                    contract_size: 1.0,
                    candles: closed_candles(&btc.fives, warmup).to_vec(),
                    ..markets[0].clone()
                });
                rows.push((1, Role::Trades, Source::prints(&prints)));
            }
            // The deal's own market is the BTC the strategy reads.
            _ if own_btc => markets[0].btc = true,
            _ => remarks.push(Remark::Run(Note::NoBtc)),
        }

        let tapes = (rows.iter().zip(1..).enumerate())
            .map(|(source, (&(market, role, _), id))| Tape {
                id,
                market,
                source,
                role,
                bin_zone_minutes: 0,
                period: whole,
            })
            .collect();
        Ok(Self {
            sources: rows.into_iter().map(|(.., source)| source).collect(),
            setup: Setup {
                seed: profile.seed,
                warmup,
                trade,
                events: false,
                exit_reasons: false,
                delay_prints: false,
                fixed_phase: true,
                timezone_minutes: profile.timezone_minutes,
                balance: BALANCE,
                maker_fee: inputs.fee,
                taker_fee: inputs.fee,
                delays: delays(inputs.round_trip_ms),
                markets,
                tapes,
                options: profile.options.clone(),
            },
            remarks,
        })
    }

    /// What one contract is worth, on a market counted in contracts.
    pub fn contract(&self) -> Option<f64> {
        let market = self.setup.markets.first().filter(|market| market.inverse)?;
        Some(market.contract_size)
    }

    /// What the run goes without.
    pub fn remarks(&self) -> &[Remark] {
        &self.remarks
    }

    /// The run for these variants.
    pub fn job(mut self, events: bool, variants: Vec<Variant>) -> Job {
        self.setup.events = events;
        Job {
            sources: self.sources,
            setup: self.setup,
            variants: variants.into(),
        }
    }
}

/// A value known at some moments, as it is told over a run: from its start to its end, each held
/// until the next.
fn held_through(
    known: impl Iterator<Item = (i64, f64)>,
    (from_ms, to_ms): (i64, i64),
) -> Vec<(f64, f32)> {
    let mut told: Vec<(f64, f32)> = Vec::new();
    for (at, value) in known {
        let at = at.clamp(from_ms, to_ms) as f64;
        let first = told.is_empty();
        told.push((if first { from_ms as f64 } else { at }, value as f32));
    }
    if let Some(&(_, last)) = told.last() {
        told.push((to_ms as f64, last));
    }
    told
}

/// The market's name for the library, which reads the coin back off it for the strategies' lists:
/// the exchange's own spelling (`BEN-USDT-SWAP`) would not match them.
fn symbol(coin: &str) -> String {
    format!("{coin}USDT")
}

/// Whether the recorded ticker is told to the library on this exchange.
///
/// The core's stops watch its ticker, and a limit exit that crosses the market fills at it. The
/// library makes one of the last print, which on a market that prints a few times a minute is far
/// from where the book stands; the recorded one ([`moon_tape_model::ticks::quotes`]) is the core's
/// own, stamped to about a second. On Gate, Hyperliquid and OKX it repeats more exits, measured
/// apart on the latest two weeks and on the month before them. On Binance and Bybit, whose tapes
/// are dense, the second it may be off by costs what the ticker gives, and more; spot has none
/// recorded.
pub fn tells_ticker(venue: Venue) -> bool {
    matches!(venue.brand, Brand::Gate | Brand::Hyperliquid | Brand::Okx)
}

/// The ticker over the run, `(Unix ms, price)`: the middle of the recorded one, and through what the
/// recording does not hold the last print, every two seconds as the library itself takes it. A
/// value told holds until the next, so a hole left alone would stand on the price before it. Empty
/// where nothing of the run is recorded: the library makes its own then.
///
/// Args:
///     quotes: The recording.
///     venue: Its exchange.
///     prints: The run's prints, from its first moment on.
///     span: The run, both ends included, Unix ms.
fn ticker(
    quotes: Option<&QuoteTrack>,
    venue: Venue,
    prints: &[Tick],
    (from_ms, to_ms): (i64, i64),
) -> Vec<(f64, f32)> {
    let Some(quotes) = quotes.filter(|_| tells_ticker(venue)) else {
        return Vec::new();
    };
    // The point in force where the run starts, and every one after it.
    let next = |at| quotes.next_point(at, to_ms);
    let first = (quotes.at(from_ms).map(|_| from_ms)).or_else(|| next(from_ms));
    if first.is_none() {
        return Vec::new();
    }
    let mut told: Vec<_> = std::iter::successors(first, |&at| next(at))
        .filter_map(|at| Some((at as f64, quotes.at(at)?.mid() as f32)))
        .collect();
    let holes = samples(prints, from_ms, to_ms).into_iter();
    told.extend(
        holes
            .filter(|&(at, _)| quotes.at(at).is_none())
            .map(|(at, price)| (at as f64, price as f32)),
    );
    told.sort_by(|a, b| a.0.total_cmp(&b.0));
    told
}

/// The delays of a core: where its archived round trip is longer than [`DELAYS`] ever
/// draw, half of it on the way there and half on the way back, each a quarter longer or shorter.
/// A shorter one they hold already, and the archive's stamps, sixteen milliseconds apart on
/// Windows, tell no more of it.
///
/// On Hyperliquid an order takes most of a second to move, and every step of a sell line waits for
/// the one before it: with the default the line runs ahead of the core's by a second a step.
fn delays(round_trip_ms: Option<f64>) -> Delays {
    let drawn_ms = f64::from(DELAYS.command.max + DELAYS.reply.max) / 1000.0;
    let known = round_trip_ms.filter(|&ms| ms > drawn_ms && ms < 60_000.0);
    let Some(round_trip_ms) = known else {
        return DELAYS;
    };
    let half_us = round_trip_ms * 500.0;
    let half = DelayUs {
        min: (half_us * 0.75) as u32,
        max: (half_us * 1.25) as u32,
    };
    Delays {
        command: half,
        reply: half,
        ..DELAYS
    }
}

/// What a contract of a coin-settled market is worth, in dollars: Binance has the only such markets
/// here, and one worth for BTC and one for every other coin.
fn contract_worth(coin: &str) -> f64 {
    if coin.eq_ignore_ascii_case("BTC") {
        100.0
    } else {
        10.0
    }
}

/// A coin-settled market's prints, their quantities turned from coins into the contracts the library
/// counts there. A print is a whole number of them: what is left over is its price told in seven
/// digits.
fn contracts(ticks: &[Tick], contract_size: f64) -> impl Iterator<Item = Tick> + '_ {
    ticks.iter().map(move |tick| {
        let worth = f64::from(tick.qty) * f64::from(tick.price);
        Tick {
            qty: (worth / contract_size).round() as f32,
            ..*tick
        }
    })
}

/// The usual fee of one side, as a fraction of turnover. Of a real trade's run it decides no money,
/// only the level of a stop that holds the entry's price.
pub fn usual_fee(venue: Venue) -> f64 {
    match (venue.brand, venue.kind) {
        (Brand::Binance, MarketKind::Spot) => 0.000_75,
        (Brand::Binance, _) => 0.000_4,
        _ => 0.001,
    }
}

/// BTC during the run as prints: its minutes, and its five-minute candles where no minute is held.
fn btc_prints(btc: &super::history::Btc, from_ms: i64, to_ms: i64) -> Vec<Tick> {
    let bucket = |row: &ChartCandle| (row.t_open_ms as i64).div_euclid(CANDLE_MS);
    let inside = |row: &&ChartCandle| (from_ms..=to_ms).contains(&(row.t_open_ms as i64));
    let has_minute =
        |five: &ChartCandle| (btc.minutes.binary_search_by_key(&bucket(five), bucket)).is_ok();
    let minutes = btc
        .minutes
        .iter()
        .filter(inside)
        .map(|row| (row, MINUTE_MS));
    let fives = (btc.fives.iter().filter(inside))
        .filter(|five| !has_minute(five))
        .map(|row| (row, CANDLE_MS));
    let mut prints: Vec<Tick> = minutes
        .chain(fives)
        .flat_map(|(row, span)| candle_prints(row, span))
        .filter(|print| print.time_ms <= to_ms as f64)
        .collect();
    prints.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    if prints.is_empty() {
        // The last price before the run, held through it: the deltas then stand where they stood.
        let last = btc.fives.iter().rfind(|row| row.t_open_ms < from_ms as f64);
        prints.extend(last.map(|row| Tick {
            time_ms: from_ms as f64,
            price: row.close,
            qty: ADDED_QTY,
            side: Side::Buy,
        }));
    }
    prints
}

/// A candle as four prints a quarter of it apart: its open, the end it turned away from, the end
/// it went to, its close.
fn candle_prints(row: &ChartCandle, span_ms: i64) -> [Tick; 4] {
    let (up, down) = (Side::Buy, Side::Sell);
    let path = if row.close >= row.open {
        [
            (row.open, up),
            (row.low, down),
            (row.high, up),
            (row.close, up),
        ]
    } else {
        [
            (row.open, down),
            (row.high, up),
            (row.low, down),
            (row.close, down),
        ]
    };
    let mut at = row.t_open_ms;
    path.map(|(price, side)| {
        let time_ms = at;
        at += span_ms as f64 / 4.0;
        Tick {
            time_ms,
            price,
            // A quiet minute has a price and no volume, and the library takes no print of nothing.
            qty: (row.volume / 4.0).max(ADDED_QTY),
            side,
        }
    })
}

#[cfg(test)]
mod tests;
