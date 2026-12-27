//! Frozen replay reads from matching cores, without advancing any live chart cursor.

use super::{CoreReplayTicks, MarketDataSource, ReplayAddress};
use crate::feed::{Side, Tick};
use crate::market::trade_replay::ReplayWindow;
use crate::session::CoreId;

/// Bound the requested interval copy; unrelated retained history must not reject a donor.
const MAX_CORE_ROWS: usize = 250_000;

/// A bounded live delta with freshness independent of whether the delta contains a print.
#[derive(Debug)]
pub struct LiveTicks {
    pub ticks: Vec<Tick>,
    pub truncated: bool,
    pub last_tick_ms: Option<i64>,
}

/// The mark-price points and liquidations a core's client retains for one market in a window.
///
/// Each is `None` where no client serving the market holds a ring for it, or the ring holds
/// nothing in the window: a spot market has no mark, and a venue that reports no liquidations has
/// none to show.
#[derive(Debug, Default)]
pub struct LiveMarks {
    /// `(UTC ms, mark price)`, oldest first.
    pub marks: Option<Vec<(i64, f32)>>,
    /// Liquidation prints, oldest first: `side` is the liquidation ORDER's side.
    pub liquidations: Option<Vec<Tick>>,
}

impl MarketDataSource {
    /// Resolve a recorder key only when the exact core's feed-accepted connection, native
    /// catalog and venue agree with the recorder address.
    pub fn recorded_market_exchange(&self, core: CoreId, market: &str) -> Option<String> {
        let address = self.replay_address(core).ok()?;
        let client = self.core_client(core)?;
        let origin = self.core_automation_origin(core)?;
        let snapshot = client.snapshot_versioned()?;
        let catalog = snapshot.markets();
        (catalog.indexes_synchronized()
            && catalog.get(market).is_some()
            && serves_exchange(&snapshot, &address.exchange_key)
            && origin.matches(&client, &snapshot)
            && origin.current(&client))
        .then_some(address.exchange_key)
    }

    /// Copy at most `max` newest prints inside inclusive UTC bounds without moving a chart
    /// cursor. Empty deltas retain the source's latest timestamp; only an unavailable market
    /// or connection returns `None`. Keep the copy bounded with periodic newest-print selection
    /// under the ring view, then sort after releasing it. Overflow sets `truncated`.
    pub fn live_core_ticks(
        &self,
        core: CoreId,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        max: usize,
    ) -> Option<LiveTicks> {
        let address = self.replay_address(core).ok()?;
        let last_tick_ms = self.latest_trade_ms(core, market);
        let (donors, archive, _) = self.venue_donors(&address);
        let mut best: Option<LiveTicks> = None;
        for (provider, slot) in donors {
            let Some((client, epoch)) = slot.get_with_epoch() else {
                continue;
            };
            let Some(snapshot) = client.snapshot_versioned() else {
                continue;
            };
            if !serves_exchange(&snapshot, &address.exchange_key) {
                continue;
            }
            let Some(readers) = snapshot.market_history_readers(market) else {
                continue;
            };
            let Some(reader) = readers.futures_trades.or(readers.spot_trades) else {
                continue;
            };
            archive.request(provider, market, &client, epoch);
            // Retained append order can contain late resends, so an old timestamp cannot end
            // the scan. Bound the copied subset under the view; sort after releasing it.
            let capture = reader.with_last(reader.capacity(), |view| {
                let mut capture = LiveCapture::new(from_ms, to_ms, max);
                view.for_each(|row| {
                    capture.push(Tick {
                        time_ms: row.unix_millis() as f64,
                        price: row.price,
                        qty: row.quantity(),
                        side: if row.is_buy() { Side::Buy } else { Side::Sell },
                    });
                });
                capture
            });
            let candidate = capture.finish(last_tick_ms);
            let end = |run: &LiveTicks| run.ticks.last().map(|tick| tick.time_ms as i64);
            if best.as_ref().is_none_or(|old| end(&candidate) > end(old)) {
                best = Some(candidate);
            }
        }
        best
    }

    /// Copy the mark-price points and the liquidation prints the clients of `core`'s venue retain
    /// for `market` inside inclusive UTC bounds, without moving any chart cursor and without
    /// asking anything new of a core: only what the market's subscription already brings.
    ///
    /// The marks are thinned evenly to at most `max` (the window keeps its shape and its newest
    /// point); the liquidations keep their newest `max`.
    pub fn live_marks(
        &self,
        core: CoreId,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        max: usize,
    ) -> LiveMarks {
        let mut out = LiveMarks::default();
        let Ok(address) = self.replay_address(core) else {
            return out;
        };
        let (donors, _, _) = self.venue_donors(&address);
        for (_provider, slot) in donors {
            if out.marks.is_some() && out.liquidations.is_some() {
                break;
            }
            let Some((client, _epoch)) = slot.get_with_epoch() else {
                continue;
            };
            let Some(snapshot) = client.snapshot_versioned() else {
                continue;
            };
            if !serves_exchange(&snapshot, &address.exchange_key) {
                continue;
            }
            let Some(readers) = snapshot.market_history_readers(market) else {
                continue;
            };
            if let Some(reader) = readers.mark_prices.as_ref().filter(|_| out.marks.is_none()) {
                let mut rows = Vec::new();
                reader.copy_time_range_ms(from_ms, to_ms, reader.capacity(), &mut rows);
                let points: Vec<(i64, f32)> = rows
                    .iter()
                    .map(|row| (row.unix_millis(), row.price()))
                    .filter(|(_, price)| price.is_finite() && *price > 0.0)
                    .collect();
                out.marks = (!points.is_empty()).then(|| thin_evenly(points, max));
            }
            if let Some(reader) = readers
                .liquidations
                .as_ref()
                .filter(|_| out.liquidations.is_none())
            {
                let mut rows = Vec::new();
                reader.copy_time_range_ms(from_ms, to_ms, reader.capacity(), &mut rows);
                let mut prints: Vec<Tick> = rows
                    .iter()
                    .map(|row| Tick {
                        time_ms: row.unix_millis() as f64,
                        price: row.price,
                        qty: row.quantity(),
                        side: if row.is_buy() { Side::Buy } else { Side::Sell },
                    })
                    .filter(|tick| tick.price.is_finite() && tick.price > 0.0)
                    .collect();
                prints.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
                if prints.len() > max {
                    prints.drain(..prints.len() - max);
                }
                out.liquidations = (!prints.is_empty()).then_some(prints);
            }
        }
        out
    }

    /// Request archives through the shared gate and copy the best currently retained trade span.
    ///
    /// Called only on the replay worker. Identity includes the platform and DEX discriminator,
    /// so a spot core never donates to a futures replay of the same name; within one donor the
    /// ring is whichever the client filled. Missing or late archives fall through immediately
    /// to REST, whose candle stage gives the archive time to arrive.
    pub(crate) fn replay_core_ticks(
        &self,
        address: &ReplayAddress,
        market: &str,
        window: ReplayWindow,
    ) -> (Option<CoreReplayTicks>, bool) {
        let read = self.core_ticks(address, market, window, CoreSpanRule::BracketPosition, None);
        (read.best, read.all_settled)
    }

    /// Copy whatever a matching core's ring holds inside `[from_ms, to_ms]` — the capture a
    /// trade's close files while the ring still holds it.
    ///
    /// Unlike [`Self::replay_core_ticks`], the ring need not bracket anything: it is contiguous,
    /// so the stretch it holds inside the span is exhaustive whatever its edges, and the copy is
    /// clipped to that stretch. A ring lagging behind the span's end covers up to its own last
    /// print; the rest is another pass's or the venue's.
    ///
    /// Args:
    ///     address: The core's exchange addressing.
    ///     market: Exchange-native market name.
    ///     from_ms: Left edge, inclusive.
    ///     to_ms: Right edge, inclusive.
    ///     archive_deadline: Wait for each donor's first archive answer before copying, until this
    ///         moment — for the tape stage, whose copy is final; it passes ONE deadline for every
    ///         span of a focus ([`super::ARCHIVE_WAIT`] from its start). `None` copies at once:
    ///         the close-time capture, whose window is the live tail.
    pub(crate) fn capture_core_span(
        &self,
        address: &ReplayAddress,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        archive_deadline: Option<std::time::Instant>,
    ) -> Option<CoreReplayTicks> {
        self.capture_core_span_answer(address, market, from_ms, to_ms, archive_deadline)
            .0
    }

    /// Return retained tape and whether an answered, non-overflowing donor missed the window.
    pub(crate) fn capture_core_span_answer(
        &self,
        address: &ReplayAddress,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        archive_deadline: Option<std::time::Instant>,
    ) -> (Option<CoreReplayTicks>, bool) {
        let window = ReplayWindow {
            from_ms,
            to_ms,
            open_ms: from_ms,
            close_ms: to_ms,
            margin_ms: 0,
            long_position_ms: crate::market::trade_replay::long_position_ms(),
            over_budget: false,
        };
        let read = self.core_ticks(
            address,
            market,
            window,
            CoreSpanRule::Overlap,
            archive_deadline,
        );
        (read.best, read.answered_miss)
    }

    /// Ask every matching core for `market`'s chart archive and wait, up to
    /// [`super::ARCHIVE_WAIT`] in all, for the first answer — without copying anything.
    ///
    /// For a caller that files the ring through the close-time capture afterwards
    /// (`trade_replay::worker::capture`): the capture runs on the worker's coordinator, which
    /// answers the tuner's held-data queries and may not block, so the wait happens here, on the
    /// caller's thread, and the capture then copies a ring that already holds the archive. Once
    /// per market and client the wait is real; later calls return at once.
    pub(crate) fn await_core_archive(&self, address: &ReplayAddress, market: &str) {
        let deadline = std::time::Instant::now() + super::ARCHIVE_WAIT;
        let (donors, archive, _) = self.venue_donors(address);
        // The first core that answers is enough: its ring is the one the capture copies, and
        // every further ask is another multi-megabyte archive for the same prints.
        for (provider, slot) in donors {
            let Some((client, epoch)) = slot.get_with_epoch() else {
                continue;
            };
            let Some(snapshot) = client.snapshot_versioned() else {
                continue;
            };
            if !serves_exchange(&snapshot, &address.exchange_key)
                || snapshot.market_history_readers(market).is_none()
            {
                continue;
            }
            let waited =
                archive.request_and_wait(provider, market, &client, epoch, deadline, || {
                    slot.get_with_epoch().map(|(_, e)| e) == Some(epoch)
                });
            super::market_diag(format!(
                "autoload archive wait {market} provider={provider}: {waited:?}"
            ));
            if waited == super::archive::ArchiveWait::Answered
                || std::time::Instant::now() >= deadline
            {
                return;
            }
        }
    }

    /// Every known core on the exchange, including slots still waiting for a client.
    fn venue_donors(
        &self,
        address: &ReplayAddress,
    ) -> (
        Vec<(CoreId, crate::feed::SharedMoonClient)>,
        std::sync::Arc<super::archive::ArchiveGate>,
        usize,
    ) {
        let inner = self.inner.read().expect("market source poisoned");
        let mut total = 0;
        let donors = inner
            .core_venue
            .iter()
            .filter_map(|(id, venue)| {
                let exchange = venue.id;
                if format!("{}:{:08x}", exchange.code, exchange.dex) != address.exchange_key {
                    return None;
                }
                total += 1;
                inner.clients.get(id).map(|slot| (*id, slot.clone()))
            })
            .collect();
        (donors, inner.archive.clone(), total)
    }

    /// Copy the best donor span and separately retain clean, answered window misses.
    fn core_ticks(
        &self,
        address: &ReplayAddress,
        market: &str,
        window: ReplayWindow,
        rule: CoreSpanRule,
        // One deadline for every donor, and the caller's for every span: a venue with a dozen
        // cores, or a long position's two ends, must not wait a dozen times.
        deadline: Option<std::time::Instant>,
    ) -> DonorRead {
        let (donors, archive, total) = self.venue_donors(address);
        let mut settled = 0;
        let mut best: Option<CoreReplayTicks> = None;
        let mut answered_miss = false;
        for (provider, slot) in donors {
            let Some((client, epoch)) = slot.get_with_epoch() else {
                continue;
            };
            let Some(snapshot) = client.snapshot_versioned() else {
                continue;
            };
            // A queued job can outlive a provider election or slot replacement. Recheck the
            // actual client's identity before accepting its catalog or issuing an archive ask.
            if !serves_exchange(&snapshot, &address.exchange_key) {
                continue;
            }
            let Some(mut readers) = snapshot.market_history_readers(market) else {
                continue;
            };
            let mut archive_answered = false;
            match deadline {
                Some(deadline) => {
                    let started = std::time::Instant::now();
                    let waited = archive.request_and_wait(
                        provider,
                        market,
                        &client,
                        epoch,
                        deadline,
                        || slot.get_with_epoch().map(|(_, e)| e) == Some(epoch),
                    );
                    let elapsed = started.elapsed();
                    archive_answered = waited == super::archive::ArchiveWait::Answered;
                    // Only a wait that actually blocked is worth a line; an earlier answer returns
                    // in microseconds on every later row of the market.
                    if elapsed >= std::time::Duration::from_millis(1) {
                        super::market_diag(format!(
                            "tape archive wait {market} provider={provider}: {waited:?} after {} ms",
                            elapsed.as_millis()
                        ));
                    }
                    // The readers were taken before the answer; take them again, from whatever
                    // client the slot holds NOW, so the copy reads the rings the merge produced —
                    // or, after a reconnect mid-wait, the live client's rather than the dead one's.
                    match slot
                        .get_with_epoch()
                        .and_then(|(client, fresh_epoch)| {
                            archive_answered &= fresh_epoch == epoch;
                            client.snapshot_versioned()
                        })
                        .and_then(|snapshot| snapshot.market_history_readers(market))
                    {
                        Some(fresh) => readers = fresh,
                        None => continue,
                    }
                }
                None => archive.request(provider, market, &client, epoch),
            }
            // Whichever ring this client filled, as every other reader of the rings takes it
            // (`history.rs`, `read.rs`, `volume.rs`): the donor is ONE client of ONE venue, so
            // it holds this market's prints under one kind only, and picking strictly by the
            // venue's kind left every Hyperliquid spot market — filed by moonproto under
            // `futures_trades` — with no donor at all, in the replay and in the close-time
            // capture alike.
            let Some(reader) = readers.futures_trades.or(readers.spot_trades) else {
                continue;
            };
            let archive_settled = rule == CoreSpanRule::BracketPosition
                && archive.replay_settled(provider, market, epoch);
            // Inspect bounds across the retained ring, but copy only the narrow tick window.
            // Total ring length does not spend the replay's copy budget.
            let captured = reader.with_last(reader.capacity(), |view| {
                let mut capture = ReplayCapture::new(window, MAX_CORE_ROWS, rule);
                view.for_each(|row| {
                    capture.push(Tick {
                        time_ms: row.unix_millis() as f64,
                        price: row.price,
                        qty: row.quantity(),
                        side: if row.is_buy() { Side::Buy } else { Side::Sell },
                    })
                });
                if archive_settled && capture.last >= window.close_ms {
                    settled += 1;
                }
                let (ticks, missed) = capture.finish_answer(archive_answered);
                answered_miss |= missed;
                ticks
            });
            let Some(mut candidate) = captured else {
                continue;
            };
            candidate.archive_answered = archive_answered;
            let covered = candidate.covered;
            if best
                .as_ref()
                .is_some_and(|old| old.covered.1 - old.covered.0 >= covered.1 - covered.0)
            {
                continue;
            }
            best = Some(candidate);
            if covered == (window.from_ms, window.to_ms) {
                break;
            }
        }
        DonorRead {
            best,
            answered_miss,
            all_settled: total > 0 && settled == total,
        }
    }
}

/// Keep the newest bounded subset even when resends arrive out of timestamp order.
struct LiveCapture {
    from_ms: i64,
    to_ms: i64,
    max: usize,
    ticks: Vec<Tick>,
    truncated: bool,
}

impl LiveCapture {
    /// Bound the final payload by the core copy ceiling as well as the consumer's budget.
    fn new(from_ms: i64, to_ms: i64, max: usize) -> Self {
        Self {
            from_ms,
            to_ms,
            max: max.min(MAX_CORE_ROWS),
            ticks: Vec::new(),
            truncated: false,
        }
    }

    /// Periodically keep only the newest prints so the locked copy stays bounded.
    fn push(&mut self, tick: Tick) {
        if !tick.time_ms.is_finite()
            || !tick.price.is_finite()
            || tick.price <= 0.0
            || !(self.from_ms..=self.to_ms).contains(&(tick.time_ms as i64))
        {
            return;
        }
        self.ticks.push(tick);
        if self.ticks.len() > self.max.saturating_mul(2) {
            let max = self.max;
            self.ticks
                .select_nth_unstable_by(max, |a, b| b.time_ms.total_cmp(&a.time_ms));
            self.ticks.truncate(max);
            self.truncated = true;
        }
    }

    /// Sort the retained delta and carry freshness from `latest_trade_ms`, including on empty.
    fn finish(mut self, last_tick_ms: Option<i64>) -> LiveTicks {
        self.ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        let truncated = self.truncated || self.ticks.len() > self.max;
        self.ticks
            .drain(..self.ticks.len().saturating_sub(self.max));
        LiveTicks {
            ticks: self.ticks,
            truncated,
            last_tick_ms,
        }
    }
}

/// Whether the client behind `snapshot` is connected to the exchange `exchange_key` names —
/// `"{code}:{dex:08x}"`, the replay address's key.
fn serves_exchange(snapshot: &moonproto::MoonClientSnapshot, exchange_key: &str) -> bool {
    let info = snapshot.server_info();
    let Some(code) = info.exchange_code else {
        return false;
    };
    let exchange = crate::feed::ExchangeId::with_dex(
        code.stable_id(),
        info.dex_name.as_deref().unwrap_or_default(),
    );
    format!("{}:{:08x}", exchange.code, exchange.dex) == exchange_key
}

/// A clean miss by one capture donor does not settle a chart waiting on all donors.
struct DonorRead {
    best: Option<CoreReplayTicks>,
    answered_miss: bool,
    all_settled: bool,
}

/// What a ring must hold before its copy of a window counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreSpanRule {
    /// The whole position, `open_ms..close_ms`: the rule for REPLACING a venue tick stage,
    /// where a ring holding half the trade must not win over a route that holds it all.
    BracketPosition,
    /// Any overlap with `from_ms..to_ms`: the rule for a CAPTURE, which keeps whatever the ring
    /// holds and leaves the rest to a later pass.
    Overlap,
}

/// Collect one requested range while retaining the ring's bounds from the same locked read.
struct ReplayCapture {
    window: ReplayWindow,
    budget: usize,
    rule: CoreSpanRule,
    first: i64,
    last: i64,
    ticks: Vec<Tick>,
    overflow: bool,
}

impl ReplayCapture {
    /// Start with no observed coverage; rows outside the range contribute bounds, not allocations.
    fn new(window: ReplayWindow, budget: usize, rule: CoreSpanRule) -> Self {
        Self {
            window,
            budget,
            rule,
            first: i64::MAX,
            last: i64::MIN,
            ticks: Vec::new(),
            overflow: false,
        }
    }

    /// Count only requested points against the copy budget, including out-of-order resend rows.
    fn push(&mut self, tick: Tick) {
        if !tick.time_ms.is_finite() || !tick.price.is_finite() || tick.price <= 0.0 {
            return;
        }
        let stamp = tick.time_ms as i64;
        self.first = self.first.min(stamp);
        self.last = self.last.max(stamp);
        if stamp < self.window.from_ms || stamp > self.window.to_ms {
            return;
        }
        if self.ticks.len() == self.budget {
            self.overflow = true;
        } else {
            self.ticks.push(tick);
        }
    }

    /// Preserve answered misses separately from overflow and unanswered archive reads.
    fn finish_answer(self, archive_answered: bool) -> (Option<CoreReplayTicks>, bool) {
        let clean = archive_answered && !self.overflow;
        let ticks = self.finish(archive_answered);
        let missed = clean && ticks.is_none();
        (ticks, missed)
    }

    /// Freeze retained coverage, accepting quiet captures only after an answered archive.
    fn finish(mut self, archive_answered: bool) -> Option<CoreReplayTicks> {
        let quiet_capture = matches!(self.rule, CoreSpanRule::Overlap)
            && archive_answered
            && self.first <= self.window.from_ms
            && self.last >= self.window.to_ms;
        if self.overflow || (self.ticks.is_empty() && !quiet_capture) {
            return None;
        }
        let covered = match self.rule {
            CoreSpanRule::BracketPosition => usable_span(self.first, self.last, self.window),
            CoreSpanRule::Overlap => overlap_span(self.first, self.last, self.window),
        };
        let Some(covered) = covered else {
            // The one fact a refused capture needs on record: where the ring's bounds sat
            // against the ask, or "the ring holds this market but nothing near the trade"
            // cannot be told apart from "the ring's stamps are on another clock".
            log::debug!(
                "[x] core archive refused {:?}: ring {}..{} vs ask {}..{} (position {}..{}), {} rows inside",
                self.rule,
                self.first,
                self.last,
                self.window.from_ms,
                self.window.to_ms,
                self.window.open_ms,
                self.window.close_ms,
                self.ticks.len()
            );
            return None;
        };
        self.ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        Some(CoreReplayTicks {
            ticks: self.ticks,
            covered,
            archive_answered,
        })
    }
}

/// A donor must bracket the whole position before it can replace the exchange tick stage.
fn usable_span(first: i64, last: i64, window: ReplayWindow) -> Option<(i64, i64)> {
    (first <= window.open_ms && last >= window.close_ms && first < last)
        .then_some((first.max(window.from_ms), last.min(window.to_ms)))
}

/// Whatever contiguous stretch of the ring falls inside the window, for a capture.
fn overlap_span(first: i64, last: i64, window: ReplayWindow) -> Option<(i64, i64)> {
    (first <= window.to_ms && last >= window.from_ms && first < last)
        .then_some((first.max(window.from_ms), last.min(window.to_ms)))
}

#[cfg(test)]
mod tests;

/// Keep at most `max` of `points` spread evenly across them, the newest always among them, so a
/// thinned line keeps the shape of the whole window rather than only its newest stretch.
pub(crate) fn thin_evenly<T: Copy>(mut points: Vec<T>, max: usize) -> Vec<T> {
    if max == 0 {
        return Vec::new();
    }
    if points.len() <= max {
        return points;
    }
    let last = points.len() - 1;
    if max == 1 {
        return vec![points[last]];
    }
    let step = last as f64 / (max - 1) as f64;
    let picked: Vec<T> = (0..max)
        .map(|i| points[((i as f64 * step).round() as usize).min(last)])
        .collect();
    points.clear();
    points.extend(picked);
    points
}
