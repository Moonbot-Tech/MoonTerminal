//! The tape as it travels between the station and a terminal (STATION.md §4.9): the station reads
//! its recorder's file without owning it, the prints cross the wire in the file's own packing, and
//! the terminal files what arrived as the station's.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::{KeepMap, StoredSpan, Table, TradeCache, codec, read_span_bounds};
use crate::store::tiles::TileSource;
use moon_tape_model::tape::Tick;

/// Pack prints for the wire: the file's own codec (~4 bytes a print), in base64.
///
/// Args:
///     ticks: Ascending by time.
pub fn encode_prints(ticks: &[Tick]) -> String {
    STANDARD.encode(codec::encode(ticks))
}

/// Unpack [`encode_prints`]; `None` when the text is not such a packing.
pub fn decode_prints(text: &str) -> Option<Vec<Tick>> {
    let bytes = STANDARD.decode(text).ok()?;
    codec::decode(&bytes).ok()
}

/// A tape file read by a process that does not own it — the station's API reading the recorder's
/// `tape_recorder.sqlite`. Read-only: a row that does not decode is skipped, never deleted; that is
/// the owner's to do.
pub struct TapeFile {
    pub(super) conn: rusqlite::Connection,
}

impl TapeFile {
    /// Open `path` read-only; `Err` when it does not exist yet or is not such a file.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        Ok(Self { conn })
    }

    /// The stretches of every market of the file, off its indexes alone, for a reader that must not
    /// wait behind the owner's queue ([`TradeCache::coverage`] is the owner's own answer).
    pub fn coverage(&self) -> rusqlite::Result<KeepMap> {
        let _snapshot = self.conn.unchecked_transaction()?;
        super::trim::coverage(&self.conn)
    }

    /// Check packed count prefixes against the filed counts before decoding, in the same
    /// SQLite snapshot as the actual read. No full blob is needed for admission.
    pub fn bounded_spans(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> anyhow::Result<Vec<StoredSpan>> {
        let _snapshot = self.conn.unchecked_transaction()?;
        let mut rows_seen = 0;
        let mut prints = 0_u64;
        let mut bytes = 0_u64;
        for table in Table::ALL {
            let sql = format!(
                "SELECT length(ticks), substr(ticks,1,10), {} FROM {} WHERE exchange=?1 AND market=?2
                 AND from_ms <= ?4 AND to_ms >= ?3",
                table.prints_sql(),
                table.name()
            );
            let mut statement = self.conn.prepare_cached(&sql)?;
            let mut rows = statement.query(rusqlite::params![exchange, market, from_ms, to_ms])?;
            while let Some(row) = rows.next()? {
                rows_seen += 1;
                let len = u64::try_from(row.get::<_, i64>(0)?)
                    .map_err(|_| anyhow::anyhow!("negative tape length; coverage unknown"))?;
                let n = match table {
                    Table::Legacy => {
                        let width = codec::LEGACY_ROW_BYTES as u64;
                        anyhow::ensure!(len % width == 0, "partial legacy print; coverage unknown");
                        len / width
                    }
                    Table::Packs => {
                        let head: Vec<u8> = row.get(1)?;
                        let (n, _) = codec::header(&head, len, Some(row.get(2)?)).map_err(|e| {
                            anyhow::anyhow!("invalid tape header ({e}); coverage unknown")
                        })?;
                        n
                    }
                };
                bytes = bytes.saturating_add(len);
                prints = prints.saturating_add(n);
                anyhow::ensure!(
                    rows_seen <= 128 && prints <= 250_000 && bytes <= 8 * 1024 * 1024,
                    "tape decode budget exceeded; this interval is censored. Narrow the interval; an oversized stored span remains unavailable"
                );
            }
        }
        Ok(self
            .spans(exchange, market, from_ms, to_ms)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Every span of the market intersecting `[from_ms, to_ms]`, ascending, decoded only when
    /// requested from the iterator so a page never unpacks the remainder of a long tape.
    /// An empty span is covered and quiet; a broken one is warned about and skipped, not deleted.
    /// Bounds are read up front without blobs; iterator errors are failures reading a span.
    pub fn spans<'a>(
        &'a self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> rusqlite::Result<impl Iterator<Item = rusqlite::Result<StoredSpan>> + 'a> {
        let bounds = read_span_bounds(&self.conn, exchange, market, from_ms, to_ms)?;
        let (exchange, market) = (exchange.to_owned(), market.to_owned());
        Ok(bounds.into_iter().flat_map(move |(from, to)| {
            match self.read_span(&exchange, &market, from, to) {
                Ok(spans) => spans.into_iter().map(Ok).collect::<Vec<_>>(),
                Err(e) => vec![Err(e)],
            }
        }))
    }

    /// Fetch only this stored span by its indexed key, never scanning earlier blobs or reading
    /// the next span. Both layouts remain readable; damaged packs keep the read-only warning.
    fn read_span(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> rusqlite::Result<Vec<StoredSpan>> {
        let mut out = Vec::new();
        for table in Table::ALL {
            let mut stmt = self.conn.prepare_cached(&format!(
                "SELECT ticks, source, {} FROM {} WHERE exchange = ?1 AND market = ?2
                 AND from_ms = ?3 AND to_ms = ?4",
                table.prints_sql(),
                table.name()
            ))?;
            let mut rows = stmt.query(rusqlite::params![exchange, market, from_ms, to_ms])?;
            while let Some(row) = rows.next()? {
                match table.decode(row.get_ref(0)?.as_blob()?, row.get(2)?) {
                    Ok(ticks) => out.push(StoredSpan {
                        from_ms,
                        to_ms,
                        ticks,
                        source: TileSource::from_code(row.get(1)?),
                    }),
                    Err(e) => log::warn!(
                        target: legacy_log_target!("remote"),
                        "trade cache: a {} span of {exchange}/{market} does not decode ({e}); skipped",
                        table.name()
                    ),
                }
            }
        }
        Ok(out)
    }
}

impl TradeCache {
    /// Queue a span the station answered: `[from_ms, to_ms]` covered, with these prints. Filed
    /// like any source — only the stretches not yet held — under the one the station named, which
    /// says what the quantities count; a station that names none leaves [`TileSource::Station`].
    pub fn insert_from_station(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        ticks: Vec<Tick>,
        source: Option<TileSource>,
    ) {
        let source = source.unwrap_or(TileSource::Station);
        self.queue(exchange, market, (from_ms, to_ms), ticks, source, true);
    }
}

#[cfg(test)]
mod tests;
