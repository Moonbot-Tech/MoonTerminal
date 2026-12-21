//! The grid's scan: how near each offered market is to a level, on every timeframe judged.
//!
//! The detectors and the rules are the chart's own (`moon_chart::auto_figures::scan`): this file only
//! runs them over the rows coins are picked by, once per timeframe — two rows that follow the cell
//! draw other lines on each — and keeps the distances. It reads what the terminal holds
//! ([`ScanSource`]), never a core and never the network; what the history of a coin lacks for its
//! rows it says beside the distance ([`LevelScan::into_parts`]), for a limited number of coins.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use moon_chart::auto_figures::events::{EventSet, bars_read};
use moon_chart::auto_figures::scan::{
    NativeBars, ScanLine, ScanResult, ScanRow, Sought, assemble_bars, closed_5m_rows, scan_market,
};
use moon_core::config::auto_figures::{AutoFigureRow, AutoFiguresCfg, TfId, TfSource};
use moon_core::market::kline_fill::FillWindow;
use moon_core::market::mini_bars::{MarketRows, Need, is_answered};

use super::load::Lack;
use super::prefs::TIMEFRAMES;
use super::select::{MarketId, Near, Offer};
use super::source::ScanSource;
use crate::chartdx::auto_figures_sync::daily;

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
    /// Which rows of the set coins are ranked by when no event is looked for.
    chooses: Vec<bool>,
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
            chooses: (0..figures.rows.len())
                .map(|ix| figures.chooses_coins(ix))
                .collect(),
            event,
        }
    }

    /// Whether a line of `row` can be what a coin is picked for: of the rows that choose coins
    /// (`AutoFiguresCfg::chooses_coins`), or under an event of any that can show it.
    fn can_pick(&self, row: &ScanRow) -> bool {
        match self.event {
            None => self.chooses.get(row.row_ix).copied().unwrap_or(false),
            Some(event) => row.can_show(event),
        }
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

    /// The timeframes these rows read whose own candles the cache may hold, as its kinds, and how
    /// far back each is read, ms: as far as its rows look, and `own_bars` of the cell's at least.
    pub(super) fn native_spans(&self, own_bars: i64) -> Vec<(u32, i64)> {
        let kind = |tf: TfId| (tf.ms() / 60_000) as u32;
        let own = (kind(self.tf), own_bars * self.tf.ms());
        let rows = self
            .rows
            .iter()
            .map(|row| (kind(row.tf), read_span_ms([row])));
        widest(std::iter::once(own).chain(rows))
    }

    /// Run the rows over one market's stored rows; `listed_ms` is where its daily history begins,
    /// when known ([`day_listing`]).
    pub(super) fn scan(
        &self,
        read: &MarketRows,
        now_ms: i64,
        (price, tick): (Option<f64>, Option<f64>),
        listed_ms: Option<f64>,
        out: &mut ScanResult,
    ) {
        let native: Vec<NativeBars<'_>> = read
            .native
            .iter()
            .filter_map(|own| {
                let tf = TfId::from_ms(i64::from(own.kind_min) * 60_000)?;
                Some(NativeBars {
                    tf,
                    bars: &own.rows,
                    listed_ms: listed_ms.filter(|_| tf == TfId::D1),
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

/// The kinds with candles of their own among `spans`, each with the widest of its spans.
fn widest(spans: impl Iterator<Item = (u32, i64)>) -> Vec<(u32, i64)> {
    let mut out: BTreeMap<u32, i64> = BTreeMap::new();
    for (kind_min, span_ms) in spans {
        if (kind_min == 1 || kind_min >= 30) && span_ms > 0 {
            let widest = out.entry(kind_min).or_default();
            *widest = span_ms.max(*widest);
        }
    }
    out.into_iter().collect()
}

/// One ranking's scan, carried from slice to slice on the background executor.
pub(super) struct LevelScan {
    offers: Vec<Offer>,
    next: usize,
    sets: Vec<TfRows>,
    /// The kinds read beside the 5-minute rows, each from the time beside it.
    native: Vec<(u32, i64)>,
    span_ms: i64,
    now_ms: i64,
    result: ScanResult,
    near: HashMap<MarketId, Near>,
    /// The markets whose history is to be topped up, and what those read so far lack.
    top_up: HashSet<MarketId>,
    lacks: Vec<(MarketId, Lack)>,
    /// The rows read from daily bars that are drawn and not run here — the month's, the year's and
    /// all history's high and low choose no coin — whose days the markets topped up lack all the same:
    /// their cells draw them.
    days: Vec<ScanRow>,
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
        let days: Vec<ScanRow> = sets.first().map_or_else(Vec::new, |set| {
            set.rows
                .iter()
                .filter(|row| row.params.reads_day_so_far() && !set.can_pick(row))
                .copied()
                .collect()
        });
        for set in &mut sets {
            set.rows = std::mem::take(&mut set.rows)
                .into_iter()
                .filter(|row| set.can_pick(row))
                .collect();
        }
        let native = widest(sets.iter().flat_map(|set| set.native_spans(0)))
            .into_iter()
            .map(|(kind_min, span_ms)| (kind_min, now_ms - span_ms))
            .collect();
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
            native,
            span_ms,
            now_ms,
            result: ScanResult::default(),
            near,
            top_up: HashSet::new(),
            lacks: Vec::new(),
            days,
        }
    }

    /// Say of `markets` what their history lacks, too.
    pub(super) fn topping_up(mut self, markets: HashSet<MarketId>) -> Self {
        self.top_up = markets;
        self
    }

    /// `(scanned, total)`.
    pub(super) fn progress(&self) -> (usize, usize) {
        (self.next, self.offers.len())
    }

    pub(super) fn finished(&self) -> bool {
        self.next >= self.offers.len()
    }

    /// Everything known, found now or held from before, and what the history of the markets to top
    /// up lacks: only what the exchange was not asked for yet.
    pub(super) fn into_parts(self) -> (HashMap<MarketId, Near>, Vec<(MarketId, Lack)>) {
        (self.near, self.lacks)
    }

    /// Scan markets until `budget` is spent, at least one.
    pub(super) fn step(&mut self, source: &dyn ScanSource, budget: Duration) {
        let timer = crate::diag::timer();
        let started = Instant::now();
        while let Some(offer) = self.offers.get(self.next) {
            self.next += 1;
            if let Some((exchange, read)) = self.read(source, offer) {
                let tick = source.price_tick(offer.core, &offer.id.market);
                // The price it traded at, as its cell has it: the listing's is the ask, which stands
                // past a resistance the market is only touching.
                let price = source.last_price(offer.core, &offer.id.market);
                let rows = self.sets.iter().flat_map(|set| &set.rows);
                let listed = day_listing(&read, rows, &exchange, &offer.id.market, self.now_ms);
                let near = scan_offer(
                    &read,
                    (price.or(offer.price), tick),
                    listed,
                    &self.sets,
                    self.now_ms,
                    &mut self.result,
                );
                crate::diag::bump(&crate::diag::LEVEL_SCAN_MARKETS);
                self.near.insert(offer.id.clone(), near);
                if self.top_up.contains(&offer.id) {
                    let read = self.with_days(source, offer, &exchange, read);
                    let rows = || self.sets.iter().flat_map(|set| &set.rows);
                    let market = &offer.id.market;
                    let mut lacks = lacks_of(&read, rows(), &exchange, market, self.now_ms);
                    let days = rows().chain(&self.days);
                    lacks.extend(day_lacks(&read, days, &exchange, market, self.now_ms));
                    self.lacks
                        .extend(lacks.into_iter().map(|lack| (offer.id.clone(), lack)));
                }
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        crate::diag::record_us(&crate::diag::LEVEL_SCAN_US, timer);
    }

    /// `read` with the daily candles [`Self::days`] read from, when there are such rows: what their
    /// top-up is judged by. Read for the markets topped up only — fifty, not every coin offered. A
    /// read that does not happen leaves `read` as it is, and the days are judged next time.
    fn with_days(
        &self,
        source: &dyn ScanSource,
        offer: &Offer,
        exchange: &str,
        mut read: MarketRows,
    ) -> MarketRows {
        let span_ms = read_span_ms(&self.days);
        if span_ms == 0 || read.native.iter().any(|own| own.kind_min == DAY_KIND_MIN) {
            return read;
        }
        let days = source.read_rows(
            offer.core,
            exchange,
            &offer.id.market,
            &[(DAY_KIND_MIN, self.now_ms - span_ms)],
            self.now_ms,
            self.now_ms,
        );
        if let Some(days) = days {
            read.native.extend(days.native);
        }
        read
    }

    /// The exchange key and the rows of `offer`'s market; `None` when they could not be read.
    fn read(&self, source: &dyn ScanSource, offer: &Offer) -> Option<(String, MarketRows)> {
        let market = &offer.id.market;
        let exchange = source.exchange(offer.core, market)?;
        let from_ms = self.now_ms - self.span_ms;
        let read = source.read_rows(
            offer.core,
            &exchange,
            market,
            &self.native,
            from_ms,
            self.now_ms,
        )?;
        Some((exchange, read))
    }
}

use daily::DAY_KIND_MIN;

/// Where `read`'s market's daily history begins, when the venue is known to hold nothing older
/// (`daily::listed_ms`), judged from the deepest of `rows` read from daily bars; `None` without such a
/// row or such knowledge.
pub(super) fn day_listing<'a>(
    read: &MarketRows,
    rows: impl IntoIterator<Item = &'a ScanRow>,
    exchange: &str,
    market: &str,
    now_ms: i64,
) -> Option<f64> {
    let needed = rows
        .into_iter()
        .filter(|row| row.params.reads_day_so_far())
        .map(|row| row.params.bars_needed(row.tf))
        .max()?;
    let first = read
        .native
        .iter()
        .filter(|own| own.kind_min == DAY_KIND_MIN)
        .flat_map(|own| own.rows.iter())
        .map(|b| b.t_open_ms)
        .filter(|t| t.is_finite())
        .min_by(f64::total_cmp);
    daily::listed_ms(
        exchange,
        market,
        first,
        daily::history_from_ms(needed, now_ms),
    )
}

/// The days the rows of `rows` read from daily bars lack, and the exchange was not asked for yet: one
/// request, judged on the very bars those rows read (`scan::assemble_bars`) by the rule the chart
/// asks by (`daily::missing_window`). Nothing without such a row.
pub(super) fn day_lacks<'a>(
    read: &MarketRows,
    rows: impl IntoIterator<Item = &'a ScanRow>,
    exchange: &str,
    market: &str,
    now_ms: i64,
) -> Vec<Lack> {
    let Some(deepest) = rows
        .into_iter()
        .filter(|row| row.params.reads_day_so_far())
        .max_by_key(|row| row.params.bars_needed(row.tf))
    else {
        return Vec::new();
    };
    let needed = deepest.params.bars_needed(deepest.tf);
    let mut m5 = Vec::new();
    closed_5m_rows(&read.base(), now_ms as f64, &mut m5);
    let own = read
        .native
        .iter()
        .find(|own| own.kind_min == DAY_KIND_MIN)
        .map(|own| NativeBars {
            tf: TfId::D1,
            bars: &own.rows,
            listed_ms: None,
        });
    let mut days = Vec::new();
    assemble_bars(
        &deepest.params,
        TfId::D1,
        &m5,
        own.as_ref(),
        now_ms as f64,
        needed,
        &mut days,
    );
    let from = daily::history_from_ms(needed, now_ms);
    daily::missing_window(&days, from, now_ms)
        .filter(|window| !is_answered(exchange, market, *window))
        .map(|window| Lack {
            exchange: exchange.to_string(),
            market: market.to_string(),
            window,
        })
        .into_iter()
        .collect()
}

/// What the history of one market lacks that `rows` look back over, on every timeframe they are on,
/// and that the exchange was not asked for yet, one request per kind: five and fifteen minutes are
/// made of the same rows. The rows read from daily bars are [`day_lacks`]'s.
pub(super) fn lacks_of<'a>(
    read: &MarketRows,
    rows: impl IntoIterator<Item = &'a ScanRow>,
    exchange: &str,
    market: &str,
    now_ms: i64,
) -> Vec<Lack> {
    let mut spans: BTreeMap<TfId, i64> = BTreeMap::new();
    for row in rows
        .into_iter()
        .filter(|row| !row.params.reads_day_so_far())
    {
        let span = spans.entry(row.tf).or_default();
        *span = read_span_ms([row]).max(*span);
    }
    let base = read.base();
    let mut windows: Vec<FillWindow> = Vec::new();
    for (tf, span_ms) in spans {
        for window in read.missing(&base, tf.ms(), now_ms - span_ms, now_ms, Need::Ranges) {
            // Days stand in on a chart for what is older than the 5-minute rows, and make no bar here.
            if i64::from(window.kind_min) * 60_000 > tf.ms() {
                continue;
            }
            match windows.iter_mut().find(|w| w.kind_min == window.kind_min) {
                Some(held) => {
                    held.from_ms = held.from_ms.min(window.from_ms);
                    held.to_ms = held.to_ms.max(window.to_ms);
                }
                None => windows.push(window),
            }
        }
    }
    windows
        .into_iter()
        .filter(|window| !is_answered(exchange, market, *window))
        .map(|window| Lack {
            exchange: exchange.to_string(),
            market: market.to_string(),
            window,
        })
        .collect()
}

/// Scan one market's rows at its `price` and price tick. A market whose cache lags has no distance:
/// whatever it found is of the moment the cache stops.
fn scan_offer(
    read: &MarketRows,
    (price, tick): (Option<f64>, Option<f64>),
    listed_ms: Option<f64>,
    sets: &[TfRows],
    now_ms: i64,
    result: &mut ScanResult,
) -> Near {
    let mut near = Near::default();
    for set in sets {
        set.scan(read, now_ms, (price, tick), listed_ms, result);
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
    near
}

/// How far back the cache is read for `rows`, ms: the widest row's bars — the detector's
/// `bars_needed` or the events' `bars_read`, whichever is more — plus two of its bars, one for the
/// partial first bucket the resample drops and one for the bucket still forming.
///
/// Not a fixed 15 days: a set of M5 and H1 rows reads a few days, not the whole cache. A row
/// deeper than the cache keeps simply gets what is there.
pub(super) fn read_span_ms<'a>(rows: impl IntoIterator<Item = &'a ScanRow>) -> i64 {
    rows.into_iter()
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
