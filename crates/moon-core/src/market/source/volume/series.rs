//! A market's BOUGHT and SOLD turnover as an ordered series of one-second slots, as deep as the
//! retained history reaches — the data behind the chart's `candle_volume_sides` band.
//!
//! # Resolution
//!
//! Trades still in the ring land in the slot of their own second, so the live tail has the
//! per-print edges Moonbot's band shows (its `Auto` goes down to two seconds). Mini-candles are
//! five-second aggregates and land whole in the slot of their open, so history older than the
//! ring steps every five seconds — the finest the retained history can say.
//!
//! # Why not the track
//!
//! [`super::track::MarketTrack`] answers "how much over the last period" and keeps one hour in a
//! ring addressed by bucket id. The chart draws a WINDOW — any hour of the last day, at any bucket
//! width — so it needs the buckets in order, back to wherever the mini-candles end, and it needs
//! them summed over a ROLLING window at every step of the way. That is a sorted vector, not a
//! ring, and it is only ever walked over the window being drawn.
//!
//! # Seeding and advancing
//!
//! The same two sources in the same order as the track, and for the same reason: the retained
//! mini-candles are built from trades EVICTED from the trade ring, so the two never overlap. The
//! series is seeded once from every mini-candle and the trades newer than the newest of them, then
//! advanced from a cursor over the trade ring alone. Two things rebuild it from scratch rather
//! than leave a hole: a cursor that fell behind retention (a terminal busy for longer than the
//! ring holds) reports itself as `clipped`, and the rows it missed are now mini-candles; and the
//! core's chart ARCHIVE arriving, which prepends rows OLDER than any cursor — exactly the case
//! `MarketRevisions::archive` documents for every cursor-keeping consumer. A chart is usually
//! open before its archive lands, so without the second the band would stay "since connect"
//! for as long as the pane lived.
//!
//! # Units
//!
//! Quote turnover only. A mini-candle carries `price × quantity` and no quantity, so a
//! coin-denominated series would be unknown over most of its length; the chart band is monetary
//! either way, like the candle band beside it.

use super::prepare::HistoryKey;
use moonproto::MoonTime;
use moonproto::state::{MiniCandle, SeqRingCursor, SeqRingReader, TradeHistoryRow};

mod prepare;
pub(super) use prepare::SeriesCache;

/// Width of one native slot, milliseconds: a second, so a trade keeps its own second and a
/// two-second interval can be summed honestly. Mini-candles (five-second aggregates) fill one
/// slot in five.
pub const SIDE_BUCKET_MS: i64 = 1_000;

/// Most rows one advance folds in — the same bound the track uses, for the same reason.
const DRAIN_LIMIT: usize = 20_000;

/// Most slots a series keeps: three days of one-second slots if every second traded, well past
/// what the retained mini-candles reach. The seed cannot exceed it, and a pane left open for a
/// week would otherwise grow one slot per traded second for the whole session — an advance drops
/// the oldest past this, so a market costs at most ~12 MB (the vector's capacity doubles on the
/// push that crosses the cap and is never shrunk) however long it is watched.
const MAX_SLOTS: usize = 262_144;

/// One bucket of bought and sold turnover, in the market's quote currency.
///
/// What the chart uploads. For the live series this is one SAMPLE of the rolling sums: `tf_ms` is
/// the sample's screen span (the sampling step), not the window the sums cover — the window is the
/// band's configured interval, which the pane knows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SideVolumeBucket {
    /// Bucket opening time, unix milliseconds, aligned to `tf_ms`.
    pub t_open_ms: i64,
    /// Bucket width, milliseconds.
    pub tf_ms: i64,
    /// Bought over the bucket, quote currency.
    pub buy_quote: f32,
    /// Sold over the bucket, quote currency.
    pub sell_quote: f32,
}

/// One native slot, keyed by `floor(time / SIDE_BUCKET_MS)`: what was bought and sold, in quote
/// currency, over one second.
///
/// Public because a trade replay carries its split as these — summed from the venue's own prints
/// BEFORE the prints are thinned for drawing, since thinning keeps a few representative ticks
/// per bucket and drops the rest with their quantities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideSlot {
    /// `floor(time_ms / SIDE_BUCKET_MS)`.
    pub id: i64,
    /// Bought over the second, quote currency.
    pub buy: f64,
    /// Sold over the second, quote currency.
    pub sell: f64,
}

type Slot = SideSlot;

/// One market's ordered buckets and its place in the trade stream.
pub(super) struct SideSeries {
    /// Sorted by `id`, one slot per non-empty second.
    slots: Vec<Slot>,
    /// Next trade row to fold in.
    cursor: SeqRingCursor,
    /// Whether the slots have been filled at all.
    seeded: bool,
    /// Retained source identity the slots were seeded under; a different one is a rebuild.
    source_key: HistoryKey,
    /// Reusable drain buffer, so an advance that folds in forty trades allocates nothing.
    rows: Vec<TradeHistoryRow>,
}

impl SideSeries {
    /// An empty series, before it has been seeded.
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::new(),
            cursor: SeqRingCursor::default(),
            seeded: false,
            source_key: HistoryKey::default(),
            rows: Vec::new(),
        }
    }

    /// Bring the series up to date, seeding it first if this is its first read.
    ///
    /// Args:
    ///     trades: The market's raw trade ring, if it has one.
    ///     minis: Its five-second aggregates, if it has any.
    ///     source_key: Provider, client, catalog and archive identity; a change rebuilds the series.
    pub(super) fn advance(
        &mut self,
        trades: Option<&SeqRingReader<TradeHistoryRow>>,
        minis: Option<&SeqRingReader<MiniCandle>>,
        source_key: HistoryKey,
    ) {
        if !self.advance_live(trades, source_key) {
            self.slots.clear();
            self.source_key = source_key;
            self.seed(trades, minis);
        }
    }

    /// Fold a bounded live batch, returning false when a retained seed is needed off-thread.
    fn advance_live(
        &mut self,
        trades: Option<&SeqRingReader<TradeHistoryRow>>,
        source_key: HistoryKey,
    ) -> bool {
        if !self.seeded || self.source_key != source_key {
            return false;
        }
        let Some(reader) = trades else {
            return true;
        };
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        let meta = reader.drain_new_bounded(&mut self.cursor, DRAIN_LIMIT, &mut rows);
        if meta.clipped {
            // The ring moved past the cursor: the rows between are mini-candles now, and only a
            // rebuild sees them. Cheaper than a hole the band would draw as a quiet stretch.
            self.rows = rows;
            self.seeded = false;
            return false;
        }
        for row in &rows {
            self.add_trade(*row);
        }
        self.rows = rows;
        self.trim();
        true
    }

    /// Drop the oldest slots past [`MAX_SLOTS`]; see there.
    fn trim(&mut self) {
        let excess = self.slots.len().saturating_sub(MAX_SLOTS);
        if excess > 0 {
            self.slots.drain(..excess);
        }
    }

    /// Fill the slots for the first time; see the module docs for the order and why.
    fn seed(
        &mut self,
        trades: Option<&SeqRingReader<TradeHistoryRow>>,
        minis: Option<&SeqRingReader<MiniCandle>>,
    ) {
        self.seeded = true;
        let mut newest_mini = i64::MIN;
        if let Some(reader) = minis {
            let cursor = reader.cursor_from_oldest();
            let mut rows = Vec::new();
            reader.copy_from_cursor(cursor, reader.capacity().max(1), &mut rows);
            for row in rows {
                newest_mini = newest_mini.max(row.time.unix_millis());
                self.add_mini(row);
            }
        }
        let Some(reader) = trades else {
            return;
        };
        // The tail the aggregates do not cover. A mini-candle exists only because its trades were
        // evicted, so starting strictly after the newest one cannot count a trade twice.
        let mut cursor = match newest_mini > i64::MIN {
            true => reader.cursor_at_or_after_time(MoonTime::from_unix_millis(newest_mini + 1)),
            false => reader.cursor_from_oldest(),
        };
        let mut rows = std::mem::take(&mut self.rows);
        loop {
            rows.clear();
            let meta = reader.drain_new_bounded(&mut cursor, DRAIN_LIMIT, &mut rows);
            for row in &rows {
                self.add_trade(*row);
            }
            if meta.caught_up || meta.copied == 0 {
                break;
            }
        }
        self.rows = rows;
        self.cursor = cursor;
        self.trim();
    }

    /// Fold one trade into its slot.
    fn add_trade(&mut self, row: TradeHistoryRow) {
        let qty = f64::from(row.quantity());
        let value = f64::from(row.price) * qty;
        if !value.is_finite() || value <= 0.0 {
            return;
        }
        let id = row.time.unix_millis().div_euclid(SIDE_BUCKET_MS);
        let (buy, sell) = match row.is_buy() {
            true => (value, 0.0),
            false => (0.0, value),
        };
        self.add(id, buy, sell);
    }

    /// Fold one five-second aggregate into the slot of its open second.
    fn add_mini(&mut self, row: MiniCandle) {
        let id = row.time.unix_millis().div_euclid(SIDE_BUCKET_MS);
        let buy = f64::from(row.buy_vol);
        let sell = f64::from(row.sell_vol);
        self.add(
            id,
            if buy.is_finite() { buy.max(0.0) } else { 0.0 },
            if sell.is_finite() { sell.max(0.0) } else { 0.0 },
        );
    }

    /// Add to the slot for `id`, creating it in order.
    ///
    /// Rows arrive in time order almost always, so the common case is the last slot or a new one
    /// after it; an out-of-order row pays a binary search rather than corrupting the order.
    fn add(&mut self, id: i64, buy: f64, sell: f64) {
        match self.slots.last_mut() {
            Some(last) if last.id == id => {
                last.buy += buy;
                last.sell += sell;
            }
            Some(last) if last.id < id => self.slots.push(Slot { id, buy, sell }),
            None => self.slots.push(Slot { id, buy, sell }),
            Some(_) => match self.slots.binary_search_by_key(&id, |s| s.id) {
                Ok(ix) => {
                    self.slots[ix].buy += buy;
                    self.slots[ix].sell += sell;
                }
                Err(ix) => self.slots.insert(ix, Slot { id, buy, sell }),
            },
        }
    }

    /// Sample the ROLLING sums over `[from_ms, to_ms]`: at every `step_ms` the turnover of each
    /// side over the `tf_ms` that ended there.
    ///
    /// This is what Moonbot's `Vol` draws — "the volume at each moment is the total over the
    /// interval" — and it is why its band is a continuous hill rather than a row of columns: a
    /// print stays in the picture for a whole interval after it happened, and a thin market
    /// reads as plateaus instead of lone bars. See [`rolling_slots`] for the sampling contract.
    ///
    /// Args:
    ///     tf_ms: Rolling window length, milliseconds; below the native width reads as native.
    ///     step_ms: Sample spacing, milliseconds — a multiple of the native width, at most one
    ///         sample per screen pixel; below the native width reads as native.
    ///     from_ms: Lower bound on sample open time; the first sample is aligned down to a whole
    ///         step and may therefore open up to one step before it.
    ///     to_ms: Inclusive upper bound on sample open time.
    ///     out: Reused buffer; cleared first.
    pub(super) fn rolling_into(
        &self,
        tf_ms: i64,
        step_ms: i64,
        from_ms: i64,
        to_ms: i64,
        out: &mut Vec<SideVolumeBucket>,
    ) {
        rolling_slots(&self.slots, tf_ms, step_ms, from_ms, to_ms, out);
    }
}

/// Round a width up to a whole number of native slots, never below one.
fn native_multiple(ms: i64) -> i64 {
    let n = (ms.max(1) + SIDE_BUCKET_MS - 1) / SIDE_BUCKET_MS;
    n.max(1) * SIDE_BUCKET_MS
}

/// The sampling behind [`SideSeries::rolling_into`], on a bare slot slice so it can be tested.
///
/// A sample opening at `t` covers the screen span `[t, t + step)` and carries the sums over the
/// slots opening in `[t + step - tf, t + step)` — the window that ENDS where the sample ends, so
/// the picture at a pixel is what traded in the interval up to that pixel. Only samples with
/// something in them are emitted: a stretch quiet for longer than the window costs nothing.
///
/// Two pointers walk the sorted slots once, so the cost is the samples plus the slots inside the
/// range, never the whole series.
fn rolling_slots(
    slots: &[Slot],
    tf_ms: i64,
    step_ms: i64,
    from_ms: i64,
    to_ms: i64,
    out: &mut Vec<SideVolumeBucket>,
) {
    out.clear();
    if from_ms > to_ms {
        return;
    }
    let step = native_multiple(step_ms);
    // Never narrower than the step: a window shorter than the gap between samples would leave
    // prints between two windows in no sample at all — dropped, not undersampled. A far zoom
    // therefore reads each sample as the total over its own step, which is the honest picture.
    let tf = native_multiple(tf_ms).max(step);
    let first = from_ms.div_euclid(step) * step;
    // Slots at or after the first window's start; everything older never enters a window.
    let window_start = first + step - tf;
    let mut lo = slots.partition_point(|s| s.id * SIDE_BUCKET_MS < window_start);
    let mut hi = lo;
    let (mut buy, mut sell) = (0.0f64, 0.0f64);
    let mut t = first;
    while t <= to_ms {
        let end = t + step;
        // Take in the slots that entered the window, drop the ones that left it.
        while hi < slots.len() && slots[hi].id * SIDE_BUCKET_MS < end {
            buy += slots[hi].buy;
            sell += slots[hi].sell;
            hi += 1;
        }
        while lo < hi && slots[lo].id * SIDE_BUCKET_MS < end - tf {
            buy -= slots[lo].buy;
            sell -= slots[lo].sell;
            lo += 1;
        }
        // A window that emptied out leaves rounding dust behind the subtractions; clear it so
        // an empty sample is empty and a run of them uploads nothing.
        if lo == hi {
            buy = 0.0;
            sell = 0.0;
        }
        if buy > 0.0 || sell > 0.0 {
            out.push(SideVolumeBucket {
                t_open_ms: t,
                tf_ms: step,
                buy_quote: buy.max(0.0) as f32,
                sell_quote: sell.max(0.0) as f32,
            });
        }
        t = end;
    }
}

/// A bench's stand-in for the split: each candle's turnover divided by its direction, spread
/// evenly over the candle's seconds, then sampled exactly as the live series is.
///
/// The fixture holds candles and no trade history, so it has no sides to serve. This gives the
/// band something to draw on the bench — a rising bar leans to buying, a falling one to selling —
/// and is NOT a measurement: `docs-internal/FIXTURES.md` lists it among what the bench makes up.
/// Spread rather than lumped at the candle's open so a rolling interval narrower than a candle
/// still reads as a continuous hill, the way live slots do.
pub fn synthetic_sides(
    candles: &[crate::market::ChartCandle],
    tf_ms: i64,
    step_ms: i64,
    from_ms: i64,
    to_ms: i64,
) -> Vec<SideVolumeBucket> {
    let mut slots: Vec<Slot> = Vec::new();
    push_candle_slots(&mut slots, candles, &[], 60_000, SIDE_BUCKET_MS);
    finish_slots(slots, tf_ms, step_ms, from_ms, to_ms)
}

/// The per-second split of a run of prints: every tick's `price × qty` into the slot of its
/// second, by side, sorted and merged.
///
/// This is what a trade replay keeps of its ticks' VOLUME, and it is taken from the raw run —
/// before `fit_ticks` thins the prints for drawing, which keeps a few representative ticks per
/// bucket and drops the rest with their quantities. Summed from the thinned run instead, the
/// band collapsed exactly where the ticks were.
///
/// Args:
///     ticks: The prints, any order, their quantities in coins.
///
/// Returns:
///     The slots ascending by id, one per second that traded.
pub fn side_slots_of_ticks(ticks: &[crate::feed::Tick]) -> Vec<SideSlot> {
    let mut slots: Vec<Slot> = Vec::with_capacity(ticks.len().min(4096));
    for tick in ticks {
        let value = f64::from(tick.price) * f64::from(tick.qty);
        if !value.is_finite() || value <= 0.0 || !tick.time_ms.is_finite() {
            continue;
        }
        let id = (tick.time_ms as i64).div_euclid(SIDE_BUCKET_MS);
        let (buy, sell) = match tick.side {
            crate::feed::Side::Buy => (value, 0.0),
            crate::feed::Side::Sell => (0.0, value),
        };
        slots.push(Slot { id, buy, sell });
    }
    merge_slots(&mut slots);
    slots
}

/// Merge slot runs summed separately — one per print source of a replay — into one ascending run,
/// same-second slots added together.
///
/// Args:
///     slots: Any number of runs concatenated, any order.
///
/// Returns:
///     One run ascending by id, one slot per second.
pub fn merge_side_slots(mut slots: Vec<SideSlot>) -> Vec<SideSlot> {
    merge_slots(&mut slots);
    slots
}

/// The split of a trade REPLAY: the real sides where the replay holds ticks, the candle turnover
/// leaned by direction everywhere else — the same seam the live series has where its trade
/// history runs out and the candle half takes over.
///
/// The tick slots are the venue's own prints with a side each ([`side_slots_of_ticks`]), so
/// inside `covered` the band is a measurement; outside it the bars are what the replay has, and
/// they are made up into sides exactly as [`synthetic_sides`] makes them up for the bench. The
/// seam is drawn PER SECOND, not per bar: `covered` is the tick walk's own span, whose ends are
/// the fetch window's millisecond-exact stamps and never a minute boundary, so a bar straddling
/// an end gives the band only the seconds of it the ticks do not — the covered seconds already
/// hold the real prints, and adding the bar's share on top would inflate exactly the minutes
/// around the entry and the exit. The one second an end falls inside is taken from both — its
/// prints and the bar's sixtieth — since a second is the finest slot there is; that is one slot at
/// each end, not a minute. A bar longer than a minute is laid in slots of several seconds, and the
/// seam is as coarse as they are.
///
/// Args:
///     tick_slots: The replay's prints per second, from [`side_slots_of_ticks`].
///     covered: The inclusive spans the ticks are exhaustive over, disjoint; empty for no ticks
///         at all.
///     candles: The replay's bars, ascending.
///     bar_ms: How long each of them is: a minute, or more on a chart of a long period.
///     tf_ms: Rolling window, milliseconds.
///     step_ms: Sample spacing, milliseconds.
///     from_ms: First sample open, unix milliseconds.
///     to_ms: Last sample open, unix milliseconds.
///
/// Returns:
///     The samples, exactly as the live series emits them.
pub fn replay_sides(
    tick_slots: &[SideSlot],
    covered: &[(i64, i64)],
    candles: &[crate::market::ChartCandle],
    bar_ms: i64,
    tf_ms: i64,
    step_ms: i64,
    from_ms: i64,
    to_ms: i64,
) -> Vec<SideVolumeBucket> {
    let mut slots: Vec<Slot> = tick_slots.to_vec();
    // Only the bars a sample can reach: a chart of a month holds them all.
    let reach = tf_ms.max(step_ms).max(bar_ms);
    let (from, to) = (
        from_ms.saturating_sub(reach * 2),
        to_ms.saturating_add(reach),
    );
    let lo = candles.partition_point(|c| (c.t_open_ms as i64) < from);
    let hi = candles.partition_point(|c| (c.t_open_ms as i64) <= to);
    push_candle_slots(
        &mut slots,
        &candles[lo..hi.max(lo)],
        covered,
        bar_ms,
        // A tenth of the window at most, or a slot more or less in it would show.
        tf_ms.max(step_ms) / 10,
    );
    finish_slots(slots, tf_ms, step_ms, from_ms, to_ms)
}

/// Whether the one-second slot `id` (`floor(time / SIDE_BUCKET_MS)`) lies wholly inside
/// `[lo, hi]`, both in unix milliseconds.
fn slot_inside_span(id: i64, lo: i64, hi: i64) -> bool {
    let open = id * SIDE_BUCKET_MS;
    open >= lo && open + SIDE_BUCKET_MS - 1 <= hi
}

/// Spread each candle's turnover over its seconds, leaned by its direction, skipping seconds
/// already answered by exhaustive tick coverage.
///
/// Args:
///     slots: Where the slots go, unsorted.
///     candles: The bars.
///     covered: Inclusive spans that hold the real prints.
///     bar_ms: How long a bar is.
///     grain_ms: The coarsest slot a bar longer than a minute may be spread in.
fn push_candle_slots(
    slots: &mut Vec<Slot>,
    candles: &[crate::market::ChartCandle],
    covered: &[(i64, i64)],
    bar_ms: i64,
    grain_ms: i64,
) {
    let parts = (bar_ms / SIDE_BUCKET_MS).max(1);
    let stride = match bar_ms > 60_000 {
        true => (grain_ms / SIDE_BUCKET_MS).clamp(1, parts),
        false => 1,
    };
    for c in candles {
        if !(c.quote_volume.is_finite() && c.quote_volume > 0.0 && c.t_open_ms.is_finite()) {
            continue;
        }
        // The bar, spread over its slots. The share is per SECOND, so a bar of which
        // only some seconds are taken contributes only those seconds' share — never the whole
        // minute squeezed into the remainder.
        let first = (c.t_open_ms as i64).div_euclid(SIDE_BUCKET_MS);
        let end = first + parts;
        // A span covering both endpoints also covers every slot between them.
        if covered
            .iter()
            .any(|&(lo, hi)| slot_inside_span(first, lo, hi) && slot_inside_span(end - 1, lo, hi))
        {
            continue;
        }
        let buy_share: f64 = if c.close >= c.open { 0.62 } else { 0.38 };
        let total = f64::from(c.quote_volume) / parts as f64;
        for from in (first..end).step_by(stride as usize) {
            let wide = stride.min(end - from);
            // A slot that stands for several seconds speaks for its middle one.
            let id = from + wide / 2;
            if covered.iter().any(|&(lo, hi)| slot_inside_span(id, lo, hi)) {
                continue;
            }
            slots.push(Slot {
                id,
                buy: total * wide as f64 * buy_share,
                sell: total * wide as f64 * (1.0 - buy_share),
            });
        }
    }
}

/// Sort unordered slots and merge the ones of one second.
fn merge_slots(slots: &mut Vec<Slot>) {
    slots.sort_by_key(|s| s.id);
    slots.dedup_by(|b, a| {
        if a.id == b.id {
            a.buy += b.buy;
            a.sell += b.sell;
            true
        } else {
            false
        }
    });
}

/// Sort and merge unordered slots, then sample them as the live series is sampled.
fn finish_slots(
    mut slots: Vec<Slot>,
    tf_ms: i64,
    step_ms: i64,
    from_ms: i64,
    to_ms: i64,
) -> Vec<SideVolumeBucket> {
    merge_slots(&mut slots);
    let mut out = Vec::new();
    rolling_slots(&slots, tf_ms, step_ms, from_ms, to_ms, &mut out);
    out
}

#[cfg(test)]
mod tests;
