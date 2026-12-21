//! One-minute bars out of what the terminal holds in memory.
//!
//! MoonProto keeps a market's trades in a ring and folds the ones that fall out of it into groups
//! ([`MiniCandle`]): five seconds from a group's first trade, a high, a low and a turnover, and
//! nothing about the order of the prices in it. The two follow each other without overlap, so the
//! groups give the older minutes and the trades the newest ones. How far back they reach depends on
//! the market and on how long the core has been connected: right after a start there is next to
//! nothing, which is what the top-up is for.
//!
//! # What a minute made of groups knows
//!
//! Its high and low, and no open or close (`NaN`): a group does not say which of its prices was the
//! first one, and none is guessed.
//!
//! # A group across two minutes
//!
//! A group carries the time of its first trade only, so one that began less than five seconds before
//! the minute ended may have traded on into the next. Its range is then of either minute, and it is
//! given out by what is known of the two ([`LiveMinutes::settle_shared`]): an extreme one of them
//! reached anyway is given to neither, one that neither did goes to the single minute that came
//! nearest to it, and a minute whose own candle is known is left as it is. A price is thus never
//! lost and never in two bars, and at worst it is one minute off.

use moonproto::state::MiniCandle;

use super::{ChartCandle, each_trade, has_open_and_close, join, oldest_ms, settled};
use crate::market::source::{MarketDataSource, aggregate_recorder_trade, copy_window};
use crate::session::CoreId;

pub(super) use moon_tape_model::window::MINUTE_MS;

/// The longest a group lasts after its first trade, ms: MoonProto opens another with the first
/// trade further away than this.
const GROUP_MS: i64 = 5_000;

/// A group that may have traded in the minute after its own.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shared {
    /// Open time of the minute its first trade is in.
    minute_ms: i64,
    low: f32,
    high: f32,
    quote: f32,
}

/// The minutes of one market that are in memory, the forming one last, and the groups between them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveMinutes {
    bars: Vec<ChartCandle>,
    shared: Vec<Shared>,
}

impl LiveMinutes {
    /// These minutes beside the `stored` ones, ascending. The exchange's own candle stands for a
    /// closed minute as it does for a longer bar ([`settled`]).
    pub(super) fn over(mut self, stored: &[ChartCandle], now_ms: i64) -> Vec<ChartCandle> {
        let closed = |b: &&ChartCandle| b.t_open_ms as i64 + MINUTE_MS <= now_ms;
        join(&mut self.bars, stored.iter().filter(closed), settled);
        self.settle_shared();
        self.bars
    }

    /// Give out the groups that may be of two minutes (module doc).
    fn settle_shared(&mut self) {
        let bars = &mut self.bars;
        let mut alone = Vec::new();
        for group in &self.shared {
            let at = |ms: i64| {
                bars.binary_search_by(|b| b.t_open_ms.total_cmp(&(ms as f64)))
                    .ok()
            };
            // Its first trade is in the first of the two, whatever else is.
            let Some(first) = at(group.minute_ms) else {
                alone.push(range_bar(
                    group.minute_ms,
                    group.low,
                    group.high,
                    group.quote,
                ));
                continue;
            };
            let second = at(group.minute_ms + MINUTE_MS);
            let open_to = |i: &usize| !has_open_and_close(&bars[*i]);
            let takers = [Some(first).filter(open_to), second.filter(open_to)];
            let high = |i: usize| bars[i].high;
            let low = |i: usize| bars[i].low;
            let both = || [Some(first), second].into_iter().flatten();
            let to_high = takers
                .into_iter()
                .flatten()
                .max_by(|a, b| high(*a).total_cmp(&high(*b)))
                .filter(|_| !both().any(|i| high(i) >= group.high));
            let to_low = takers
                .into_iter()
                .flatten()
                .min_by(|a, b| low(*a).total_cmp(&low(*b)))
                .filter(|_| !both().any(|i| low(i) <= group.low));
            if let Some(i) = to_high {
                bars[i].high = group.high;
            }
            if let Some(i) = to_low {
                bars[i].low = group.low;
            }
            if let Some(i) = takers[0] {
                bars[i].quote_volume += group.quote;
            }
        }
        join(bars, alone.iter(), |_, there| *there);
    }
}

/// A minute of which only the range is known. The turnover in coins is not, and is left at zero:
/// a group carries it in the quote currency only.
fn range_bar(minute_ms: i64, low: f32, high: f32, quote: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: minute_ms as f64,
        open: f32::NAN,
        high,
        low,
        close: f32::NAN,
        volume: 0.0,
        quote_volume: quote,
    }
}

/// Folds a market's groups, then its trades, into minutes.
#[derive(Default)]
struct Fold {
    out: LiveMinutes,
    /// The newest group: whether it may reach the next minute is known once the row after it is.
    group: Option<MiniCandle>,
}

impl Fold {
    /// Take the next group; they come in the order of their time.
    fn add_group(&mut self, group: MiniCandle) {
        self.close_group(group.unix_millis());
        self.group = Some(group);
    }

    /// Take the next trade; every one of them is newer than the groups.
    fn add_trade(&mut self, row: &moonproto::state::TradeHistoryRow) {
        self.close_group(row.unix_millis());
        aggregate_recorder_trade(row, MINUTE_MS, &mut self.out.bars);
    }

    /// Put the group at hand into its minute, `next_ms` being the time of the row after it.
    fn close_group(&mut self, next_ms: i64) {
        let Some(group) = self.group.take() else {
            return;
        };
        let (low, high) = (group.min_price, group.max_price);
        if !(low.is_finite() && high.is_finite() && low > 0.0 && high >= low) {
            return;
        }
        let from_ms = group.unix_millis();
        let minute_ms = from_ms.div_euclid(MINUTE_MS) * MINUTE_MS;
        let end_ms = minute_ms + MINUTE_MS;
        let quote = group.buy_vol + group.sell_vol;
        if group.cnt > 1 && from_ms + GROUP_MS >= end_ms && next_ms > end_ms {
            self.out.shared.push(Shared {
                minute_ms,
                low,
                high,
                quote,
            });
            return;
        }
        match self.out.bars.last_mut() {
            Some(bar) if bar.t_open_ms as i64 >= minute_ms => {
                bar.high = bar.high.max(high);
                bar.low = bar.low.min(low);
                bar.quote_volume += quote;
            }
            _ => self.out.bars.push(range_bar(minute_ms, low, high, quote)),
        }
    }

    /// The minutes, without the one the history begins in the middle of — `oldest_ms` is the time
    /// of its first row. Where that one is still forming at `now_ms` it stays, without the open
    /// nobody saw.
    fn finish(mut self, oldest_ms: i64, now_ms: i64) -> LiveMinutes {
        self.close_group(i64::MAX);
        if self.out == LiveMinutes::default() {
            return self.out;
        }
        let whole = moon_market_record::candles::first_full_bucket_ms(oldest_ms as f64, MINUTE_MS);
        let forming = now_ms.div_euclid(MINUTE_MS) * MINUTE_MS;
        let mut out = self.out;
        out.bars
            .retain(|b| b.t_open_ms as i64 >= whole.min(forming));
        out.shared
            .retain(|group| group.minute_ms >= whole.min(forming));
        // A minute that began inside a group is not one whose open is known.
        for group in &out.shared {
            let next = (group.minute_ms + MINUTE_MS) as f64;
            if let Ok(at) = out.bars.binary_search_by(|b| b.t_open_ms.total_cmp(&next)) {
                out.bars[at].open = f32::NAN;
            }
        }
        for bar in &mut out.bars {
            if !has_open_and_close(bar) || (bar.t_open_ms as i64) < whole {
                (bar.open, bar.close) = (f32::NAN, f32::NAN);
            }
        }
        out
    }
}

impl MarketDataSource {
    /// The minutes of `market` in memory from the one `from_ms` is in. Empty where the market has no
    /// live tape. Reads retained rings only; walks every row since `from_ms`, so it belongs off the
    /// UI thread.
    pub fn live_minutes(
        &self,
        core: CoreId,
        market: &str,
        from_ms: i64,
        now_ms: i64,
    ) -> LiveMinutes {
        let Some(readers) = self.live_readers(core, market) else {
            return LiveMinutes::default();
        };
        let from_ms = from_ms.div_euclid(MINUTE_MS) * MINUTE_MS;
        let mut fold = Fold::default();
        let mut oldest = None;
        // The trades that are in a group are gone from their ring.
        let mut trades_from_ms = from_ms;
        if let Some(reader) = &readers.mini_candles {
            oldest = oldest_ms(reader);
            let mut groups = Vec::new();
            copy_window(reader, from_ms, i64::MAX, &mut groups);
            for group in groups {
                trades_from_ms = group.unix_millis() + 1;
                fold.add_group(group);
            }
        }
        if let Some(reader) = readers.futures_trades.or(readers.spot_trades) {
            oldest = oldest.or_else(|| oldest_ms(&reader));
            each_trade(&reader, trades_from_ms, |row| fold.add_trade(row));
        }
        fold.finish(oldest.unwrap_or(i64::MAX), now_ms)
    }
}

#[cfg(test)]
mod tests;
