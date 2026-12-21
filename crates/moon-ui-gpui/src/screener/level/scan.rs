//! The grid's scan: how near each offered market is to a level, on every timeframe judged.
//!
//! The detectors and the rules are the chart's own (`moon_chart::auto_figures::scan`): this file only
//! runs them over the rows coins are picked by, once per timeframe — two rows that follow the cell
//! draw other lines on each — and keeps the distances. It reads the local cache ([`ScanSource`]),
//! never a core and never the network.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use moon_chart::auto_figures::events::bars_read;
use moon_chart::auto_figures::scan::{NativeBars, ScanResult, ScanRow, scan_market};
use moon_core::config::auto_figures::{AutoFigureRow, TfId, TfSource};
use moon_core::market::mini_bars::MarketRows;

use super::select::{MarketId, Near, Offer};
use super::source::ScanSource;

/// How long one background slice of a scan runs before the page hears of its progress.
///
/// A soft budget: it is checked after each market, so a slice ends with the first market read past
/// it (a cache read waits at most the cache's own read timeout). A ranking that is replaced stops at
/// this boundary.
pub(super) const SLICE: Duration = Duration::from_millis(100);

/// The scan rows of one timeframe, and which of them follow it. Equal rows find the same lines,
/// whatever the lines look like.
#[derive(Debug, PartialEq)]
pub(super) struct TfRows {
    pub(super) tf: TfId,
    pub(super) rows: Vec<ScanRow>,
    follows: Vec<bool>,
}

impl TfRows {
    /// The rows of `figures` (`Prefs::figures`) for a cell on `tf`.
    pub(super) fn new(figures: &moon_core::config::auto_figures::AutoFiguresCfg, tf: TfId) -> Self {
        let follows = |row: &AutoFigureRow| row.tf == TfSource::Auto;
        Self {
            tf,
            rows: ScanRow::from_rows_on(&figures.rows, tf),
            follows: figures.rows.iter().map(follows).collect(),
        }
    }

    /// The timeframes these rows read whose own candles the cache may hold, as its kinds.
    pub(super) fn native_kinds(&self) -> Vec<u32> {
        let mut kinds: Vec<u32> = std::iter::once(self.tf)
            .chain(self.rows.iter().map(|row| row.tf))
            .filter(|tf| *tf >= TfId::M30)
            .map(|tf| (tf.ms() / 60_000) as u32)
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }

    /// Run the rows over one market's stored rows.
    pub(super) fn scan(
        &self,
        read: &MarketRows,
        now_ms: i64,
        price: Option<f64>,
        tick: Option<f64>,
        out: &mut ScanResult,
    ) {
        let native: Vec<NativeBars<'_>> = read
            .native
            .iter()
            .filter_map(|own| {
                Some(NativeBars {
                    tf: TfId::from_ms(i64::from(own.kind_min) * 60_000)?,
                    bars: &own.rows,
                })
            })
            .collect();
        scan_market(
            &self.rows,
            &read.real,
            &read.ring,
            &native,
            now_ms as f64,
            price,
            tick,
            out,
        );
    }
}

/// One ranking's scan, carried from slice to slice on the background executor.
pub(super) struct LevelScan {
    offers: Vec<Offer>,
    next: usize,
    sets: Vec<TfRows>,
    native_kinds: Vec<u32>,
    span_ms: i64,
    now_ms: i64,
    result: ScanResult,
    near: HashMap<MarketId, Near>,
}

impl LevelScan {
    /// The scan of `offers` with one set of rows per timeframe judged.
    ///
    /// Args:
    ///     held: What the last ranking found of the markets on screen (`Ranking::held_over`), by the
    ///         same rows and timeframes. One that cannot be read this time — the cache's worker was
    ///         busy for a moment — keeps it, and with it its cell.
    pub(super) fn new(
        offers: Vec<Offer>,
        sets: Vec<TfRows>,
        held: HashMap<MarketId, Near>,
        now_ms: i64,
    ) -> Self {
        let mut native_kinds: Vec<u32> = sets.iter().flat_map(TfRows::native_kinds).collect();
        native_kinds.sort_unstable();
        native_kinds.dedup();
        let span_ms = sets
            .iter()
            .map(|s| read_span_ms(&s.rows))
            .max()
            .unwrap_or(0);
        // No row to run finds no line: nothing is read for it. And a scan that reads nothing has no
        // failed read for an earlier distance to stand in for.
        let (offers, near) = match span_ms > 0 && !offers.is_empty() {
            true => (offers, held),
            false => Default::default(),
        };
        Self {
            offers,
            next: 0,
            sets,
            native_kinds,
            span_ms,
            now_ms,
            result: ScanResult::default(),
            near,
        }
    }

    /// `(scanned, total)`.
    pub(super) fn progress(&self) -> (usize, usize) {
        (self.next, self.offers.len())
    }

    pub(super) fn finished(&self) -> bool {
        self.next >= self.offers.len()
    }

    /// Everything known: found now, or held from before.
    pub(super) fn into_near(self) -> HashMap<MarketId, Near> {
        self.near
    }

    /// Scan markets until `budget` is spent, at least one.
    pub(super) fn step(&mut self, source: &dyn ScanSource, budget: Duration) {
        let timer = crate::diag::timer();
        let started = Instant::now();
        while let Some(offer) = self.offers.get(self.next) {
            self.next += 1;
            if let Some(near) = scan_offer(
                source,
                offer,
                &self.sets,
                &self.native_kinds,
                (self.now_ms - self.span_ms, self.now_ms),
                &mut self.result,
            ) {
                crate::diag::bump(&crate::diag::LEVEL_SCAN_MARKETS);
                self.near.insert(offer.id.clone(), near);
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        crate::diag::record_us(&crate::diag::LEVEL_SCAN_US, timer);
    }
}

/// Scan one market over `window`; `None` when its rows could not be read. A market whose cache
/// lags has no distance: whatever it found is of the moment the cache stops.
fn scan_offer(
    source: &dyn ScanSource,
    offer: &Offer,
    sets: &[TfRows],
    native_kinds: &[u32],
    (from_ms, now_ms): (i64, i64),
    result: &mut ScanResult,
) -> Option<Near> {
    let exchange = source.exchange(offer.core, &offer.id.market)?;
    let read = source.read_rows(&exchange, &offer.id.market, native_kinds, from_ms, now_ms)?;
    let tick = source.price_tick(offer.core, &offer.id.market);
    let mut near = Near::default();
    for set in sets {
        set.scan(&read, now_ms, offer.price, tick, result);
        let current = result.cache_lag_ms.is_none();
        let follows = |ix: usize| set.follows.get(ix).copied().unwrap_or(false);
        let own = result.nearest_atr_of(|line| follows(line.row_ix));
        near.by_tf.push((set.tf, own.filter(|_| current)));
        let any = result.nearest_atr().filter(|_| current);
        if let Some(d) = any
            && near.distance.is_none_or(|held| d.abs() < held.abs())
        {
            near.distance = Some(d);
        }
    }
    Some(near)
}

/// How far back the cache is read for `rows`, ms: the widest row's bars — the detector's
/// `bars_needed` or the events' `bars_read`, whichever is more — plus two of its bars, one for the
/// partial first bucket the resample drops and one for the bucket still forming.
///
/// Not a fixed 15 days: a set of M5 and H1 rows reads a few days, not the whole cache. A row
/// deeper than the cache keeps simply gets what is there.
pub(super) fn read_span_ms(rows: &[ScanRow]) -> i64 {
    rows.iter()
        .map(|row| {
            let events = u32::try_from(bars_read(row.params.broken_policy())).unwrap_or(u32::MAX);
            let bars = row.params.bars_needed(row.tf).max(events);
            (i64::from(bars) + 2).saturating_mul(row.tf.ms())
        })
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
