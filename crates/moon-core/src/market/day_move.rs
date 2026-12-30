//! Where the last 24 hours or a shorter retained window took a market's price.
//!
//! The Screener's `24h Delta` is an unsigned range: how far the price travelled, not which way, nor
//! whether it came back. [`DayMove`] says both, from the core's own 5-minute ring that the Screener's
//! rows are read from anyway. A bar of that ring states only its high and its low, so the price "a day
//! ago" is the middle of the bar that holds that moment.
//!
//! No clock and no I/O here: the bars and the price are handed in, oldest first, and nothing is kept
//! of them but five numbers.

/// How the price got from the start of the day to where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DayShape {
    /// Hardly moved, or wandered inside a range.
    Flat,
    /// Most of the day's range is the way up it kept.
    Up,
    /// Most of the day's range is the way down it kept.
    Down,
    /// Rose over most of the range and came back.
    UpAndBack,
    /// Fell over most of the range and came back.
    DownAndBack,
}

/// A market's day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayMove {
    /// The price now against the price a day ago, percent, with its sign.
    pub change_pct: f64,
    pub shape: DayShape,
}

const DAY_MS: i64 = 86_400_000;
const BAR_MS: i64 = 300_000;
/// How long after "a day ago" the first bar may open for the day still to be a day: a quiet market
/// has no bar for a period nobody traded in.
const REACH_SLACK_MS: i64 = 30 * 60_000;
/// The most bars of the ring a day can hold: one for every five minutes, and the one a day ago fell
/// into.
pub(super) const DAY_BARS: usize = (DAY_MS / BAR_MS) as usize + 1;

/// A day whose whole range is under this many percent is flat whatever way it went.
const FLAT_RANGE_PCT: f64 = 1.0;
/// The share of the range a change has to cover to be what the day was about.
const KEPT_SHARE: f64 = 0.5;
/// The share of the range the price has to have left on both its ends to have been there and back.
const TRIP_SHARE: f64 = 0.6;
/// The least ratio between two neighbouring bars that can be a redenomination of the coin.
const SPLIT_RATIO: f64 = 1.8;

/// Folds a market's bars into its [`DayMove`].
#[derive(Clone, Copy, Debug)]
pub(super) struct DayScan {
    from_ms: i64,
    /// Keep the Screener's allowance for quiet days out of the much shorter hourly windows.
    reach_slack_ms: i64,
    /// Only a short window can borrow the last bar immediately before a gap.
    previous: Option<(f64, f64)>,
    /// The first bar's price, once there is one that reaches back far enough.
    start: Option<f64>,
    /// The first bar opened too late: what is known is less than a day.
    short: bool,
    high: f64,
    low: f64,
    /// `(low, high)` of the last bar, on the prices it was traded at.
    last: Option<(f64, f64)>,
}

impl DayScan {
    /// Keep the Screener's original day, including the first-bar tolerance on quiet markets.
    pub(super) fn new(now_ms: i64) -> Self {
        Self {
            from_ms: now_ms - DAY_MS,
            reach_slack_ms: REACH_SLACK_MS,
            previous: None,
            start: None,
            short: false,
            high: f64::MIN,
            low: f64::MAX,
            last: None,
        }
    }

    /// Include the bar spanning the start of an hourly window and one preceding bar.
    pub(super) fn for_window(
        now_ms: i64,
        window: crate::config::LabelWindow,
    ) -> Option<(Self, usize)> {
        use crate::config::LabelWindow::{H1, H3, H24};
        match window {
            H24 => Some((Self::new(now_ms), DAY_BARS)),
            H1 | H3 => Some((
                Self {
                    from_ms: now_ms - window.millis(),
                    reach_slack_ms: 0,
                    ..Self::new(now_ms)
                },
                (window.millis() / BAR_MS) as usize + 2,
            )),
            _ => None,
        }
    }

    /// Take the next bar of the ring, which is stamped with the END of its five minutes.
    pub(super) fn bar(&mut self, closed_ms: i64, low: f64, high: f64) {
        if !(low > 0.0 && high >= low && high.is_finite()) {
            return;
        }
        if closed_ms <= self.from_ms {
            if self.reach_slack_ms == 0 && closed_ms >= self.from_ms - BAR_MS {
                self.previous = Some((low, high));
            }
            return;
        }
        if self.start.is_none() && closed_ms - BAR_MS > self.from_ms + self.reach_slack_ms {
            if let Some((low, high)) = self.previous.take() {
                self.take(low, high);
            } else {
                self.short = true;
            }
        }
        self.take(low, high);
    }

    /// Take a stretch of prices that follows the last one.
    fn take(&mut self, low: f64, high: f64) {
        let middle = (low + high) / 2.0;
        // A coin that is consolidated or split goes on at another scale from one bar to the next, and
        // the venue keeps what came before as it was traded. A market moves THROUGH its prices, so two
        // neighbouring bars that far apart with nothing in between are such a step; the day so far is
        // brought to the scale of what follows.
        if let Some((was_low, was_high)) = self.last {
            let ratio = middle / ((was_low + was_high) / 2.0);
            let apart = low > was_high || high < was_low;
            if apart && !(1.0 / SPLIT_RATIO..SPLIT_RATIO).contains(&ratio) {
                self.start = self.start.map(|start| start * ratio);
                self.high *= ratio;
                self.low *= ratio;
            }
        }
        self.start.get_or_insert(middle);
        self.high = self.high.max(high);
        self.low = self.low.min(low);
        self.last = Some((low, high));
    }

    /// The day up to `price`, the price now; `None` when the bars do not reach a day back.
    pub(super) fn finish(mut self, price: f64) -> Option<DayMove> {
        if self.short || self.start.is_none() || !(price > 0.0 && price.is_finite()) {
            return None;
        }
        self.take(price, price);
        let start = self.start?;
        let range = self.high - self.low;
        let kept = price - start;
        let shape = if range / self.low * 100.0 < FLAT_RANGE_PCT {
            DayShape::Flat
        } else if kept.abs() >= KEPT_SHARE * range {
            match kept > 0.0 {
                true => DayShape::Up,
                false => DayShape::Down,
            }
        } else if self.high - start.max(price) >= TRIP_SHARE * range {
            DayShape::UpAndBack
        } else if start.min(price) - self.low >= TRIP_SHARE * range {
            DayShape::DownAndBack
        } else {
            DayShape::Flat
        };
        Some(DayMove {
            change_pct: kept / start * 100.0,
            shape,
        })
    }
}

#[cfg(test)]
mod tests;
