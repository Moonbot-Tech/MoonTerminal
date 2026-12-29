//! What makes a moment of a market worth keeping.

use serde::{Deserialize, Serialize};

/// The longest a shot may take, seconds, and the most that is kept around a moment, minutes: a week.
/// Whoever asks for conditions holds them to it.
pub const WITHIN_MAX_S: u32 = 3_600;
pub const AROUND_MAX_MIN: u32 = 7 * 24 * 60;

/// From and to, both included; an empty one is no bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bounds {
    pub from: Option<f64>,
    pub to: Option<f64>,
}

impl Bounds {
    /// A lower bound alone.
    pub fn at_least(from: f64) -> Self {
        Self {
            from: Some(from),
            to: None,
        }
    }

    /// Whether there is any bound. What is without one is not asked for.
    pub fn asks(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }
}

/// A trade away from the highest (down) or the lowest (up) price of the last seconds, itself
/// included, in per cent of that price.
///
/// The upper bound is on the depth the move has reached SO FAR. A shot that goes 2 % and then 5 % is
/// a moment of "up to 3 %" at its 2 %: a strategy that buys there buys it, not knowing what comes,
/// and a set without the ones that went on would promise it a better market than there is. On its
/// way back, at 2 % again, it is none: it has been seen to reach 5.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shot {
    pub down: Bounds,
    pub up: Bounds,
    pub within_s: u32,
}

impl Default for Shot {
    fn default() -> Self {
        Self {
            down: Bounds::default(),
            up: Bounds::default(),
            within_s: 2,
        }
    }
}

/// How far the highest and the lowest price of a window lie apart, in per cent of the lowest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Range {
    pub moved: Bounds,
    pub over: RangeWindow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RangeWindow {
    Min1,
    #[default]
    Min5,
    Min15,
    Hour1,
}

impl RangeWindow {
    pub fn seconds(self) -> i64 {
        match self {
            Self::Min1 => 60,
            Self::Min5 => 300,
            Self::Min15 => 900,
            Self::Hour1 => 3_600,
        }
    }
}

/// What was traded in a window, in the quote currency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Turnover {
    pub traded: Bounds,
    pub over: TurnoverWindow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnoverWindow {
    #[default]
    Min1,
    Min5,
    Hour1,
    Day1,
}

impl TurnoverWindow {
    pub fn seconds(self) -> i64 {
        match self {
            Self::Min1 => 60,
            Self::Min5 => 300,
            Self::Hour1 => 3_600,
            Self::Day1 => 86_400,
        }
    }
}

/// The conditions a market's prints are cut by, and how much around a moment is kept.
///
/// A moment is a trade at which any one of the movements asked for ([`Self::shot`] down, up,
/// [`Self::range`]) and every volume condition asked for holds. With no movement asked for the
/// volume makes the moment; with nothing asked for at all everything is kept ([`Self::keeps_all`]).
///
/// Every condition looks back only, and none is taken to hold on a guess. While a window reaches
/// back past the first moment the prints are known from, a lower bound holds as soon as what is seen
/// of the window reaches it, for the rest can only add; an upper bound does not hold until the
/// window is full.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
// A field a later build adds must fail here: passed over, the rest would keep what it leaves out.
#[serde(default, deny_unknown_fields)]
pub struct Conditions {
    pub shot: Shot,
    pub range: Range,
    pub turnover: Turnover,
    /// The turnover of the last minute, in average minutes of the hour before it: at least so many.
    /// After an hour without a trade any trade is a burst.
    pub burst: Option<f64>,
    /// Kept before a moment and after it.
    pub before_min: u32,
    pub after_min: u32,
    /// A shorter stretch is dropped; zero drops none.
    pub shortest_min: u32,
}

impl Default for Conditions {
    fn default() -> Self {
        Self {
            shot: Shot::default(),
            range: Range::default(),
            turnover: Turnover::default(),
            burst: None,
            before_min: 10,
            after_min: 30,
            shortest_min: 0,
        }
    }
}

impl Conditions {
    /// Whether a movement of the price is asked for.
    pub(super) fn asks_movement(&self) -> bool {
        self.shot.down.asks() || self.shot.up.asks() || self.range.moved.asks()
    }

    /// Whether nothing is asked for, and every print is kept. What is kept around a moment and the
    /// shortest stretch mean nothing then.
    pub fn keeps_all(&self) -> bool {
        !self.asks_movement() && !self.turnover.traded.asks() && self.burst.is_none()
    }

    /// How much before a run its candles have to tell of for every volume window to be full at its
    /// first print, ms; zero where no volume is asked for.
    pub fn looks_back_ms(&self) -> i64 {
        let turnover = (self.turnover.traded.asks()).then(|| self.turnover.over.seconds());
        let burst = self.burst.map(|_| super::windows::BURST_S);
        turnover.max(burst).unwrap_or(0) * 1_000
    }
}
