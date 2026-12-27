//! JSON shapes for Mini App read routes and owner commands.
//!
//! This crate does not localize. The Backend fills these values and the page renders them.

/// Maximum number of prints in a closed-trade chart.
pub const MAX_CHART_TICKS: usize = 6000;
/// Maximum number of prints in one live-chart response.
pub const MAX_LIVE_TICKS: usize = 4000;
/// Maximum number of raw side-volume buckets in a closed-trade chart.
pub const MAX_VOLUME_BUCKETS: usize = 600;

/// Initial viewport of a closed-trade chart; fetching always includes both margins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChartRangeDto {
    #[serde(rename = "deal")]
    Deal,
    #[serde(rename = "30")]
    Seconds30,
    #[serde(rename = "300")]
    Seconds300,
}

/// Chart availability, serialized using the frozen Mini App state names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartStateDto {
    Ok,
    Loading,
    NoTape,
    ArchivePending,
    /// The tape exists but the source is still catching up (busy recorder, rate-limited host,
    /// core not reconnected yet); the page keeps retrying on a slow cadence.
    CatchingUp,
    #[default]
    Error,
    Live,
    Stale,
    Closed,
    Closing,
}

/// Meaning of a horizontal chart level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelKindDto {
    /// On a live chart, an entry held by a buy condition (`pending_buy_cond_price`) and not filled
    /// yet: the terminal draws it in the unfilled entry colour with the pending dash. On a closed
    /// trade's chart, the price its buy order last stood at.
    Buy,
    /// An entry limit placed with no buy condition and not filled yet, live charts only: the
    /// terminal draws it in the same unfilled entry colour as [`Self::Buy`] but with a solid pen,
    /// since the dash belongs to the condition alone (moon-chart `order_geometry`).
    /// `/api/chart/move` moves it as the `buy` line, like [`Self::Buy`].
    BuyPlaced,
    /// The position's exit: on a live chart, the exit order's own price (the terminal's Sell
    /// line), which `/api/chart/move` with `line: "take"` moves.
    Take,
    Stop,
    /// An entry that has filled (or partly filled): the terminal's entry colour, solid.
    Entry,
    /// The price trailing waits for (`take_profit`), drawn only while the order's own trailing is
    /// on; a mark, not an order — it cannot be moved. Live order charts only.
    TrailTake,
}

/// One price level, with its wire-stable kind.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct LevelDto {
    pub kind: LevelKindDto,
    pub price: f64,
}

/// Closed-trade chart; unavailable data is omitted rather than invented.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct TradeTicksDto {
    pub state: ChartStateDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_in_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at_ms: Option<i64>,
    pub open_ms: i64,
    pub close_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<LevelDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ticks: Option<Vec<(i64, f64, f64, u8)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinned_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_bucket_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<Vec<(i64, f64, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exchange: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_decimals: Option<u32>,
}

/// Snapshot of an open position and its incremental chart prints.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct LiveTicksDto {
    pub state: ChartStateDto,
    pub now_ms: i64,
    pub last_tick_ms: Option<i64>,
    pub entry_ms: i64,
    /// `entry_ms` as the page shows it, like [`TradeDto::opened_clock_text`].
    pub entry_clock_text: String,
    pub entry_price: f64,
    pub mark_price: f64,
    pub levels: Vec<LevelDto>,
    pub ticks: Vec<(i64, f64, f64, u8)>,
    pub truncated: bool,
    pub pnl_text: String,
    pub pnl_sign: i8,
    pub change_text: String,
    pub take_dist_text: String,
    pub stop_dist_text: String,
    pub price_decimals: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trade: Option<TradeDto>,
}

/// One read of the chart's live push channel: the prints of one market after a cursor and, when
/// asked, its order book. The listener frames it as `{"t":"ticks", ...}` once it carries anything
/// the page has not seen.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct LiveFrameDto {
    /// Freshness of the market's tape at `now_ms`, the poll's own rule (`live` within 5 s).
    pub state: ChartStateDto,
    /// The host's clock at the read, true-UTC milliseconds.
    pub now_ms: i64,
    /// Newest print the source has seen, even when the delta is empty.
    pub last_tick_ms: Option<i64>,
    /// More prints came after the cursor than one read carries: the page starts its tape over.
    pub truncated: bool,
    /// `[t_ms, price, qty, side]` from the cursor on, oldest first — the poll's tick shape.
    pub ticks: Vec<(i64, f64, f64, u8)>,
    /// The order book, when this read asked for it and the host holds one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book: Option<BookDto>,
}

/// Timeframe of a market chart; names match the Mini App mode switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CoinTfDto {
    #[serde(rename = "ticks")]
    Ticks,
    #[serde(rename = "1m")]
    M1,
    #[serde(rename = "5m")]
    M5,
    #[serde(rename = "15m")]
    M15,
}

/// One visible core's order level on a shared market chart.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoinLevelDto {
    pub kind: LevelKindDto,
    pub price: f64,
    pub core: String,
    pub core_name: String,
    pub is_short: bool,
    pub pending: bool,
    /// The order's uid as a decimal string when the chat may manage it — the owner, whose
    /// `/api/chart/move` names the order by it — and `null` for a viewer. Always serialized.
    pub uid: Option<String>,
    /// The order's phase, as [`OrderDto::phase`]; `/api/chart/move` sends it back.
    pub phase: String,
    /// Whether `/api/chart/move` would accept moving this line of this order now: the owner, a
    /// connected core, and the order holding this line (`control::line_open`). Always `false`
    /// for a viewer.
    pub movable: bool,
}

/// One open order or position, retaining unknown valuation as null.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoinPositionDto {
    pub core: String,
    pub core_name: String,
    pub is_short: bool,
    pub pending: bool,
    /// Held quantity in the base coin of a filled order; `None` while the order holds no position.
    pub qty: Option<f64>,
    pub entry: f64,
    pub take: Option<f64>,
    pub stop: Option<f64>,
    pub strategy: String,
    pub volume_usd: Option<f64>,
    pub pnl_pct: Option<f64>,
}

/// Recent closed execution in the market chart's window.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoinDealDto {
    pub core_name: String,
    pub is_short: bool,
    pub profit_usd: Option<f64>,
    pub profit_pct: Option<f64>,
    pub open_ms: Option<i64>,
    pub close_ms: i64,
    pub open_price: f64,
    pub close_price: f64,
}

/// Shared market stream and overlays; candles are UTC millisecond OHLCV arrays.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct CoinTicksDto {
    pub state: ChartStateDto,
    pub now_ms: i64,
    pub last_tick_ms: Option<i64>,
    pub mark_price: f64,
    pub price_decimals: u32,
    pub ticks: Vec<(i64, f64, f64, u8)>,
    pub truncated: bool,
    pub exchange: String,
    pub market_display: String,
    pub open_price: Option<f64>,
    pub candles: Vec<[f64; 6]>,
    pub levels: Vec<CoinLevelDto>,
    pub positions: Vec<CoinPositionDto>,
    pub deals: Vec<CoinDealDto>,
    /// `true` when this host serves the chart's live push channel (`GET /api/live`); absent from
    /// an older host, whose page then keeps polling exactly as before. Set by the listener, not
    /// the reader: the channel is the listener's, so whoever answers through it offers it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stream: bool,
    /// The market's order book while the chart watches it, `null` while there is none yet — the
    /// first snapshot has not come, or the core or venue keeps no book. Always serialized.
    pub book: Option<BookDto>,
    /// Mark-price points `[t_ms, price]` in the ticks' window, oldest first, thinned evenly to at
    /// most [`MAX_LIVE_TICKS`]; `null` where the market has no mark (spot) or nothing is held.
    pub mark: Option<Vec<(i64, String)>>,
    /// Liquidations in the ticks' window, oldest first; `null` where none are held.
    pub liquidations: Option<Vec<LiquidationDto>>,
    /// The summed USDT result of this core's closed trades on this market since the request's
    /// `session_from_ms`, from the report replica; `null` without that field or without a valued
    /// row since then.
    pub session_usd: Option<f64>,
    /// The core this chart reads, by name, with its balance — so the chart says which account a
    /// tap trades on. `null` for a core the host no longer lists. Always serialized.
    pub chart_core: Option<ChartCoreDto>,
}

/// The core a market chart reads: its display name and its balance, the free and total in USDT
/// the Cores tab and the terminal's header show for it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ChartCoreDto {
    pub name: String,
    pub balance: CoreBalanceFigureDto,
}

/// Answer of `POST /api/coin/history`: minute history before the first print or an older
/// page at the selected candle width.
///
/// Its own route rather than a field of [`CoinTicksDto`]: the tape is polled every half second
/// and the history is asked for about once a minute, so it never rides the tape's poll.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct CoinHistoryDto {
    /// The host's clock when it composed the answer, UTC ms.
    pub now_ms: i64,
    /// Candle width in milliseconds.
    pub tf_ms: i64,
    /// `[t_open_ms, open, high, low, close, volume]`, oldest first, with volume in base coins.
    pub candles: Vec<[f64; 6]>,
    /// The venue is still being asked for minutes the answer lacks: ask again shortly rather than
    /// at the next regular refresh.
    pub pending: bool,
    /// The page reaches the cache retention floor. A pending fill can still complete this page.
    pub exhausted: bool,
}

/// One liquidation print on the chart.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct LiquidationDto {
    pub t_ms: i64,
    /// Price, as a decimal string.
    pub price: String,
    /// Quantity in the base coin.
    pub qty: f64,
    /// The liquidated POSITION: a sell liquidation order closes a `long`, a buy one a `short`.
    pub side: &'static str,
}

/// One order book for the chart's ladder: up to [`BOOK_DEPTH`] levels a side, best first.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct BookDto {
    /// `[price, qty]`, highest price first; the price as a decimal string, the quantity in the
    /// BASE coin as the exchange's book states it (MoonProto's `OrderBookLevel::quantity`, the
    /// amount the terminal's own ladder prints and multiplies by the price for notional) — never
    /// a USD figure. A coin-margined contract market's venue states contracts there, and the
    /// terminal does not convert them either.
    pub bids: Vec<(String, f64)>,
    /// `[price, qty]`, lowest price first.
    pub asks: Vec<(String, f64)>,
    /// When the host last saw this book change, true-UTC milliseconds.
    pub at_ms: i64,
    /// The bid side held more than [`BOOK_DEPTH`] levels and was cut there: the page must not
    /// mark its last level as the end of the book. Left out of the JSON while `false`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bids_cut: bool,
    /// As [`Self::bids_cut`], for the ask side.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub asks_cut: bool,
}

/// Levels a side the chart's book carries: past whatever a core hands the terminal, so the phone
/// shows the same book the desktop ladder does rather than a slice of it.
///
/// Measured on 2026-12-05 (`channels.market`, `view_book_len` of the developer's cores): a core
/// stores 36 to 66 levels a side, 83 to 134 in all. Bounded all the same, because the book rides
/// every changed live frame (at most four a second, `live::BOOK_EVERY`): 100 levels a side is at
/// most about 5 KB of JSON a frame (pinned by `the_chart_book_stays_small_at_full_depth`).
pub const BOOK_DEPTH: usize = 100;

impl BookDto {
    /// The page's book from one host book, best levels first and at most [`BOOK_DEPTH`] a side,
    /// each side marked when it was cut there.
    ///
    /// Prices and quantities are `f32` in the book (the wire's own width), written as their
    /// shortest decimals: widening to `f64` first would print `0.002516` as
    /// `0.0025160000664`. A level whose price or quantity is not a finite positive number is
    /// left out.
    ///
    /// Returns:
    ///     The book, or `None` when neither side has a level left.
    pub fn from_book(book: &crate::feed::OrderBook, at_ms: i64) -> Option<Self> {
        // The side's best levels, and whether a usable level was left past the depth.
        let side = |levels: &[crate::feed::Level]| -> (Vec<(String, f64)>, bool) {
            let mut usable = levels.iter().filter(|level| {
                level.price.is_finite()
                    && level.price > 0.0
                    && level.qty.is_finite()
                    && level.qty > 0.0
            });
            let kept = usable
                .by_ref()
                .take(BOOK_DEPTH)
                .map(|level| {
                    let qty = format!("{}", level.qty).parse().unwrap_or(0.0);
                    (format!("{}", level.price), qty)
                })
                .collect();
            (kept, usable.next().is_some())
        };
        let (bids, bids_cut) = side(&book.bids);
        let (asks, asks_cut) = side(&book.asks);
        let dto = Self {
            bids,
            asks,
            at_ms,
            bids_cut,
            asks_cut,
        };
        (!dto.bids.is_empty() || !dto.asks.is_empty()).then_some(dto)
    }
}

/// Named report window. Serialized as snake_case (`last_month`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportPeriodDto {
    Today,
    Yesterday,
    Month,
    LastMonth,
}

/// Money total. `usdt: None` means unvalued, never serialize 0 for it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MoneyDto {
    pub usdt: Option<f64>,
    pub text: Option<String>,
    /// Closed report rows, including Funding. A funding-only report still has money.
    pub orders: u64,
    pub trades: u64,
    pub unknown_orders: u64,
}

/// One named slice of a report total.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct RowDto {
    pub key: String,
    pub name: String,
    /// Exchange section caption of a per-core row; absent on a per-exchange row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub money: MoneyDto,
}

/// One day in a report series. `start` is an ISO date `YYYY-MM-DD`.
///
/// `trades` is the day's closed-trade count, the same figure the chat report's day table shows.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DayDto {
    pub start: String,
    pub usdt: Option<f64>,
    pub text: Option<String>,
    pub trades: u64,
}

/// Authenticated report for one [`ReportPeriodDto`].
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ReportDto {
    /// Opaque identifier of the report grant and timezone for this WebView.
    pub scope: String,
    /// First instant when this period selects a different civil window.
    pub valid_until_ms: i64,
    pub from: String,
    pub to: String,
    /// Window start as the chat report stamps it, `DD.MM.YYYY HH:MM` in the report zone.
    pub from_text: String,
    /// Window end, same format as `from_text`.
    pub to_text: String,
    pub total: MoneyDto,
    pub by_exchange: Vec<RowDto>,
    pub by_core: Vec<RowDto>,
    pub days: Vec<DayDto>,
}

/// Connection phase of one core. Serialized as snake_case.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnDto {
    Ready,
    Connecting,
    Stage,
    Failed,
    Disconnected,
}

/// Live status of one core, including the owner's outstanding buy orders when observable.
///
/// `fault`, when present, is one of the closed kind keys [`crate::feed::fault_keys::fault_kind`]
/// derives from [`crate::feed::ConnFaultKind`] (`key_empty`, `connect_timed_out`, ...). It is not
/// localized text.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoreStatusDto {
    pub id: u64,
    pub name: String,
    pub exchange: String,
    pub conn: ConnDto,
    pub ping_ms: Option<u32>,
    pub exch_ping_ms: Option<u32>,
    pub cpu_proc: Option<f32>,
    pub cpu_sys: Option<f32>,
    pub fault: Option<String>,
    /// Trading switch; `None` when the core has not reported it.
    pub trading: Option<bool>,
    /// Auto-detect switch; `None` when the core has not reported it.
    pub auto_detect: Option<bool>,
    /// Cancel Buy targets, available only to the owner on a connected core.
    pub pending_buys: Option<usize>,
    /// Core build text; `None` when the core has not reported its version.
    pub version: Option<String>,
    /// Memory the core process uses, in MB; `None` when not reported.
    pub mem_mb: Option<u32>,
    /// Free physical memory on the core host, in MB; `None` when not reported.
    pub free_mem_mb: Option<u32>,
    /// This core's free and total. Always present. A core the store has not seen is awaiting,
    /// with empty figure text.
    pub balance: CoreBalanceFigureDto,
    /// Coin holdings after priced-dust filtering; unpriced holdings are retained.
    pub coins: Vec<CoinBalanceDto>,
}

/// Core status list for one chat, including the balance total those cores share.
///
/// `can_control` is true only for the owner. `total` is `None` and `total_text` is empty when
/// `counted == 0` (unavailable, never a fake zero). `excluded` counts awaiting and unpriced
/// cores. `stale` counts cores inside `counted` whose figure is stale.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoresDto {
    pub cores: Vec<CoreStatusDto>,
    pub can_control: bool,
    pub total: Option<f64>,
    pub total_text: String,
    pub counted: u32,
    pub stale: u32,
    pub excluded: u32,
    pub per_exchange: Vec<ExchangeBalanceDto>,
}

/// Core switch a Mini App command flips. Serialized as snake_case.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreSwitchDto {
    Trading,
    AutoDetect,
}

/// Freshness of one core's balance. Serialized as snake_case.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BalanceStateDto {
    Live,
    Stale,
    Awaiting,
    Unpriced,
}

/// One core's free and total on the Cores response.
///
/// `free` and `total` are `Some` only when the reading is usable (live or stale, and finite).
/// The texts are empty when it is not, so a missing figure is not serialized as zero.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoreBalanceFigureDto {
    pub state: BalanceStateDto,
    pub free: Option<f64>,
    pub total: Option<f64>,
    pub free_text: String,
    pub total_text: String,
}

/// One held coin on a core.
///
/// `value` is `Some` only when that core's balance reading is usable and the coin's USDT value
/// is positive. Otherwise `value_text` is the localized unpriced word. The reader omits dust.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoinBalanceDto {
    pub coin: String,
    pub qty_text: String,
    pub value: Option<f64>,
    pub value_text: String,
}

/// Sum across the cores of one exchange.
///
/// `total` and `total_text` are `None` when `counted == 0`. `excluded` counts cores left out
/// of the sum (awaiting or unpriced). `stale` counts cores that did contribute a stale figure.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExchangeBalanceDto {
    pub exchange: String,
    pub total: Option<f64>,
    pub total_text: Option<String>,
    pub counted: u32,
    pub stale: u32,
    pub excluded: u32,
}

/// One open order. Quote-money volume and prices are preformatted text.
///
/// `side` is the closed set `"buy"` (long) or `"sell"` (short).
/// `change_pct` and `change_text` are the directional move from entry to the
/// current mark, the same percent the desktop orders table shows. Both are
/// absent when that percent cannot be computed, which includes every order
/// whose entry has not filled: it holds no position, so it has no PnL.
/// `to_entry_pct` and `to_entry_text` cover exactly that case instead: how far
/// the current mark still has to travel to reach the entry. The percent is
/// signed so that a negative value means the mark has already passed it; the
/// text is unsigned, since it is a distance, not a result. They are absent once
/// the order holds a position. Adaptive `entry_text` and `mark_text` drop
/// cents once a price reaches 1000, so the page cannot recover either percent
/// by parsing them.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct OrderDto {
    pub core: u64,
    pub core_name: String,
    /// Exchange section caption of the order's core.
    pub exchange: String,
    /// Decimal string on the wire ([`id_text`]); moonproto types it as a full `u64`.
    #[serde(serialize_with = "id_text::serialize")]
    pub uid: u64,
    /// The core's worker phase of this order (`OrderRow::status`). `/api/order/cancel` sends it back,
    /// and the host refuses once the order has left it: one uid is an entry first, its take later.
    pub phase: String,
    pub coin: String,
    pub market: String,
    pub side: String,
    /// Entry notional in the market quote; absent for unusable inputs or an unknown quote.
    pub volume_text: Option<String>,
    pub entry_text: Option<String>,
    pub mark_text: Option<String>,
    /// Open PnL in the market's own quote currency.
    pub pnl: Option<f64>,
    /// [`Self::pnl`] with its unit: `$` for a USD-stable quote, otherwise the quote ticker; a bare
    /// number when the quote is unknown.
    pub pnl_text: Option<String>,
    /// Sign of [`Self::pnl_text`] as printed (-1, 0, 1): the row's tone follows the rounded text,
    /// so a loss that rounds to zero is not painted red.
    pub pnl_sign: i8,
    /// [`Self::pnl`] in dollars through the USD rate of the same quote [`Self::pnl_text`] names;
    /// absent while that quote or its rate is unknown.
    /// Order sums add this, never `pnl`, which is in a different currency per market.
    pub pnl_usd: Option<f64>,
    /// An emulated order: marked, and kept out of every order sum, as the desktop keeps it apart.
    pub emulator: bool,
    pub change_pct: Option<f64>,
    pub change_text: Option<String>,
    pub to_entry_pct: Option<f64>,
    pub to_entry_text: Option<String>,
    pub panic_armed: bool,
}

/// Open orders, plus whether this chat may send money commands. The shared row allocation keeps
/// cached responses and coalesced replies cheap to clone; serialization remains the same JSON array.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct OrdersDto {
    pub orders: std::sync::Arc<[OrderDto]>,
    pub can_control: bool,
}

/// One closed trade. Money, prices and dates are preformatted text.
///
/// `side` is the closed set `"buy"` (long) or `"sell"` (short). `closed_at` is UTC seconds.
/// `profit` and `profit_pct` are `None` when the trade could not be valued.
/// `volume_text` is the safe entry notional in USDT, absent when it cannot be reconstructed.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct TradeDto {
    pub core: u64,
    pub core_name: String,
    /// Exchange section caption of the trade's core.
    pub exchange: String,
    /// Displayed report id; `0` on a replica row that has none.
    pub rec_id: i64,
    /// Recorder `newrecid`: the chart identity of a row without a displayed id.
    pub new_rec_id: i64,
    pub coin: String,
    /// Catalog-verified market key, absent while the originating core cannot resolve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<String>,
    pub side: String,
    pub profit: Option<f64>,
    pub profit_text: Option<String>,
    pub profit_pct: Option<f64>,
    pub profit_pct_text: Option<String>,
    pub closed_at: i64,
    pub closed_text: String,
    /// Report-zone date and clock. Both are empty when the close is unknown.
    #[serde(default)]
    pub closed_day: String,
    #[serde(default)]
    pub closed_time_text: String,
    /// Compact close time for the list row: `HH:MM` today, `DD.MM HH:MM` otherwise.
    pub closed_short_text: String,
    /// Report-zone entry time: `HH:MM:SS` today, `DD.MM HH:MM:SS` otherwise, empty when unknown.
    #[serde(default)]
    pub opened_clock_text: String,
    /// Report-zone close time, in the form of [`Self::opened_clock_text`].
    #[serde(default)]
    pub closed_clock_text: String,
    pub entry_text: Option<String>,
    pub exit_text: Option<String>,
    /// Recorded execution price without display rounding.
    pub exit_price: Option<f64>,
    /// Recorded close in UTC milliseconds.
    pub close_ms: Option<i64>,
    pub qty_text: String,
    pub volume_text: Option<String>,
    /// Seconds from entry to close; `None` when the entry time is unknown.
    pub duration_secs: Option<i64>,
    /// Strategy name; `None` for a manual trade or one whose strategy is unknown.
    pub strategy: Option<String>,
    /// The row marks the trade as manual (`strategyid = 0`); `false` when a strategy is named or
    /// the row carries no strategy id at all.
    pub manual: bool,
}

/// Latest closed trades, newest first, at most `limit` of them.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct TradesDto {
    pub trades: Vec<TradeDto>,
    pub limit: u32,
    /// How old the list is, milliseconds since its read began; `0` when it is known to be current.
    pub age_ms: u64,
}

/// Unconfirmed state of a strategy toggle. Serialized as snake_case.
///
/// `TimedOut` means the core did not confirm in time; the real state is unknown, not rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum StrategyPendingDto {
    Pending,
    TimedOut,
}

/// One strategy row. `wanted` is the state last asked for while it is unconfirmed.
///
/// `id` goes out as a decimal string ([`id_text`]): strategy ids span the whole 64-bit range.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategyDto {
    #[serde(serialize_with = "id_text::serialize")]
    #[cfg_attr(test, serde(deserialize_with = "id_text::deserialize"))]
    pub id: u64,
    pub name: String,
    /// The strategy's kind as the core names it, shown at the right of its tree row. Additive:
    /// an older station sends none, and the row shows no kind.
    #[serde(default)]
    pub kind: String,
    /// The checkbox: the strategy is selected to run. Since MoonBot 7.73 N12 that is not the
    /// same as running — see `active`.
    pub checked: bool,
    /// Whether the core is actually running this strategy (MoonBot 7.73 N12), or `None` while
    /// it has not reported. Additive: a payload from an older station has no field and reads as
    /// unknown, which the page draws as no marker.
    #[serde(default)]
    pub active: Option<bool>,
    pub wanted: Option<bool>,
    pub pending: Option<StrategyPendingDto>,
    #[serde(default)]
    pub coins: Vec<CoinRefDto>,
}

/// Exact market identity behind a displayed coin button.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct CoinRefDto {
    pub coin: String,
    pub market: String,
}

/// Strategies of one folder, with the folder's names already decoded by MoonProto on the host.
///
/// The page never parses a path: MoonProto's quoting (`"EMA/USDT"` is one folder, `EMA/USDT` two)
/// is decoded here, so the page holds no second copy of the rule.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StrategyFolderDto {
    /// The folder's encoded MoonProto path, `""` for the root: its identity, and the key the page
    /// remembers a folded folder by.
    pub path: String,
    /// Folder names from the outermost down, as the tree shows them; empty for the root.
    pub names: Vec<String>,
    /// Encoded path of every folder this one passes through, outermost first, one per name; the
    /// last is `path`. The page nests and keys its tree nodes by these.
    pub keys: Vec<String>,
    pub strategies: Vec<StrategyDto>,
}

/// Strategies of one core, grouped by folder.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CoreStrategiesDto {
    pub core: u64,
    pub core_name: String,
    pub exchange: String,
    pub folders: Vec<StrategyFolderDto>,
}

/// Strategy list. `can_control` is true only for the owner.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StrategiesDto {
    pub cores: Vec<CoreStrategiesDto>,
    pub can_control: bool,
}

/// Most strategies one editor read or one save may name: a folder-wide group edit, bounded so
/// the save's body stays under the route's 16 KiB limit with room for the values.
pub const MAX_STRATEGY_TARGETS: usize = 100;

/// Which control the page draws for one strategy setting, as the terminal's editor decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum StrategyFieldControlDto {
    /// Free text; the page picks the keyboard and the line count from `type_name`.
    Text,
    /// A checkbox: the value is `Yes` or `No`.
    Check,
    /// A dropdown over `choices`, the core's own list.
    Pick,
    /// An `AARRGGBB` colour text.
    Color,
}

/// One setting of the editor: its control and the value the selected strategies share.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategyFieldDto {
    pub name: String,
    /// The core schema's type name (`Bool`, `Int32`, `Double`, `String`, …).
    pub type_name: String,
    pub control: StrategyFieldControlDto,
    /// The core's value list for a `pick` control; empty otherwise.
    pub choices: Vec<String>,
    /// The value every selected strategy holds, or `None` when they differ.
    pub value: Option<String>,
    /// Only for a mixed field, in target order, so a group save can be checked per strategy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// No selected strategy stores this setting: `value` is the schema default.
    pub default: bool,
}

/// One section of the editor, titled and ordered as the core's schema lays it out.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategySectionDto {
    pub title: String,
    pub fields: Vec<StrategyFieldDto>,
}

/// One strategy the editor is open on.
///
/// `revision` is the strategy's last edit time on the core in ms; a save sends it back and is
/// refused when the strategy changed since (an edit from the terminal or another client).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategyTargetDto {
    #[serde(serialize_with = "id_text::serialize")]
    #[cfg_attr(test, serde(deserialize_with = "id_text::deserialize"))]
    pub id: u64,
    pub name: String,
    pub kind: String,
    /// Folder as the core spells it (MoonProto-encoded, or raw text the library rejects); `""` is
    /// the root. Display only.
    pub path: String,
    pub checked: bool,
    pub active: Option<bool>,
    pub revision: i64,
    /// An edit of this strategy was sent and the core has not resolved it yet; the shown values
    /// are the ones sent.
    pub pending: bool,
}

/// The editor of one strategy or of a selection on one core.
///
/// `sections` hold only the settings every selected strategy's kind has. `schema` is false when
/// the core has not sent its strategy schema, and then `sections` is empty.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategyParamsDto {
    pub core: u64,
    pub core_name: String,
    /// Only the owner may save.
    pub can_edit: bool,
    pub schema: bool,
    pub targets: Vec<StrategyTargetDto>,
    pub sections: Vec<StrategySectionDto>,
}

/// Why a strategy save sent nothing. Serialized as snake_case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum StrategyEditErrorDto {
    /// The core, or one of the strategies, is not there.
    NotFound,
    /// The core is not connected.
    Offline,
    /// The session refused the command.
    Unavailable,
    /// A strategy changed on the core since the page read it; `stale` names which.
    Stale,
    /// A setting does not exist for a strategy's kind, or its text is not a value of its type;
    /// `invalid` names which.
    Invalid,
}

/// Result of `POST /api/strategy/edit`. On `ok` the edit is queued for the core, which confirms
/// it a moment later; the next editor read shows it as `pending` until then.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StrategyEditResultDto {
    pub ok: bool,
    pub error: Option<StrategyEditErrorDto>,
    /// Ids (decimal strings) of the strategies that changed since the read.
    pub stale: Vec<String>,
    /// Names of the settings refused.
    pub invalid: Vec<String>,
}

/// One card of the Mini App's Detects feed: a core detect the terminal's Detects feed would show.
///
/// Built by the host from the core's detect ring through `moon_app::detects`, the very admission
/// rule the terminal's panel applies; the known differences from the panel's own card state are in
/// `docs/ARCHITECTURE.md` (Mini App).
/// `core` is a decimal string like [`CoinLevelDto::core`]; `market` is the full market key the
/// `/api/coin/ticks` route takes, so a tap opens that coin's live chart. `time_ms` is when the
/// host received the detect (the core's detect carries no time of its own) and `ttl_ms` how long
/// the card lives from then.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DetectDto {
    pub core: String,
    pub core_name: String,
    /// Store sequence of the row, per core; with `core` and the response's `run` it names the
    /// card across polls.
    pub seq: u64,
    pub market: String,
    /// Base coin label as the terminal card prints it.
    pub coin: String,
    pub time_ms: i64,
    pub ttl_ms: i64,
    /// Strategy name; empty for a drawn-figure alert firing, which no strategy produced.
    pub strat_name: String,
    /// Strategy kind ordinal (`StrategyKind`).
    pub kind: u8,
    /// Badge code for this kind and direction from the host's badge configuration (a station has
    /// only the shipped defaults); empty when that configuration switches the kind's badge off,
    /// so the card shows none.
    pub kind_label: String,
    pub is_short: bool,
    pub is_alert: bool,
    /// Strategy `AddToChart` tab; `0` when the detect is not routed to a chart.
    pub add_to_chart: u32,
    /// The detect's text line, redacted on receipt as the terminal's copy is.
    pub text: String,
}

/// The Detects feed at `now_ms`: the live cards, newest first, at most the feed's seat count
/// (`moon_app::detects::FEED_SEATS`).
///
/// `run` changes whenever the host process restarts; per-core `seq` numbers restart with it, so a
/// page that remembers cards by `(core, seq)` must forget them when `run` changes.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DetectsDto {
    pub run: String,
    pub now_ms: i64,
    pub detects: Vec<DetectDto>,
}

/// Result of a Mini App money command. `armed` is the state after a panic command.
///
/// The chart's trading routes (`/api/chart/*`) answer this same document. Two optional fields are
/// theirs alone and are left out of every other answer, so the older routes' JSON is unchanged:
/// `refusal`, beside `error: "refused"`, names why the order was not sent, and `sent` states the
/// order a placement handed to the core.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct CommandResultDto {
    pub ok: bool,
    pub armed: Option<bool>,
    pub error: Option<CommandErrorDto>,
    /// Why a chart trading command was refused; present only with `error: "refused"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<TradeRefusalDto>,
    /// The order a chart placement queued for the core; present only on a placed order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<OrderSentDto>,
}

/// What a chart placement handed to the core, as decimal strings — the numbers the core's
/// `NewOrder` carries.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct OrderSentDto {
    /// Position side the order opens: `long` or `short` on a futures market, `buy` on spot.
    pub side: &'static str,
    /// Limit price, as asked.
    pub price: String,
    /// Wire size, in the account's balance currency for this market (dollars on a linear or spot
    /// market, the coin on a coin-margined one) — never a coin amount on a linear market.
    pub size: String,
    /// The USD amount the size was computed from.
    pub usd: f64,
    /// The sell price the order carries, or `null` when it carries none and the core prices its
    /// sell from its own take profit.
    pub planned_sell: Option<String>,
    /// The stop the core arms at the fill, in percent (negative), or `null` when off.
    pub stop_pct: Option<f64>,
}

/// Why a chart trading command was refused before anything was sent. Serialized as snake_case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeRefusalDto {
    /// The amount is below the market's minimum order value; it is never rounded up.
    BelowMinimum,
    /// A short asked on a spot market, or on a core whose market type is not known yet.
    ShortOnSpot,
    /// A spot market quoted in a currency other than the account's, with no margin borrowing.
    QuoteMismatch,
    /// A Compact core did not load this market and would drop the order without an answer.
    CompactMissing,
    /// The market's order-size figures have not arrived, or the market is not in the catalog.
    MarketUnknown,
    /// The account currency's USD rate is unknown, so the amount cannot become a size.
    NoRate,
    /// The core has not sent the settings the command reads yet.
    NotReady,
    /// The stop is outside the 0–20 % range the core takes, or the take is not a positive percent.
    ExitOutOfRange,
    /// Leverage asked on a market that is not a futures market.
    NotFutures,
    /// Leverage that is not whole, or outside 1..=the venue's maximum.
    LeverageOutOfRange,
    /// The order holds no such line now: an entry already filled (or partly), an exit not yet
    /// placed, or an order that left the phase the page showed it in.
    NoSuchLine,
}

/// Position side a chart order opens. `buy` is a long, the only side a spot market has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeSideDto {
    Long,
    Short,
    Buy,
}

/// The line of an own order `/api/chart/move` moves, as the terminal's chart drags them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderLineDto {
    /// The entry limit of an order not filled at all (`move_order`); a filled entry is history.
    Buy,
    /// The exit limit of a filled order (`move_order`, its panic flag dropped first).
    Take,
    /// The stop loss, as a fixed price (`move_order_stop_price`).
    Stop,
}

/// One owner trading command from the Mini App's chart, validated for shape by the HTTP layer.
///
/// Prices arrive as decimal strings and are parsed to `f64` there, the type every session call
/// takes; the money rules — size, minimum, sell price, stop — are the consumer's.
#[derive(Clone, Debug, PartialEq)]
pub enum ChartTradeDto {
    /// Place one manual limit order.
    Order {
        core: u64,
        market: String,
        side: TradeSideDto,
        price: f64,
        /// Order amount in USD, positive.
        usd: f64,
        /// Take profit in percent, positive; `None` leaves the sell to the core's own take profit.
        take_pct: Option<f64>,
        /// Stop distance in percent, positive; `None` keeps the core's own stop setting.
        stop_pct: Option<f64>,
    },
    /// Move one line of one own order.
    Move {
        core: u64,
        uid: u64,
        /// [`CoinLevelDto::phase`] of the line the page showed. The entry and the exit move only
        /// while the order is still in it; the stop belongs to the order in either phase.
        phase: String,
        line: OrderLineDto,
        price: f64,
    },
    /// The terminal's Take: move the position's exits, or without them the entries, to `price`.
    Take {
        core: u64,
        market: String,
        price: f64,
    },
    /// Cancel this market's buy orders.
    CancelBuys { core: u64, market: String },
    /// Join this market's sell orders.
    Join { core: u64, market: String },
    /// Split this market's one sell order.
    Split { core: u64, market: String },
    /// Set this market's leverage.
    Leverage {
        core: u64,
        market: String,
        leverage: f64,
    },
}

impl ChartTradeDto {
    /// The route label this command came in on, for the owner's log line.
    pub fn route(&self) -> &'static str {
        match self {
            Self::Order { .. } => "order",
            Self::Move { .. } => "move",
            Self::Take { .. } => "take",
            Self::CancelBuys { .. } => "cancel_buys",
            Self::Join { .. } => "join",
            Self::Split { .. } => "split",
            Self::Leverage { .. } => "leverage",
        }
    }
}

/// One market of `POST /api/chart/market`: what the chart needs to trade it.
///
/// Prices are decimal strings, written by Rust's shortest round-trip formatting, so the page
/// never sees a float rounded on the wire.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ChartMarketDto {
    /// The core's display name.
    pub core: String,
    pub market: String,
    pub coin: String,
    pub quote: String,
    pub futures: bool,
    pub short_allowed: bool,
    /// The exchange's price tick (`"0"` while it is not known).
    pub price_step: String,
    pub min_order_usd: Option<f64>,
    /// Leverage in force on this market for this account.
    pub leverage: Option<f64>,
    /// The venue's maximum leverage for this market.
    pub leverage_max: Option<f64>,
    pub last_price: Option<String>,
    pub position: Option<ChartPositionDto>,
}

/// This core's open position on one market: its side, size in the base coin, and entry.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ChartPositionDto {
    /// `long` or `short`.
    pub side: &'static str,
    pub qty: String,
    pub entry: String,
}

/// Whether one chart write, named by its `intent`, has executed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentStateDto {
    /// It executed, and `result` is its answer.
    Done,
    /// The host holds no answer for it: it never reached the owner, or its answer has aged out
    /// of the host's memory (10 minutes).
    Absent,
}

/// Answer of `POST /api/chart/intent`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct IntentDto {
    pub state: IntentStateDto,
    /// The write's answer when `done`, `null` when `absent`. Always serialized.
    pub result: Option<CommandResultDto>,
}

/// Answer of `POST /api/markets/search`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MarketsDto {
    pub markets: Vec<MarketHitDto>,
}

/// One market the search found.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MarketHitDto {
    pub market: String,
    pub coin: String,
    pub quote: String,
    pub futures: bool,
}

/// Write a price for the page: Rust's shortest decimal that reads back as the same `f64`, never
/// in exponent form.
///
/// Args:
///     value: A finite price.
///
/// Returns:
///     The decimal text.
pub fn price_text(value: f64) -> String {
    format!("{value}")
}

/// Read a price the page sent as a decimal string: digits with at most one point, at most 32
/// characters, finite and positive.
///
/// Stricter than `str::parse::<f64>`, which also takes `inf`, `NaN`, signs and exponents — none
/// of which a chart tap produces, and every one of which must not become an order price.
///
/// Args:
///     text: The string from the request.
///
/// Returns:
///     The price, or `None` for anything else.
pub fn parse_price(text: &str) -> Option<f64> {
    let digits_and_point = !text.is_empty()
        && text.len() <= 32
        && text.chars().all(|c| c.is_ascii_digit() || c == '.')
        && text.chars().filter(|&c| c == '.').count() <= 1
        && text.chars().any(|c| c.is_ascii_digit());
    if !digits_and_point {
        return None;
    }
    text.parse::<f64>()
        .ok()
        .filter(|price| price.is_finite() && *price > 0.0)
}

/// Whether a write's `intent` is a client id the host can remember it by: 8 to 64 characters of
/// `[A-Za-z0-9_-]`.
pub fn intent_ok(intent: &str) -> bool {
    (8..=64).contains(&intent.len())
        && intent
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Result of a Mini App command over several cores.
///
/// Of `requested` known cores, `sent` accepted the command now, `already` were in the asked state
/// and needed nothing, and `offline` were skipped because they are not connected (a command queued
/// for them would fire whenever they come back). `ok` only when every core ended up sent or
/// already there.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ScopeResultDto {
    pub ok: bool,
    pub sent: u32,
    pub requested: u32,
    pub already: u32,
    pub offline: u32,
    pub error: Option<CommandErrorDto>,
}

/// Why a Mini App money command did not succeed. Serialized as snake_case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandErrorDto {
    NotFound,
    Unavailable,
    Rejected,
    Forbidden,
    /// The core is not connected, so nothing was sent.
    Offline,
    /// A chart trading command refused before sending; `refusal` names why.
    Refused,
}

/// One core the chat may include in a notification rule.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct NotifyCoreDto {
    /// Saved core id, serialized as a JSON number like the Cores list's ids.
    pub id: u64,
    /// Display name.
    pub name: String,
    /// Exchange section caption.
    pub exchange: String,
}

/// Notification settings for the signed chat, plus the cores that chat may name.
///
/// `error` and `fault` are always present. `null` means the read or the save succeeded.
/// `revision` is the stored counter the next save must send back.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct NotifyDto {
    /// Stored rules. A missing chat is the all-off default.
    pub settings: crate::telegram::notify::NotifySettings,
    /// Cores this chat is allowed to see, in Mini App order.
    pub cores: Vec<NotifyCoreDto>,
    /// Stored chat revision. `0` when this chat has no row yet.
    pub revision: u64,
    /// Localized save problem, or `null` when nothing went wrong.
    pub error: Option<String>,
    /// Machine kind of a save problem, or `null` when the read or the save succeeded.
    ///
    /// `stale`, `cores`, `invalid`, and `save` are the only values. The page branches on
    /// `stale` and still shows `error`.
    pub fault: Option<String>,
}

/// 64-bit identifiers as decimal strings on the Mini App wire.
///
/// JavaScript parses every JSON number into an IEEE double, which holds integers exactly only up
/// to 2^53. Strategy ids and order uids use the whole `u64` range, so as numbers the page would
/// round them and send a different id back. As strings they survive both ways unchanged. Small
/// counters (core ids from `UidCounter`, trade row ids) stay numbers.
pub mod id_text {
    use serde::{Deserialize, Deserializer, Serializer};

    /// Write `id` as its decimal string.
    ///
    /// Args:
    ///     id: Identifier to write.
    ///     serializer: Target serializer.
    ///
    /// Returns:
    ///     The serializer's result.
    pub fn serialize<S: Serializer>(id: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(id)
    }

    /// Read an identifier sent as a decimal string.
    ///
    /// Args:
    ///     deserializer: Source deserializer.
    ///
    /// Returns:
    ///     The id; a JSON number or a string that is not a `u64` is an error, so a rounded id
    ///     can never be accepted silently.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests;
