//! The grid's scan: how near each offered market is to a level, on every timeframe judged.
//!
//! The detectors and the rules are the chart's own (`moon_chart::auto_figures::scan`): this file only
//! runs them over the rows coins are picked by, once per timeframe — two rows that follow the cell
//! draw other lines on each — and keeps the distances. It reads the local cache ([`ScanSource`]),
//! never a core and never the network.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use moon_chart::auto_figures::events::{EventSet, bars_read};
use moon_chart::auto_figures::scan::{
    NativeBars, ScanLine, ScanResult, ScanRow, Sought, scan_market,
};
use moon_core::config::auto_figures::{AutoFigureRow, AutoFiguresCfg, TfId, TfSource};
use moon_core::market::mini_bars::MarketRows;

use super::prefs::TIMEFRAMES;
use super::select::{MarketId, Near, Offer};
use super::source::ScanSource;

/// How long one background slice of a scan runs before the page hears of its progress.
///
/// A soft budget: it is checked after each market, so a slice ends with the first market read past
/// it (a cache read waits at most the cache's own read timeout). A ranking that is replaced stops at
/// this boundary.
pub(super) const SLICE: Duration = Duration::from_millis(100);

/// The scan rows of one timeframe, which of them follow it, and the event coins are picked by. Equal
/// rows find the same lines and stand for the same one of them, whatever the lines look like.
#[derive(Debug, PartialEq)]
pub(super) struct TfRows {
    pub(super) tf: TfId,
    pub(super) rows: Vec<ScanRow>,
    follows: Vec<bool>,
    pub(super) event: Option<Sought>,
}

impl TfRows {
    /// The rows of `figures` (`Prefs::figures`) for a cell on `tf`, looking for `event`. The ranking
    /// and the cell both scan by these, so the line a coin is picked for is in its cell.
    pub(super) fn new(figures: &AutoFiguresCfg, tf: TfId, event: Option<Sought>) -> Self {
        let follows = |row: &AutoFigureRow| row.tf == TfSource::Auto;
        let look = |row: ScanRow| match event {
            Some(event) => row.looking_for(event),
            None => row,
        };
        Self {
            tf,
            rows: ScanRow::from_rows_on(&figures.rows, tf)
                .into_iter()
                .map(look)
                .collect(),
            follows: figures.rows.iter().map(follows).collect(),
            event,
        }
    }

    /// Whether a line of `row` can be what a coin is picked for.
    fn can_pick(&self, row: &ScanRow) -> bool {
        self.event.is_none_or(|event| row.can_show(event))
    }

    /// Whether any row can.
    pub(super) fn has_picking(&self) -> bool {
        self.rows.iter().any(|row| self.can_pick(row))
    }

    /// Whether the rows that `ran` say anything of this timeframe. A row pinned to a finer one runs
    /// here too — the shipped high and low of the day, on five minutes — and speaks for four hours only
    /// when no row reads them.
    fn judged_by(&self, mut ran: impl Iterator<Item = usize>) -> bool {
        let own = |row: &ScanRow| row.tf == self.tf;
        let has_own = self.rows.iter().any(own);
        ran.any(|at| !has_own || self.rows.get(at).is_some_and(own))
    }

    /// Whether a line showing `events` can be what the coin is picked for.
    fn counts(&self, events: EventSet) -> bool {
        self.event
            .is_none_or(|event| events.contains(event.event()))
    }

    /// Whether `line` speaks for this timeframe when each coin is shown on its own: the lines that
    /// follow the cell are measured on every one, a pinned line is the same on all and says nothing.
    /// An event is on one timeframe, pinned or not, and a coin picked by it is shown there: on the
    /// coarsest a cell has that is no coarser than the event's.
    fn places(&self, line: &ScanLine) -> bool {
        match self.event {
            None => self.follows.get(line.row_ix).copied().unwrap_or(false),
            Some(_) => {
                let shown_on = TIMEFRAMES.into_iter().rfind(|tf| *tf <= line.tf);
                shown_on == Some(self.tf)
            }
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
    /// The scan of `offers` with one set of rows per timeframe judged; the rows whose lines a coin
    /// cannot be picked for are not run.
    ///
    /// Args:
    ///     held: What the last ranking found of the markets on screen (`Ranking::held_over`), by the
    ///         same rows and timeframes. One that cannot be read this time — the cache's worker was
    ///         busy for a moment — keeps it, and with it its cell.
    pub(super) fn new(
        offers: Vec<Offer>,
        mut sets: Vec<TfRows>,
        held: HashMap<MarketId, Near>,
        now_ms: i64,
    ) -> Self {
        for set in &mut sets {
            set.rows = std::mem::take(&mut set.rows)
                .into_iter()
                .filter(|row| set.can_pick(row))
                .collect();
        }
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
        near.judged |= current && set.judged_by(result.rows_run());
        let own = result.nearest_atr(|line, events| set.counts(events) && set.places(line));
        near.by_tf.push((set.tf, own.filter(|_| current)));
        let any = result
            .nearest_atr(|_, events| set.counts(events))
            .filter(|_| current);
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
