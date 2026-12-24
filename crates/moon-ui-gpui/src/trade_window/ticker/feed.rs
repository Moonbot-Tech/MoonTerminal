//! What a ticker's chart is fed: the candles the terminal holds of the period, and which of them,
//! with which prints, suit the interval on screen. Everything here is of local stores; no exchange
//! is asked for anything.
//!
//! The stores keep prints longer than candles, so what no exchange candle tells of a held tape is
//! told by its own prints folded into minutes: its price is on the chart at any scale.

use moon_core::feed::Tick;
use moon_core::market::ChartCandle;
use moon_core::market::candles::{
    BasePart, CANDLE_TF_CHOICES_MIN, aggregate_trades, bucket_open_ms, merge_bases,
    orient_range_rows,
};
use moon_core::market::kline_cache::{KIND_5M_MS, KlineCache, RING_5M_KIND};
use moon_core::market::trade_replay::Coverage;

#[cfg(test)]
mod tests;

/// An interval, Unix ms, both ends in it.
pub(crate) type Span = (i64, i64);

const MINUTE_MS: i64 = 60_000;

/// Most candles the interval on screen is drawn with: past it they are thinner than the eye reads.
const MAX_BARS: i64 = 400;

/// The part of the plot a tape takes at least, one in so many, for its prints to be drawn: in a
/// narrower one they are a smear, and candles tell the same path.
const PRINTS_SHARE: i64 = 20;

/// The most of one tape on screen, and the widest interval, that are drawn by prints: past them
/// there are more prints than a chart shows apart.
const PRINTS_MOST_MS: i64 = 3 * 60 * MINUTE_MS;
const PRINTS_SPAN_MS: i64 = 12 * 60 * MINUTE_MS;

/// How much further in than a thinned read the chart may be zoomed before it is read finer.
const REFINE_FROM: i64 = 4;

/// How many times a store that did not answer is asked again.
const READ_TRIES: usize = 4;

/// The cached kinds beside the core's own five-minute ring, finest first, in minutes: each is made
/// of whole candles of the one before it.
const KINDS_MIN: [u32; 5] = [1, 5, 60, 240, 1440];

/// How much of a tape is folded at a time.
const PIECE_MS: i64 = 60 * MINUTE_MS;

/// The length of an interval.
pub(crate) fn span_ms((from, to): Span) -> i64 {
    to.saturating_sub(from)
}

/// The candles the terminal holds of a period, by the timeframe they are filed under.
#[derive(Clone, Debug, Default)]
pub(crate) struct PeriodCandles {
    /// The core's five-minute ring.
    ring: Vec<ChartCandle>,
    /// The cached kinds, each by its timeframe.
    kinds: Vec<(i64, Vec<ChartCandle>)>,
    /// The held prints as minutes, and the stretches they are of.
    folded: Vec<ChartCandle>,
    folded_of: Coverage,
}

impl PeriodCandles {
    /// Read them off the cache. Blocks: off the UI thread only.
    ///
    /// Returns:
    ///     `None` when the cache stayed busy, which is not "no candles".
    pub(super) fn read(
        cache: &KlineCache,
        exchange_key: &str,
        market: &str,
        (from_ms, to_ms): Span,
    ) -> Option<Self> {
        let read = |kind: u32| {
            let mut rows = (0..READ_TRIES)
                .find_map(|_| cache.read_range(exchange_key, market, kind, from_ms, to_ms))?;
            rows.retain(is_drawable);
            Some(rows)
        };
        let mut ring = read(RING_5M_KIND)?;
        orient_range_rows(&mut ring);
        let kinds = KINDS_MIN.map(|kind| Some((i64::from(kind) * MINUTE_MS, read(kind)?)));
        Some(Self {
            ring,
            kinds: kinds.into_iter().collect::<Option<_>>()?,
            ..Self::default()
        })
    }

    /// Keep what an earlier reading of the same ticker folded, of the prints that are held still.
    pub(super) fn keep_folded(&mut self, before: &Self, held: &Coverage) {
        self.folded.clone_from(&before.folded);
        retain_by(&mut self.folded, MINUTE_MS, held, true);
        self.folded_of = before.folded_of.clip(held);
    }

    /// The held stretches whose prints are not folded yet.
    pub(super) fn unfolded(&self, held: &Coverage) -> Coverage {
        held.minus(&self.folded_of)
    }

    /// Take the minutes of more stretches.
    ///
    /// Args:
    ///     rows: The minutes, as [`fold`] gives them.
    ///     of: The stretches they are of.
    ///     held: All that is held by now: some of them may have gone while they were folded.
    pub(super) fn take_folded(&mut self, rows: Vec<ChartCandle>, of: &Coverage, held: &Coverage) {
        self.folded.extend(rows);
        self.folded.sort_by_key(|row| row.t_open_ms as i64);
        for &span in of.spans() {
            self.folded_of.add(span);
        }
        retain_by(&mut self.folded, MINUTE_MS, held, true);
        self.folded_of = self.folded_of.clip(held);
    }

    /// The candles of one timeframe, ascending.
    pub(crate) fn at(&self, tf_ms: i64) -> Vec<ChartCandle> {
        self.beside(tf_ms, &Coverage::none())
    }

    /// The candles of one timeframe to be drawn beside some prints: none is folded of those very
    /// prints.
    ///
    /// Every kind fills its gaps with the finer ones, from the minutes up. An hour told by
    /// five-minute candles that end before a tape would otherwise be told without the tape.
    pub(super) fn beside(&self, tf_ms: i64, prints: &Coverage) -> Vec<ChartCandle> {
        let mut finer = (MINUTE_MS, self.folded.clone());
        retain_by(&mut finer.1, MINUTE_MS, prints, false);
        if tf_ms > MINUTE_MS {
            // The ring has five minutes whole where a tape may have a part of them.
            finer.1.retain(|row| {
                let open = bucket_open_ms(row.t_open_ms, KIND_5M_MS);
                let whole = |ring: &ChartCandle| ring.t_open_ms.total_cmp(&open);
                self.ring.binary_search_by(whole).is_err()
            });
        }
        let mut out = Vec::new();
        for kind in KINDS_MIN.map(|kind| i64::from(kind) * MINUTE_MS) {
            if kind > tf_ms {
                break;
            }
            let part = |rows, tf_ms| BasePart { rows, tf_ms };
            let mut parts = Vec::new();
            if kind == KIND_5M_MS {
                // The ring tells a range alone: every other source is taken over it.
                parts.push(part(&self.ring, KIND_5M_MS));
            }
            parts.push(part(&finer.1, finer.0));
            let own = self.kinds.iter().filter(|(of, _)| *of == kind);
            parts.extend(own.map(|(_, rows)| part(rows, kind)));
            merge_bases(kind, &parts, &mut out);
            finer = (kind, std::mem::take(&mut out));
        }
        let (finest, rows) = finer;
        if finest == tf_ms {
            return rows;
        }
        let whole = BasePart {
            rows: &rows,
            tf_ms: finest,
        };
        merge_bases(tf_ms, &[whole], &mut out);
        out
    }

    /// The exchange's own candles, by the timeframe they are filed under.
    fn parts(&self) -> impl Iterator<Item = (i64, &[ChartCandle])> {
        let kinds = self.kinds.iter().map(|(of, rows)| (*of, &rows[..]));
        std::iter::once((KIND_5M_MS, &self.ring[..])).chain(kinds)
    }

    /// The timeframe an interval is drawn at: the finest that keeps it readable and is held there
    /// as fully as the next one. Minutes are kept for some days only, and a chart of the others
    /// would stand empty beside five-minute candles that are at hand; where neither is, a coarser
    /// one that still fits the interval is better than none.
    pub(super) fn tf_for(&self, shown: Span) -> i64 {
        let span = span_ms(shown);
        let mut tf_ms = readable_tf(span, MAX_BARS);
        if tf_ms == MINUTE_MS && self.held(MINUTE_MS, shown) * 10 < self.held(KIND_5M_MS, shown) * 9
        {
            tf_ms = KIND_5M_MS;
        }
        if self.any(tf_ms, shown) {
            return tf_ms;
        }
        (KINDS_MIN.into_iter())
            .map(|kind| i64::from(kind) * MINUTE_MS)
            .filter(|&coarser| coarser > tf_ms && coarser <= span)
            .find(|&coarser| self.any(coarser, shown))
            .unwrap_or(tf_ms)
    }

    /// How much of an interval the candles filed under a timeframe cover, milliseconds: the fullest
    /// of its parts.
    fn held(&self, tf_ms: i64, (from, to): Span) -> i64 {
        let inside = |row: &ChartCandle| {
            let open = row.t_open_ms as i64;
            ((open + tf_ms).min(to) - open.max(from)).max(0)
        };
        (self.parts())
            .filter(|(of, _)| *of == tf_ms)
            .map(|(_, rows)| rows_in(rows, tf_ms, (from, to)).iter().map(inside).sum())
            .max()
            .unwrap_or(0)
    }

    /// Whether any of them that can be drawn at a timeframe lies in an interval.
    fn any(&self, tf_ms: i64, shown: Span) -> bool {
        (self.parts())
            .filter(|(of, _)| tf_ms % of == 0)
            .any(|(of, rows)| !rows_in(rows, of, shown).is_empty())
    }
}

/// Whether every price of a row can be drawn.
fn is_drawable(row: &ChartCandle) -> bool {
    [row.open, row.high, row.low, row.close]
        .into_iter()
        .all(|price| price.is_finite() && price > 0.0)
        && row.t_open_ms.is_finite()
}

/// The finest timeframe that draws a span with at most `bars` candles.
pub(crate) fn readable_tf(span_ms: i64, bars: i64) -> i64 {
    let choices = CANDLE_TF_CHOICES_MIN.map(|minutes| i64::from(minutes) * MINUTE_MS);
    (choices.into_iter())
        .find(|tf_ms| span_ms / tf_ms <= bars)
        .unwrap_or(choices[choices.len() - 1])
}

/// The rows of a timeframe that touch an interval.
pub(super) fn rows_in(rows: &[ChartCandle], tf_ms: i64, (from, to): Span) -> &[ChartCandle] {
    let lo = rows.partition_point(|row| row.t_open_ms as i64 + tf_ms <= from);
    let hi = rows.partition_point(|row| row.t_open_ms as i64 <= to);
    &rows[lo..hi.max(lo)]
}

/// Keep the rows that touch some stretches, or those that do not.
fn retain_by(rows: &mut Vec<ChartCandle>, tf_ms: i64, stretches: &Coverage, touching: bool) {
    let mut spans = stretches.spans();
    rows.retain(|row| {
        let open = row.t_open_ms as i64;
        while spans.first().is_some_and(|&(_, to)| to < open) {
            spans = &spans[1..];
        }
        spans.first().is_some_and(|&(from, _)| from < open + tf_ms) == touching
    });
}

/// The candles with a part outside the prints. The chart cuts one where the prints begin or end, so
/// the two meet; one that lies under them whole is not seen, and must not tell the scale its range.
pub(super) fn clear_of(
    mut rows: Vec<ChartCandle>,
    tf_ms: i64,
    prints: &Coverage,
) -> Vec<ChartCandle> {
    rows.retain(|row| {
        let open = row.t_open_ms as i64;
        !prints.contains((open, open + tf_ms - 1))
    });
    rows
}

/// Some stretches by pieces to be read one at a time.
pub(super) fn pieces(of: &Coverage) -> impl Iterator<Item = Span> + use<> {
    let spans = of.spans().to_vec().into_iter();
    spans.flat_map(|(from, to)| {
        let starts = (from..=to).step_by(PIECE_MS as usize);
        starts.map(move |at| (at, to.min(at + PIECE_MS - 1)))
    })
}

/// The prints of a piece as minutes. A minute that two pieces share is told twice, and
/// [`merge_bases`] makes one of them.
///
/// Args:
///     sized: Whether the quantities are in coins; no volume is stated of others.
pub(super) fn fold(ticks: &[Tick], sized: bool) -> Vec<ChartCandle> {
    let mut rows = Vec::new();
    aggregate_trades(ticks, MINUTE_MS, &mut rows);
    if !sized {
        for row in &mut rows {
            (row.volume, row.quote_volume) = (0.0, 0.0);
        }
    }
    rows
}

/// What an interval is to be drawn with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Want {
    pub(super) tf_ms: i64,
    /// The interval that is read, wider than the one on screen so that a small pan reads nothing.
    pub(super) wide: Span,
    /// The stretches of it whose prints are drawn.
    pub(super) prints: Coverage,
}

impl Want {
    /// What suits an interval. Which tapes are drawn by their prints depends on the scale alone, so
    /// that nothing changes under a pan.
    ///
    /// Args:
    ///     shown: The interval on screen.
    ///     held: The stretches the store holds prints of.
    ///     candles: The candles of the period.
    pub(super) fn of(shown: Span, held: &Coverage, candles: &PeriodCandles) -> Self {
        let span = span_ms(shown);
        let wide = (
            shown.0.saturating_sub(span / 2),
            shown.1.saturating_add(span / 2),
        );
        let is_read = |tape: &Span| {
            let of = span_ms(*tape);
            of >= span / PRINTS_SHARE && of.min(span) <= PRINTS_MOST_MS && span <= PRINTS_SPAN_MS
        };
        let readable = held.spans().iter().copied().filter(is_read);
        Self {
            tf_ms: candles.tf_for(shown),
            wide,
            prints: Coverage::from_spans(readable).clip(&Coverage::one(wide)),
        }
    }
}

/// What the chart was last fed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fed {
    pub(super) of: Want,
    /// Whether the prints were thinned to fit.
    pub(super) thinned: bool,
}

impl Fed {
    /// Whether what is on the chart still suits the interval on screen.
    pub(super) fn suits(&self, want: &Want, shown: Span) -> bool {
        let on_screen = |of: &Want| of.prints.clip(&Coverage::one(shown));
        self.of.tf_ms == want.tf_ms
            && on_screen(&self.of) == on_screen(want)
            && !(self.thinned && span_ms(self.of.wide) > span_ms(shown) * REFINE_FROM)
    }
}
