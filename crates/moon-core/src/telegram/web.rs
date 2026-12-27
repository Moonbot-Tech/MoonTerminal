//! Loopback-only Mini App HTTP server.
//!
//! All `touche` types stay inside this module. The listener binds only `127.0.0.1` with an
//! OS-selected port. Static assets are embedded (`assets.rs`: the page's ES modules under `/js/`
//! and its stylesheets under `/css/`; `theme.rs` renders `/theme.css` from the terminal's
//! defaults), all served under one content-hashed prefix `/v/<hash>` as `immutable`, while `/`
//! and every API answer stay `no-store`; the authenticated `POST /api/session` route
//! verifies Telegram `initData` and then authorizes the signed identity against paired chat ids.
//!
//! Every `/api/*` route, read or write, re-verifies initData HMAC, the paired chat, and
//! `auth_date` within `INIT_DATA_MAX_AGE_SECS` (3600 s) before anything reaches the consumer.
//! Routes: `POST /api/session`, `POST /api/report`, `POST /api/cores`,
//! `POST /api/orders`, `POST /api/order/cancel`, `POST /api/panic`, `POST /api/core/switch`,
//! `POST /api/cores/switch`, `POST /api/core/cancel_all`, `POST /api/trades`,
//! `POST /api/strategies`, `POST /api/strategy/toggle`, the strategy editor's
//! `POST /api/strategy/params` and `POST /api/strategy/edit`, `POST /api/core/reconnect`,
//! `POST /api/notify`, `POST /api/notify/save`, `POST /api/trade/ticks`,
//! `POST /api/order/ticks`, `POST /api/coin/ticks`, `POST /api/coin/history`, `POST /api/detects`,
//! the chart's market reads
//! `POST /api/chart/market`, `POST /api/markets/search` and `POST /api/chart/intent`, and the
//! chart's owner trading writes
//! `POST /api/chart/order`, `POST /api/chart/move`, `POST /api/chart/take`,
//! `POST /api/chart/cancel_buys`, `POST /api/chart/join`, `POST /api/chart/split` and
//! `POST /api/chart/leverage`, and the chart's live push channel `GET /api/live`, a WebSocket
//! whose first message carries the initData the routes take as a header (`live.rs`).
//!
//! Every chart trading write carries the page's `intent`, a client id for the one tap; the
//! consumer answers a repeat of it with the first answer and sends nothing again, so the same
//! intent always gets the same result. A tap whose answer was lost (a `504`, a dropped
//! connection) is resolved through `POST /api/chart/intent`, which says whether that intent has
//! executed and with what result; it is queued behind every write sent before it, so it never
//! answers ahead of one. A route-level miss of the chart's reads — a core the chat does not see, a
//! market not in the catalog — is `404 {"error":"market_unavailable"}`; an unknown route stays
//! `404 {"error":"not_found"}`, as on every older host.

use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use touche::body::HttpBody;
use touche::{Body, HeaderMap, Method, Request, Response, Server, StatusCode};

use super::init_data::{
    InitDataError, SignedInitData, authorize_paired_identity, verify_init_data,
};
use crate::config::Secret;
use crate::util::time::now_unix_secs;

mod assets;
pub mod dto;
mod live;
mod theme;

pub use live::LiveFeed;

use dto::{
    ChartMarketDto, ChartTradeDto, CommandResultDto, CoreSwitchDto, CoresDto, MarketsDto,
    OrderLineDto, OrdersDto, ReportDto, ReportPeriodDto, ScopeResultDto, StrategiesDto,
    StrategyEditResultDto, StrategyParamsDto, TradeSideDto, TradesDto,
};

const INDEX_HTML: &str = include_str!("web/index.html");

/// Maximum JSON body accepted on Mini App API routes.
const MAX_BODY_BYTES: u64 = 16 * 1024;
/// Maximum number of request headers.
const MAX_HEADER_COUNT: usize = 32;
/// Maximum combined header name+value bytes.
const MAX_HEADER_BYTES: usize = 8 * 1024;
/// How long an idle connection may wait for request bytes.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an API handler waits for its consumer reply.
const API_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Header carrying raw Telegram `initData`.
const INIT_DATA_HEADER: &str = "x-telegram-init-data";

/// Owner of the loopback Mini App listener thread.
///
/// Stop and Drop wake the accept loop, join the listener thread, and leave no bound socket.
pub struct MiniAppServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    events_tx: SyncSender<MiniAppApiRequest>,
    events_rx: Option<mpsc::Receiver<MiniAppApiRequest>>,
    admission: Arc<RwLock<Admission>>,
}

/// What the listener admits and shows, replaced in place while it runs: a pairing or a language
/// change must not cost the tunnel its public address.
struct Admission {
    /// Chat ids allowed to authenticate Mini App API requests.
    chats: Vec<i64>,
    /// Localized page labels, served inside the page.
    labels: std::collections::BTreeMap<String, String>,
}

/// Inputs required to bind the Mini App listener. The process is not started until
/// [`MiniAppServer::bind`].
pub struct MiniAppServerConfig {
    /// Bot token used only for HMAC verification; never logged or returned.
    pub token: Secret,
    /// Chat ids allowed to authenticate Mini App API requests.
    pub authorized_chat_ids: Vec<i64>,
}

/// Authenticated Mini App API event emitted after HMAC and pairing checks succeed.
pub enum MiniAppApiRequest {
    /// Read the chart of one closed trade after validating its request bounds.
    TradeTicks {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        /// Displayed report id; `0` when the row has none.
        rec_id: i64,
        /// Recorder `newrecid`; names the row when it has no displayed id.
        new_rec_id: i64,
        range: dto::ChartRangeDto,
        reply: SyncSender<Result<dto::TradeTicksDto, MiniAppApiError>>,
    },
    /// Read an incremental chart snapshot without advancing the chart cursor.
    OrderTicks {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        uid: u64,
        since_ms: Option<i64>,
        reply: SyncSender<Result<dto::LiveTicksDto, MiniAppApiError>>,
    },
    /// Admit one market chart to the live push channel and hand over its feed; asked again every
    /// few seconds while the socket lives, which renews the chart's hold on the market and ends
    /// the socket once the chat's grant or the core's visibility goes. Never coalesced.
    LiveOpen {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        /// Market key, 1 to 64 bytes.
        market: String,
        /// The feed, with the grant the chart was admitted under: a viewer's socket counts
        /// against the viewers' share of the socket slots (`live::MAX_VIEWER_SOCKETS`).
        reply: SyncSender<
            Result<
                (
                    Box<dyn LiveFeed>,
                    crate::config::telegram_access::TelegramReportAccess,
                ),
                MiniAppApiError,
            >,
        >,
    },
    /// Read one market stream with overlays from every visible core on that venue.
    CoinTicks {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        market: String,
        tf: dto::CoinTfDto,
        since_ms: Option<i64>,
        /// Start of the chart's session (UTC ms): the answer then carries its `session_usd`.
        session_from_ms: Option<i64>,
        reply: SyncSender<Result<dto::CoinTicksDto, MiniAppApiError>>,
    },
    /// Minute history for the tape or a page of candles before an exclusive boundary.
    CoinHistory {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        market: String,
        page: Option<(dto::CoinTfDto, i64)>,
        reply: SyncSender<Result<dto::CoinHistoryDto, MiniAppApiError>>,
    },
    /// The Detects feed of every visible core, as the terminal's Detects feed admits it.
    Detects {
        identity: SignedInitData,
        chat_id: i64,
        /// Whether chart-routed (`AddToChart`) detects get a card too — the terminal feed's own
        /// switch of the same name.
        show_add_to_chart: bool,
        reply: SyncSender<Result<dto::DetectsDto, MiniAppApiError>>,
    },
    /// What the chart needs to trade one market of one core. Owner only.
    ChartMarket {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        /// Market key, 1 to 64 bytes.
        market: String,
        reply: SyncSender<Result<ChartMarketDto, MiniAppApiError>>,
    },
    /// The markets of one core matching a typed query, as the terminal's coin search finds them.
    /// Owner only.
    MarketsSearch {
        identity: SignedInitData,
        chat_id: i64,
        core: u64,
        /// Trimmed query, 1 to 64 bytes.
        query: String,
        reply: SyncSender<Result<MarketsDto, MiniAppApiError>>,
    },
    /// Whether one of this chat's chart writes, named by its `intent`, has executed. Owner only.
    /// Never coalesced, and queued like a write, so it is answered only after every write sent
    /// before it.
    ChartIntent {
        identity: SignedInitData,
        chat_id: i64,
        intent: String,
        reply: SyncSender<Result<dto::IntentDto, MiniAppApiError>>,
    },
    /// One owner trading command from the chart. Never coalesced: each is its own Work item, and
    /// a repeat is recognized by `intent` alone.
    ChartTrade {
        identity: SignedInitData,
        chat_id: i64,
        /// The page's id for this tap, 8 to 64 characters of `[A-Za-z0-9_-]`.
        intent: String,
        command: ChartTradeDto,
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Data-free session check. The body is discarded after bounds checks.
    Session {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot reply for the HTTP handler.
        reply: SyncSender<Result<(), MiniAppApiError>>,
    },
    /// Report for one named period.
    Report {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Window requested in the JSON body.
        period: ReportPeriodDto,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<ReportDto, MiniAppApiError>>,
    },
    /// Live status of every visible core.
    Cores {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CoresDto, MiniAppApiError>>,
    },
    /// Open orders for every visible core.
    Orders {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<OrdersDto, MiniAppApiError>>,
    },
    /// Cancel one open order. Nothing is sent when that uid is not on the core, or has left the
    /// phase the page showed.
    CancelOrder {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Core that owns the order.
        core: u64,
        /// Order uid from the same list the orders route returns.
        uid: u64,
        /// The order's phase in that list ([`dto::OrderDto::phase`]).
        phase: String,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Arm or disarm Panic Sell for one market.
    PanicSell {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Core that owns the market.
        core: u64,
        /// Market key. Longer than 64 bytes is rejected before this event is built.
        market: String,
        /// Armed state the page asked for.
        on: bool,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Flip one core's trading or auto-detect switch. Nothing is sent for an unknown core.
    CoreSwitch {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Target core.
        core: u64,
        /// Which switch to flip.
        switch: CoreSwitchDto,
        /// State the page asked for.
        on: bool,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Flip one switch on several cores. Empty or over-cap lists are rejected before this
    /// event is built.
    CoresSwitch {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Target cores; unknown ids are never sent.
        cores: Vec<u64>,
        /// Which switch to flip.
        switch: CoreSwitchDto,
        /// State the page asked for.
        on: bool,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<ScopeResultDto, MiniAppApiError>>,
    },
    /// Cancel every open order of one core. Nothing is sent for an unknown core.
    CancelAllOrders {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Target core.
        core: u64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Latest closed trades for every visible core.
    Trades {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<TradesDto, MiniAppApiError>>,
    },
    /// Strategies for every visible core.
    Strategies {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<StrategiesDto, MiniAppApiError>>,
    },
    /// Turn one strategy on or off. Nothing is sent for an unknown core or strategy.
    StrategyToggle {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Core that owns the strategy.
        core: u64,
        /// Strategy id from the same list the strategies route returns.
        id: u64,
        /// State the page asked for.
        on: bool,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Read the editor of one strategy, or of a selection of strategies on one core.
    StrategyParams {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Core that owns the strategies.
        core: u64,
        /// 1..=[`dto::MAX_STRATEGY_TARGETS`] distinct strategy ids, in the page's order.
        ids: Vec<u64>,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<StrategyParamsDto, MiniAppApiError>>,
    },
    /// Save settings of one or more strategies of one core, each guarded by the revision the
    /// page read. Nothing is sent unless every strategy and every value passes.
    StrategyEdit {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Core that owns the strategies.
        core: u64,
        /// `(strategy id, revision read)`, distinct ids, 1..=[`dto::MAX_STRATEGY_TARGETS`].
        targets: Vec<(u64, i64)>,
        /// `(setting name, value text)` to set on every target, at least one.
        fields: Vec<(String, String)>,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<StrategyEditResultDto, MiniAppApiError>>,
    },
    /// Reconnect one core. Nothing is sent for an unknown core.
    CoreReconnect {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Target core.
        core: u64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<CommandResultDto, MiniAppApiError>>,
    },
    /// Read this chat's notification settings and the cores it may name.
    Notify {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<dto::NotifyDto, MiniAppApiError>>,
    },
    /// Replace this chat's notification settings.
    NotifySave {
        /// Signed identity that passed pairing.
        identity: SignedInitData,
        /// Paired chat id.
        chat_id: i64,
        /// Rules the page asked to store. The consumer validates them.
        settings: crate::telegram::notify::NotifySettings,
        /// Revision the page loaded. The consumer refuses a mismatch.
        revision: u64,
        /// One-shot typed reply for the HTTP handler.
        reply: SyncSender<Result<dto::NotifyDto, MiniAppApiError>>,
    },
}

/// Handler-level API failure that does not carry secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniAppApiError {
    /// Consumer refused the request.
    Rejected,
    /// The consumer could not finish the read.
    ReadFailed,
    /// The consumer is already busy with another read.
    Busy,
    /// The signed chat is not allowed to see this data.
    Forbidden,
    /// The named target does not exist.
    NotFound,
    /// A chart route's core is not visible to the chat or its market is not in the catalog:
    /// `404 {"error":"market_unavailable"}`, told apart from an unknown route's `not_found`.
    MarketUnavailable,
}

impl MiniAppServer {
    /// Bind `127.0.0.1:0`, spawn the listener thread, and return a stopped-on-drop owner.
    ///
    /// Args:
    ///     config: Token and paired chat ids. The token is copied only into the HMAC verifier.
    ///
    /// Returns:
    ///     A running loopback server whose [`MiniAppServer::addr`] is the OS-assigned port.
    ///
    /// Errors:
    ///     Returns I/O errors from bind or thread spawn. The listener is not left running.
    pub fn bind(config: MiniAppServerConfig) -> io::Result<Self> {
        Self::bind_localized(config, std::collections::BTreeMap::new())
    }

    /// Bind with localized UI strings supplied by the application, including initial error states.
    pub fn bind_localized(
        config: MiniAppServerConfig,
        labels: std::collections::BTreeMap<String, String>,
    ) -> io::Result<Self> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let listener = TcpListener::bind(addr)?;
        let bound = listener.local_addr()?;
        if !bound.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "mini app listener refused a non-loopback bind",
            ));
        }
        listener.set_nonblocking(false)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (events_tx, events_rx) = mpsc::sync_channel(64);
        let admission = Arc::new(RwLock::new(Admission {
            chats: config.authorized_chat_ids,
            labels,
        }));
        let app = App {
            admission: Arc::clone(&admission),
            token: Arc::new(config.token),
            events_tx: events_tx.clone(),
            stop: Arc::clone(&stop),
            sockets: Arc::default(),
        };
        let incoming = StoppableAccept {
            listener,
            stop: Arc::clone(&stop),
        };
        let join = thread::Builder::new()
            .name("telegram-miniapp".into())
            .spawn(move || {
                let _ = Server::builder()
                    .read_timeout(READ_TIMEOUT)
                    .from_connections(incoming)
                    .serve_single_thread(app);
            })?;
        Ok(Self {
            addr: bound,
            stop,
            join: Some(join),
            events_tx,
            events_rx: Some(events_rx),
            admission,
        })
    }

    /// Replace the admitted chats and the page labels without rebinding: the next request sees
    /// them, a removed chat is refused from that request on.
    ///
    /// Args:
    ///     authorized_chat_ids: Chat ids allowed to authenticate from now on.
    ///     labels: Localized page labels for the next page load.
    pub fn update(
        &self,
        authorized_chat_ids: Vec<i64>,
        labels: std::collections::BTreeMap<String, String>,
    ) {
        let mut admission = self
            .admission
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        admission.chats = authorized_chat_ids;
        admission.labels = labels;
    }

    /// OS-assigned loopback address of the listener.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Loopback TCP port of the listener.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Bounded sender of authenticated API events.
    pub fn events(&self) -> &SyncSender<MiniAppApiRequest> {
        &self.events_tx
    }

    /// Take the event receiver. The first caller owns draining authenticated API events.
    pub fn take_events(&mut self) -> Option<mpsc::Receiver<MiniAppApiRequest>> {
        self.events_rx.take()
    }

    /// Wake the accept loop and join the listener thread. Safe to call twice.
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
            return;
        }
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for MiniAppServer {
    /// Stop and join the listener thread before releasing the server owner.
    fn drop(&mut self) {
        self.stop();
    }
}

/// Accept loop that ends when [`MiniAppServer::stop`] sets the flag and connects once.
struct StoppableAccept {
    listener: TcpListener,
    stop: Arc<AtomicBool>,
}

impl Iterator for StoppableAccept {
    type Item = TcpStream;

    /// Bound stalled writes as well as reads on the connection owned by the listener thread.
    fn next(&mut self) -> Option<Self::Item> {
        if self.stop.load(Ordering::SeqCst) {
            return None;
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                if self.stop.load(Ordering::SeqCst) {
                    None
                } else {
                    stream.set_write_timeout(Some(READ_TIMEOUT)).ok()?;
                    Some(stream)
                }
            }
            Err(_) => None,
        }
    }
}

/// Body of `POST /api/report`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportPeriodBody {
    period: ReportPeriodDto,
}

/// Body of `POST /api/order/cancel`. Unknown fields are rejected.
///
/// `phase` is required. The host serves the page it answers, so the only page without it is one left
/// open across an update: its cancel is a `400`, which that page shows as a failed command, until it
/// is reopened. Taking the phase from the host's own row instead would cancel a take in the entry's
/// place.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelOrderBody {
    core: u64,
    #[serde(deserialize_with = "dto::id_text::deserialize")]
    uid: u64,
    phase: String,
}

/// Closed-trade chart request; unknown fields never reach the owner thread.
///
/// A station replica row may have no displayed id (`rec_id` 0), so either identity may be absent,
/// but at least one must be positive.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TradeTicksBody {
    core: u64,
    #[serde(default)]
    rec_id: i64,
    #[serde(default)]
    new_rec_id: i64,
    range: dto::ChartRangeDto,
}

/// Live chart request with a lossless order identifier.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderTicksBody {
    core: u64,
    #[serde(deserialize_with = "dto::id_text::deserialize")]
    uid: u64,
    since_ms: Option<i64>,
}

/// Market chart request, bounded before dispatch and refusing unrecognized fields.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoinTicksBody {
    core: u64,
    market: String,
    tf: dto::CoinTfDto,
    since_ms: Option<i64>,
    /// Start of the chart's session, UTC ms: the answer then states the session's result.
    #[serde(default)]
    session_from_ms: Option<i64>,
}

/// Body of `POST /api/coin/history`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoinHistoryBody {
    core: u64,
    market: String,
    tf: Option<dto::CoinTfDto>,
    before_ms: Option<i64>,
}

/// Body of `POST /api/detects`. Unknown fields are rejected; an absent switch is `false`, the
/// terminal feed's default.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DetectsBody {
    #[serde(default)]
    show_add_to_chart: bool,
}

/// Body of `POST /api/core/switch`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreSwitchBody {
    core: u64,
    switch: CoreSwitchDto,
    on: bool,
}

/// Most cores accepted by `POST /api/cores/switch`.
const MAX_SCOPE_CORES: usize = 256;

/// Body of `POST /api/cores/switch`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoresSwitchBody {
    cores: Vec<u64>,
    switch: CoreSwitchDto,
    on: bool,
}

/// Body of `POST /api/core/cancel_all`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelAllBody {
    core: u64,
}

/// Body of `POST /api/strategy/toggle`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyToggleBody {
    core: u64,
    #[serde(deserialize_with = "dto::id_text::deserialize")]
    id: u64,
    on: bool,
}

/// Body of `POST /api/strategy/params`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyParamsBody {
    core: u64,
    /// Strategy ids as decimal strings, as the strategies route sends them.
    ids: Vec<String>,
}

/// One target of `POST /api/strategy/edit`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyEditTargetBody {
    #[serde(deserialize_with = "dto::id_text::deserialize")]
    id: u64,
    revision: i64,
}

/// Body of `POST /api/strategy/edit`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyEditBody {
    core: u64,
    targets: Vec<StrategyEditTargetBody>,
    fields: std::collections::BTreeMap<String, String>,
}

/// Longest strategy setting name accepted by `POST /api/strategy/edit`, in bytes.
const MAX_FIELD_NAME_BYTES: usize = 64;

/// Strategy ids of an editor read: distinct, 1..=[`dto::MAX_STRATEGY_TARGETS`].
///
/// Returns:
///     The parsed ids in the page's order, or `None` for an empty, oversized, duplicated or
///     unparsable list.
fn strategy_ids(ids: &[String]) -> Option<Vec<u64>> {
    if ids.is_empty() || ids.len() > dto::MAX_STRATEGY_TARGETS {
        return None;
    }
    let mut out = Vec::with_capacity(ids.len());
    for text in ids {
        let id: u64 = text.parse().ok()?;
        if out.contains(&id) {
            return None;
        }
        out.push(id);
    }
    Some(out)
}

/// `(targets, fields)` of a strategy save, as [`MiniAppApiRequest::StrategyEdit`] carries them.
type StrategyEditParts = (Vec<(u64, i64)>, Vec<(String, String)>);

/// A strategy save checked for shape: distinct targets within the cap, at least one setting,
/// every name a short non-empty identifier.
///
/// Returns:
///     `(targets, fields)` for the consumer, or `None` when the body breaks a bound.
fn strategy_edit_parts(body: StrategyEditBody) -> Option<StrategyEditParts> {
    if body.targets.is_empty()
        || body.targets.len() > dto::MAX_STRATEGY_TARGETS
        || body.fields.is_empty()
    {
        return None;
    }
    let mut targets: Vec<(u64, i64)> = Vec::with_capacity(body.targets.len());
    for target in &body.targets {
        if targets.iter().any(|(id, _)| *id == target.id) {
            return None;
        }
        targets.push((target.id, target.revision));
    }
    if body
        .fields
        .keys()
        .any(|name| name.is_empty() || name.len() > MAX_FIELD_NAME_BYTES)
    {
        return None;
    }
    Some((targets, body.fields.into_iter().collect()))
}

/// Body of `POST /api/core/reconnect`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreReconnectBody {
    core: u64,
}

/// Body of `POST /api/notify/save`. Unknown fields are rejected.
///
/// `settings` itself accepts unknown fields so an older file shape still loads. A missing
/// `settings` or `revision` fails here, before an event is built.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifySaveBody {
    settings: crate::telegram::notify::NotifySettings,
    /// Revision the page loaded with these settings.
    revision: u64,
}

/// Longest `market` accepted by `POST /api/panic`, `POST /api/coin/ticks`,
/// `POST /api/coin/history` and the chart routes, in bytes.
const MAX_MARKET_BYTES: usize = 64;

/// Body of `POST /api/panic`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PanicSellBody {
    core: u64,
    market: String,
    on: bool,
}

/// Longest `query` accepted by `POST /api/markets/search`, in bytes.
const MAX_QUERY_BYTES: usize = 64;

/// Body of `POST /api/chart/market`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartMarketBody {
    core: u64,
    market: String,
}

/// Body of `POST /api/markets/search`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MarketsSearchBody {
    core: u64,
    query: String,
}

/// Body of `POST /api/chart/intent`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartIntentBody {
    intent: String,
}

/// Body of `POST /api/chart/order`. Unknown fields are rejected; an absent `take_pct` or
/// `stop_pct` is `null`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartOrderBody {
    core: u64,
    market: String,
    side: TradeSideDto,
    price: String,
    usd: f64,
    #[serde(default)]
    take_pct: Option<f64>,
    #[serde(default)]
    stop_pct: Option<f64>,
    intent: String,
}

/// Body of `POST /api/chart/move`. Unknown fields, and a `line` other than `buy`, `take` or
/// `stop`, are rejected. `phase` is required, as in [`CancelOrderBody`].
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartMoveBody {
    core: u64,
    #[serde(deserialize_with = "dto::id_text::deserialize")]
    uid: u64,
    phase: String,
    line: OrderLineDto,
    price: String,
    intent: String,
}

/// Body of `POST /api/chart/take`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartTakeBody {
    core: u64,
    market: String,
    price: String,
    intent: String,
}

/// Join acts on the position the page showed, even if the latest order table changed.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartJoinBody {
    core: u64,
    market: String,
    side: TradeSideDto,
    intent: String,
}

/// Body of `POST /api/chart/cancel_buys` and `/api/chart/split`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartMarketWriteBody {
    core: u64,
    market: String,
    intent: String,
}

/// Body of `POST /api/chart/leverage`. Unknown fields are rejected.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartLeverageBody {
    core: u64,
    market: String,
    leverage: f64,
    intent: String,
}

/// Whether a market key fits the routes' bound: 1 to 64 bytes.
fn market_ok(market: &str) -> bool {
    !market.is_empty() && market.len() <= MAX_MARKET_BYTES
}

/// Whether an optional percent is absent or finite and positive.
fn pct_ok(pct: Option<f64>) -> bool {
    pct.is_none_or(|pct| pct.is_finite() && pct > 0.0)
}

/// Parse one chart trading body into its intent and command, checking its shape: a known body,
/// a market within bounds, a decimal price, a positive amount and an `intent` the host can key.
/// The money rules are the consumer's.
///
/// Args:
///     path: The route.
///     body: The request's JSON object.
///
/// Returns:
///     The intent and the command, or `None` for a `400 json`.
fn chart_trade_command(path: &str, body: Value) -> Option<(String, ChartTradeDto)> {
    let (intent, command) = match path {
        "/api/chart/order" => {
            let b: ChartOrderBody = serde_json::from_value(body).ok()?;
            let ok = market_ok(&b.market)
                && b.usd.is_finite()
                && b.usd > 0.0
                && pct_ok(b.take_pct)
                && pct_ok(b.stop_pct);
            if !ok {
                return None;
            }
            (
                b.intent,
                ChartTradeDto::Order {
                    core: b.core,
                    market: b.market,
                    side: b.side,
                    price: dto::parse_price(&b.price)?,
                    usd: b.usd,
                    take_pct: b.take_pct,
                    stop_pct: b.stop_pct,
                },
            )
        }
        "/api/chart/move" => {
            let b: ChartMoveBody = serde_json::from_value(body).ok()?;
            (
                b.intent,
                ChartTradeDto::Move {
                    core: b.core,
                    uid: b.uid,
                    phase: b.phase,
                    line: b.line,
                    price: dto::parse_price(&b.price)?,
                },
            )
        }
        "/api/chart/take" => {
            let b: ChartTakeBody = serde_json::from_value(body).ok()?;
            if !market_ok(&b.market) {
                return None;
            }
            (
                b.intent,
                ChartTradeDto::Take {
                    core: b.core,
                    market: b.market,
                    price: dto::parse_price(&b.price)?,
                },
            )
        }
        "/api/chart/join" => {
            let b: ChartJoinBody = serde_json::from_value(body).ok()?;
            if !market_ok(&b.market) || b.side == TradeSideDto::Buy {
                return None;
            }
            (
                b.intent,
                ChartTradeDto::Join {
                    core: b.core,
                    market: b.market,
                    short: b.side == TradeSideDto::Short,
                },
            )
        }
        "/api/chart/cancel_buys" | "/api/chart/split" => {
            let b: ChartMarketWriteBody = serde_json::from_value(body).ok()?;
            if !market_ok(&b.market) {
                return None;
            }
            let (core, market) = (b.core, b.market);
            let command = match path {
                "/api/chart/cancel_buys" => ChartTradeDto::CancelBuys { core, market },
                _ => ChartTradeDto::Split { core, market },
            };
            (b.intent, command)
        }
        "/api/chart/leverage" => {
            let b: ChartLeverageBody = serde_json::from_value(body).ok()?;
            if !market_ok(&b.market) || !b.leverage.is_finite() {
                return None;
            }
            (
                b.intent,
                ChartTradeDto::Leverage {
                    core: b.core,
                    market: b.market,
                    leverage: b.leverage,
                },
            )
        }
        _ => return None,
    };
    dto::intent_ok(&intent).then_some((intent, command))
}

/// Per-connection `touche` service. Clone is cheap: only Arcs and a channel sender.
#[derive(Clone)]
struct App {
    admission: Arc<RwLock<Admission>>,
    token: Arc<Secret>,
    events_tx: SyncSender<MiniAppApiRequest>,
    stop: Arc<AtomicBool>,
    /// Live push sockets open now, each on its own thread: at most `live::MAX_LIVE_SOCKETS`
    /// admitted ones and `live::MAX_UNADMITTED` still waiting for their first message.
    sockets: Arc<live::Sockets>,
}

impl App {
    /// Answer one HTTP request and log an API rejection.
    ///
    /// A `4xx`/`5xx` on an `/api/` route writes one info line naming the route, the status and the
    /// reason token ([`rejection_line`]), so a class of refused requests shows up in the log
    /// without any user data.
    fn handle(&self, request: Request<Body>) -> Response<Body> {
        let route = api_route_label(request.uri().path());
        let response = self.route(request);
        if let Some(line) = route.and_then(|route| rejection_line(route, &response)) {
            log::info!("{line}");
        }
        response
    }

    /// Dispatch one HTTP request onto the fixed Mini App route table.
    // Route closures return `Result<_, Response<Body>>`. Boxing that error would
    // change the shared helper the same way `authenticate` refuses to.
    #[allow(clippy::result_large_err)]
    fn route(&self, request: Request<Body>) -> Response<Body> {
        if self.stop.load(Ordering::SeqCst) {
            return status_response(StatusCode::SERVICE_UNAVAILABLE, "stopped");
        }
        if let Err(status) = check_peer_and_headers(request.headers(), request.uri().host()) {
            return status_response(status, "rejected");
        }
        if request.method() == Method::GET {
            if let Some(path) = assets::under_base(request.uri().path()) {
                if path == "/theme.css" {
                    return asset_response(assets::CSS, theme::theme_css());
                }
                if let Some(asset) = assets::find(path) {
                    return asset_response(asset.content_type, asset.body);
                }
            }
        }
        match (request.method(), request.uri().path()) {
            (&Method::GET, "/") => {
                let labels = serde_json::to_string(
                    &self
                        .admission
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .labels,
                )
                .unwrap_or_else(|_| "{}".into())
                .replace('<', "\\u003c");
                page_response(&index_page(&labels))
            }
            (&Method::POST, "/api/session") => self.handle_session(request),
            (&Method::GET, "/api/live") => live::upgrade(
                live::LiveContext {
                    token: Arc::clone(&self.token),
                    admission: Arc::clone(&self.admission),
                    events_tx: self.events_tx.clone(),
                    stop: Arc::clone(&self.stop),
                    sockets: Arc::clone(&self.sockets),
                },
                &request,
            ),
            (&Method::POST, "/api/report") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<ReportPeriodBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::Report {
                        identity,
                        chat_id,
                        period: parsed.period,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/cores") => {
                self.handle_api(request, |identity, chat_id, _body, reply| {
                    Ok(MiniAppApiRequest::Cores {
                        identity,
                        chat_id,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/orders") => {
                self.handle_api(request, |identity, chat_id, _body, reply| {
                    Ok(MiniAppApiRequest::Orders {
                        identity,
                        chat_id,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/order/cancel") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CancelOrderBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::CancelOrder {
                        identity,
                        chat_id,
                        core: parsed.core,
                        uid: parsed.uid,
                        phase: parsed.phase,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/trade/ticks") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<TradeTicksBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.rec_id < 0
                        || parsed.new_rec_id < 0
                        || (parsed.rec_id == 0 && parsed.new_rec_id == 0)
                    {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::TradeTicks {
                        identity,
                        chat_id,
                        core: parsed.core,
                        rec_id: parsed.rec_id,
                        new_rec_id: parsed.new_rec_id,
                        range: parsed.range,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/order/ticks") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<OrderTicksBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.since_ms.is_some_and(|stamp| stamp < 0) {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::OrderTicks {
                        identity,
                        chat_id,
                        core: parsed.core,
                        uid: parsed.uid,
                        since_ms: parsed.since_ms,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/coin/ticks") => {
                // The live channel is this listener's, so its offer rides every chart read.
                let offer = |mut dto: dto::CoinTicksDto| {
                    dto.stream = true;
                    dto
                };
                self.handle_api_map(request, offer, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CoinTicksBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.market.is_empty()
                        || parsed.market.len() > MAX_MARKET_BYTES
                        || parsed.since_ms.is_some_and(|stamp| stamp < 0)
                        || parsed.session_from_ms.is_some_and(|stamp| stamp < 0)
                    {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::CoinTicks {
                        identity,
                        chat_id,
                        core: parsed.core,
                        market: parsed.market,
                        tf: parsed.tf,
                        since_ms: parsed.since_ms,
                        session_from_ms: parsed.session_from_ms,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/coin/history") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CoinHistoryBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.market.is_empty() || parsed.market.len() > MAX_MARKET_BYTES {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    let page = match (parsed.tf, parsed.before_ms) {
                        (None, None) => None,
                        (Some(tf), Some(end)) if tf != dto::CoinTfDto::Ticks && end > 0 => {
                            Some((tf, end))
                        }
                        _ => return Err(status_response(StatusCode::BAD_REQUEST, "json")),
                    };
                    Ok(MiniAppApiRequest::CoinHistory {
                        identity,
                        chat_id,
                        core: parsed.core,
                        market: parsed.market,
                        page,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/detects") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<DetectsBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::Detects {
                        identity,
                        chat_id,
                        show_add_to_chart: parsed.show_add_to_chart,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/chart/market") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<ChartMarketBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if !market_ok(&parsed.market) {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::ChartMarket {
                        identity,
                        chat_id,
                        core: parsed.core,
                        market: parsed.market,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/chart/intent") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<ChartIntentBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if !dto::intent_ok(&parsed.intent) {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::ChartIntent {
                        identity,
                        chat_id,
                        intent: parsed.intent,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/markets/search") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<MarketsSearchBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    let query = parsed.query.trim();
                    if query.is_empty() || query.len() > MAX_QUERY_BYTES {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::MarketsSearch {
                        identity,
                        chat_id,
                        core: parsed.core,
                        query: query.to_string(),
                        reply,
                    })
                })
            }
            (
                &Method::POST,
                path @ ("/api/chart/order"
                | "/api/chart/move"
                | "/api/chart/take"
                | "/api/chart/cancel_buys"
                | "/api/chart/join"
                | "/api/chart/split"
                | "/api/chart/leverage"),
            ) => {
                let path = path.to_string();
                self.handle_api(request, move |identity, chat_id, body, reply| {
                    let (intent, command) = chart_trade_command(&path, body)
                        .ok_or_else(|| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::ChartTrade {
                        identity,
                        chat_id,
                        intent,
                        command,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/panic") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<PanicSellBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.market.len() > MAX_MARKET_BYTES {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::PanicSell {
                        identity,
                        chat_id,
                        core: parsed.core,
                        market: parsed.market,
                        on: parsed.on,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/core/switch") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CoreSwitchBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::CoreSwitch {
                        identity,
                        chat_id,
                        core: parsed.core,
                        switch: parsed.switch,
                        on: parsed.on,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/cores/switch") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CoresSwitchBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    if parsed.cores.is_empty() || parsed.cores.len() > MAX_SCOPE_CORES {
                        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
                    }
                    Ok(MiniAppApiRequest::CoresSwitch {
                        identity,
                        chat_id,
                        cores: parsed.cores,
                        switch: parsed.switch,
                        on: parsed.on,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/core/cancel_all") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CancelAllBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::CancelAllOrders {
                        identity,
                        chat_id,
                        core: parsed.core,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/trades") => {
                self.handle_api(request, |identity, chat_id, _body, reply| {
                    Ok(MiniAppApiRequest::Trades {
                        identity,
                        chat_id,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/strategies") => {
                self.handle_api(request, |identity, chat_id, _body, reply| {
                    Ok(MiniAppApiRequest::Strategies {
                        identity,
                        chat_id,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/strategy/toggle") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<StrategyToggleBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::StrategyToggle {
                        identity,
                        chat_id,
                        core: parsed.core,
                        id: parsed.id,
                        on: parsed.on,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/strategy/params") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<StrategyParamsBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    let ids = strategy_ids(&parsed.ids)
                        .ok_or_else(|| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::StrategyParams {
                        identity,
                        chat_id,
                        core: parsed.core,
                        ids,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/strategy/edit") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<StrategyEditBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    let core = parsed.core;
                    let (targets, fields) = strategy_edit_parts(parsed)
                        .ok_or_else(|| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::StrategyEdit {
                        identity,
                        chat_id,
                        core,
                        targets,
                        fields,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/core/reconnect") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<CoreReconnectBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::CoreReconnect {
                        identity,
                        chat_id,
                        core: parsed.core,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/notify") => {
                self.handle_api(request, |identity, chat_id, _body, reply| {
                    Ok(MiniAppApiRequest::Notify {
                        identity,
                        chat_id,
                        reply,
                    })
                })
            }
            (&Method::POST, "/api/notify/save") => {
                self.handle_api(request, |identity, chat_id, body, reply| {
                    let parsed = serde_json::from_value::<NotifySaveBody>(body)
                        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
                    Ok(MiniAppApiRequest::NotifySave {
                        identity,
                        chat_id,
                        settings: parsed.settings,
                        revision: parsed.revision,
                        reply,
                    })
                })
            }
            (&Method::GET, "/api/session")
            | (
                &Method::GET,
                "/api/report"
                | "/api/cores"
                | "/api/orders"
                | "/api/order/cancel"
                | "/api/trade/ticks"
                | "/api/order/ticks"
                | "/api/coin/ticks"
                | "/api/coin/history"
                | "/api/detects"
                | "/api/chart/market"
                | "/api/markets/search"
                | "/api/chart/intent"
                | "/api/chart/order"
                | "/api/chart/move"
                | "/api/chart/take"
                | "/api/chart/cancel_buys"
                | "/api/chart/join"
                | "/api/chart/split"
                | "/api/chart/leverage"
                | "/api/panic"
                | "/api/core/switch"
                | "/api/cores/switch"
                | "/api/core/cancel_all"
                | "/api/trades"
                | "/api/strategies"
                | "/api/strategy/toggle"
                | "/api/strategy/params"
                | "/api/strategy/edit"
                | "/api/core/reconnect"
                | "/api/notify"
                | "/api/notify/save",
            )
            | (&Method::HEAD, "/")
            | (&Method::OPTIONS, _) => status_response(StatusCode::METHOD_NOT_ALLOWED, "method"),
            _ => {
                if matches!(
                    request.method(),
                    &Method::POST | &Method::PUT | &Method::PATCH | &Method::DELETE
                ) && request.uri().path().starts_with("/api/")
                {
                    status_response(StatusCode::NOT_FOUND, "not_found")
                } else if request.method() != Method::GET {
                    status_response(StatusCode::METHOD_NOT_ALLOWED, "method")
                } else {
                    status_response(StatusCode::NOT_FOUND, "not_found")
                }
            }
        }
    }

    /// Authenticate, authorize, and emit a data-free session check.
    fn handle_session(&self, request: Request<Body>) -> Response<Body> {
        let (identity, chat_id) = match self.authenticate(&request) {
            Ok(parts) => parts,
            Err(response) => return response,
        };
        if let Err(response) = require_json_content_type(request.headers()) {
            return response;
        }
        if let Err(response) = read_limited_json_object(request) {
            return response;
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        match self.events_tx.try_send(MiniAppApiRequest::Session {
            identity,
            chat_id,
            reply: reply_tx,
        }) {
            Ok(()) => {}
            Err(_) => return status_response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        }
        match reply_rx.recv_timeout(API_REPLY_TIMEOUT) {
            Ok(Ok(())) => json_response(StatusCode::OK, json!({"ok": true})),
            Ok(Err(_)) => status_response(StatusCode::FORBIDDEN, "rejected"),
            Err(RecvTimeoutError::Timeout) => {
                status_response(StatusCode::GATEWAY_TIMEOUT, "timeout")
            }
            Err(RecvTimeoutError::Disconnected) => {
                status_response(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
        }
    }

    /// Authenticate one JSON API route and wait for a typed consumer reply.
    ///
    /// Args:
    ///     request: POST whose body is a JSON object and whose header carries initData.
    ///     build: Turns the signed identity and that object into one [`MiniAppApiRequest`].
    ///         An `Err` skips the consumer and becomes the HTTP response.
    ///
    /// Returns:
    ///     `200` and the typed JSON on success. `Rejected` and `Forbidden` are both
    ///     `403 rejected`. `ReadFailed` is `500 read_failed`, `Busy` is `503 busy`,
    ///     `NotFound` is `404 not_found`, `MarketUnavailable` is `404 market_unavailable`, a
    ///     late reply is `504 timeout`, and a dropped
    ///     or full channel is `503 unavailable`.
    ///
    /// [`handle_session`] stays on its own path so its `403` source line is unchanged.
    fn handle_api<T: Serialize>(
        &self,
        request: Request<Body>,
        build: impl FnOnce(
            SignedInitData,
            i64,
            Value,
            SyncSender<Result<T, MiniAppApiError>>,
        ) -> Result<MiniAppApiRequest, Response<Body>>,
    ) -> Response<Body> {
        self.handle_api_map(request, |value| value, build)
    }

    /// [`Self::handle_api`] with the consumer's answer passed through `finish` before it is
    /// serialized — for what the listener itself adds to a reply.
    fn handle_api_map<T, U: Serialize>(
        &self,
        request: Request<Body>,
        finish: impl FnOnce(T) -> U,
        build: impl FnOnce(
            SignedInitData,
            i64,
            Value,
            SyncSender<Result<T, MiniAppApiError>>,
        ) -> Result<MiniAppApiRequest, Response<Body>>,
    ) -> Response<Body> {
        let (identity, chat_id) = match self.authenticate(&request) {
            Ok(parts) => parts,
            Err(response) => return response,
        };
        if let Err(response) = require_json_content_type(request.headers()) {
            return response;
        }
        let body = match read_limited_json_object(request) {
            Ok(value) => value,
            Err(response) => return response,
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let event = match build(identity, chat_id, body, reply_tx) {
            Ok(event) => event,
            Err(response) => return response,
        };
        match self.events_tx.try_send(event) {
            Ok(()) => {}
            Err(_) => return status_response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        }
        match reply_rx.recv_timeout(API_REPLY_TIMEOUT) {
            Ok(Ok(value)) => json_response(StatusCode::OK, finish(value)),
            Ok(Err(MiniAppApiError::Rejected | MiniAppApiError::Forbidden)) => {
                status_response(StatusCode::FORBIDDEN, "rejected")
            }
            Ok(Err(MiniAppApiError::ReadFailed)) => {
                status_response(StatusCode::INTERNAL_SERVER_ERROR, "read_failed")
            }
            Ok(Err(MiniAppApiError::Busy)) => {
                status_response(StatusCode::SERVICE_UNAVAILABLE, "busy")
            }
            Ok(Err(MiniAppApiError::NotFound)) => {
                status_response(StatusCode::NOT_FOUND, "not_found")
            }
            Ok(Err(MiniAppApiError::MarketUnavailable)) => {
                status_response(StatusCode::NOT_FOUND, "market_unavailable")
            }
            Err(RecvTimeoutError::Timeout) => {
                status_response(StatusCode::GATEWAY_TIMEOUT, "timeout")
            }
            Err(RecvTimeoutError::Disconnected) => {
                status_response(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
        }
    }

    /// Validate initData HMAC and paired identity. Body is not consumed.
    // Failures are HTTP responses. Boxing `Response<Body>` would change every `?` on this path.
    #[allow(clippy::result_large_err)]
    fn authenticate(
        &self,
        request: &Request<Body>,
    ) -> Result<(SignedInitData, i64), Response<Body>> {
        let init_data = request
            .headers()
            .get(INIT_DATA_HEADER)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| status_response(StatusCode::UNAUTHORIZED, "missing_init_data"))?;
        authenticate_init_data(&self.token, &self.admission, init_data)
            .map_err(|error| status_response(auth_status(error), auth_reason(error)))
    }
}

/// Check one raw `initData`: its HMAC under the bot token, its `auth_date` within the hour, and
/// its chat among the paired ones — the credential every `/api/*` route and the live channel's
/// first message carry.
///
/// Returns:
///     The signed identity and the paired chat id it matched.
///
/// Errors:
///     The [`InitDataError`] of the first check that failed; a poisoned admission admits nobody.
fn authenticate_init_data(
    token: &Secret,
    admission: &RwLock<Admission>,
    init_data: &str,
) -> Result<(SignedInitData, i64), InitDataError> {
    let signed = verify_init_data(init_data, token.expose(), now_unix_secs())?;
    let chat_id = admission
        .read()
        .map(|admission| authorize_paired_identity(&signed, &admission.chats))
        .unwrap_or(Err(InitDataError::Unpaired))?;
    Ok((signed, chat_id))
}

impl touche::server::Service for App {
    type Body = Body;
    type Error = io::Error;

    /// Close every response so keep-alive cannot outlive the owned listener's shutdown. A `101`
    /// keeps its `Connection: Upgrade`: its connection leaves the listener for a live socket's
    /// own thread, which ends with the stop flag.
    fn call(&mut self, request: Request<Body>) -> Result<Response<Self::Body>, Self::Error> {
        let mut response = self.handle(request);
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            response.headers_mut().insert(
                touche::header::CONNECTION,
                touche::header::HeaderValue::from_static("close"),
            );
        }
        Ok(response)
    }
}

/// Reject non-loopback Host headers and oversized header maps.
fn check_peer_and_headers(headers: &HeaderMap, host: Option<&str>) -> Result<(), StatusCode> {
    if headers.len() > MAX_HEADER_COUNT {
        return Err(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
    }
    let mut total = 0usize;
    for (name, value) in headers.iter() {
        total = total
            .saturating_add(name.as_str().len())
            .saturating_add(value.as_bytes().len());
        if total > MAX_HEADER_BYTES {
            return Err(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
        }
    }
    if let Some(host_header) = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .or(host)
    {
        let host_only = host_header.split(':').next().unwrap_or(host_header);
        if host_only != "127.0.0.1" && host_only != "localhost" {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}

/// Require `application/json` (optional charset) on API POSTs.
// The error is the HTTP response itself. Boxing it changes the helper's `Result`.
#[allow(clippy::result_large_err)]
fn require_json_content_type(headers: &HeaderMap) -> Result<(), Response<Body>> {
    let value = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| status_response(StatusCode::UNSUPPORTED_MEDIA_TYPE, "content_type"))?;
    let media = value.split(';').next().unwrap_or(value).trim();
    if !media.eq_ignore_ascii_case("application/json") {
        return Err(status_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type",
        ));
    }
    Ok(())
}

/// Read a JSON object body capped at [`MAX_BODY_BYTES`].
// The error is the HTTP response itself. Boxing it changes the helper's `Result`.
#[allow(clippy::result_large_err)]
fn read_limited_json_object(request: Request<Body>) -> Result<Value, Response<Body>> {
    if let Some(len) = request.body().len() {
        if len > MAX_BODY_BYTES {
            return Err(status_response(StatusCode::PAYLOAD_TOO_LARGE, "body"));
        }
    }
    let mut reader = request.into_body().into_reader();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = reader
            .read(&mut chunk)
            .map_err(|_| status_response(StatusCode::BAD_REQUEST, "body"))?;
        if read == 0 {
            break;
        }
        if buf.len().saturating_add(read) as u64 > MAX_BODY_BYTES {
            return Err(status_response(StatusCode::PAYLOAD_TOO_LARGE, "body"));
        }
        buf.extend_from_slice(&chunk[..read]);
    }
    if buf.is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_slice(&buf)
        .map_err(|_| status_response(StatusCode::BAD_REQUEST, "json"))?;
    if !value.is_object() {
        return Err(status_response(StatusCode::BAD_REQUEST, "json"));
    }
    Ok(value)
}

/// Map initData errors to HTTP statuses without leaking HMAC material.
fn auth_status(error: InitDataError) -> StatusCode {
    match error {
        InitDataError::Unpaired => StatusCode::FORBIDDEN,
        InitDataError::Stale | InitDataError::Future => StatusCode::UNAUTHORIZED,
        InitDataError::InvalidHash
        | InitDataError::MissingHash
        | InitDataError::DuplicateKey
        | InitDataError::Malformed
        | InitDataError::MissingUser
        | InitDataError::InvalidUser
        | InitDataError::MissingAuthDate
        | InitDataError::InvalidAuthDate => StatusCode::UNAUTHORIZED,
    }
}

/// Stable machine reason for an initData failure.
fn auth_reason(error: InitDataError) -> &'static str {
    match error {
        InitDataError::Malformed => "malformed",
        InitDataError::DuplicateKey => "duplicate",
        InitDataError::MissingHash | InitDataError::InvalidHash => "hash",
        InitDataError::MissingAuthDate | InitDataError::InvalidAuthDate => "auth_date",
        InitDataError::MissingUser | InitDataError::InvalidUser => "user",
        InitDataError::Stale => "stale",
        InitDataError::Future => "future",
        InitDataError::Unpaired => "unpaired",
    }
}

/// Build a small JSON error body.
fn status_response(status: StatusCode, error: &'static str) -> Response<Body> {
    let mut response = json_response(status, json!({ "error": error }));
    response.extensions_mut().insert(RejectReason(error));
    response
}

/// Reason token of a [`status_response`], kept beside the body for the rejection log.
#[derive(Clone, Copy)]
struct RejectReason(&'static str);

/// Every API path the route table names; anything else under `/api/` is logged as `other`.
const API_ROUTES: &[&str] = &[
    "/api/session",
    "/api/live",
    "/api/report",
    "/api/cores",
    "/api/orders",
    "/api/order/cancel",
    "/api/trade/ticks",
    "/api/order/ticks",
    "/api/coin/ticks",
    "/api/coin/history",
    "/api/detects",
    "/api/chart/market",
    "/api/markets/search",
    "/api/chart/intent",
    "/api/chart/order",
    "/api/chart/move",
    "/api/chart/take",
    "/api/chart/cancel_buys",
    "/api/chart/join",
    "/api/chart/split",
    "/api/chart/leverage",
    "/api/panic",
    "/api/core/switch",
    "/api/cores/switch",
    "/api/core/cancel_all",
    "/api/trades",
    "/api/strategies",
    "/api/strategy/toggle",
    "/api/strategy/params",
    "/api/strategy/edit",
    "/api/core/reconnect",
    "/api/notify",
    "/api/notify/save",
];

/// Log label of an API path: the fixed route, `other` for an unknown `/api/` path, `None` for a
/// static asset. A request path is never logged as sent, so nothing a client typed reaches the log.
fn api_route_label(path: &str) -> Option<&'static str> {
    if !path.starts_with("/api/") {
        return None;
    }
    Some(
        API_ROUTES
            .iter()
            .copied()
            .find(|route| *route == path)
            .unwrap_or("other"),
    )
}

/// The log line of a rejected API response, `None` for a success.
///
/// Args:
///     route: Label from [`api_route_label`].
///     response: The answer about to be sent.
///
/// Returns:
///     `[mini-api] rejected route=<route> status=<code> reason=<token>` for a `4xx`/`5xx`.
fn rejection_line(route: &str, response: &Response<Body>) -> Option<String> {
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return None;
    }
    let reason = response
        .extensions()
        .get::<RejectReason>()
        .map_or("status", |reason| reason.0);
    Some(format!(
        "[mini-api] rejected route={route} status={} reason={reason}",
        status.as_u16()
    ))
}

/// Serialize `value` as a JSON response.
fn json_response(status: StatusCode, value: impl Serialize) -> Response<Body> {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{\"error\":\"encode\"}".to_vec());
    Response::builder()
        .status(status)
        .header("content-type", "application/json; charset=utf-8")
        .header("cache-control", "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// `index.html` with the page's labels, the versioned asset prefix and a preload line for every
/// module filled in.
///
/// Args:
///     labels: The label map as JSON, already safe inside a `<script>` (`<` escaped).
fn index_page(labels: &str) -> String {
    // The prefix and the preloads never change: filled in once, only the labels per request.
    static PAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PAGE.get_or_init(|| {
        INDEX_HTML
            .replace("__MODULE_PRELOADS__", &assets::module_preloads())
            .replace("__ASSET_BASE__", assets::base())
    })
    .replace("__TELEGRAM_LABELS__", labels)
}

/// Cache lifetime of a file under the versioned prefix: a year, never revalidated. Its URL
/// carries the hash of every page file, so its bytes can never change under that URL.
const ASSET_CACHE: &str = "max-age=31536000, immutable";

/// Serve the page itself, `no-store`: it carries the live labels and names the asset prefix, so
/// every open must see the current one.
fn page_response(body: &str) -> Response<Body> {
    static_response("text/html; charset=utf-8", "no-store", body)
}

/// Serve an embedded page file found under the versioned prefix, cached as [`ASSET_CACHE`].
fn asset_response(content_type: &'static str, body: &str) -> Response<Body> {
    static_response(content_type, ASSET_CACHE, body)
}

/// A `200` with `body` under the given content type and `cache-control`.
fn static_response(content_type: &'static str, cache: &'static str, body: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", content_type)
        .header("cache-control", cache)
        .body(Body::from(body.as_bytes().to_vec()))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[cfg(test)]
mod tests;
