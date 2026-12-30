//! The Levels tab: a grid of mini charts of the coins standing nearest to their levels.
//!
//! # What runs, and when
//!
//! Only while the tab is on screen. [`LevelView::set_shown`] drops every task behind another tab,
//! and closing the window drops the page; nothing is started again until the tab is back.
//!
//! - A **ranking**, once a minute, a little earlier when missing history has come, and at once after
//!   a change of what the grid shows: the markets of the displayed cores' exchanges ([`select`]),
//!   their levels ([`scan`]) in slices on the background executor, then one pick for the whole grid.
//!   It reads the listing and the trades in memory and the local kline cache: no core and no exchange
//!   is asked anything.
//! - A **pulse** once a second: each cell looks whether its bars are due and whether its price moved
//!   ([`cell`]), the next piece of missing history is asked for ([`load::PoolTopUp`]), and the tab
//!   looks whether its settings were edited elsewhere: the rows it picks coins by are Main's, and the
//!   chart's popup edits them too.
//!
//! # Which coin is in which cell
//!
//! From one minute to the next a coin keeps its cell while it ranks among the best one and a half
//! grids; a cell that falls free takes the best newcomer. When the trader changes what the grid shows
//! it starts over: the coins are laid out in their order from the first cell, in their first zoom.
//! What stood there stays on screen until the ranking he asked for is in.
//!
//! # Coins picked by an event
//!
//! With an event chosen ([`Prefs::event`]) only the coins with a line that shows it are ranked, by the
//! distance to that line, and a coin whose event is over leaves its cell with the next ranking. The
//! ranking and the cells look for it by the same rows ([`scan::TfRows`]), so a cell draws the line its
//! coin was picked for, whatever the stored rows do with a broken line.
//!
//! # What repaints
//!
//! A cell repaints for its own change only, the blink of a coin a ranking has just brought into it
//! included ([`arrival`]). The page repaints when its controls, its exchanges or its shape change,
//! while the first ranking runs, for its progress, and with every ranking that left the grid empty,
//! for the reason it gives; the cells are cached views, so that costs them nothing. Neither draw
//! reads `Backend`, not even under the auto-figures popup ([`figures`]): a read there would repaint
//! it for every order in the terminal. A cell asks it from its events and its pulse ([`host`]).
//!
//! # What it asks of the network
//!
//! Only the chart's own top-up service, and only for history that is missing: what a coin lacks when
//! it comes into a cell, at once, and what the coins chosen from lack, one request per host at a time
//! while the tab is on screen ([`load::PoolTopUp`]) — of the most volatile ones only, never of all.
//! The service remembers what was asked and answered. The coins whose history came are ranked anew
//! with all the others, a little earlier than in their turn.
//!
//! # Beside the coin table
//!
//! The Coins tab shows the coin chosen in its table in the same cells ([`preview`]): it lives here
//! because it is made of this module's parts, and shares nothing with the grid while it runs.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::config::trade_sounds::exchange_key;
use moon_core::config::{ChartTheme, ScreenerLevels};
use moon_core::feed::ExchangeId;
use moon_core::market::MarketDataSource;
use moon_core::session::CoreId;
use moon_core::venue::{Brand, MarketKind};
use moon_ui::{MoonInputEvent, MoonInputState, MoonPalette, v_flex};

use super::tabs::ScreenerPage;
use super::volumes::{Home, VolumePopup, Volumes};
use crate::chart_tabs::auto_figures_popup::FigureSetHost;
use crate::workspace::DisplayOwner;
use crate::{Backend, design};

mod alerts;
mod armed;
mod arrival;
mod cell;
mod controls;
mod figures;
mod host;
#[cfg(test)]
mod leak_fixture;
mod lines;
mod load;
mod prefs;
mod press;
mod preview;
mod scan;
mod select;
mod source;

use armed::Armed;
pub(super) use arrival::blinks;
use cell::{CellPlace, CellStyle, LevelCell, Shown};
use host::CellHost;
use load::{Lack, PoolTopUp};
pub(super) use prefs::TIMEFRAMES;
use prefs::{Grid, Prefs, store_most_volatile};
pub(super) use preview::{
    CoinPreview, PreviewCoin, Step, four_timeframes, set_four_timeframe, set_shows_stats,
    shows_stats,
};
use scan::{LevelScan, SLICE, TfRows};
use select::{MarketId, Offer, Ranking, most_volatile, to_scan, to_top_up};
use source::CacheSource;

/// Between two pulses of the cells.
const PULSE: Duration = Duration::from_secs(1);
/// From the end of one ranking to the start of the next, ms.
const RANK_EVERY_MS: i64 = 60_000;
/// The same after a ranking that had no market to choose from: the cores are still connecting.
const RANK_AGAIN_MS: i64 = 5_000;
/// The same when history has come meanwhile for coins that are chosen from: they come for minutes
/// after a first start, one a second.
const RANK_LANDED_MS: i64 = 15_000;
/// From the last keystroke in a box of the row to its number taking effect.
const TYPING_PAUSE: Duration = Duration::from_millis(700);
/// The most digits the box for a number of coins takes: no exchange lists more markets.
const COINS_DIGITS: usize = 5;

/// The least size of a cell, in design units: under it the header and the axes leave no chart.
const CELL_MIN: (f32, f32) = (250.0, 130.0);
/// Design-unit height of everything in the window that is not the grid.
const AROUND_GRID_H: f32 = 116.0;

/// One exchange the grid may show, with the cores that are on it.
#[derive(Clone, Debug, PartialEq)]
struct Exchange {
    id: ExchangeId,
    key: String,
    label: SharedString,
    private: bool,
    brand: Option<Brand>,
    /// Its market-data providers, each with the displayed cores it serves in the trader's order.
    providers: Vec<(CoreId, Vec<CoreId>)>,
}

/// The Levels tab's page.
pub(super) struct LevelView {
    backend: Entity<Backend>,
    focus: FocusHandle,
    /// The tool the cells share.
    armed: Entity<Armed>,
    prefs: Prefs,
    style: Rc<CellStyle>,
    /// The auto-figures popup while it is up: the list it shows, as last read from the settings.
    figures_popup: Option<AutoFiguresCfg>,
    /// The figure rows per timeframe, one allocation each for as long as the set stands, so a cell
    /// that is handed the same ones knows that nothing changed.
    rows: HashMap<TfId, Arc<TfRows>>,
    exchanges: Vec<Exchange>,
    /// As much of the chosen grid as the window has room for.
    grid: Grid,
    /// The next ranking starts the grid over instead of keeping coins in their cells.
    start_over: bool,
    /// The next ranking brings coins because an exchange came or went, not because the market moved:
    /// they do not blink ([`arrival`]).
    quiet: bool,
    /// Another grid was chosen: the ranking at hand is laid out anew on the next draw, which knows
    /// how much of it fits.
    lay_out_anew: bool,
    /// How many of the most volatile coins to choose from, as it is being typed.
    coins_input: Entity<MoonInputState>,
    /// The least turnovers by exchange. What it edits is adopted with the next pulse.
    volumes: Entity<VolumePopup>,
    typed_task: Option<Task<()>>,
    /// The cells, row by row; as many as `grid` holds once there is something to show.
    cells: Vec<Entity<LevelCell>>,
    ranking: Ranking,
    /// Whether a ranking has answered what decides that a coin is on the grid at all, as it is chosen
    /// now: until one has, an empty grid is being worked on, not empty.
    ranked: bool,
    /// `(scanned, total)` of the ranking being worked on.
    progress: Option<(usize, usize)>,
    rank_due_ms: i64,
    /// The history the coins chosen from lack, on its way.
    pool: PoolTopUp,
    rank_task: Option<Task<()>>,
    pulse_task: Option<Task<()>>,
    shown: bool,
}

impl LevelView {
    /// The page as the settings have it, already at work.
    pub(super) fn new(
        backend: Entity<Backend>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = Prefs::saved(&backend.read(cx).layout);
        let style = Rc::new(style_of(&backend, &prefs, false, cx));
        cx.observe_window_bounds(window, |this, window, cx| {
            // Behind another tab the grid waits for its next draw, which fits it too.
            if this.shown {
                let grid = fitting(this.prefs.grid, window, cx);
                this.resize(grid, cx);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async { crate::media::exchange_logos::prewarm() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.set_style(true, cx);
                this.volumes
                    .update(cx, |volumes, cx| volumes.logos_ready(cx));
            });
        })
        .detach();
        let coins_input = coins_input(prefs.most_volatile, window, cx);
        let untouched = prefs.volumes.untouched();
        let volumes =
            cx.new(|cx| VolumePopup::new(backend.clone(), Home::Levels, untouched, window, cx));
        let focus = cx.focus_handle();
        let mut this = Self {
            backend,
            armed: cx.new(|_| Armed::new(focus.clone())),
            focus,
            figures_popup: None,
            rows: rows_of(&prefs),
            grid: fitting(prefs.grid, window, cx),
            prefs,
            style,
            exchanges: Vec::new(),
            start_over: false,
            quiet: false,
            lay_out_anew: false,
            coins_input,
            volumes,
            typed_task: None,
            cells: Vec::new(),
            ranking: Ranking::default(),
            ranked: false,
            progress: None,
            rank_due_ms: 0,
            pool: PoolTopUp::default(),
            rank_task: None,
            pulse_task: None,
            shown: true,
        };
        this.start(cx);
        this
    }

    /// Everything that runs while the tab is on screen.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.pulse(cx);
        self.pulse_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PULSE).await;
                if this.update(cx, |this, cx| this.pulse(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// One second passed.
    fn pulse(&mut self, cx: &mut Context<Self>) {
        let exchanges = exchanges_of(self.backend.read(cx));
        if exchanges != self.exchanges {
            self.exchanges = exchanges;
            // Also instead of a ranking that is running without the exchange that just came.
            self.rank_task = None;
            self.rank_due_ms = 0;
            self.quiet = true;
            cx.notify();
        }
        self.volumes.update(cx, |volumes, cx| volumes.refresh(cx));
        // A theme, a language or a hotkey chosen in the settings window.
        if outdated(&self.style, self.backend.read(cx)) {
            self.set_style(self.style.logos_ready, cx);
        }
        // Settings edited elsewhere: Main's rows, from a chart, and the least turnovers.
        self.adopt(cx);
        self.reread_figures(cx);
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        if let Some(cache) = self.source(cx).kline_cache() {
            self.pool.pulse(&cache, now_ms);
        }
        if self.rank_task.is_none() {
            let early_ms = self.rank_due_ms - (RANK_EVERY_MS - RANK_LANDED_MS);
            if now_ms >= self.rank_due_ms || (now_ms >= early_ms && self.pool.take_landed()) {
                self.rank(cx);
            }
        }
        for cell in &self.cells {
            cell.update(cx, |cell, cx| cell.pulse(cx));
        }
    }

    /// Rank the markets and fill the grid. Replaces a ranking still being worked on.
    fn rank(&mut self, cx: &mut Context<Self>) {
        let chosen: Vec<Exchange> = self.chosen().cloned().collect();
        let source = self.source(cx);
        let prefs = self.prefs.clone();
        let (sort, by_event) = (prefs.sort, prefs.event.is_some());
        let shown: Vec<MarketId> = self.coins(cx).into_iter().flatten().collect();
        let held = self.ranking.held_over(&shown);
        self.progress = None;
        self.rank_task = Some(cx.spawn(async move |this, cx| {
            let (offers, listed, mut scan, mut reader) = cx
                .background_spawn(async move {
                    let (offers, listed) = offers_of(&source, &chosen, &prefs.volumes);
                    let offers = most_volatile(offers, prefs.most_volatile);
                    // For the chosen grid, not for what the window has room for now: a window made
                    // larger shows the rest at once, each on a timeframe that was found for it.
                    let wanted = to_scan(&offers, &prefs, &shown);
                    let top_up = to_top_up(&offers, &prefs);
                    let sets = prefs
                        .tf
                        .judged()
                        .iter()
                        .map(|&tf| TfRows::new(&prefs.figures, tf, prefs.event))
                        .collect();
                    let now_ms = moon_core::util::time::now_unix_ms_i64();
                    let scan = LevelScan::new(wanted, sets, held, now_ms).topping_up(top_up);
                    (offers, listed, scan, CacheSource::new(source))
                })
                .await;
            while !scan.finished() {
                (scan, reader) = cx
                    .background_spawn(async move {
                        scan.step(&reader, SLICE);
                        (scan, reader)
                    })
                    .await;
                let progress = scan.progress();
                let told = this.update(cx, |this, cx| this.take_progress(progress, cx));
                if told.is_err() {
                    return;
                }
            }
            crate::diag::bump(&crate::diag::LEVEL_SCAN);
            let (mut ranking, lacks) = cx
                .background_spawn(async move {
                    let (near, lacks) = scan.into_parts();
                    let ranking = Ranking::new(offers, near, sort, by_event);
                    let lacks = ranking.best_first(lacks);
                    (ranking, lacks)
                })
                .await;
            ranking.listed = listed;
            let _ = this.update(cx, |this, cx| this.take_ranking(ranking, lacks, cx));
        }));
    }

    /// The ranking moved on. Only an empty grid shows it.
    fn take_progress(&mut self, progress: (usize, usize), cx: &mut Context<Self>) {
        self.progress = Some(progress);
        if self.waits() {
            cx.notify();
        }
    }

    /// The connected exchanges the grid is to show; none when the chosen one is not connected.
    fn chosen(&self) -> impl Iterator<Item = &Exchange> {
        let key = self.prefs.exchange.as_ref();
        self.exchanges
            .iter()
            .filter(move |e| key.is_none_or(|key| *key == e.key))
    }

    /// Whether the grid is empty because its first ranking is still being worked on.
    fn waits(&self) -> bool {
        !self.ranked && self.ranking.order.is_empty() && self.chosen().next().is_some()
    }

    fn take_ranking(&mut self, ranking: Ranking, lacks: Vec<Lack>, cx: &mut Context<Self>) {
        self.pool.want(lacks);
        let empty = ranking.order.is_empty();
        // Over a listing that has not arrived it is still the first one.
        let listed = ranking.listed;
        // An empty grid says why, and one empty ranking may have another reason than the last.
        let looks_other = empty || self.ranked != listed || self.ranking.order.is_empty();
        // An event that has happened nowhere is an answer, and is asked again in its turn: the whole
        // market would otherwise be scanned every few seconds.
        self.rank_due_ms = moon_core::util::time::now_unix_ms_i64()
            + match ranking.has_offers() {
                true => RANK_EVERY_MS,
                false => RANK_AGAIN_MS,
            };
        self.rank_task = None;
        self.progress = None;
        // A core that reconnects has no listing for a moment: the coins stay, zooms and all.
        if !listed && !self.ranking.order.is_empty() && self.chosen().next().is_some() {
            return;
        }
        // The first coins a grid gets, and the ones the trader has just asked for, are no news.
        let quiet = std::mem::take(&mut self.quiet) || !self.ranked || !self.ranking.has_offers();
        self.ranked = listed;
        self.ranking = ranking;
        let anew = std::mem::take(&mut self.start_over);
        let before = self.coins(cx);
        self.fill(anew, cx);
        if !anew && !quiet {
            self.announce(&before, cx);
        }
        if looks_other {
            cx.notify();
        }
    }

    /// Put the best of the ranking into the grid: in their order from the first cell when it is laid
    /// out `anew`, moving as few cells as possible otherwise.
    fn fill(&mut self, anew: bool, cx: &mut Context<Self>) {
        let count = self.grid.cells();
        let held: Vec<Option<(MarketId, TfId)>> = self
            .cells
            .iter()
            .map(|cell| cell.read(cx).holds().map(|(id, tf)| (id.clone(), tf)))
            .collect();
        let next: Vec<Option<Shown>> = self
            .ranking
            .lay_out(if anew { &[] } else { &held }, self.prefs.tf, count)
            .into_iter()
            .map(|place| place.map(|(offer, tf)| self.shown_as(offer, tf)))
            .collect();
        let source = self.source(cx);
        let host: Rc<dyn CellHost> = Rc::new(self.backend.clone());
        self.cells.truncate(count);
        while self.cells.len() < count {
            let (host, armed, source) = (host.clone(), self.armed.clone(), source.clone());
            let (style, rows) = (self.style.clone(), self.rows_on(TfId::M15));
            self.cells.push(
                cx.new(|cx| LevelCell::new(CellPlace::Grid, host, armed, source, style, rows, cx)),
            );
        }
        for (cell, next) in self.cells.iter().zip(next) {
            let rows = self.rows_on(next.as_ref().map_or(TfId::M15, |next| next.tf));
            cell.update(cx, |cell, cx| {
                if anew {
                    cell.reset_view(cx);
                }
                cell.show(next, rows, cx);
            });
        }
    }

    /// `offer` as a cell shows it on `tf`.
    fn shown_as(&self, offer: &Offer, tf: TfId) -> Shown {
        let id = offer.id.exchange();
        let exchange = self.exchanges.iter().find(|e| e.id == id);
        Shown {
            id: offer.id.clone(),
            core: offer.core,
            coin: offer.coin.clone().into(),
            venue: exchange.map(|e| e.label.clone()).unwrap_or_default(),
            private_venue: exchange.is_some_and(|e| e.private),
            brand: exchange.and_then(|e| e.brand),
            tf,
        }
    }

    /// The figure rows of a cell on `tf`.
    fn rows_on(&self, tf: TfId) -> Arc<TfRows> {
        match self.rows.get(&tf) {
            Some(rows) => rows.clone(),
            None => Arc::new(TfRows::new(&self.prefs.figures, tf, self.prefs.event)),
        }
    }

    fn source(&self, cx: &App) -> MarketDataSource {
        self.backend.read(cx).session.market_source()
    }

    /// Hand the cells a new style when anything in it moved.
    fn set_style(&mut self, logos_ready: bool, cx: &mut Context<Self>) {
        let style = style_of(&self.backend, &self.prefs, logos_ready, cx);
        if style == *self.style {
            return;
        }
        self.style = Rc::new(style);
        for cell in &self.cells {
            let style = self.style.clone();
            cell.update(cx, |cell, cx| cell.restyle(style, cx));
        }
    }

    /// Change a stored setting of the tab and act on it.
    fn choose(&mut self, change: impl FnOnce(&mut ScreenerLevels), cx: &mut Context<Self>) {
        self.backend.update(cx, |b, _| {
            change(b.layout.screener_levels.get_or_insert_default());
            b.layout_dirty = true;
        });
        // A box that lost the keyboard to another tab is heard behind it.
        if self.shown {
            self.adopt(cx);
        }
    }

    /// Take the number of coins as it is typed now.
    fn take_coins(&mut self, cx: &mut Context<Self>) {
        self.typed_task = None;
        let coins = self.coins_input.read(cx).value().parse().unwrap_or(0);
        if coins as usize != self.prefs.most_volatile {
            self.choose(|levels| store_most_volatile(levels, coins), cx);
        }
    }

    /// Take it once the typing pauses.
    fn await_coins(&mut self, cx: &mut Context<Self>) {
        self.typed_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = this.update(cx, |this, cx| this.take_coins(cx));
        }));
    }

    /// Act on the settings as they are stored now.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        let next = Prefs::saved(&self.backend.read(cx).layout);
        if next == self.prefs {
            return;
        }
        let was = std::mem::replace(&mut self.prefs, next);
        // Only what the detectors read and the event looked for: a line drawn in another colour is
        // found just the same.
        let figures = take_rows(&mut self.rows, &self.prefs);
        self.set_style(self.style.logos_ready, cx);
        if figures || was.tf != self.prefs.tf {
            self.ranking.forget_levels();
        }
        // The lines on screen are the edited rows' at once: a cell names a line's row by its place.
        if figures && !self.cells.is_empty() {
            self.fill(false, cx);
        }
        self.lay_out_anew |= was.grid != self.prefs.grid;
        if figures || was.reranks(&self.prefs) {
            self.start_over = true;
            self.ranked &= was.offers_alike(&self.prefs);
            self.rank_task = None;
            self.rank(cx);
        }
        cx.notify();
    }

    fn resize(&mut self, grid: Grid, cx: &mut Context<Self>) {
        let anew = std::mem::take(&mut self.lay_out_anew);
        if grid == self.grid && !anew {
            return;
        }
        self.grid = grid;
        if !self.ranking.order.is_empty() {
            self.fill(anew, cx);
        }
        cx.notify();
    }
}

/// The box for a number of coins, holding `coins`: digits only, and its number is taken on Enter, on
/// leaving it and when the typing pauses.
fn coins_input(
    coins: usize,
    window: &mut Window,
    cx: &mut Context<LevelView>,
) -> Entity<MoonInputState> {
    let input = cx.new(|cx| {
        let digits = |text: &str, _: &mut Context<MoonInputState>| {
            text.len() <= COINS_DIGITS && text.bytes().all(|b| b.is_ascii_digit())
        };
        let mut state = MoonInputState::new(window, cx)
            .placeholder("0")
            .validate(digits);
        if coins > 0 {
            state.set_value(coins.to_string(), window, cx);
        }
        state
    });
    cx.subscribe(&input, |this, _, event: &MoonInputEvent, cx| match event {
        MoonInputEvent::Change => this.await_coins(cx),
        MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. } => this.take_coins(cx),
        MoonInputEvent::Focus => {}
    })
    .detach();
    input
}

/// As much of `grid` as `window` has room for.
fn fitting(grid: Grid, window: &Window, cx: &App) -> Grid {
    let area = window.viewport_size();
    let around = design::ui_value(cx, AROUND_GRID_H);
    grid.fitting(
        (
            f32::from(area.width),
            (f32::from(area.height) - around).max(0.0),
        ),
        (
            design::font_w(cx, CELL_MIN.0),
            design::ui_value(cx, CELL_MIN.1),
        ),
    )
}

/// The figure rows of `prefs` per timeframe a cell can show.
fn rows_of(prefs: &Prefs) -> HashMap<TfId, Arc<TfRows>> {
    prefs::TIMEFRAMES
        .into_iter()
        .map(|tf| (tf, Arc::new(TfRows::new(&prefs.figures, tf, prefs.event))))
        .collect()
}

/// Bring `held` to the figure rows of `prefs`, keeping the allocation of every set that stands.
///
/// Returns:
///     Whether any of them changed.
fn take_rows(held: &mut HashMap<TfId, Arc<TfRows>>, prefs: &Prefs) -> bool {
    let mut changed = false;
    for (tf, rows) in rows_of(prefs) {
        if held.get(&tf).is_none_or(|held| *held != rows) {
            changed = true;
            held.insert(tf, rows);
        }
    }
    changed
}

/// The colours the charts are drawn with now: the settings window's draft while one is open.
fn chart_theme(b: &Backend) -> &ChartTheme {
    b.preview.as_ref().unwrap_or(&b.config).chart_theme()
}

/// Whether `style` was made under another theme, language or hotkey than the terminal has now.
fn outdated(style: &CellStyle, b: &Backend) -> bool {
    chart_theme(b) != &style.theme
        || *rust_i18n::locale() != *style.locale
        || b.ruler_drag() != style.ruler_drag
}

/// The style of the cells under `prefs`.
fn style_of(backend: &Entity<Backend>, prefs: &Prefs, logos_ready: bool, cx: &App) -> CellStyle {
    let b = backend.read(cx);
    CellStyle {
        theme: chart_theme(b).clone(),
        figures: prefs.figures.clone(),
        volume_bars: prefs.volume_bars,
        ruler_drag: b.ruler_drag(),
        logos_ready,
        locale: rust_i18n::locale().to_string(),
    }
}

/// The exchanges of the cores the terminal displays, by caption. Delivery contracts are an exchange
/// of their own on Binance and are not on the list; one with a dated contract among its perpetuals
/// is, and the contract is left out by its expiry ([`Offer::of`]).
fn exchanges_of(b: &Backend) -> Vec<Exchange> {
    let source = b.session.market_source();
    let venues = b.session.core_venues();
    let preset = b.display_preset(DisplayOwner::Singleton);
    let mut out: Vec<Exchange> = Vec::new();
    for session in b.session.sessions() {
        let Some(venue) = venues.get(&session.id).filter(|venue| venue.is_nameable()) else {
            continue;
        };
        let delivery = venue
            .resolved()
            .is_some_and(|venue| venue.kind == MarketKind::Quarterly);
        if delivery || !b.core_displayed(preset, session.id) {
            continue;
        }
        let Some(provider) = source.provider_of(session.id) else {
            continue;
        };
        let at = out
            .iter()
            .position(|e| e.id == venue.id)
            .unwrap_or_else(|| {
                out.push(Exchange {
                    id: venue.id,
                    key: exchange_key(venue.id),
                    label: crate::controls::venue_label(venue).into(),
                    private: crate::problem_report::covers::private_venue(venue),
                    brand: venue.brand(),
                    providers: Vec::new(),
                });
                out.len() - 1
            });
        let providers = &mut out[at].providers;
        match providers.iter_mut().find(|(id, _)| *id == provider) {
            Some((_, cores)) => cores.push(session.id),
            None => providers.push((provider, vec![session.id])),
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.key.cmp(&b.key)));
    out
}

/// Every market of `exchanges` the grid may show, each once, on the first core that carries it, and
/// whether they listed any market at all. A pass over the whole listing: off the UI thread.
fn offers_of(
    source: &MarketDataSource,
    exchanges: &[Exchange],
    volumes: &Volumes,
) -> (Vec<Offer>, bool) {
    let mut listed = false;
    let mut seen = HashSet::new();
    let mut offers = Vec::new();
    for exchange in exchanges {
        let min_volume = volumes.floor(&exchange.key);
        for (provider, cores) in &exchange.providers {
            // A Compact core loads only its own whitelist and cannot open anything else.
            let cores: Vec<_> = cores
                .iter()
                .map(|&core| (core, source.compact_catalog(core)))
                .collect();
            // The rate is a property of the quote currency; a listing has a handful of them.
            let mut rates: HashMap<String, Option<f64>> = HashMap::new();
            for row in source.screener_market_rows(*provider) {
                listed = true;
                let core = cores
                    .iter()
                    .find(|(_, own)| own.as_ref().is_none_or(|own| own.carries(&row.market)));
                let Some(&(core, _)) = core else {
                    continue;
                };
                let usd = *rates
                    .entry(moon_core::symbol::resolve_quote(&row.market))
                    .or_insert_with(|| source.quote_usd_rate(*provider, &row.market));
                let offer = Offer::of(row, exchange.id, core, usd, min_volume);
                offers.extend(offer.filter(|offer| seen.insert(offer.id.clone())));
            }
        }
    }
    (offers, listed)
}

impl ScreenerPage for LevelView {
    /// Hidden, the page and its cells stop everything; back on screen they take the settings changed
    /// meanwhile and read what they missed. The grid keeps its coins, so what comes back is what was
    /// left.
    fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.adopt(cx);
            self.start(cx);
            cx.notify();
        } else {
            self.close_popup(cx);
            self.pulse_task = None;
            self.rank_task = None;
            // Stored now, acted on when the tab is back.
            self.take_coins(cx);
            self.typed_task = None;
            self.armed.update(cx, |armed, cx| armed.disarm(cx));
            for cell in &self.cells {
                cell.update(cx, |cell, cx| cell.rest(cx));
            }
        }
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
        self.show_figure_popup(false, cx);
        self.volumes
            .update(cx, |volumes, cx| volumes.show(false, cx));
    }
}

impl Focusable for LevelView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LevelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        // A grid is chosen without a window at hand; its fit is settled here, on the draw the
        // change asked for.
        let grid = fitting(self.prefs.grid, window, cx);
        if grid != self.grid || self.lay_out_anew {
            cx.defer_in(window, move |this, _, cx| this.resize(grid, cx));
        }
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let esc = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
                if esc && this.armed.update(cx, |armed, cx| armed.disarm(cx)) {
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(
                cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                    // A pointer that left the window straight from a cell still rests there for it.
                    let held = event.modifiers.secondary() && window.is_window_hovered();
                    for cell in &this.cells {
                        cell.update(cx, |cell, cx| cell.modifier(held, cx));
                    }
                }),
            )
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(self.controls(p, cx))
            .children(self.nothing_to_pick_by(p, cx))
            .child(self.body(p, cx))
    }
}
