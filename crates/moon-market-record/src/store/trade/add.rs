//! Filing a stretch brought from outside, with an answer.
//!
//! [`TradeCache::insert`] is for producers that go on whatever became of a span: it is queued, a
//! failure is logged, and past the ceiling the oldest spans make room. A stretch the user puts in
//! is told of piece by piece, and is never worth a tape that is already there. So this one waits,
//! says what it added, and is refused where there is no room for it.

use std::sync::mpsc;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::{Op, StoredSpan, TradeCache, codec, filed, insert_span, waited};
use crate::store::tiles::TileSource;

/// What a stretch added to the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// Where nothing was held before.
    pub covered: Coverage,
    /// How many prints lie there.
    pub prints: usize,
}

/// Why a stretch was not added.
#[derive(Debug)]
pub enum AddError {
    /// It would push older tapes out of the file.
    NoRoom,
    /// The database refused it.
    Failed(rusqlite::Error),
    /// The writer is gone or did not answer.
    Gone,
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRoom => f.write_str("no room without dropping older tapes"),
            Self::Failed(error) => write!(f, "the tape store refused it: {error}"),
            Self::Gone => f.write_str("the tape store did not answer"),
        }
    }
}

impl std::error::Error for AddError {}

/// A stretch on its way to the file.
pub(super) struct Job {
    exchange: String,
    market: String,
    covered: Coverage,
    ticks: Vec<Tick>,
    source: TileSource,
    reply: mpsc::Sender<Result<Added, AddError>>,
}

impl Job {
    /// The market and the outer bounds of what it files.
    pub(super) fn stretch(&self) -> Option<(&str, &str, (i64, i64))> {
        Some((&self.exchange, &self.market, self.covered.hull()?))
    }

    /// File the parts of the stretch that are not held, all of them or none, and answer.
    pub(super) fn serve(self, conn: &rusqlite::Connection, held: &mut i64, limit: Option<i64>) {
        let filed = self.file(conn, limit.map(|limit| limit.saturating_sub(*held)));
        let answer = filed.map(|(added, bytes)| {
            *held += bytes;
            if bytes > 0 {
                filed::note_write(&self.exchange, &self.market, false);
            }
            added
        });
        let _ = self.reply.send(answer);
    }

    fn file(
        &self,
        conn: &rusqlite::Connection,
        room: Option<i64>,
    ) -> Result<(Added, i64), AddError> {
        let tx = conn.unchecked_transaction().map_err(AddError::Failed)?;
        let now = crate::clock::now_unix_ms_i64();
        let mut before = Coverage::none();
        let mut bytes = 0;
        for &(from_ms, to_ms) in self.covered.spans() {
            let (exchange, market) = (&*self.exchange, &*self.market);
            let held = super::read_span_bounds(&tx, exchange, market, from_ms, to_ms);
            for span in held.map_err(AddError::Failed)? {
                before.add(span);
            }
            bytes += insert_span(
                &tx,
                exchange,
                market,
                from_ms,
                to_ms,
                &self.ticks,
                self.source,
                now,
            )
            .map_err(AddError::Failed)?;
        }
        if room.is_some_and(|room| bytes > room.max(0)) {
            return Err(AddError::NoRoom);
        }
        tx.commit().map_err(AddError::Failed)?;
        let covered = self.covered.minus(&before);
        let prints = inside(&self.ticks, &covered).count();
        Ok((Added { covered, prints }, bytes))
    }
}

/// The prints inside a coverage.
fn inside<'a>(ticks: &'a [Tick], covered: &'a Coverage) -> impl Iterator<Item = &'a Tick> {
    (covered.spans().iter()).flat_map(|&(from_ms, to_ms)| {
        let from = ticks.partition_point(|tick| (tick.time_ms as i64) < from_ms);
        let to = ticks.partition_point(|tick| (tick.time_ms as i64) <= to_ms);
        &ticks[from..to.max(from)]
    })
}

impl TradeCache {
    /// File where a stretch is not held yet, in one transaction, and wait for it.
    ///
    /// Args:
    ///     covered: Where the prints are all there were.
    ///     ticks: Ascending.
    pub fn add(
        &self,
        exchange: &str,
        market: &str,
        covered: Coverage,
        ticks: Vec<Tick>,
        source: TileSource,
    ) -> Result<Added, AddError> {
        let (reply, answer) = mpsc::channel();
        let job = Job {
            exchange: exchange.to_owned(),
            market: market.to_owned(),
            covered,
            ticks,
            source,
            reply,
        };
        self.tx.send(Op::Add(job)).map_err(|_| AddError::Gone)?;
        waited(&answer).unwrap_or(Err(AddError::Gone))
    }

    /// How many packed bytes the file takes before older tapes would have to go; `None` when the
    /// writer does not answer.
    pub fn room(&self) -> Option<i64> {
        let (reply, room) = mpsc::channel();
        self.tx.send(Op::Room { reply }).ok()?;
        waited(&room).ok()
    }

    /// The bounds of the stored rows a stretch touches, ascending, waiting for the writer behind
    /// whatever it does. `None` when it does not answer.
    pub(crate) fn held_rows(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<(i64, i64)>> {
        let rows = self.held_spans_start(exchange, market, from_ms, to_ms);
        waited(&rows).ok()?.ok()
    }

    /// Where a stretch is held: [`Self::held_rows`] joined.
    pub fn held(&self, exchange: &str, market: &str, from_ms: i64, to_ms: i64) -> Option<Coverage> {
        let rows = self.held_rows(exchange, market, from_ms, to_ms)?;
        Some(Coverage::from_spans(rows))
    }

    /// [`Self::read`] that waits for the writer behind whatever it does.
    pub fn read_waiting(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<StoredSpan>> {
        let (reply, raw) = mpsc::channel();
        let read = Op::Read {
            exchange: exchange.to_owned(),
            market: market.to_owned(),
            from_ms,
            to_ms,
            reply,
        };
        self.tx.send(read).ok()?;
        let raw = waited(&raw).ok()?.ok()?;
        Some(self.decode_read(raw, exchange, market))
    }
}

/// The bytes the file takes for these prints over a coverage.
pub(crate) fn packed_bytes(ticks: &[Tick], covered: &Coverage) -> i64 {
    (covered.spans().iter())
        .map(|&span| {
            let ticks: Vec<Tick> = inside(ticks, &Coverage::one(span)).copied().collect();
            codec::encode(&ticks).len() as i64
        })
        .sum()
}

#[cfg(test)]
mod tests;
