//! One donor: the recorder's own client of one core, in the station's mode (`STATION.md` §3.1).
//!
//! Compact history, no periodic market refresh, no strategies, and no trade subscription except
//! the pairs some trade is being recorded for. moonproto's capture-station recipe (`docs/trades.md`,
//! "Compact Capture Stations") is followed as written: select the pair with the complete set still
//! needed, `request_chart` at once, restart the pair's cursor from the oldest row after `Ready`,
//! drain the ring's new rows by cursor for as long as the pair stays selected, and forget it by
//! selecting the rest — the last one with `unsubscribe_all_trades`, because an empty selection
//! means ALL markets. No archive is asked again while a pair records.
//!
//! # Order books
//!
//! A pair a Mini App chart watches (its lease, `watch_market`) also has its order book subscribed
//! on this client, for as long as the lease runs and no longer ([`Donor::watch_books`]); the chart
//! reads it through [`Donor::book`]. Nothing else subscribes a book here.
//!
//! The terminal's own client of the same core is untouched: the subscription is per client (the
//! core shares only the trades packet), and the archive merges into this client's rings alone.
//!
//! # Is the stream alive
//!
//! A selected pair makes the core send the donor its exchange's whole trade stream, so a trades
//! packet arrives many times a second whatever the pair itself does; each is a
//! `TradesEvent::Applied`. The last one's time bounds every recording's frontier
//! ([`Donor::frontier_ms`]).
//! A reconnect, or a packet after more than [`STALL_MS`] of silence, starts a new stream EPOCH:
//! the rows of the gap are gone, and every recording of the old epoch has to be seeded again.
//!
//! The pulse is the donor's, not the pair's: it proves the stream is alive, not that a given
//! pair's prints can reach this client. Those arrive only through the pair's own ring, and a
//! client with no ring for the market — a core that does not load it (a Compact core outside its
//! whitelists), or a catalog that has not listed it yet — reads nothing whatever the stream does.
//! Such a pair therefore has no frontier at all ([`Donor::frontier_ms`]): filing up to the donor's
//! pulse would claim a silence nothing observed, and catch-up never refills a stretch filed as
//! covered. A ring that turns up later (the catalog listed the market after the recording began)
//! still says nothing about the time before it: the pair stays without a frontier until the ring
//! yields its first print, and everything the recording needed before that print is named lost
//! ([`Drained::late`]) for catch-up to fill, never filed as silence.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use moonproto::state::{
    MarketHistoryEvent, SeqRingCursor, SeqRingReader, TradeHistoryRow, TradesEvent,
};
use moonproto::{Event, LifecycleEvent};

use crate::config::ServerConfig;
use crate::feed::station::StationLink;
use crate::feed::{Side, Tick};
use crate::session::CoreId;

/// How long a new donor may take to finish Init before the recorder gives up on its core.
pub(super) const READY_WAIT: Duration = Duration::from_secs(60);

/// How long an asked archive may stay unanswered. moonproto re-asks every 15 s of silence on its
/// own; past this the recording starts from the live rows alone, and an answer that still comes
/// later seeds it again.
pub(super) const ANSWER_WAIT: Duration = Duration::from_secs(45);

/// A trade stream silent this long has broken rather than paused: a selected pair brings the
/// exchange's whole stream, which is never quiet for this long, and moonproto itself resubscribes
/// after 15 s without a packet.
pub(super) const STALL_MS: i64 = 10_000;

/// Rows copied per bounded drain call.
const DRAIN_BATCH: usize = 4_096;

/// What one archive request came back as.
pub(super) enum Reply {
    /// Merged into this client's ring: restart the pair's cursor from its oldest row.
    Ready(String),
    /// Rejected by the client or the core, with its reason.
    Failed(String, String),
}

/// What one drain read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Drained {
    /// Prints before this stamp could not be read: the ring overwrote them, or (with
    /// [`Self::late`]) the ring did not exist yet. The first row read is at this stamp.
    pub resumed_ms: Option<i64>,
    /// `resumed_ms` marks a ring that turned up after the recording began, not an overwrite.
    pub late: bool,
}

/// One selected pair.
#[derive(Default)]
struct Pair {
    /// When its archive was asked, while the answer is on its way.
    asked: Option<Instant>,
    /// The ring and the cursor into it; taken from the snapshot when the recording (re)starts.
    ring: Option<(SeqRingReader<TradeHistoryRow>, SeqRingCursor)>,
    /// A restart found no ring for the market: until the ring yields a print, the time since is
    /// unobserved and the pair has no frontier.
    missed: bool,
}

impl Pair {
    /// Whether the pair's prints are being observed: a ring exists and has yielded a print since
    /// any time it was missing.
    fn observed(&self) -> bool {
        self.ring.is_some() && !self.missed
    }
}

/// The donor's trade stream as a pulse: its epoch and when it was last seen alive.
///
/// Kept apart from the client so the frontier rule can be exercised without a core.
#[derive(Debug, Default)]
struct Pulse {
    /// When the last trades packet arrived, true-UTC milliseconds; `None` while nothing is
    /// selected or since the stream broke.
    alive_ms: Option<i64>,
    /// [`Self::alive_ms`] of the epoch before the current one.
    previous_alive_ms: Option<i64>,
    epoch: u64,
}

impl Pulse {
    /// Start a new epoch: the rows of the gap are gone.
    fn next_epoch(&mut self) {
        self.previous_alive_ms = self.alive_ms.take();
        self.epoch += 1;
    }

    /// One trades packet at `now_ms`; a packet after [`STALL_MS`] of silence starts an epoch.
    fn beat(&mut self, now_ms: i64) {
        if self.alive_ms.is_some_and(|at| now_ms - at > STALL_MS) {
            self.next_epoch();
        }
        self.alive_ms = Some(now_ms);
    }

    /// When the stream of `epoch` was last seen alive: the current one's last packet, or the
    /// previous one's, for filing what it brought before it broke.
    fn alive_ms(&self, epoch: u64) -> Option<i64> {
        if epoch == self.epoch {
            self.alive_ms
        } else if epoch.saturating_add(1) == self.epoch {
            self.previous_alive_ms
        } else {
            None
        }
    }

    /// How far a recording of `epoch` may be filed: the stream's pulse, but only for a pair
    /// whose prints can reach this client through a ring — see the module header.
    fn frontier_ms(&self, epoch: u64, has_ring: bool) -> Option<i64> {
        if has_ring { self.alive_ms(epoch) } else { None }
    }
}

pub(super) struct Donor {
    pub core: CoreId,
    /// The exchange key (`"{code}:{dex:08x}"`) of the core when it was connected: its pairs are
    /// keyed under it.
    pub exchange: String,
    client: StationLink,
    connected_at: Instant,
    ready_at: Option<Instant>,
    /// The selection the core was last sent.
    pairs: BTreeMap<String, Pair>,
    pulse: Pulse,
    /// When the donor last had a pair selected, for dropping one nobody needs any more.
    pub last_used: Instant,
    /// The core reported a market change (MoonBot 7.73 N11). MoonProto dropped this client's pair
    /// selection with it while `pairs` still lists them, and a quote switch keeps the exchange
    /// key, so only dropping the donor stops it from recording nothing under that key.
    market_changed: bool,
    events: Vec<Event>,
    lifecycle: Vec<LifecycleEvent>,
    rows: Vec<TradeHistoryRow>,
    /// Order books subscribed for watched pairs, with the revision a read last saw and when.
    books: BTreeMap<String, BookSeen>,
}

/// The last revision of one subscribed book a read saw, and the time it first saw it.
#[derive(Default)]
struct BookSeen {
    revision: Option<u64>,
    at_ms: i64,
}

impl Donor {
    /// Connect a client of `server` in the station's mode. Returns at once; [`Self::pump`]
    /// notices when Init finished.
    pub(super) fn connect(
        server: &ServerConfig,
        resolved: Option<crate::feed::CoreEndpoint>,
        exchange: String,
        now: Instant,
    ) -> anyhow::Result<Self> {
        let client = StationLink::connect(server, resolved)?;
        Ok(Self {
            core: server.id,
            exchange,
            client,
            connected_at: now,
            ready_at: None,
            pairs: BTreeMap::new(),
            pulse: Pulse::default(),
            last_used: now,
            market_changed: false,
            events: Vec::new(),
            lifecycle: Vec::new(),
            rows: Vec::new(),
            books: BTreeMap::new(),
        })
    }

    /// Whether Init finished — selections and requests are sent only then.
    pub(super) fn is_ready(&self) -> bool {
        self.ready_at.is_some()
    }

    /// How long Init took, once it did.
    pub(super) fn init_took(&self) -> Option<Duration> {
        self.ready_at.map(|at| at.duration_since(self.connected_at))
    }

    /// The core switched its market under this client; see the field.
    pub(super) fn market_changed(&self) -> bool {
        self.market_changed
    }

    /// Init has not finished within [`READY_WAIT`].
    pub(super) fn stalled(&self, now: Instant) -> bool {
        self.ready_at.is_none() && now.duration_since(self.connected_at) > READY_WAIT
    }

    /// Archives asked and not answered.
    pub(super) fn in_flight(&self) -> usize {
        self.pairs.values().filter(|p| p.asked.is_some()).count()
    }

    /// Pairs selected.
    pub(super) fn selected(&self) -> usize {
        self.pairs.len()
    }

    /// The current stream epoch — see the module header.
    pub(super) fn epoch(&self) -> u64 {
        self.pulse.epoch
    }

    /// How far a recording of `market` in `epoch` may be filed: the stream's last pulse of that
    /// epoch, or `None` while the pair has no ring to read its prints from — see the module
    /// header for why the pulse alone is not enough.
    pub(super) fn frontier_ms(&self, market: &str, epoch: u64) -> Option<i64> {
        let observed = self.pairs.get(market).is_some_and(Pair::observed);
        self.pulse.frontier_ms(epoch, observed)
    }

    /// Drain everything the client queued — most of it (orders, balances, logs the core sends
    /// every client) is dropped here — note the stream's pulse, and collect the archive answers
    /// into `replies`.
    pub(super) fn pump(&mut self, now: Instant, now_ms: i64, replies: &mut Vec<Reply>) {
        let mut lifecycle = std::mem::take(&mut self.lifecycle);
        lifecycle.clear();
        self.client.drain_lifecycle_events_into(&mut lifecycle);
        for event in &lifecycle {
            match event {
                LifecycleEvent::Ready if self.ready_at.is_none() => self.ready_at = Some(now),
                // A reconnect: whatever the stream sent while the link was down is gone.
                LifecycleEvent::Connected { fresh: false } => self.pulse.next_epoch(),
                LifecycleEvent::MarketChanged { .. } => self.market_changed = true,
                _ => {}
            }
        }
        self.lifecycle = lifecycle;
        let mut events = std::mem::take(&mut self.events);
        events.clear();
        self.client.drain_events_into(&mut events);
        for event in events.drain(..) {
            match event {
                Event::MarketHistory(MarketHistoryEvent::Ready { ticket, .. }) => {
                    if let Some(pair) = self.pairs.get_mut(ticket.market.as_str()) {
                        pair.asked = None;
                        replies.push(Reply::Ready(ticket.market.clone()));
                    }
                }
                Event::MarketHistory(MarketHistoryEvent::Failed { ticket, error }) => {
                    if let Some(pair) = self.pairs.get_mut(ticket.market.as_str()) {
                        pair.asked = None;
                        replies.push(Reply::Failed(ticket.market.clone(), error.to_string()));
                    }
                }
                // Packets still in flight after the last pair was let go are not a pulse.
                Event::Trade(TradesEvent::Applied { .. }) if !self.pairs.is_empty() => {
                    self.pulse.beat(now_ms);
                }
                _ => {}
            }
        }
        self.events = events;
    }

    /// Send the complete set of pairs still needed, when it changed. A pair left out is
    /// forgotten with its ring; a pair added starts with an empty one.
    pub(super) fn select(
        &mut self,
        markets: &BTreeSet<String>,
        now: Instant,
    ) -> Result<(), String> {
        if self.pairs.keys().eq(markets.iter()) {
            return Ok(());
        }
        self.client
            .select_pairs(markets.iter().map(String::as_str))?;
        self.pairs.retain(|market, _| markets.contains(market));
        for market in markets {
            self.pairs.entry(market.clone()).or_default();
        }
        if markets.is_empty() {
            // The stream stops because it was let go, not because it broke.
            self.pulse.alive_ms = None;
        } else {
            self.last_used = now;
        }
        Ok(())
    }

    /// Keep exactly `markets`' order books subscribed: subscribe the new ones, let go of the rest.
    ///
    /// A subscription that failed is not recorded, so the next call tries it again; one whose
    /// release failed is dropped from the set all the same — the lease is over, and the client is
    /// let go with the donor when it idles.
    ///
    /// Returns:
    ///     The first error met, after every market was tried.
    pub(super) fn watch_books(&mut self, markets: &BTreeSet<String>) -> Result<(), String> {
        let mut first_error = None;
        let gone: Vec<String> = self
            .books
            .keys()
            .filter(|market| !markets.contains(*market))
            .cloned()
            .collect();
        for market in gone {
            self.books.remove(&market);
            if let Err(e) = self.client.unsubscribe_orderbook(&market) {
                first_error.get_or_insert(e);
            }
        }
        for market in markets {
            if self.books.contains_key(market) {
                continue;
            }
            match self.client.subscribe_orderbook(market) {
                Ok(()) => {
                    self.books.insert(market.clone(), BookSeen::default());
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// The order book of a watched `market` and when this donor first saw its current revision,
    /// or `None` for a market whose book is not subscribed or has not arrived yet.
    pub(super) fn book(
        &mut self,
        market: &str,
        now_ms: i64,
    ) -> Option<(crate::feed::OrderBook, i64)> {
        let seen = self.books.get_mut(market)?;
        let (book, revision) = self.client.order_book(market)?;
        if seen.revision != Some(revision) {
            seen.revision = Some(revision);
            seen.at_ms = now_ms;
        }
        Some((book, seen.at_ms))
    }

    /// Request the archive of a selected `market`.
    pub(super) fn ask(&mut self, market: &str, now: Instant) -> Result<(), String> {
        let Some(pair) = self.pairs.get_mut(market) else {
            return Err("not selected".to_string());
        };
        self.client.request_chart(market)?;
        pair.asked = Some(now);
        self.last_used = now;
        Ok(())
    }

    /// Pairs whose archive was asked longer than [`ANSWER_WAIT`] ago; each is reported once.
    pub(super) fn expired(&mut self, now: Instant) -> Vec<String> {
        let mut out = Vec::new();
        for (market, pair) in &mut self.pairs {
            if pair
                .asked
                .is_some_and(|at| now.duration_since(at) > ANSWER_WAIT)
            {
                pair.asked = None;
                out.push(market.clone());
            }
        }
        out
    }

    /// Point the pair's cursor at the oldest row its ring holds — after the archive merged, or
    /// when the recording starts without one.
    pub(super) fn restart(&mut self, market: &str) {
        let ring = self.client.trades_ring(market).map(|reader| {
            let cursor = reader.cursor_from_oldest();
            (reader, cursor)
        });
        if let Some(pair) = self.pairs.get_mut(market) {
            pair.missed |= ring.is_none();
            pair.ring = ring;
        }
    }

    /// Append every row of `market`'s ring past its cursor to `out`, converted exactly as the
    /// terminal's own ring copy converts it (`market::source::replay`), so the two can be compared
    /// print for print. A pair whose ring was not found yet looks for it again, from its oldest
    /// row.
    pub(super) fn drain(&mut self, market: &str, out: &mut Vec<Tick>) -> Drained {
        let found = self.pairs.get(market).is_some_and(|p| p.ring.is_some());
        if !found {
            self.restart(market);
        }
        let Some(Pair { ring, missed, .. }) = self.pairs.get_mut(market) else {
            return Drained::default();
        };
        let Some((reader, cursor)) = ring.as_mut() else {
            return Drained::default();
        };
        let mut drained = Drained::default();
        loop {
            let meta = reader.drain_new_bounded(cursor, DRAIN_BATCH, &mut self.rows);
            // Taken from the raw row: a first row the filter below drops still marks where the
            // read resumed.
            if (meta.clipped || *missed) && drained.resumed_ms.is_none() {
                drained.resumed_ms = self.rows.first().map(|row| row.unix_millis());
                // A ring that turned up late is observed from its first print on.
                if *missed && drained.resumed_ms.is_some() {
                    *missed = false;
                    drained.late = true;
                }
            }
            for row in &self.rows {
                let tick = Tick {
                    time_ms: row.unix_millis() as f64,
                    price: row.price,
                    qty: row.quantity(),
                    side: if row.is_buy() { Side::Buy } else { Side::Sell },
                };
                if tick.time_ms.is_finite() && tick.price.is_finite() && tick.price > 0.0 {
                    out.push(tick);
                }
            }
            if meta.caught_up || meta.copied == 0 {
                return drained;
            }
        }
    }
}

#[cfg(test)]
mod tests;
