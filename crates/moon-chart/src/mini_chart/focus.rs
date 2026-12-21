//! How many bars a chart opens on when it is shown for the sake of one level: enough to see the
//! level from its first touch.

/// The fewest and the most bars the span to a level is counted in.
const MIN_BARS: f64 = 120.0;
const MAX_BARS: f64 = 800.0;

/// The share of that span a chart opens on: closer reads better, and it still reaches the level's own
/// bar.
const SHOWN_SHARE: f64 = 2.0 / 3.0;

/// Bars left of the first touch: half of what has passed since, and these.
const ROOM_SHARE: f64 = 0.5;
const ROOM_BARS: f64 = 20.0;

/// How near a level must be to be what the chart opens on, in ATRs as the grid ranks it
/// (`auto_figures::rank::ranked_at`). A further one would open the chart on history the price has
/// long left.
const NEAR_ATR: f64 = 8.0;

/// The level a chart is shown for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusLevel {
    /// Slots from the bar of its first touch to the newest one, both counted.
    pub since: f64,
    /// Its distance from the price in ATRs as the grid ranks it, on either side.
    pub ranked_atr: f64,
}

/// The bars a chart opens on: `level` from its first touch, or the widest view when there is no
/// level near.
pub fn focus_bars(level: Option<FocusLevel>) -> f64 {
    let span = level
        .filter(|level| level.ranked_atr.abs() <= NEAR_ATR && level.since.is_finite())
        .map_or(MAX_BARS, |level| {
            (level.since * (1.0 + ROOM_SHARE) + ROOM_BARS).clamp(MIN_BARS, MAX_BARS)
        });
    (span * SHOWN_SHARE).floor()
}

#[cfg(test)]
mod tests;
