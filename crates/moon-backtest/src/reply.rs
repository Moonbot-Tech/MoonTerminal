//! What a run answers: a summary, the deals, and the annotated events behind them.
//!
//! Identifiers — of events, orders and deals — are the run's own and mean nothing outside it. Two
//! runs are compared by strategy, side, time, price and quantity.

use std::fmt;

use moon_tape_model::tape::Side;

use crate::request::UnixUs;

/// Bytes of one deal.
const DEAL_BYTES: usize = 124;

/// Bytes of the market at a deal's entry, after the deal
/// ([`crate::request::Setup::entry_snapshots`]).
const SNAPSHOT_BYTES: usize = 100;

/// Bytes of what closed a deal, the last of its row ([`crate::request::Setup::exit_reasons`]).
const REASON_BYTES: usize = 1;

/// [`RunDeal::exit_code`] of an exit that was filled where it was first placed.
const FIRST_TAKE_PROFIT: u8 = 19;

/// Bytes of one event.
const EVENT_BYTES: usize = 88;

/// The library's refusal of a request or of one variant of a batch, in its own words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// Its code, in the manner of HTTP: 400 for bytes it cannot read, 422 for conditions it
    /// cannot run.
    pub code: u32,
    /// Its explanation, in English.
    pub text: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MoonBacktest refused: {} (code {})",
            self.text, self.code
        )
    }
}

impl std::error::Error for Refusal {}

/// A reply that does not have the documented layout, and the part that broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed(pub(crate) &'static str);

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unreadable MoonBacktest reply: {}", self.0)
    }
}

impl std::error::Error for Malformed {}

/// The outcome of one variant.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The account over the run.
    pub summary: Summary,
    /// Every deal, in the library's order.
    pub deals: Vec<RunDeal>,
    /// The events, ascending; empty when the run was asked for none.
    pub events: Vec<RunEvent>,
}

/// The account over one run. Money is in the account's currency.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// The seed of the delays, drawn or given; giving it back repeats them.
    pub seed: u64,
    /// The traded stretch's start.
    pub from: UnixUs,
    /// Its end.
    pub to: UnixUs,
    /// Prints the exchange processed, those not yet delivered to the strategies included.
    pub prints: u64,
    /// The starting balance.
    pub start_balance: f64,
    /// Free funds at the end.
    pub free: f64,
    /// Funds reserved by orders and positions at the end.
    pub reserved: f64,
    /// The result of what was closed, fees taken.
    pub realized: f64,
    /// The result of what is still open.
    pub unrealized: f64,
    /// Fees paid.
    pub fees: f64,
    /// The balance and everything open, at the end.
    pub end_equity: f64,
    /// The deepest fall of the balance from its peak.
    pub max_drawdown: f64,
    /// Orders still standing at the end.
    pub open_orders: u32,
    /// Positions still open at the end.
    pub open_positions: u32,
    /// Commands still on their way to the exchange at the end.
    pub pending_commands: u32,
    /// The version of the strategy rules the library was built from.
    pub rules: String,
    /// What the library modelled, lacked or skipped, in its own words. Meant for the user.
    pub notes: Vec<String>,
}

/// Where a deal was left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DealExit {
    /// The last fill of the exit.
    pub at: UnixUs,
    /// Its average price.
    pub price: f64,
}

/// One deal of the run.
#[derive(Clone, Debug, PartialEq)]
pub struct RunDeal {
    /// The run's number for it.
    pub id: u64,
    /// The strategy that made it.
    pub strategy_id: u64,
    /// The [`crate::request::Tape::id`] it was made on.
    pub tape_id: u64,
    /// The order that opened it; zero for a joined position.
    pub entry_order: u64,
    /// The order that closed it, or stands to; zero for none.
    pub exit_order: u64,
    /// Index into [`crate::request::Setup::markets`].
    pub market: usize,
    /// Whether it sells first.
    pub short: bool,
    /// Whether it is over. A deal left with less than the exchange's least lot counts as over
    /// while the rest stays on the account: see `exited_qty`.
    pub closed: bool,
    /// The entry's fill.
    pub entry_at: UnixUs,
    /// Its average price.
    pub entry_price: f64,
    /// The exit; `None` while nothing was sold back.
    pub exit: Option<DealExit>,
    /// Quantity bought, or sold short.
    pub entered_qty: f64,
    /// Quantity sold back.
    pub exited_qty: f64,
    /// Fees of both sides.
    pub fees: f64,
    /// The result of the exited part, fees taken.
    pub realized: f64,
    /// The market's price at the end of the run, for what is still open.
    pub mark_price: f64,
    /// The result of the open part at that price.
    pub unrealized: f64,
    /// What the last fill of the exit was of, where the run was asked for it
    /// ([`Report::exit_reason`] reads it): zero before any, an [`ExitReason`], or 19 for an exit
    /// nothing had moved.
    pub exit_code: Option<u8>,
    /// The market at the entry, where the run was asked for it.
    pub snapshot: Option<EntrySnapshot>,
}

/// The market as the strategy's filters saw it when a deal was entered.
#[derive(Clone, Debug, PartialEq)]
pub struct EntrySnapshot {
    /// The figures, in the order of [`SNAPSHOT_FIELDS`]. What the run was not given is zero: the
    /// exchange's deltas, the mark price, BTC.
    pub values: [f32; SNAPSHOT_FIELDS.len()],
    /// From the last fill of the entry to the first take on the exchange, ms; zero when it was not
    /// measured.
    pub lag_tp_ms: i64,
}

/// What [`EntrySnapshot::values`] are, by the names the report has for the same figures of a real
/// trade.
pub const SNAPSHOT_FIELDS: [&str; 23] = [
    "btc1hdelta",
    "btc24hdelta",
    "btc5mdelta",
    "dbtc1m",
    "exchange1hdelta",
    "exchange24hdelta",
    "bvsvratio",
    "pump1h",
    "dump1h",
    "d24h",
    "d3h",
    "d1h",
    "d15m",
    "d5m",
    "d1m",
    "pricebug",
    "vd1m",
    "hvol",
    "hvolf",
    "dvol",
    "da1m",
    "d5s",
    "dmark",
];

/// Something that happened in the run.
#[derive(Clone, Debug, PartialEq)]
pub struct RunEvent {
    /// When.
    pub at: UnixUs,
    /// The run's number for it.
    pub id: u64,
    /// The earlier event that led to it; zero for none.
    pub cause: u64,
    /// The strategy concerned; zero for none.
    pub strategy_id: u64,
    /// The tape concerned; zero for none.
    pub tape_id: u64,
    /// The order concerned; zero for none.
    pub order_id: u64,
    /// The deal concerned; zero for none.
    pub deal_id: u64,
    /// Index into [`crate::request::Setup::markets`].
    pub market: usize,
    /// What happened; `None` for a kind newer than this version knows — the library is updated
    /// apart from it.
    pub kind: Option<EventKind>,
    /// The order's side; `None` for an event without an order.
    pub side: Option<Side>,
    /// The reason's code, read by [`Report::reason`]: its meaning depends on the kind and on
    /// whose order it was.
    pub reason_code: u16,
    /// The trigger key set or cleared, for the events about keys.
    pub trigger_key: u16,
    /// The price concerned.
    pub price: f64,
    /// The quantity concerned.
    pub qty: f64,
    /// The quantity left unfilled.
    pub remaining: f64,
}

/// Define an enum over the protocol's numbers, with the way back from a number.
macro_rules! coded {
    (
        $(#[$doc:meta])* $name:ident: $code:ty;
        $($(#[$item_doc:meta])* $item:ident = $value:literal,)+
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$item_doc])* $item,)+
        }

        impl $name {
            /// Read the protocol's number; `None` for one this version does not know.
            pub const fn from_code(code: $code) -> Option<Self> {
                match code {
                    $($value => Some(Self::$item),)+
                    _ => None,
                }
            }
        }
    };
}

coded! {
    /// What an event is.
    EventKind: u8;
    /// A strategy detected its signal.
    Detect = 1,
    /// A trigger key was set.
    KeySet = 2,
    /// A trigger key was cleared.
    KeyCleared = 3,
    /// A signal was passed over.
    Skipped = 4,
    /// An order was sent.
    PlaceSent = 5,
    /// An order stands in the book.
    Placed = 6,
    /// A move of an order was sent.
    MoveSent = 7,
    /// An order stands at its new price.
    Moved = 8,
    /// A cancellation was sent.
    CancelSent = 9,
    /// An order left the book.
    Cancelled = 10,
    /// An order was filled, wholly or in part.
    Fill = 11,
    /// The exchange's answer arrived.
    Answered = 12,
    /// The exchange's private notification arrived.
    Notified = 13,
    /// A stop fired.
    Stop = 14,
    /// Positions were joined or split.
    Joined = 15,
    /// Another attempt.
    Retry = 16,
    /// A penalty was set.
    Penalty = 17,
    /// The bot is done with a deal.
    Finished = 18,
}

coded! {
    /// Why a trigger key was set.
    KeyReason: u16;
    /// A signal.
    Signal = 0,
    /// A purchase, or its order kept by a shot strategy.
    Entry = 1,
    /// A profitable exit.
    Profit = 2,
    /// A losing exit.
    Loss = 3,
}

coded! {
    /// Why a signal was passed over.
    SkipReason: u16;
    /// The price or the lot.
    PriceOrLot = 2,
    /// The admission check.
    Admission = 3,
    /// The ratio of bought to sold volume.
    BvSv = 4,
    /// No coins to sell on spot.
    NoCoins = 5,
    /// Cancelled before it was placed.
    CancelledEarly = 6,
    /// The session's limit.
    Session = 101,
    /// The market's penalty.
    MarketPenalty = 102,
    /// Trading is paused.
    TradePause = 103,
    /// Detection is paused.
    DetectPause = 104,
    /// `MaxBalance`.
    MaxBalance = 105,
    /// The market is taken.
    MarketBusy = 106,
    /// `MaxOrdersPerMarket`.
    MaxOrdersPerMarket = 107,
    /// `MaxActiveOrders`.
    MaxActiveOrders = 108,
    /// `MaxMarkets`.
    MaxMarkets = 109,
    /// Free funds.
    FreeFunds = 110,
    /// The profile's `MaxOrders`.
    MaxOrders = 111,
    /// The order's size.
    Size = 112,
    /// `MinFreeBalance`.
    MinFreeBalance = 113,
}

coded! {
    /// Why an entry order was moved or cancelled.
    EntryReason: u16;
    /// There was no price.
    NoPrice = 1,
    /// The strategy was stopped.
    StrategyStopped = 2,
    /// Its time ran out.
    Expired = 3,
    /// It was filled in part.
    PartlyFilled = 4,
    /// The market came closer.
    MarketNearer = 5,
    /// The market went away.
    MarketFarther = 6,
}

coded! {
    /// Why an exit order was moved, or what stop fired.
    ExitReason: u16;
    /// A trigger key.
    TriggerKey = 1,
    /// A formula.
    Formula = 2,
    /// A filter.
    Filter = 3,
    /// The market is delisted.
    Delisting = 4,
    /// The first stop.
    StopLoss = 5,
    /// The second stop.
    SecondStop = 6,
    /// The third stop.
    ThirdStop = 7,
    /// The trailing stop.
    Trailing = 8,
    /// The ratio of bought to sold volume.
    BvSv = 9,
    /// `VStop`.
    VStop = 10,
    /// The stop kept on the exchange.
    ExchangeStop = 11,
    /// `SellShot`.
    SellShot = 12,
    /// `SellSpread`.
    SellSpread = 13,
    /// `SellLevel`.
    SellLevel = 14,
    /// `PriceDown`.
    PriceDown = 15,
    /// `Pump`.
    Pump = 16,
    /// A limit exit called by a filter.
    FilterLimit = 17,
    /// The trader's command.
    Trader = 18,
}

coded! {
    /// What a deal is after positions were joined or split.
    JoinReason: u16;
    /// One that was there before.
    Earlier = 0,
    /// A new exit.
    NewExit = 1,
}

coded! {
    /// What a penalty holds back.
    PenaltyScope: u16;
    /// The strategy's session.
    Session = 1,
    /// The market.
    Market = 2,
}

/// Why an event happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Of a key being set.
    Key(KeyReason),
    /// Of a signal being passed over.
    Skip(SkipReason),
    /// Of an entry order being moved or cancelled.
    Entry(EntryReason),
    /// Of an exit order being moved or cancelled, or of a stop.
    Exit(ExitReason),
    /// Of positions being joined or split.
    Join(JoinReason),
    /// Of a penalty.
    Penalty(PenaltyScope),
    /// The event gives none, or a code this version has no name for.
    Unnamed(u16),
}

impl Report {
    /// Why an event of this report happened.
    ///
    /// Moves and cancellations of entries and of exits share their numbers with different
    /// meanings, so the order's place in its deal decides which are read. An order whose deal is
    /// not in the report is an entry that was never filled.
    pub fn reason(&self, event: &RunEvent) -> Reason {
        let code = event.reason_code;
        let Some(kind) = event.kind else {
            return Reason::Unnamed(code);
        };
        let named = match kind {
            EventKind::KeySet => KeyReason::from_code(code).map(Reason::Key),
            EventKind::Skipped => SkipReason::from_code(code).map(Reason::Skip),
            EventKind::Stop => ExitReason::from_code(code).map(Reason::Exit),
            EventKind::Joined => JoinReason::from_code(code).map(Reason::Join),
            EventKind::Penalty => PenaltyScope::from_code(code).map(Reason::Penalty),
            EventKind::MoveSent
            | EventKind::Moved
            | EventKind::CancelSent
            | EventKind::Cancelled => {
                match self.deals.iter().find(|deal| deal.id == event.deal_id) {
                    Some(deal) if deal.entry_order != event.order_id => {
                        ExitReason::from_code(code).map(Reason::Exit)
                    }
                    _ => EntryReason::from_code(code).map(Reason::Entry),
                }
            }
            _ => None,
        };
        named.unwrap_or(Reason::Unnamed(code))
    }

    /// What drove a deal to the price it closed at: the last move of its exit order that took
    /// effect, or a stop that needed no move. A move still on its way when the order was filled
    /// did not make the price.
    ///
    /// Returns:
    ///     `None` for a deal that is still open, one that closed at the price its exit was placed
    ///     at, and any deal of a run without events that was not asked for the reasons either.
    pub fn exit_reason(&self, deal: &RunDeal) -> Option<ExitReason> {
        let exit = deal.exit.filter(|_| deal.closed)?;
        if let Some(code) = deal.exit_code {
            return ExitReason::from_code(code.into()).filter(|_| code != FIRST_TAKE_PROFIT);
        }
        let mut moved_by = None;
        let mut late = false;
        for event in self.events.iter().rev().filter(|e| e.at <= exit.at) {
            let of_exit = event.order_id == deal.exit_order;
            match event.kind {
                Some(EventKind::Moved) if of_exit && moved_by.is_none() => {
                    moved_by = Some(event.cause);
                }
                // The reason is on the command, which the applied move points back to.
                Some(EventKind::MoveSent) if moved_by == Some(event.id) => {
                    return ExitReason::from_code(event.reason_code);
                }
                Some(EventKind::MoveSent) if of_exit => late = true,
                Some(EventKind::Stop) if event.deal_id == deal.id && !late => {
                    return ExitReason::from_code(event.reason_code);
                }
                _ => {}
            }
        }
        None
    }
}

/// How a run stands, from the reply to Get.
#[derive(Debug, PartialEq)]
pub(crate) enum State<'a> {
    /// Under way, this many hundredths of a per cent through the tape.
    Running(u16),
    /// Finished; its three sections.
    Done([&'a [u8]; 3]),
    /// Stopped on request.
    Stopped,
}

/// Read the reply to Get.
pub(crate) fn state(reply: &[u8]) -> Result<State<'_>, Malformed> {
    let mut bytes = Bytes(reply);
    let state = match bytes.u8()? {
        0 => State::Running(bytes.u16()?),
        1 => State::Done(bytes.sections()?),
        2 => State::Stopped,
        _ => return Err(Malformed("the state of the run")),
    };
    bytes.end()?;
    Ok(state)
}

/// The length of a deal's row, with what the run was asked to put after the deal.
const fn deal_bytes(snapshot: bool, reason: bool) -> usize {
    DEAL_BYTES + if snapshot { SNAPSHOT_BYTES } else { 0 } + if reason { REASON_BYTES } else { 0 }
}

/// Read the three sections of an ordinary run.
pub(crate) fn report([summary, deals, events]: [&[u8]; 3]) -> Result<Report, Malformed> {
    let (summary, count) = read_summary(summary)?;
    // The row is as long as the run was asked to make it; the count tells which it is.
    let (snapshot, reason) = [(false, true), (true, false), (true, true)]
        .into_iter()
        .find(|&(snapshot, reason)| {
            count.checked_mul(deal_bytes(snapshot, reason)) == Some(deals.len())
        })
        .unwrap_or((false, false));
    Ok(Report {
        summary,
        deals: rows(deals, deal_bytes(snapshot, reason), |row| {
            read_deal(row, snapshot, reason)
        })?,
        events: rows(events, EVENT_BYTES, read_event)?,
    })
}

/// Read the first section of a batch: one answer a variant, in the request's order.
pub(crate) fn batch(section: &[u8]) -> Result<Vec<Result<Report, Refusal>>, Malformed> {
    let mut bytes = Bytes(section);
    let count = bytes.u32()?;
    let mut answers = Vec::new();
    for _ in 0..count {
        let code = bytes.u32()?;
        answers.push(if code == 0 {
            Ok(report(bytes.sections()?)?)
        } else {
            Err(Refusal {
                code,
                text: bytes.string()?,
            })
        });
    }
    bytes.end()?;
    Ok(answers)
}

/// [`batch`] of a request with so many variants.
pub(crate) fn batch_of(
    section: &[u8],
    variants: usize,
) -> Result<Vec<Result<Report, Refusal>>, Malformed> {
    let answers = batch(section)?;
    if answers.len() != variants {
        return Err(Malformed("it answers another number of variants"));
    }
    Ok(answers)
}

/// Read a section of rows of one size.
fn rows<T>(
    section: &[u8],
    size: usize,
    read: impl Fn(&mut Bytes<'_>) -> Result<T, Malformed>,
) -> Result<Vec<T>, Malformed> {
    let chunks = section.chunks_exact(size);
    if !chunks.remainder().is_empty() {
        return Err(Malformed("a section is not a whole number of rows"));
    }
    chunks.map(|row| read(&mut Bytes(row))).collect()
}

/// Read the summary section, and how many deals it says there are.
fn read_summary(section: &[u8]) -> Result<(Summary, usize), Malformed> {
    let mut b = Bytes(section);
    if b.u8()? != 1 {
        return Err(Malformed("the summary's version"));
    }
    let (seed, from, to, prints) = (b.u64()?, b.moment()?, b.moment()?, b.u64()?);
    let deals = usize::try_from(b.u64()?).map_err(|_| Malformed("the number of deals"))?;
    // The number of events: the section's own length says the same.
    b.take(8)?;
    let summary = Summary {
        seed,
        from,
        to,
        prints,
        start_balance: b.f64()?,
        free: b.f64()?,
        reserved: b.f64()?,
        realized: b.f64()?,
        unrealized: b.f64()?,
        fees: b.f64()?,
        end_equity: b.f64()?,
        max_drawdown: b.f64()?,
        open_orders: b.u32()?,
        open_positions: b.u32()?,
        pending_commands: b.u32()?,
        rules: b.string()?,
        notes: (0..b.u16()?)
            .map(|_| b.string())
            .collect::<Result<_, _>>()?,
    };
    b.end()?;
    Ok((summary, deals))
}

/// Read one deal's row.
fn read_deal(b: &mut Bytes<'_>, snapshot: bool, reason: bool) -> Result<RunDeal, Malformed> {
    let (id, strategy_id, tape_id) = (b.u64()?, b.u64()?, b.u64()?);
    let (entry_order, exit_order) = (b.u64()?, b.u64()?);
    let (market, short, closed) = (b.u16()?, b.flag()?, b.flag()?);
    let (entry_at, exit_at) = (b.moment()?, b.moment()?);
    let (entry_price, exit_price) = (b.f64()?, b.f64()?);
    Ok(RunDeal {
        id,
        strategy_id,
        tape_id,
        entry_order,
        exit_order,
        market: market.into(),
        short,
        closed,
        entry_at,
        entry_price,
        // The protocol writes zeros where nothing was sold back.
        exit: (exit_at.us() != 0).then_some(DealExit {
            at: exit_at,
            price: exit_price,
        }),
        entered_qty: b.f64()?,
        exited_qty: b.f64()?,
        fees: b.f64()?,
        realized: b.f64()?,
        mark_price: b.f64()?,
        unrealized: b.f64()?,
        // The reason is the last byte of the row, after the snapshot.
        snapshot: if snapshot {
            Some(read_snapshot(b)?)
        } else {
            None
        },
        exit_code: if reason { Some(b.u8()?) } else { None },
    })
}

/// Read the market at a deal's entry.
fn read_snapshot(b: &mut Bytes<'_>) -> Result<EntrySnapshot, Malformed> {
    let mut values = [0.0; SNAPSHOT_FIELDS.len()];
    for value in &mut values {
        *value = f32::from_le_bytes(b.array()?);
    }
    Ok(EntrySnapshot {
        values,
        lag_tp_ms: i64::from_le_bytes(b.array()?),
    })
}

/// Read one event's row.
fn read_event(b: &mut Bytes<'_>) -> Result<RunEvent, Malformed> {
    let (at, id, cause) = (b.moment()?, b.u64()?, b.u64()?);
    let (strategy_id, tape_id) = (b.u64()?, b.u64()?);
    let (order_id, deal_id) = (b.u64()?, b.u64()?);
    let (market, kind, side) = (b.u16()?, b.u8()?, b.u8()?);
    Ok(RunEvent {
        at,
        id,
        cause,
        strategy_id,
        tape_id,
        order_id,
        deal_id,
        market: market.into(),
        kind: EventKind::from_code(kind),
        side: match (order_id, side) {
            (0, _) => None,
            (_, 0) => Some(Side::Buy),
            (_, 1) => Some(Side::Sell),
            _ => return Err(Malformed("a side is neither 0 nor 1")),
        },
        reason_code: b.u16()?,
        trigger_key: b.u16()?,
        price: b.f64()?,
        qty: b.f64()?,
        remaining: b.f64()?,
    })
}

/// What is left of a reply; every read takes its bytes off the front, or fails.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    /// The next `n` bytes.
    fn take(&mut self, n: usize) -> Result<&'a [u8], Malformed> {
        let (taken, rest) = self
            .0
            .split_at_checked(n)
            .ok_or(Malformed("it ends too early"))?;
        self.0 = rest;
        Ok(taken)
    }

    /// The next `N` bytes, as an array.
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Malformed> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    /// A byte.
    fn u8(&mut self) -> Result<u8, Malformed> {
        self.array().map(u8::from_le_bytes)
    }

    /// A byte that is zero or one.
    fn flag(&mut self) -> Result<bool, Malformed> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Malformed("a flag is neither 0 nor 1")),
        }
    }

    /// Two bytes.
    fn u16(&mut self) -> Result<u16, Malformed> {
        self.array().map(u16::from_le_bytes)
    }

    /// Four bytes.
    fn u32(&mut self) -> Result<u32, Malformed> {
        self.array().map(u32::from_le_bytes)
    }

    /// Eight bytes.
    fn u64(&mut self) -> Result<u64, Malformed> {
        self.array().map(u64::from_le_bytes)
    }

    /// A moment.
    fn moment(&mut self) -> Result<UnixUs, Malformed> {
        self.array().map(i64::from_le_bytes).map(UnixUs::from_us)
    }

    /// A number.
    fn f64(&mut self) -> Result<f64, Malformed> {
        self.array().map(f64::from_le_bytes)
    }

    /// Text after its two-byte length. A broken character is shown as one.
    fn string(&mut self) -> Result<String, Malformed> {
        let len = self.u16()?;
        Ok(String::from_utf8_lossy(self.take(len.into())?).into_owned())
    }

    /// The three sections, each after its four-byte length.
    fn sections(&mut self) -> Result<[&'a [u8]; 3], Malformed> {
        let mut out: [&[u8]; 3] = [&[]; 3];
        for section in &mut out {
            let len = self.u32()? as usize;
            *section = self.take(len)?;
        }
        Ok(out)
    }

    /// Nothing may be left.
    fn end(&self) -> Result<(), Malformed> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Malformed("bytes after its end"))
        }
    }
}

#[cfg(test)]
mod tests;
