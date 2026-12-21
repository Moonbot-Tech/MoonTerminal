//! A private cursor over the same retained trades the main chart reads.

use std::collections::BTreeMap;

use moon_core::market::{ChartHistoryBuffers, ChartHistoryCursor, MarketDataSource};

use super::LineKey;

#[cfg(test)]
mod tests;

/// Two hours of trade time, in milliseconds.
const WINDOW: i64 = 7_200_000;
/// Keep both extremes within each five seconds, even for a very busy tape.
const BUCKET: i64 = 5_000;

/// Price samples keep their time so a brief spike and an irregular gap stay visible.
pub(super) type Sample = (i64, f32);

/// The oldest, lowest, highest and newest trades in a short interval.
struct Range {
    first: Sample,
    low: Sample,
    high: Sample,
    last: Sample,
}

impl Range {
    /// Preserve chronological endpoints even for a late resend.
    fn push(&mut self, sample: Sample) {
        if sample.0 < self.first.0 {
            self.first = sample;
        }
        if sample.0 >= self.last.0 {
            self.last = sample;
        }
        if sample.1 < self.low.1 {
            self.low = sample;
        }
        if sample.1 > self.high.1 {
            self.high = sample;
        }
    }
}

/// Incremental read state owned by the background task during a refresh.
#[derive(Default)]
pub(super) struct History {
    cursor: ChartHistoryCursor,
    buffers: ChartHistoryBuffers,
    ranges: BTreeMap<i64, Range>,
    reference: Option<(i64, Option<f32>)>,
}

/// The bounded, chronological series passed to GPUI.
#[derive(Default)]
pub(super) struct Line {
    pub samples: Vec<Sample>,
    pub day: Option<f32>,
}

impl History {
    /// Consume only this panel's delta. An unavailable tape must not leave the old line on screen.
    pub(super) fn read(&mut self, source: &MarketDataSource, key: &LineKey, now: i64) -> Line {
        let read = source.read_chart_history_into(
            key.core,
            &key.market,
            now as f64,
            -(WINDOW as f32),
            1.0,
            false,
            None,
            None,
            &mut self.cursor,
            &mut self.buffers,
        );
        let Some(read) = read.filter(|r| r.provider == key.provider) else {
            *self = Self::default();
            return Line::default();
        };
        let minute = now / 60_000;
        if self.reference.is_none_or(|(at, _)| at != minute) {
            self.reference = Some((minute, day_price(source, key, now)));
        }
        self.update(now, read.combo_reset)
    }

    /// Retire expired buckets, replace a clipped tape and reduce new prints off the UI thread.
    fn update(&mut self, now: i64, reset: bool) -> Line {
        let start = now - WINDOW;
        if reset {
            self.ranges.clear();
        }
        while self
            .ranges
            .first_key_value()
            .is_some_and(|(&t, _)| t < start / BUCKET)
        {
            self.ranges.pop_first();
        }
        for tick in &self.buffers.ticks {
            let time = tick.time_ms as i64;
            let price = tick.price;
            if !(start..=now).contains(&time) || !price.is_finite() || price <= 0.0 {
                continue;
            }
            let point = (time, price);
            self.ranges
                .entry(time / BUCKET)
                .and_modify(|range| range.push(point))
                .or_insert(Range {
                    first: point,
                    low: point,
                    high: point,
                    last: point,
                });
        }
        let mut samples = Vec::with_capacity(self.ranges.len() * 4);
        for range in self.ranges.values() {
            let mut points = [range.first, range.low, range.high, range.last];
            points.sort_by_key(|s| s.0);
            samples.extend(points.into_iter().filter(|s| s.0 >= start));
        }
        samples.dedup();
        Line {
            samples,
            day: self.reference.and_then(|(_, price)| price),
        }
    }
}

/// Use the latest closed local minute (or five-minute bar) at the target, never the ticker's
/// deviation from a rolling average or the oldest available trade on a short tape.
fn day_price(source: &MarketDataSource, key: &LineKey, now: i64) -> Option<f32> {
    let (cache, exchange) = source.kline_address(key.core, &key.market)?;
    let target = now - 86_400_000;
    [1, 5].into_iter().find_map(|minutes| {
        let duration = i64::from(minutes) * 60_000;
        let open = target / duration * duration - duration;
        cache
            .read_range(&exchange, &key.market, minutes, open, open)?
            .first()
            .map(|bar| bar.close)
            .filter(|price| price.is_finite() && *price > 0.0)
    })
}
