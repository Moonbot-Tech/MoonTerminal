//! What the Levels tab was told to show: its choices, the keys they are stored by, and the settings
//! as one value the tab compares to know what a change asks of it.

use moon_chart::auto_figures::scan::Sought;
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::config::{ScreenerLevels, WindowLayout};

use crate::screener::volumes::Volumes;

/// The timeframes a cell can show, finest first.
pub(in crate::screener) const TIMEFRAMES: [TfId; 5] =
    [TfId::M1, TfId::M5, TfId::M15, TfId::H1, TfId::H4];

/// Which timeframe the cells show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::screener) enum CellTf {
    /// Each coin on the one its level is nearest on.
    #[default]
    Auto,
    /// One of [`TIMEFRAMES`] for every cell.
    One(TfId),
}

impl CellTf {
    /// Every answer, in the order the control lists them.
    pub(super) const ALL: [Self; 6] = [
        Self::Auto,
        Self::One(TfId::M1),
        Self::One(TfId::M5),
        Self::One(TfId::M15),
        Self::One(TfId::H1),
        Self::One(TfId::H4),
    ];

    /// What the layout stores: the timeframe in minutes, or `auto`.
    pub(super) fn key(self) -> String {
        match self {
            Self::Auto => "auto".to_string(),
            Self::One(tf) => (tf.ms() / 60_000).to_string(),
        }
    }

    /// The timeframes a market is judged on.
    pub(super) fn judged(self) -> &'static [TfId] {
        match self {
            Self::Auto => &TIMEFRAMES,
            Self::One(tf) => {
                let at = TIMEFRAMES.iter().position(|t| *t == tf).unwrap_or(0);
                &TIMEFRAMES[at..=at]
            }
        }
    }
}

/// What the grid orders the coins by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::screener) enum SortBy {
    /// The distance to the nearest level, in ATRs.
    #[default]
    Level,
    /// 24-hour turnover.
    Volume,
    /// The range of the last 24 hours, in percent.
    Range24h,
    /// The range of the last hour, in percent.
    Range1h,
}

impl SortBy {
    /// Every answer, in the order the control lists them.
    pub(super) const ALL: [Self; 4] = [Self::Level, Self::Volume, Self::Range24h, Self::Range1h];

    fn key(self) -> &'static str {
        match self {
            Self::Level => "level",
            Self::Volume => "volume",
            Self::Range24h => "range_24h",
            Self::Range1h => "range_1h",
        }
    }

    /// Locale key of the caption.
    pub(super) fn label_key(self) -> &'static str {
        match self {
            Self::Level => "screener.level.sort_level",
            Self::Volume => "screener.level.sort_volume",
            Self::Range24h => "screener.level.sort_range_24h",
            Self::Range1h => "screener.level.sort_range_1h",
        }
    }
}

/// What the "Event" control offers, in its order; `None` is any coin, event or not.
pub(super) const EVENTS: [Option<Sought>; 4] = [
    None,
    Some(Sought::Breakout),
    Some(Sought::FalseBreak),
    Some(Sought::Squeeze),
];

/// What the layout stores for an event.
fn event_key(event: Sought) -> &'static str {
    match event {
        Sought::Breakout => "breakout",
        Sought::FalseBreak => "false_break",
        Sought::Squeeze => "squeeze",
    }
}

/// How many charts the grid holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::screener) struct Grid {
    cols: usize,
    rows: usize,
}

impl Default for Grid {
    fn default() -> Self {
        Self { cols: 3, rows: 3 }
    }
}

impl Grid {
    /// Every size offered.
    pub(super) const ALL: [Self; 6] = [
        Self { cols: 2, rows: 2 },
        Self { cols: 3, rows: 3 },
        Self { cols: 4, rows: 3 },
        Self { cols: 4, rows: 4 },
        Self { cols: 5, rows: 4 },
        Self { cols: 6, rows: 4 },
    ];

    /// The size as the control prints it and the layout stores it.
    pub(super) fn key(self) -> String {
        format!("{}x{}", self.cols, self.rows)
    }

    /// Cells in a row.
    pub(super) fn cols(self) -> usize {
        self.cols
    }

    pub(super) fn cells(self) -> usize {
        self.cols * self.rows
    }

    /// As much of the grid as fits an area of `size` with no cell under `least`, both as width and
    /// height in the same unit: charts are dropped, never drawn too small to read. At least one.
    pub(super) fn fitting(self, size: (f32, f32), least: (f32, f32)) -> Self {
        let fits = |wanted: usize, room: f32, least: f32| {
            let most = (room / least).floor();
            if most >= wanted as f32 {
                wanted
            } else {
                (most.max(1.0)) as usize
            }
        };
        Self {
            cols: fits(self.cols, size.0, least.0),
            rows: fits(self.rows, size.1, least.1),
        }
    }
}

/// The least 24-hour turnover the tab ships with, USD. The most volatile coins of all the exchanges are not worth showing
/// without one: on 20.12.2026 43 of the first 50 turned over less than a million dollars a day.
const DEFAULT_MIN_VOLUME: f64 = 5e6;
/// How many of the most volatile coins the tab ships choosing from: the ones that move enough to
/// trade, not every quiet coin that happens to stand at a line.
const DEFAULT_MOST_VOLATILE: u32 = 50;

/// Everything the tab is told by its settings.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Prefs {
    /// The one exchange shown (`trade_sounds::exchange_key`), `None` for all.
    pub(super) exchange: Option<String>,
    pub(super) tf: CellTf,
    pub(super) sort: SortBy,
    /// Only the coins with a line that shows this now.
    pub(super) event: Option<Sought>,
    /// The least 24-hour turnovers by exchange, USD.
    pub(super) volumes: Volumes,
    /// How many of the most volatile coins are chosen from, zero for all.
    pub(super) most_volatile: usize,
    pub(super) grid: Grid,
    pub(super) volume_bars: bool,
    /// What coins are picked by and drawn with, repaired.
    pub(super) figures: AutoFiguresCfg,
}

impl Prefs {
    /// The stored settings, each as shipped where nothing usable is stored.
    pub(super) fn saved(layout: &WindowLayout) -> Self {
        let mut figures = layout.picking_figures();
        figures.sanitize();
        let none = ScreenerLevels::default();
        let saved = layout.screener_levels.as_deref().unwrap_or(&none);
        let named =
            |key: &Option<String>, name: &dyn Fn(&str) -> bool| key.as_deref().is_some_and(name);
        Self {
            exchange: saved.exchange.clone(),
            tf: CellTf::ALL
                .into_iter()
                .find(|tf| named(&saved.timeframe, &|key| key == tf.key()))
                .unwrap_or_default(),
            sort: SortBy::ALL
                .into_iter()
                .find(|sort| named(&saved.sort, &|key| key == sort.key()))
                .unwrap_or_default(),
            event: EVENTS
                .into_iter()
                .flatten()
                .find(|event| named(&saved.event, &|key| key == event_key(*event))),
            volumes: Volumes::saved(layout, untouched_volume(saved)),
            most_volatile: saved.most_volatile.unwrap_or(DEFAULT_MOST_VOLATILE) as usize,
            grid: Grid::ALL
                .into_iter()
                .find(|grid| named(&saved.grid, &|key| key == grid.key()))
                .unwrap_or_default(),
            volume_bars: saved.volume_bars.unwrap_or(true),
            figures,
        }
    }

    /// Whether the exchanges shown have the same least turnovers under `self` and under `next`, which
    /// show the same ones.
    fn floors_alike(&self, next: &Self) -> bool {
        self.volumes
            .filter_alike(&next.volumes, self.exchange.as_deref())
    }

    /// Whether the same coins, in whatever order, are on offer under `self` and under `next`. Under an
    /// event any change may move them: the rows, the timeframe and the number of coins decide which
    /// of them show it.
    pub(super) fn offers_alike(&self, next: &Self) -> bool {
        self.exchange == next.exchange
            && self.floors_alike(next)
            && self.event.is_none()
            && next.event.is_none()
    }

    /// Whether a change from `self` to `next` moves which coins the grid shows, or on which
    /// timeframe — the changes a new ranking answers. The figures are not judged here: most edits of
    /// a set change how its lines look (`LevelView::adopt`).
    ///
    /// A larger grid does under Auto when the order reads no level: only the coins that had a place
    /// were given a timeframe (`select::to_scan`). Under an event every coin was.
    pub(super) fn reranks(&self, next: &Self) -> bool {
        let unread = next.sort != SortBy::Level && next.tf == CellTf::Auto && next.event.is_none();
        self.exchange != next.exchange
            || self.tf != next.tf
            || self.sort != next.sort
            || self.event != next.event
            || !self.floors_alike(next)
            || self.most_volatile != next.most_volatile
            || (unread && self.grid.cells() < next.grid.cells())
    }
}

/// The least turnover of the tab's own, from before the exchanges had each its number.
pub(super) fn untouched_volume(saved: &ScreenerLevels) -> f64 {
    saved
        .min_volume
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(DEFAULT_MIN_VOLUME)
}

/// Store a choice of the tab.
pub(super) fn store_exchange(levels: &mut ScreenerLevels, exchange: Option<String>) {
    levels.exchange = exchange;
}

pub(super) fn store_timeframe(levels: &mut ScreenerLevels, tf: CellTf) {
    levels.timeframe = Some(tf.key());
}

pub(super) fn store_sort(levels: &mut ScreenerLevels, sort: SortBy) {
    levels.sort = Some(sort.key().to_string());
}

pub(super) fn store_event(levels: &mut ScreenerLevels, event: Option<Sought>) {
    levels.event = event.map(|event| event_key(event).to_string());
}

/// Zero is stored too: it is the choice of all coins, not the absence of one.
pub(super) fn store_most_volatile(levels: &mut ScreenerLevels, coins: u32) {
    levels.most_volatile = Some(coins);
}

pub(super) fn store_grid(levels: &mut ScreenerLevels, grid: Grid) {
    levels.grid = Some(grid.key());
}

#[cfg(test)]
mod tests;
