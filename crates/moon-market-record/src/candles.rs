//! Candle rows and the bucket arithmetic shared by history readers and recorders.

use moon_tape_model::tape::Tick;

/// One chart candle whose timestamp is the bucket's Unix opening time in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChartCandle {
    pub t_open_ms: f64,
    pub open: f32,
    pub high: f32,
    pub low: f32,
    pub close: f32,
    /// Trade volume in the bucket, denominated in the base currency.
    ///
    /// May be an ESTIMATE rather than a wire figure: the core's deep-history and 5-minute ring rows
    /// carry their volume in quote money (`crate::venue::deep_volume_is_quote`), and
    /// [`split_wire_volume`] derives this field from it the same way [`estimate_quote_volume`]
    /// derives `quote_volume` from a base figure on other sources.
    pub volume: f32,
    /// Turnover in the bucket, denominated in the quote currency.
    ///
    /// Carried as DATA rather than computed at render time, because `volume * price` uses the
    /// CURRENT price and is wrong for every historical bar. This is a source-ingestion contract:
    /// downstream readers carry or sum this field but never derive it from `volume` and a current
    /// price. `0.0` means "nothing traded, or this source does not know". Where a source reports
    /// base volume, this is an ESTIMATE produced by [`estimate_quote_volume`]; where a core row
    /// already carries turnover on the wire, this is that figure passed through unchanged — see
    /// [`split_wire_volume`], which decides per-row which of the two happened.
    pub quote_volume: f32,
}

/// Whether five wire-derived values are all finite and non-negative.
///
/// The single guard shared by [`estimate_quote_volume`], [`estimate_base_volume`] and
/// [`split_wire_volume`]'s quote branch, so what counts as a valid input cannot drift between the
/// three: a real price or a real volume/turnover figure is never negative, and a raw persisted or
/// wire-sourced `f32` cannot otherwise be assumed finite.
fn finite_non_negative(a: f32, b: f32, c: f32, d: f32, e: f32) -> bool {
    a.is_finite()
        && b.is_finite()
        && c.is_finite()
        && d.is_finite()
        && e.is_finite()
        && a >= 0.0
        && b >= 0.0
        && c >= 0.0
        && d >= 0.0
        && e >= 0.0
}

/// Estimates a bucket's quote-currency turnover from its OHLC and base volume, for sources that
/// report no turnover of their own.
///
/// Returns `volume * ((open + high + low + close) * 0.25)` (OHLC4, averaged before multiplying so
/// the result cannot overflow to infinity ahead of that averaging), or `0.0` when any input is
/// negative, any input is non-finite, or the computed result itself is not finite.
///
/// True turnover is `volume * vwap` with `vwap` somewhere in `[low, high]`. OHLC4 itself lies in
/// `[low + (high - low) / 4, high - (high - low) / 4]`, so the estimate's worst-case error is
/// `|err| <= 0.75 * (high - low) * volume` — a quarter of the `(high - low) * volume` bound a
/// `close`-based estimate would carry.
///
/// OHLC4 is also chosen for RANGE-ONLY rows, where `open == high` and `close == low` and
/// [`orient_range_rows`] may later swap them: OHLC4 collapses to `(high + low) / 2` on those rows
/// and is invariant under that swap, whereas `close` would pick a different extreme each time.
///
/// # Args
/// * `volume` - base-currency volume for the bucket; rejected if negative.
/// * `open`, `high`, `low`, `close` - the bucket's OHLC; each rejected if negative, since a real
///   price is never negative and `unpack_rows_v1` calls this on raw persisted bytes with no
///   upstream validation of its own.
///
/// # Returns
/// The estimated quote-currency turnover, or `0.0` when any input is invalid or the result would
/// not be finite.
pub fn estimate_quote_volume(volume: f32, open: f32, high: f32, low: f32, close: f32) -> f32 {
    if !finite_non_negative(volume, open, high, low, close) {
        return 0.0;
    }
    let estimate = volume * ((open + high + low + close) * 0.25);
    if estimate.is_finite() { estimate } else { 0.0 }
}

/// Estimates a bucket's base-currency volume from its OHLC and quote-currency turnover, for
/// sources whose wire `volume` is already quote money. The inverse of [`estimate_quote_volume`]:
/// `quote / OHLC4`.
///
/// Shares [`estimate_quote_volume`]'s guard via [`finite_non_negative`], plus the
/// division-specific `<= 0.0` check on OHLC4, so the two functions cannot drift apart on what
/// counts as a valid input.
///
/// On a REINTERPRETED legacy v1 row (`crate::kline::cache::legacy_volume_is_quote`) this
/// is the function that turns the stored `volume` slot from quote into base, and it hard-zeroes
/// whenever OHLC4 is `<= 0` — a zeroing path `ChartCandle::volume` never had before this task,
/// since nothing previously computed the base field, only `quote_volume`. Left unguarded on
/// purpose rather than special-cased: `volume` itself is not a rendered field (nothing displays
/// it — the band reads `quote_volume`), and `crate::kline::cache::upsert_one`'s write-time `high > 0`
/// filter already excludes the all-zero-OHLC case for anything this cache itself wrote, so the
/// zeroing path is reachable only on already-malformed persisted bytes it did not write.
///
/// # Args
/// * `quote` - quote-currency turnover for the bucket; rejected if negative.
/// * `open`, `high`, `low`, `close` - the bucket's OHLC; each rejected if negative.
///
/// # Returns
/// The estimated base-currency volume, or `0.0` when any input is invalid, when OHLC4 is `<= 0`,
/// or when the result would not be finite.
pub(crate) fn estimate_base_volume(quote: f32, open: f32, high: f32, low: f32, close: f32) -> f32 {
    if !finite_non_negative(quote, open, high, low, close) {
        return 0.0;
    }
    let ohlc4 = (open + high + low + close) * 0.25;
    if ohlc4 <= 0.0 {
        return 0.0;
    }
    let estimate = quote / ohlc4;
    if estimate.is_finite() { estimate } else { 0.0 }
}

/// Splits a source's single wire `volume` figure into `(base, quote)`, given whether that figure
/// is already quote money.
///
/// The one place that decides which of a row's two `ChartCandle` volume fields is the wire figure
/// and which is the OHLC4 estimate — see the field docs on [`ChartCandle::volume`] and
/// [`ChartCandle::quote_volume`]. Pure arithmetic: this module stays venue- and
/// moonproto-agnostic, so callers that know a row's venue (`crate::venue`) decide
/// `volume_is_quote` themselves and pass it in.
///
/// `quote_volume`'s finite-and-non-negative invariant is preserved on BOTH branches, because
/// `crate::market::source::history` writes it straight into the kline cache and
/// `moon-chart`'s volume band (`volume_bars.rs`) sums it into a scale figure that a single
/// `+Infinity` would poison. On the `false` branch that invariant already came from
/// [`estimate_quote_volume`]'s own guard; on the `true` branch — where `volume` IS the wire
/// figure returned verbatim as `quote_volume` — it is enforced HERE via [`finite_non_negative`],
/// because nothing downstream re-validates a value that looks like it was already computed.
///
/// # Args
/// * `volume` - the wire figure as the source reported it.
/// * `open`, `high`, `low`, `close` - the bucket's OHLC.
/// * `volume_is_quote` - `true` when `volume` is quote-currency turnover, `false` when it is
///   base-currency volume.
///
/// # Returns
/// `(base, quote)`: when `volume_is_quote` is `true` and every input is finite and non-negative,
/// `(estimate_base_volume(volume, ..), volume)`; when `true` and an input fails that guard,
/// `(0.0, 0.0)`; when `false`, `(volume, estimate_quote_volume(volume, ..))`.
#[doc(hidden)]
pub fn split_wire_volume(
    volume: f32,
    open: f32,
    high: f32,
    low: f32,
    close: f32,
    volume_is_quote: bool,
) -> (f32, f32) {
    if volume_is_quote {
        if !finite_non_negative(volume, open, high, low, close) {
            return (0.0, 0.0);
        }
        (estimate_base_volume(volume, open, high, low, close), volume)
    } else {
        (
            volume,
            estimate_quote_volume(volume, open, high, low, close),
        )
    }
}

/// Returns the timeframe bucket start for a timestamp, floored on the Unix-epoch grid.
pub fn bucket_open_ms(time_ms: f64, tf_ms: i64) -> f64 {
    let tf = tf_ms.max(1) as f64;
    (time_ms / tf).floor() * tf
}

/// Returns the first bucket that a source starting at `oldest_ms` covers in FULL.
///
/// A bucket the source only partly covers is not the same fact as an empty one, and the kline
/// cache cannot tell them apart afterwards: its merge is last-writer-wins per timestamp, so a
/// half-covered bucket silently REPLACES a complete row an earlier session stored. Callers use
/// this to drop the leading partial bucket rather than publishing it.
///
/// An `oldest_ms` already sitting exactly on a boundary starts a complete bucket and is returned
/// unchanged; anything inside a bucket rounds up to the next one.
pub fn first_full_bucket_ms(oldest_ms: f64, tf_ms: i64) -> i64 {
    let tf = tf_ms.max(1);
    let oldest = oldest_ms as i64;
    let floor = oldest.div_euclid(tf) * tf;
    if floor == oldest { floor } else { floor + tf }
}

/// Returns the native CoinCard-history timeframe in minutes for a series timeframe.
///
/// Exact history exists for 1/5/30/60/240/1440 minutes. Sub-minute timeframes have no
/// base and use only trades; every other timeframe is resampled from 5-minute history.
pub fn deep_kind_min_for_tf(tf_min: u32) -> u32 {
    match tf_min {
        1 => 1,
        30 => 30,
        60 => 60,
        240 => 240,
        1440 => 1440,
        _ => 5,
    }
}

/// Orients range-only candles whose real open and close values are unavailable.
///
/// Measurements show that the core's bulk 5-minute snapshot carries ONLY high/low,
/// encoded as `open == high` and `close == low`. Without real open/close values, bodies
/// would always appear bearish and wickless. Until CoinCard history with real OHLC
/// arrives, orient these rows relative to the previous midpoint: rows whose midpoint is
/// non-decreasing, including a tie, become `open = low, close = high`, while decreasing
/// rows remain unchanged.
pub fn orient_range_rows(rows: &mut [ChartCandle]) {
    let mut prev_mid: Option<f32> = None;
    for c in rows.iter_mut() {
        let mid = (c.high + c.low) * 0.5;
        if c.open == c.high && c.close == c.low {
            if let Some(pm) = prev_mid {
                if mid >= pm {
                    c.open = c.low;
                    c.close = c.high;
                }
            }
        }
        prev_mid = Some(mid);
    }
}

/// Normalizes server-candle OHLC values with a potentially swapped wire order.
///
/// Detects `(high, low, open, close)` stored in `(open, close, high, low)` fields by the
/// valid-candle invariant `h ≥ max(o,c) && l ≤ min(o,c)`, and swaps ONLY rows that violate
/// it. Correct CoinCard-history and sealed live rows pass through unchanged.
pub fn normalize_ohlc(o: f32, h: f32, l: f32, c: f32) -> (f32, f32, f32, f32) {
    if h >= o.max(c) && l <= o.min(c) {
        return (o, h, l, c); // The candle is already valid.
    }
    if o >= h.max(l) && c <= h.min(l) {
        // The (o,c,h,l) fields contain (high,low,open,close): real o=h, h=o, l=c, c=l.
        return (h, o, c, l);
    }
    // For unrecognized garbage, span the range across all four values and preserve o/c.
    let hi = o.max(c).max(h).max(l);
    let lo = o.min(c).min(h).min(l);
    (o, hi, lo, c)
}

/// Aggregates trades into candles of any timeframe.
///
/// Trades are nearly time-sorted. Late UDP resend rows may enter an OLD bucket, whose
/// high, low, and volume are updated without refining time-based open/close values: the
/// difference is visually negligible and the ring does not preserve exact ordering.
/// Empty buckets are omitted, producing a sparse series like the trade stream itself.
pub fn aggregate_trades(trades: &[Tick], tf_ms: i64, out: &mut Vec<ChartCandle>) {
    out.clear();
    for trade in trades {
        aggregate_trade(trade, tf_ms, out);
    }
}

/// Fold one trade into an ascending sparse candle series.
#[doc(hidden)]
pub fn aggregate_trade(trade: &Tick, tf_ms: i64, out: &mut Vec<ChartCandle>) {
    if !(trade.price.is_finite() && trade.price > 0.0) {
        return;
    }
    let open_ms = bucket_open_ms(trade.time_ms, tf_ms);
    match out.last_mut() {
        Some(last) if last.t_open_ms == open_ms => {
            last.high = last.high.max(trade.price);
            last.low = last.low.min(trade.price);
            last.close = trade.price;
            last.volume += trade.qty.max(0.0);
            last.quote_volume += trade.price * trade.qty.max(0.0);
        }
        Some(last) if open_ms > last.t_open_ms => {
            out.push(candle_from_tick(open_ms, trade));
        }
        None => out.push(candle_from_tick(open_ms, trade)),
        _ => {
            if let Some(c) = out.iter_mut().rev().find(|c| c.t_open_ms == open_ms) {
                c.high = c.high.max(trade.price);
                c.low = c.low.min(trade.price);
                c.volume += trade.qty.max(0.0);
                c.quote_volume += trade.price * trade.qty.max(0.0);
            } else if open_ms > out[0].t_open_ms {
                let at = out.partition_point(|c| c.t_open_ms < open_ms);
                out.insert(at, candle_from_tick(open_ms, trade));
            }
            // Ignore a trade older than the entire series because its window has moved on.
        }
    }
}

/// Thins a tick run to at most four REAL points per bucket, never inventing one.
///
/// A candle can fabricate an OHLC body because nobody reads its open/close as "a trade happened
/// at that exact instant" — a chart POINT is read exactly that way, so a bucket-mid point with no
/// matching trade would be a lie about when the market moved. Keeping the first, highest, lowest
/// and last real tick per bucket instead preserves the shape a candle would draw (open/high/low/
/// close) while every emitted point stays a value that actually traded.
///
/// Args:
///     ticks: Ascending by time (the caller sorts).
///     bucket_ms: Bucket width; `<= 0` emits the input unchanged — there is nothing to thin to.
///     out: Cleared first, then filled ascending, the same discipline [`aggregate_trades`] uses.
#[doc(hidden)]
pub fn thin_ticks(ticks: &[Tick], bucket_ms: i64, out: &mut Vec<Tick>) {
    out.clear();
    if bucket_ms <= 0 {
        out.extend_from_slice(ticks);
        return;
    }
    let mut open_ms: Option<f64> = None;
    // Indices into `ticks` for the four roles of the bucket currently being collected.
    let mut first_i = 0usize;
    let mut last_i = 0usize;
    let mut high_i = 0usize;
    let mut low_i = 0usize;
    // Emits one bucket's up-to-four representative ticks, ascending, each index kept once — a
    // quiet bucket with a single trade collapses all four roles onto the same index.
    let flush =
        |first_i: usize, high_i: usize, low_i: usize, last_i: usize, out: &mut Vec<Tick>| {
            let mut idx = [first_i, high_i, low_i, last_i];
            idx.sort_unstable();
            let mut prev: Option<usize> = None;
            for i in idx {
                if prev != Some(i) {
                    out.push(ticks[i]);
                    prev = Some(i);
                }
            }
        };

    for (i, t) in ticks.iter().enumerate() {
        let this_open = bucket_open_ms(t.time_ms, bucket_ms);
        match open_ms {
            Some(open) if open == this_open => {
                last_i = i;
                if t.price > ticks[high_i].price {
                    high_i = i;
                }
                if t.price < ticks[low_i].price {
                    low_i = i;
                }
            }
            _ => {
                if open_ms.is_some() {
                    flush(first_i, high_i, low_i, last_i, out);
                }
                open_ms = Some(this_open);
                first_i = i;
                last_i = i;
                high_i = i;
                low_i = i;
            }
        }
    }
    if open_ms.is_some() {
        flush(first_i, high_i, low_i, last_i, out);
    }
}

#[doc(hidden)]
pub fn candle_from_tick(open_ms: f64, t: &Tick) -> ChartCandle {
    ChartCandle {
        t_open_ms: open_ms,
        open: t.price,
        high: t.price,
        low: t.price,
        close: t.price,
        volume: t.qty.max(0.0),
        quote_volume: t.price * t.qty.max(0.0),
    }
}

/// Resamples time-sorted candles into a larger timeframe, such as 5 to 15 minutes.
///
/// Divisibility is not enforced; a non-multiple timeframe simply uses its floored grid.
pub fn resample(rows: &[ChartCandle], tf_ms: i64, out: &mut Vec<ChartCandle>) {
    out.clear();
    for r in rows {
        let open_ms = bucket_open_ms(r.t_open_ms, tf_ms);
        match out.last_mut() {
            Some(last) if last.t_open_ms == open_ms => {
                last.high = last.high.max(r.high);
                last.low = last.low.min(r.low);
                last.close = r.close;
                last.volume += r.volume;
                last.quote_volume += r.quote_volume;
            }
            _ => out.push(ChartCandle {
                t_open_ms: open_ms,
                ..*r
            }),
        }
    }
}

/// One base source offered to [`merge_bases`]: rows sorted by `t_open_ms`, aggregated at `tf_ms`.
///
/// Not a [`CoarseLayer`], though it looks like one: a layer is drawn at its own width into holes
/// and the FIRST layer offered wins, while a part is resampled into the series and the LAST part
/// offered wins. Extending one merge by analogy with the other's order inverts the result.
pub struct BasePart<'a> {
    pub rows: &'a [ChartCandle],
    pub tf_ms: i64,
}

/// Merges the base sources of one series into its timeframe, later parts winning a bucket.
///
/// Every part is resampled to `tf_ms` and merged by bucket key; a part whose timeframe is coarser
/// than or does not divide the target — a 5-minute snapshot under a 1-minute series — contributes
/// nothing. The caller lists the parts in ASCENDING priority, and that order is the whole
/// contract: the range-only 5-minute snapshot first, then every cached kind finer than the native
/// one (finest first, so a coarser exchange row overrides a bucket assembled from finer ones), then
/// the native cached kind, then the live deep history.
///
/// The finer kinds are what fills a HOLEY native kind. A 5-minute chart whose kind-5 cache covers
/// a fifth of its window used to draw the rest from the snapshot, whose rows carry only high and
/// low and so render as bodies without wicks — while the kind-1 rows the 1-minute chart had
/// written back covered nearly all of the same hours. A bucket resampled from fewer than a whole
/// period of finer rows is taken as it is: it is still an exchange candle for the part it covers,
/// which is more than the snapshot has, and the exchange's own coarse row overrides it the moment
/// it lands in the cache.
///
/// The result is ascending by `t_open_ms as i64`, with one candle per key; the last row with
/// that key is kept.
pub fn merge_bases(tf_ms: i64, parts: &[BasePart<'_>], out: &mut Vec<ChartCandle>) {
    out.clear();
    let mut scratch: Vec<ChartCandle> = Vec::new();
    for part in parts {
        if part.rows.is_empty() || part.tf_ms <= 0 || tf_ms < part.tf_ms || tf_ms % part.tf_ms != 0
        {
            continue;
        }
        resample(part.rows, tf_ms, &mut scratch);
        out.append(&mut scratch);
    }
    out.sort_by_key(|c| c.t_open_ms as i64);
    // The later element is passed first, and a true result drops it. Copy it into the retained
    // slot first so the last row with this key survives.
    out.dedup_by(|later, earlier| {
        if (later.t_open_ms as i64) != (earlier.t_open_ms as i64) {
            return false;
        }
        *earlier = *later;
        true
    });
}

/// The bucket opens (in `tf_ms`) that a [`merge_bases`] of `parts` takes from `parts[0]` alone —
/// buckets the first part fills and no later part has — ascending, written into `out`.
///
/// What the history layer needs to say WHICH candles of a merged series are the core's range-only
/// 5-minute ring (the first, lowest-priority part): their high and low are real, their open and
/// close only oriented for display, and a reader that decides by a close must not read them. The
/// answer is by source, never by a candle's shape, and is exact: a bucket a cached or deep row
/// overrides is not in it. A part is skipped exactly as `merge_bases` skips it. Cost
/// O(rows log rows).
pub fn first_part_only_keys(tf_ms: i64, parts: &[BasePart<'_>], out: &mut Vec<i64>) {
    out.clear();
    let usable = |part: &BasePart<'_>| {
        !part.rows.is_empty() && part.tf_ms > 0 && tf_ms >= part.tf_ms && tf_ms % part.tf_ms == 0
    };
    let Some(first) = parts.first().filter(|p| usable(p)) else {
        return;
    };
    let mut scratch: Vec<ChartCandle> = Vec::new();
    resample(first.rows, tf_ms, &mut scratch);
    out.extend(scratch.iter().map(|c| c.t_open_ms as i64));
    out.sort_unstable();
    out.dedup();
    let mut later: Vec<i64> = Vec::new();
    for part in parts[1..].iter().filter(|p| usable(p)) {
        resample(part.rows, tf_ms, &mut scratch);
        later.extend(scratch.iter().map(|c| c.t_open_ms as i64));
    }
    later.sort_unstable();
    out.retain(|k| later.binary_search(k).is_err());
}

/// Whether time-sorted `rows` aggregated at `tf_ms` leave a hole in `from_ms..to_ms`.
///
/// A hole is a missing bucket before the first row, between two consecutive rows, or after the
/// last row — "missing" meaning more than one bucket short of the edge, so the partial bucket at
/// either end is not one. The tail counts, unlike in the host chart composition: a native cache that
/// ends where the previous session did is exactly the stretch the finer kinds may cover when
/// another window has since fetched them. An empty set is one hole. This is the gate on reading
/// the finer cached kinds: a native kind without holes has nothing for them to fill.
pub fn has_holes(rows: &[ChartCandle], tf_ms: i64, from_ms: i64, to_ms: i64) -> bool {
    let tf = tf_ms.max(1) as f64;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return true;
    };
    if first.t_open_ms - from_ms as f64 > tf || to_ms as f64 - (last.t_open_ms + tf) > tf {
        return true;
    }
    rows.windows(2)
        .any(|w| w[1].t_open_ms - w[0].t_open_ms > tf)
}

#[cfg(test)]
mod tests;
