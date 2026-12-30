//! A visible tile owns a short in-memory line. No sampler runs after it disappears.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use moon_core::config::presets::library::{Figure, Tile, TileView};

use super::Unit;
use super::live::{Live, Source};

/// Two minutes at one observation per second, independent of the display refresh rate.
const CAPACITY: usize = 120;
const INTERVAL: Duration = Duration::from_secs(1);

/// Values from another venue, window or connection must not join the current line.
#[derive(Default)]
pub(crate) struct Samples {
    identity: Option<(Figure, Source, Unit)>,
    last: Option<Instant>,
    values: VecDeque<f64>,
}

impl Samples {
    /// Pass no reading when hidden or unavailable. A missing interval is never filled in.
    pub(crate) fn update(&mut self, now: Instant, shown: Option<(&Tile, &Live)>) {
        let Some((tile, live, source)) = shown.and_then(|(tile, live)| {
            let source = live.source.as_ref()?;
            (tile.view == TileView::NumberAndLine
                && matches!(
                    (&tile.figure, source),
                    (Figure::OpenPnl, Source::Orders(_))
                        | (Figure::CoinChange { .. }, Source::Market { .. })
                ))
            .then_some((tile, live, source))
        }) else {
            *self = Self::default();
            return;
        };
        if !self
            .identity
            .as_ref()
            .is_some_and(|(figure, previous, unit)| {
                *figure == tile.figure && previous == source && *unit == live.number.unit
            })
        {
            self.values.clear();
            self.last = None;
            self.identity = Some((tile.figure.clone(), source.clone(), live.number.unit));
        }
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < INTERVAL)
        {
            return;
        }
        if self.values.len() == CAPACITY {
            self.values.pop_front();
        }
        self.values.push_back(live.number.value);
        self.last = Some(now);
    }

    /// A single measurement can only supply the number beside the future line.
    pub(crate) fn line(&self) -> Option<&VecDeque<f64>> {
        (self.values.len() >= 2).then_some(&self.values)
    }
}

#[cfg(test)]
mod tests;
