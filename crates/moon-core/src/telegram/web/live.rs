//! The Mini App chart's live push channel: `GET /api/live`, upgraded to a WebSocket.
//!
//! The HTTP poll of `POST /api/coin/ticks` answers a whole chart — prints, order lines, deals,
//! the session's figure — and takes a read and a tunnel round trip, so its prints land in batches
//! about a second apart and the tape jerks. This channel carries only what moves fast: the
//! market's new prints and its order book, read from the host's memory every
//! [`READ_EVERY`] and sent the moment there is something new. The poll stays for everything else,
//! at a slower cadence while the channel is up, and for everything when it is down.
//!
//! One socket is one thread, at most [`MAX_LIVE_SOCKETS`] admitted ones per listener and
//! [`MAX_UNADMITTED`] still waiting for their first message, a pool a peer without a credential
//! cannot grow past or keep the admitted ones from: the station runs on one
//! vCPU. Viewers' sockets hold at most [`MAX_VIEWER_SOCKETS`] of the admitted slots together, so
//! the owner always finds one free however many viewers watch; the owner may hold all of them.
//! Whose a socket is the host says when it admits the chart, so the slot is claimed only then;
//! until the host answers, a socket holds one of [`MAX_LIVE_SOCKETS`] places of its own for
//! admissions in flight, so the threads and the host's work stay bounded either way. The listener thread itself only answers the upgrade and hands the stream over, so a
//! socket never holds up the HTTP routes.
//!
//! A browser cannot put a header on a WebSocket, so the page sends its Telegram `initData` as the
//! socket's first message — never in the URL, where a proxy would log it. It is checked exactly as
//! every `/api/*` route checks its header (HMAC, `auth_date` within the hour, a paired chat), the
//! host then admits the chart as it admits the poll (the chat's grant, a visible core) and hands
//! over a [`LiveFeed`] for the market. Every [`RENEW_EVERY`] the socket asks the host again, which
//! renews the chart's 30-second hold on the market and drops a socket whose grant went away; a
//! chat removed from the pairing is dropped on the next read, and a launch older than the hour is
//! closed like an HTTP route would refuse it.
//!
//! Frames, all JSON text: `{"t":"ready","now_ms":…}` once admitted, then
//! `{"t":"ticks", …LiveFrameDto}` whenever a read carries prints the page has not had, a changed
//! book or a changed tape state, and `{"t":"hb","now_ms":…}` after [`HEARTBEAT_EVERY`] without
//! one — the quick tunnel drops a socket idle for about two minutes (docs-internal/MOBILE.md,
//! §10 item 9). A refusal closes the socket with a code the page acts on: `4400` a malformed first
//! message, `4401` a launch that is not (or no longer) a credential, `4403` a chat or grant
//! refused, `4404` a core or market it may not read, `1013` the host busy, the socket cap reached
//! or a viewer past the viewers' share, `1001` the listener stopping.

use crate::problem_report::runs::catch_unwind;
use std::io;
use std::net::Shutdown;
use std::net::TcpStream;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use touche::upgrade::Upgrade;
use touche::{Body, Connection, Request, Response, StatusCode};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

use super::dto::{BookDto, ChartStateDto, LiveFrameDto};
use super::{
    API_REPLY_TIMEOUT, Admission, MAX_HEADER_BYTES, MiniAppApiError, MiniAppApiRequest,
    authenticate_init_data, market_ok, status_response,
};
use crate::config::Secret;
use crate::config::telegram_access::TelegramReportAccess;
use crate::telegram::init_data::{
    INIT_DATA_MAX_AGE_SECS, SignedInitData, authorize_paired_identity,
};
use crate::util::time::now_unix_secs;

/// Most admitted live sockets one listener holds at once. The owner's use means one or two
/// phones; the rest is headroom for a reconnect that lands before the dead socket it replaces is
/// noticed. Only a socket the host admitted takes one of these.
pub(super) const MAX_LIVE_SOCKETS: usize = 4;
/// Most of those slots viewers' sockets hold together: one always stays for the owner, whose
/// chart would otherwise fall back to the one-second poll while viewers watch theirs.
pub(super) const MAX_VIEWER_SOCKETS: usize = MAX_LIVE_SOCKETS - 1;
/// Most sockets waiting for their first message at once, a pool of their own: past it the oldest
/// is cut for the newcomer, so a peer without a credential can neither hold an admitted slot nor
/// run up threads. A burst of new connections can still cut a page in the round trip before its
/// first message arrives; that page stays on the poll and tries again on its backoff.
pub(super) const MAX_UNADMITTED: usize = 4;
/// How long a fresh socket may take to send its first message — whole, however slowly it trickles
/// in: past it the socket is cut ([`Sockets::reap`]), so a client with no credential cannot sit in
/// the waiting pool.
#[cfg(not(test))]
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(test)]
const HELLO_TIMEOUT: Duration = Duration::from_millis(500);
/// How often the market's prints are read. Also the longest a socket waits for its client's
/// next frame between two reads, so it is the loop's whole cadence.
pub(super) const READ_EVERY: Duration = Duration::from_millis(100);
/// How often a read also takes the order book: the page dims a book after 10 s unchanged and
/// draws it as bars, so four a second is smooth and spares the station's recorder a round trip
/// on every read.
const BOOK_EVERY: Duration = Duration::from_millis(250);
/// Longest stretch without a frame to the page; then a heartbeat frame. The tunnel keeps a socket
/// with a 25-second heartbeat alive (MOBILE.md §10 item 9); a little less leaves a margin. Also
/// the ping interval, whatever else is sent: the page sends nothing after its first message, so
/// its pongs are the only proof it is still there.
#[cfg(not(test))]
pub(super) const HEARTBEAT_EVERY: Duration = Duration::from_secs(20);
#[cfg(test)]
pub(super) const HEARTBEAT_EVERY: Duration = Duration::from_millis(300);
/// A client heard from neither by a message nor by a pong for this long is gone without a close
/// frame (a phone that lost the network): its slot is freed. Three pings' worth.
#[cfg(not(test))]
const CLIENT_SILENCE: Duration = Duration::from_secs(60);
#[cfg(test)]
const CLIENT_SILENCE: Duration = Duration::from_millis(900);
/// How often the socket asks the host to admit the chart again — inside the host's 30-second
/// hold on the market, with two tries to spare.
#[cfg(not(test))]
pub(super) const RENEW_EVERY: Duration = Duration::from_secs(10);
#[cfg(test)]
pub(super) const RENEW_EVERY: Duration = Duration::from_millis(300);
/// A renewal the host has not answered by then is forgotten and asked again on the next turn.
const RENEW_DEADLINE: Duration = Duration::from_secs(15);
/// How a write to a stalled client may block before the socket counts it dead.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest message accepted from the page: its first message carries `initData` (at most
/// [`MAX_HEADER_BYTES`] as a header) and a market key.
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
/// Each socket thread's stack; the loop holds one read and one frame at a time.
const SOCKET_STACK_BYTES: usize = 256 * 1024;
/// How often a live socket logs what it cost, so the station's log answers "what does a phone
/// on the chart cost" without a profiler.
const STATS_EVERY: Duration = Duration::from_secs(60);

/// The market a live socket streams, handed over by the host once it has admitted the chart.
///
/// The socket's own thread calls it every [`READ_EVERY`]; it must read only what the host already
/// holds in memory and never block for long, since a slow read delays the socket's next frame.
pub trait LiveFeed: Send {
    /// Read the market's prints from `since_ms` (inclusive) on.
    ///
    /// Args:
    ///     since_ms: The socket's cursor, the time of the newest print it has sent; `None` before
    ///         its first.
    ///     book: Whether to read the order book too.
    ///
    /// Returns:
    ///     The prints after the cursor, oldest first, at most one live window's worth
    ///     (`truncated` beyond it), and the book when asked and held.
    fn read(&mut self, since_ms: Option<i64>, book: bool) -> LiveFrameDto;
}

/// What a live socket's thread needs from the listener: the same credential check and admission
/// the HTTP routes use, the consumer's queue, the stop flag and the socket slots.
#[derive(Clone)]
pub(super) struct LiveContext {
    pub(super) token: Arc<Secret>,
    pub(super) admission: Arc<RwLock<Admission>>,
    pub(super) events_tx: SyncSender<MiniAppApiRequest>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) sockets: Arc<Sockets>,
}

/// The listener's live sockets: how many admitted ones hold a slot (the viewers' among them),
/// how many wait for the host's admission, and those still waiting for their first message, each
/// with a handle to cut it.
#[derive(Default)]
pub(super) struct Sockets {
    held: Mutex<Held>,
    next_id: AtomicU64,
    /// `(id, upgraded at, a clone of its stream)`, oldest first.
    unadmitted: Mutex<Vec<(u64, Instant, TcpStream)>>,
}

/// The admitted slots held now. One lock over both counts, so a viewer's claim and its share are
/// checked together.
#[derive(Default)]
struct Held {
    /// Every admitted socket, at most [`MAX_LIVE_SOCKETS`].
    all: usize,
    /// The viewers' sockets among them, at most [`MAX_VIEWER_SOCKETS`].
    viewers: usize,
    /// Sockets waiting for the host to admit their chart, at most [`MAX_LIVE_SOCKETS`]: a slot
    /// is claimed only with the host's answer, so this is what bounds the threads and the host's
    /// work in between.
    asking: usize,
}

impl Sockets {
    /// The admitted slots, locked; a poisoned lock still holds the right counts.
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether every admitted slot is held, whoever asks.
    fn full(&self) -> bool {
        self.held().all >= MAX_LIVE_SOCKETS
    }

    /// Cut every socket whose first message has not arrived within [`HELLO_TIMEOUT`]. The read
    /// timeout alone does not bound it: a frame trickling in a byte at a time never times out.
    /// Its thread then sees the connection end and leaves the waiting pool.
    fn reap(&self) {
        let mut unadmitted = self
            .unadmitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        unadmitted.retain(|(_, since, stream)| {
            let late = since.elapsed() > HELLO_TIMEOUT;
            if late {
                let _ = stream.shutdown(Shutdown::Both);
            }
            !late
        });
    }

    /// Note a socket waiting for its first message, cutting the oldest such socket when that
    /// pool is full ([`MAX_UNADMITTED`]).
    ///
    /// Returns:
    ///     Its id, or `None` when its stream cannot be cloned — a socket nothing could cut, which
    ///     the caller refuses.
    fn watch(&self, stream: &TcpStream) -> Option<u64> {
        let handle = stream.try_clone().ok()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut unadmitted = self
            .unadmitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        unadmitted.push((id, Instant::now(), handle));
        while unadmitted.len() > MAX_UNADMITTED {
            let (_, _, oldest) = unadmitted.remove(0);
            let _ = oldest.shutdown(Shutdown::Both);
        }
        Some(id)
    }

    /// Stop watching a socket whose first message has been read (or never will be).
    fn settle(&self, id: u64) {
        self.unadmitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(watched, _, _)| *watched != id);
    }
}

/// Answer `GET /api/live`: the `101` that switches the connection to a WebSocket, whose stream
/// then goes to a socket thread of its own.
///
/// Args:
///     ctx: The listener's credential check, queue, stop flag and socket count.
///     request: The upgrade request; its body is empty and not read.
///
/// Returns:
///     The `101` carrying the hand-over, `503 busy` while every admitted slot is held, or
///     `400 upgrade` for a request that is not a WebSocket upgrade.
pub(super) fn upgrade(ctx: LiveContext, request: &Request<Body>) -> Response<Body> {
    ctx.sockets.reap();
    // A first look only: the slot is claimed once the host admitted the chart and said whose it
    // is, and a socket that finds no slot for it then is closed with `1013`.
    if ctx.sockets.full() {
        return status_response(StatusCode::SERVICE_UNAVAILABLE, "busy");
    }
    let mut head = Request::new(());
    *head.method_mut() = request.method().clone();
    *head.uri_mut() = request.uri().clone();
    *head.version_mut() = request.version();
    *head.headers_mut() = request.headers().clone();
    let Ok(response) = tungstenite::handshake::server::create_response(&head) else {
        return status_response(StatusCode::BAD_REQUEST, "upgrade");
    };
    response
        .map(|()| Body::empty())
        .upgrade(move |connection: Connection| hand_over(ctx.clone(), connection))
}

/// Move an upgraded connection onto a socket thread and return at once, so the single listener
/// thread goes back to the HTTP routes.
fn hand_over(ctx: LiveContext, connection: Connection) {
    let Ok(stream) = connection.downcast::<TcpStream>() else {
        return;
    };
    let Some(watched) = ctx.sockets.watch(&stream) else {
        // On the listener thread: say why, but never wait for the answer here.
        let mut ws = WebSocket::from_raw_socket(stream, Role::Server, None);
        let _ = ws.close(Some(CloseFrame {
            code: CloseCode::Again,
            reason: tungstenite::Utf8Bytes::from_static("busy"),
        }));
        let _ = ws.flush();
        return;
    };
    let sockets = Arc::clone(&ctx.sockets);
    // A failed spawn drops the closure and the stream with it; the watched clone must go too, or
    // it would hold the connection open.
    let spawned = thread::Builder::new()
        .name("telegram-miniapp-live".into())
        .stack_size(SOCKET_STACK_BYTES)
        .spawn(move || session(&ctx, stream, watched));
    if spawned.is_err() {
        sockets.settle(watched);
    }
}

/// One socket's place among the admissions in flight, given back however its wait ends.
struct Asking(Arc<Sockets>);

impl Asking {
    /// Take a place for asking the host, or `None` when every slot is held — the host is not
    /// asked for a chart no socket could stream — or [`MAX_LIVE_SOCKETS`] admissions are in
    /// flight already.
    fn start(sockets: &Arc<Sockets>) -> Option<Self> {
        let mut held = sockets.held();
        if held.all >= MAX_LIVE_SOCKETS || held.asking >= MAX_LIVE_SOCKETS {
            return None;
        }
        held.asking += 1;
        Some(Self(Arc::clone(sockets)))
    }
}

impl Drop for Asking {
    /// Give the place back.
    fn drop(&mut self) {
        self.0.held().asking -= 1;
    }
}

/// One claimed socket slot, given back when the socket's thread ends however it ends.
struct Slot {
    sockets: Arc<Sockets>,
    /// The slot counts against the viewers' share ([`MAX_VIEWER_SOCKETS`]).
    viewer: bool,
}

/// Whether a socket admitted under `access` counts against the viewers' share.
fn is_viewer(access: &TelegramReportAccess) -> bool {
    matches!(access, TelegramReportAccess::Viewer(_))
}

impl Slot {
    /// Claim an admitted slot for a chart the host admitted under `access`: under
    /// [`MAX_LIVE_SOCKETS`], and for a viewer also under [`MAX_VIEWER_SOCKETS`].
    ///
    /// Returns:
    ///     The slot, or `None` when there is none for it.
    fn claim(sockets: &Arc<Sockets>, access: &TelegramReportAccess) -> Option<Self> {
        let viewer = is_viewer(access);
        let mut held = sockets.held();
        if held.all >= MAX_LIVE_SOCKETS || (viewer && held.viewers >= MAX_VIEWER_SOCKETS) {
            return None;
        }
        held.all += 1;
        held.viewers += usize::from(viewer);
        Some(Self {
            sockets: Arc::clone(sockets),
            viewer,
        })
    }

    /// Count the slot under the grant a renewal came back with: a chat demoted to a viewer (or
    /// made the owner) while its socket streams moves the slot into (or out of) the viewers'
    /// share, so the share keeps its slot for the owner.
    ///
    /// Returns:
    ///     `Err(Refusal::BUSY)` for a socket that became a viewer's while the viewers' share is
    ///     full; its slot then goes back as it was counted when the socket ends.
    fn follow(&mut self, access: &TelegramReportAccess) -> Result<(), Refusal> {
        let viewer = is_viewer(access);
        if viewer == self.viewer {
            return Ok(());
        }
        let mut held = self.sockets.held();
        if viewer {
            if held.viewers >= MAX_VIEWER_SOCKETS {
                return Err(Refusal::BUSY);
            }
            held.viewers += 1;
        } else {
            held.viewers -= 1;
        }
        self.viewer = viewer;
        Ok(())
    }
}

impl Drop for Slot {
    /// Give the slot back.
    fn drop(&mut self) {
        let mut held = self.sockets.held();
        held.all -= 1;
        held.viewers -= usize::from(self.viewer);
    }
}

/// The page's first message. Unknown fields are refused, like every route body.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    /// Raw `Telegram.WebApp.initData`, the value the HTTP routes take as a header.
    init_data: String,
    core: u64,
    /// Market key, 1 to 64 bytes.
    market: String,
    /// The page's tape cursor, the newest print it holds (inclusive); `None` for a page holding
    /// none, which then gets every print the host holds in the live window.
    #[serde(default)]
    since_ms: Option<i64>,
}

/// Why a socket ends: the close code and reason the page gets, and the word for the log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) code: u16,
    pub(super) reason: &'static str,
}

impl Refusal {
    const BAD_HELLO: Self = Self::new(4400, "hello");
    const STALE: Self = Self::new(4401, "stale");
    const REJECTED: Self = Self::new(4403, "rejected");
    const NOT_FOUND: Self = Self::new(4404, "not_found");
    const BUSY: Self = Self::new(1013, "busy");
    const STOPPED: Self = Self::new(1001, "stopped");
    /// The page closed the socket or the connection broke: nothing left to send a close to.
    const GONE: Self = Self::new(1000, "gone");

    /// A refusal with this close code and reason.
    const fn new(code: u16, reason: &'static str) -> Self {
        Self { code, reason }
    }

    /// The close code the page receives for a host's answer to the chart's admission. A read
    /// failure, a busy host or no answer is worth another try; a refusal is not.
    pub(super) fn from_api(error: MiniAppApiError) -> Self {
        match error {
            MiniAppApiError::Rejected | MiniAppApiError::Forbidden => Self::REJECTED,
            MiniAppApiError::NotFound | MiniAppApiError::MarketUnavailable => Self::NOT_FOUND,
            MiniAppApiError::Busy | MiniAppApiError::ReadFailed => Self::BUSY,
        }
    }

    /// Whether a renewal answering this still lets the socket run: only a refusal ends it.
    fn ends_renewal(self) -> bool {
        self == Self::REJECTED || self == Self::NOT_FOUND
    }
}

/// The cursor of what a socket has sent: the newest print's millisecond and the prints of that
/// millisecond already sent.
///
/// Reads are inclusive of the cursor, as the poll's `since_ms` is — a print landing later in the
/// same millisecond must not be lost — so each read repeats the cursor's millisecond. Those
/// repeats are counted against what was sent, so a read with nothing new sends nothing. A frame
/// that does bring a new print at the cursor's millisecond carries that millisecond whole — the
/// prints sent before, then the new ones — the way a poll reply repeats it: the page drops
/// repeats there one for one against what it holds (`mergeRing`), so on both paths two identical
/// trades in one millisecond stay two, and a late one is never taken for a repeat.
#[derive(Debug, Default)]
pub(super) struct Cursor {
    since: Option<i64>,
    edge: Vec<(i64, f64, f64, u8)>,
}

impl Cursor {
    /// Start from the page's own cursor; its prints at that millisecond are not known here, so the
    /// first read sends them again and the page drops the repeats (its tape merge does).
    pub(super) fn new(since: Option<i64>) -> Self {
        Self {
            since,
            edge: Vec::new(),
        }
    }

    /// The cursor reads ask from.
    pub(super) fn since(&self) -> Option<i64> {
        self.since
    }

    /// Keep the prints of one read that the page has not had, and move the cursor past them.
    ///
    /// Args:
    ///     ticks: One read's prints from the cursor on, oldest first.
    ///     truncated: The read overflowed the live window; the page starts its tape over with
    ///         these prints, so every one of them is sent.
    ///
    /// Returns:
    ///     The prints to send, oldest first.
    pub(super) fn take(
        &mut self,
        ticks: Vec<(i64, f64, f64, u8)>,
        truncated: bool,
    ) -> Vec<(i64, f64, f64, u8)> {
        if truncated {
            self.since = None;
            self.edge.clear();
        }
        let mut matched = vec![false; self.edge.len()];
        let mut out = Vec::with_capacity(ticks.len());
        let mut new_at_edge = false;
        for tick in ticks {
            if let Some(since) = self.since {
                if tick.0 < since {
                    continue;
                }
                let repeat = (tick.0 == since)
                    .then(|| (0..self.edge.len()).find(|&i| !matched[i] && self.edge[i] == tick))
                    .flatten();
                if let Some(seen) = repeat {
                    matched[seen] = true;
                    continue;
                }
                new_at_edge |= tick.0 == since;
            }
            out.push(tick);
        }
        if new_at_edge {
            // The cursor's millisecond whole: what was sent there, then the new prints.
            out.splice(0..0, self.edge.iter().copied());
        }
        if let Some(newest) = out.last().map(|tick| tick.0) {
            // Even when time stands still, the outgoing edge already includes the held prints.
            self.since = Some(newest);
            self.edge.clear();
            self.edge
                .extend(out.iter().filter(|tick| tick.0 == newest).copied());
        }
        out
    }
}

/// What one socket cost over a stats window, for its log line.
#[derive(Default)]
struct Stats {
    reads: u32,
    read_us: u64,
    max_read_us: u64,
    frames: u32,
    ticks: u64,
    bytes: u64,
    busy_us: u64,
}

impl Stats {
    /// The log line for a window `elapsed` long, then start the next window.
    fn flush(&mut self, elapsed: Duration) -> String {
        let wall_us = elapsed.as_micros().max(1) as u64;
        let line = format!(
            "[mini-live] stats reads={} read_avg_us={} read_max_us={} frames={} ticks={} bytes={} busy_pct={:.2}",
            self.reads,
            self.read_us / u64::from(self.reads.max(1)),
            self.max_read_us,
            self.frames,
            self.ticks,
            self.bytes,
            self.busy_us as f64 * 100.0 / wall_us as f64,
        );
        *self = Self::default();
        line
    }
}

/// A frame with its type tag in front of the body's own fields.
#[derive(Serialize)]
struct Tagged<'a, T: Serialize> {
    t: &'static str,
    #[serde(flatten)]
    body: &'a T,
}

/// A renewal asked of the host and not yet answered.
struct Renewal {
    answer: Receiver<Result<(Box<dyn LiveFeed>, TelegramReportAccess), MiniAppApiError>>,
    asked: Instant,
}

/// Run one socket from its first message to its close; `watched` is its entry among the sockets
/// still waiting for a first message ([`Sockets::watch`]).
fn session(ctx: &LiveContext, stream: TcpStream, watched: u64) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_read_timeout(Some(HELLO_TIMEOUT));
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let mut ws = WebSocket::from_raw_socket(stream, Role::Server, Some(config));
    let opened = Instant::now();
    let refusal = match admit(ctx, &mut ws, watched) {
        Ok((admitted, feed, mut slot)) => {
            log::info!(
                "[mini-live] open core={} market={} viewer={}",
                admitted.core,
                admitted.market,
                slot.viewer
            );
            match stream_frames(ctx, &mut ws, admitted, feed, &mut slot) {
                Err(refusal) => refusal,
                Ok(never) => match never {},
            }
        }
        Err(refusal) => refusal,
    };
    log::info!(
        "[mini-live] closed reason={} after_s={}",
        refusal.reason,
        opened.elapsed().as_secs()
    );
    if refusal != Refusal::GONE {
        close(&mut ws, CloseCode::from(refusal.code), refusal.reason);
    }
}

/// A socket the host admitted: who, which market, and from where on.
struct Admitted {
    identity: SignedInitData,
    chat_id: i64,
    core: u64,
    market: String,
    since_ms: Option<i64>,
}

/// Read the first message, check its credential, and have the host admit the chart.
///
/// Returns:
///     The admitted socket, its feed and its slot ([`MAX_LIVE_SOCKETS`], a viewer's within
///     [`MAX_VIEWER_SOCKETS`]), claimed only once the host admitted the chart and said whose it
///     is; `Refusal::BUSY` when there is no slot for it.
fn admit(
    ctx: &LiveContext,
    ws: &mut WebSocket<TcpStream>,
    watched: u64,
) -> Result<(Admitted, Box<dyn LiveFeed>, Slot), Refusal> {
    let text = read_hello(ws);
    ctx.sockets.settle(watched);
    let text = text?;
    let hello: Hello = serde_json::from_str(text.as_str()).map_err(|_| Refusal::BAD_HELLO)?;
    if hello.init_data.len() > MAX_HEADER_BYTES
        || !market_ok(&hello.market)
        || hello.since_ms.is_some_and(|since| since < 0)
    {
        return Err(Refusal::BAD_HELLO);
    }
    let (identity, chat_id) = authenticate_init_data(&ctx.token, &ctx.admission, &hello.init_data)
        .map_err(|error| match error {
            crate::telegram::init_data::InitDataError::Unpaired => Refusal::REJECTED,
            _ => Refusal::STALE,
        })?;
    // Held until the slot is claimed (or refused): the wait for the host is what it bounds.
    let _asking = Asking::start(&ctx.sockets).ok_or(Refusal::BUSY)?;
    let (reply, answer) = mpsc::sync_channel(1);
    ctx.events_tx
        .try_send(MiniAppApiRequest::LiveOpen {
            identity: identity.clone(),
            chat_id,
            core: hello.core,
            market: hello.market.clone(),
            reply,
        })
        .map_err(|_| Refusal::BUSY)?;
    let (feed, access) = match answer.recv_timeout(API_REPLY_TIMEOUT) {
        Ok(Ok(admitted)) => admitted,
        Ok(Err(error)) => return Err(Refusal::from_api(error)),
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
            return Err(Refusal::BUSY);
        }
    };
    let slot = Slot::claim(&ctx.sockets, &access).ok_or(Refusal::BUSY)?;
    Ok((
        Admitted {
            identity,
            chat_id,
            core: hello.core,
            market: hello.market,
            since_ms: hello.since_ms,
        },
        feed,
        slot,
    ))
}

/// Read the page's first message, a text frame, within [`HELLO_TIMEOUT`].
fn read_hello(ws: &mut WebSocket<TcpStream>) -> Result<tungstenite::Utf8Bytes, Refusal> {
    let deadline = Instant::now() + HELLO_TIMEOUT;
    loop {
        match ws.read() {
            Ok(Message::Text(text)) => return Ok(text),
            Ok(Message::Ping(_) | Message::Pong(_)) => {
                if Instant::now() >= deadline {
                    return Err(Refusal::BUSY);
                }
            }
            Ok(Message::Close(_)) => return Err(Refusal::GONE),
            // A page that said nothing in time may try again; one that said something else is
            // not this page.
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(Refusal::BUSY);
            }
            Ok(_) => return Err(Refusal::BAD_HELLO),
            Err(_) => return Err(Refusal::GONE),
        }
    }
}

/// Whether a socket's launch is still a credential at `now_unix`, as an HTTP route would judge it
/// on its next request.
///
/// Returns:
///     `Ok` while its `auth_date` is inside the hour and its chat still paired; else the refusal
///     the route would give — [`Refusal::STALE`] for the age, [`Refusal::REJECTED`] for the chat.
fn still_admitted(
    ctx: &LiveContext,
    identity: &SignedInitData,
    now_unix: u64,
) -> Result<(), Refusal> {
    if now_unix > identity.auth_date.saturating_add(INIT_DATA_MAX_AGE_SECS) {
        return Err(Refusal::STALE);
    }
    // A poisoned admission admits nobody, as on the HTTP routes.
    let paired = ctx
        .admission
        .read()
        .is_ok_and(|admission| authorize_paired_identity(identity, &admission.chats).is_ok());
    if paired {
        Ok(())
    } else {
        Err(Refusal::REJECTED)
    }
}

/// Stream an admitted chart until the page leaves, the host refuses it, or the listener stops;
/// each renewal recounts `slot` under the grant it came back with ([`Slot::follow`]).
///
/// Returns:
///     Never `Ok`: why the socket ends — [`Refusal::GONE`] when the page closed it or the
///     connection broke, which needs no close frame from here.
fn stream_frames(
    ctx: &LiveContext,
    ws: &mut WebSocket<TcpStream>,
    admitted: Admitted,
    mut feed: Box<dyn LiveFeed>,
    slot: &mut Slot,
) -> Result<std::convert::Infallible, Refusal> {
    let gone = Refusal::GONE;
    ws.get_ref()
        .set_read_timeout(Some(READ_EVERY))
        .map_err(|_| gone)?;
    let started = Instant::now();
    send(
        ws,
        &json!({"t": "ready", "now_ms": now_ms()}),
        &mut Stats::default(),
    )?;
    let mut cursor = Cursor::new(admitted.since_ms);
    let mut stats = Stats::default();
    let mut book: Option<BookDto> = None;
    let mut state: Option<ChartStateDto> = None;
    let mut renewal: Option<Renewal> = None;
    let (mut last_sent, mut heard) = (started, started);
    let (mut next_read, mut next_book, mut next_renew, mut next_stats) = (
        started,
        started,
        started + RENEW_EVERY,
        started + STATS_EVERY,
    );
    let mut next_ping = started + HEARTBEAT_EVERY;
    let mut stats_from = started;
    loop {
        if ctx.stop.load(Ordering::SeqCst) {
            return Err(Refusal::STOPPED);
        }
        still_admitted(ctx, &admitted.identity, now_unix_secs())?;
        // The read timeout is the loop's pause: a quiet page lets it run to `READ_EVERY`.
        match ws.read() {
            Ok(Message::Close(_)) => {
                let _ = ws.flush();
                return Err(gone);
            }
            Ok(_) => heard = Instant::now(),
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Err(gone),
        }
        let now = Instant::now();
        if now.duration_since(heard) > CLIENT_SILENCE {
            return Err(gone);
        }
        renewal = match renewal.take() {
            Some(pending) => match pending.answer.try_recv() {
                Ok(Ok((fresh, access))) => {
                    slot.follow(&access)?;
                    feed = fresh;
                    None
                }
                Ok(Err(error)) => {
                    let refusal = Refusal::from_api(error);
                    if refusal.ends_renewal() {
                        return Err(refusal);
                    }
                    None
                }
                Err(TryRecvError::Empty) if now.duration_since(pending.asked) < RENEW_DEADLINE => {
                    Some(pending)
                }
                Err(_) => None,
            },
            None if now >= next_renew => {
                next_renew = now + RENEW_EVERY;
                renew(ctx, &admitted)
            }
            None => None,
        };
        if now >= next_read {
            next_read = now + READ_EVERY;
            let with_book = now >= next_book;
            if with_book {
                next_book = now + BOOK_EVERY;
            }
            let since = cursor.since();
            let read_started = Instant::now();
            let frame = catch_unwind(AssertUnwindSafe(|| feed.read(since, with_book)))
                .map_err(|_| Refusal::BUSY)?;
            let read_us = read_started.elapsed().as_micros() as u64;
            stats.reads += 1;
            stats.read_us += read_us;
            stats.max_read_us = stats.max_read_us.max(read_us);
            let mut frame = frame;
            frame.ticks = cursor.take(std::mem::take(&mut frame.ticks), frame.truncated);
            let new_book = with_book && frame.book.is_some() && frame.book != book;
            if new_book {
                book.clone_from(&frame.book);
            } else {
                frame.book = None;
            }
            let new_state = state != Some(frame.state);
            state = Some(frame.state);
            if !frame.ticks.is_empty() || frame.truncated || new_book || new_state {
                stats.ticks += frame.ticks.len() as u64;
                send(
                    ws,
                    &Tagged {
                        t: "ticks",
                        body: &frame,
                    },
                    &mut stats,
                )?;
                last_sent = Instant::now();
            }
            stats.busy_us += read_started.elapsed().as_micros() as u64;
        }
        if now.duration_since(last_sent) >= HEARTBEAT_EVERY {
            send(ws, &json!({"t": "hb", "now_ms": now_ms()}), &mut stats)?;
            last_sent = Instant::now();
        }
        // On its own clock, busy market or not: the pong is the page's only sign of life.
        if now >= next_ping {
            next_ping = now + HEARTBEAT_EVERY;
            ws.send(Message::Ping(Default::default()))
                .map_err(|_| gone)?;
        }
        if now >= next_stats {
            next_stats = now + STATS_EVERY;
            log::info!("{}", stats.flush(now.duration_since(stats_from)));
            stats_from = now;
        }
    }
}

/// Ask the host to admit the chart again, without waiting for its answer.
///
/// Returns:
///     The pending renewal, or `None` when the queue is full — the next turn asks again.
fn renew(ctx: &LiveContext, admitted: &Admitted) -> Option<Renewal> {
    let (reply, answer) = mpsc::sync_channel(1);
    ctx.events_tx
        .try_send(MiniAppApiRequest::LiveOpen {
            identity: admitted.identity.clone(),
            chat_id: admitted.chat_id,
            core: admitted.core,
            market: admitted.market.clone(),
            reply,
        })
        .ok()?;
    Some(Renewal {
        answer,
        asked: Instant::now(),
    })
}

/// Send one JSON text frame and count it.
fn send(
    ws: &mut WebSocket<TcpStream>,
    frame: &impl Serialize,
    stats: &mut Stats,
) -> Result<(), Refusal> {
    let text = serde_json::to_string(frame).map_err(|_| Refusal::BUSY)?;
    stats.frames += 1;
    stats.bytes += text.len() as u64;
    ws.send(Message::text(text)).map_err(|_| Refusal::GONE)
}

/// How long a close waits for the page's own close frame.
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// Close the socket with `code` and `reason`, then read until the page answers the close (at most
/// [`CLOSE_WAIT`]). Dropping a socket with unread input — a pong, the page's next frame — makes
/// the OS reset the connection, and a reset can discard the close frame still on its way: the
/// page would see `1006` and retry where the code told it to stop.
fn close(ws: &mut WebSocket<TcpStream>, code: CloseCode, reason: &'static str) {
    let _ = ws.close(Some(CloseFrame {
        code,
        reason: tungstenite::Utf8Bytes::from_static(reason),
    }));
    let _ = ws.flush();
    let deadline = Instant::now() + CLOSE_WAIT;
    let _ = ws.get_ref().set_read_timeout(Some(CLOSE_WAIT));
    // `read` keeps answering until the handshake completes (`ConnectionClosed`) or fails.
    while Instant::now() < deadline && ws.read().is_ok() {}
}

/// The host's clock, true-UTC milliseconds.
fn now_ms() -> i64 {
    crate::util::now_unix_ms_i64()
}

#[cfg(test)]
mod tests;
