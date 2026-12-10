//! The host side of the chart's live push channel (`moon_core::telegram::web::live`): admitting a
//! chart to it and the feed its socket thread reads.
//!
//! Admission is the poll's own (`charts::authorize`: the chat's grant and a visible core) and, like
//! every poll, renews the chart's hold on the market (`TgHost::watch_chart_market`); the socket
//! asks again every few seconds, so the hold lasts exactly as long as the socket. The feed reads
//! only the prints after the socket's cursor and the book — never the order lines, deals or the
//! session's figure, which stay on the poll.

use std::sync::mpsc::SyncSender;

use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::market::MarketDataSource;
use moon_core::telegram::web::dto::LiveFrameDto;
use moon_core::telegram::web::{LiveFeed, MiniAppApiError};

use super::charts::{
    CHART_WATCH, authorize, chart_book, live_state, read_market_with_watch, wire_ticks,
};
use crate::TgHost;

/// How long a feed whose market the in-memory ring does not hold waits before asking the tape
/// recorder again. A recorder read is a round trip to its thread and an SQL read of the trade
/// cache (a station right after a restart, before its donor's ring has the pair); the poll asks
/// it about once a second, and so does this.
const RECORDER_EVERY_MS: i64 = 1000;

/// Admit `chat`'s chart of `core`'s `market` to the live channel and hand over its feed.
///
/// Args:
///     chat: Paired chat that opened (or keeps) the socket.
///     core: Core whose venue the market is read from.
///     market: Market key, already bounded by the listener.
///     reply: The socket thread's one-shot answer.
///
/// Replies:
///     The feed with the grant it was admitted under — the listener holds a viewer's socket to
///     the viewers' share of its slots, so one always stays free for the owner — or the refusal
///     `charts::authorize` gives the poll: `Rejected` without a grant, `NotFound` for a core the
///     chat does not see.
pub(super) fn mini_live_open(
    host: &mut dyn TgHost,
    chat: i64,
    core: u64,
    market: String,
    reply: SyncSender<Result<(Box<dyn LiveFeed>, TelegramReportAccess), MiniAppApiError>>,
) {
    let access = match authorize(host, chat, core) {
        Ok(access) => access,
        Err(error) => {
            let _ = reply.try_send(Err(error));
            return;
        }
    };
    host.watch_chart_market(core, &market, CHART_WATCH);
    let feed = LiveTape::new(host.session().market_source(), core, market);
    let _ = reply.try_send(Ok((Box::new(feed), access)));
}

/// One market's prints and book, read on the socket's own thread.
pub(super) struct LiveTape {
    source: MarketDataSource,
    core: u64,
    market: String,
    /// Before this host millisecond the recorder is not asked again ([`RECORDER_EVERY_MS`]).
    recorder_after: i64,
    /// The newest print seen, carried through a paced read so the tape's state stays right.
    last_tick_ms: Option<i64>,
}

impl LiveTape {
    /// A feed for `core`'s `market` from the host's market source.
    pub(super) fn new(source: MarketDataSource, core: u64, market: String) -> Self {
        Self {
            source,
            core,
            market,
            recorder_after: i64::MIN,
            last_tick_ms: None,
        }
    }
}

impl LiveFeed for LiveTape {
    /// Read the prints from `since_ms` on — the poll's own source order: the core's ring, else the
    /// tape recorder, paced — and the book when asked.
    ///
    /// The recorder's lease is not renewed here: the socket's admission renews it every few
    /// seconds, and a read ten times a second must not post to the recorder each time.
    fn read(&mut self, since_ms: Option<i64>, book: bool) -> LiveFrameDto {
        let now = moon_core::util::now_unix_ms_i64();
        let mut frame = LiveFrameDto {
            now_ms: now,
            ..LiveFrameDto::default()
        };
        if now >= self.recorder_after {
            let (data, used) = read_market_with_watch(
                &self.source,
                self.core,
                &self.market,
                since_ms,
                now,
                |_, _, _| {},
            );
            if used != "ring" {
                self.recorder_after = now.saturating_add(RECORDER_EVERY_MS);
            }
            if let Some(data) = data {
                self.last_tick_ms = data.last_tick_ms;
                frame.truncated = data.truncated;
                frame.ticks = wire_ticks(data.ticks);
            }
        }
        frame.last_tick_ms = self.last_tick_ms;
        frame.state = live_state(now, frame.last_tick_ms);
        if book {
            frame.book = chart_book(&self.source, self.core, &self.market);
        }
        frame
    }
}
