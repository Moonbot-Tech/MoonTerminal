//! What the recorder holds of one closed trade, asked by whoever draws it (the Telegram deal
//! chart) seconds after the close — long before the key's tail is filed.
//!
//! The answer is built on the recorder's own thread: what the file holds through the recorder's
//! own `TradeCache` handle — its queue is the one every filing went through, so the read sees
//! every print already handed to it — and then the prints still buffered past the last filing.
//! Read from outside, the two halves could miss each other: a flush moves prints out of the buffer
//! before the file has them.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::{Cmd, INSTANCE, Key, Recorder, TickValue, TradeId};
use moon_market_record::tape::peek::{Buffered, SETTLE_LAG_MS, read_window};
pub use moon_market_record::tape::peek::{ClosedTrades, RecorderSpan, TapeMiss, TradeTape};
use moon_market_record::units::worth_on;

/// What a contract of a market's public route is worth, asked once the trade's market is known.
pub(super) type MarketValue = Box<dyn FnOnce(&str) -> TickValue + Send>;

/// The prints of `trade` from `lead_ms` before its entry to `tail_ms` after its exit. `value`
/// says what a contract of the trade's market is worth, for prints catch-up fetched in contracts.
pub fn trade_tape(
    trade: TradeId,
    lead_ms: i64,
    tail_ms: i64,
    value: impl FnOnce(&str) -> TickValue + Send + 'static,
    timeout: Duration,
) -> Result<TradeTape, TapeMiss> {
    let Some(Some(tx)) = INSTANCE.tx.get() else {
        return Err(TapeMiss::Unknown);
    };
    let (reply, answer) = mpsc::channel();
    tx.send(Cmd::Peek {
        trade,
        lead_ms,
        tail_ms,
        value: Box::new(value),
        reply,
    })
    .map_err(|_| TapeMiss::Unknown)?;
    // A recorder switched off drops the question unanswered: the sender is gone, not late.
    match answer.recv_timeout(timeout) {
        Ok(tape) => tape,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(TapeMiss::Busy),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(TapeMiss::Unknown),
    }
}

/// Read a market's filed and buffered prints, settlement and contiguous coverage inside inclusive
/// UTC bounds without starting the recorder. Returns `Unknown` when absent and `Busy` on timeout.
/// `value` is what a contract of the market's public route is worth.
pub fn market_tape(
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
    value: TickValue,
    timeout: Duration,
) -> Result<RecorderSpan, TapeMiss> {
    let Some(Some(tx)) = INSTANCE.tx.get() else {
        return Err(TapeMiss::Unknown);
    };
    let (reply, answer) = mpsc::channel();
    tx.send(Cmd::PeekKey {
        key: (exchange_key.to_owned(), market.to_owned()),
        from_ms,
        to_ms,
        value,
        reply,
    })
    .map_err(|_| TapeMiss::Unknown)?;
    match answer.recv_timeout(timeout) {
        Ok(tape) => tape,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(TapeMiss::Busy),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(TapeMiss::Unknown),
    }
}

impl Recorder {
    /// Read only the requested span through the recorder's own cache queue before adding
    /// unfiled prints, so a concurrent flush cannot leave a gap between the two halves. Return
    /// settlement separately from coverage: a recording can stop with holes still unfilled.
    pub(super) fn read_key(
        &self,
        key: &Key,
        from_ms: i64,
        to_ms: i64,
        value: TickValue,
    ) -> Result<RecorderSpan, TapeMiss> {
        read_window(
            from_ms,
            to_ms,
            worth_on(&key.0, value),
            || self.cache.read(&key.0, &key.1, from_ms, to_ms),
            || {
                let task = self.tasks.get(key)?;
                let ticks = task.unfiled(from_ms, to_ms);
                let alive_ms = task
                    .live_epoch()
                    .and_then(|epoch| self.donor_of(key)?.frontier_ms(&key.1, epoch));
                let covered = alive_ms
                    .map(|alive_ms| task.buffered_coverage(alive_ms.saturating_sub(SETTLE_LAG_MS)))
                    .unwrap_or_default();
                Some(Buffered {
                    ticks,
                    covered,
                    alive_ms,
                    wants_pair: task.wants_pair(),
                })
            },
        )
    }

    /// Answer [`trade_tape`] on the recorder's thread.
    pub(super) fn peek(
        &self,
        trade: TradeId,
        lead_ms: i64,
        tail_ms: i64,
        value: MarketValue,
    ) -> Result<TradeTape, TapeMiss> {
        let (key, open_ms, close_ms) = self
            .closed
            .lookup(trade, self.catchup.known_trade(&trade), Instant::now())
            .ok_or(TapeMiss::Unknown)?;
        let from_ms = open_ms.saturating_sub(lead_ms.max(0));
        let to_ms = close_ms.saturating_add(tail_ms.max(0));
        let span = self.read_key(&key, from_ms, to_ms, value(&key.1))?;
        Ok(TradeTape {
            exchange: key.0,
            market: key.1,
            open_ms,
            close_ms,
            ticks: span.ticks,
            settled: span.settled,
            covered: span.covered,
            sized: span.sized,
        })
    }
}
