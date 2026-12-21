//! The Levels tab: a grid of mini charts of the coins standing nearest to their levels.
//!
//! # What runs, and when
//!
//! Only while the tab is on screen. [`LevelView::set_shown`] drops every task behind another tab,
//! and closing the window drops the page; nothing is started again until the tab is back.
//!
//! - A **ranking**, at most once a minute and at once after a change of what the grid shows: the
//!   markets of the displayed cores' exchanges ([`select`]), their levels ([`scan`]) in slices on
//!   the background executor, then one pick for the whole grid. It reads the listing in memory and
//!   the local kline cache: no core and no exchange is asked anything.
//! - A **pulse** once a second: each cell looks whether its bars are due and whether its price moved
//!   ([`cell`]), and the tab whether its settings were edited elsewhere: the rows it picks coins by
//!   are Main's, and the chart's popup edits them too.
//!
//! # What repaints
//!
//! A cell repaints for its own change only. The page repaints when its controls, its exchanges or
//! its shape change, and while the first ranking runs, for its progress; the cells are cached views,
//! so that costs them nothing. The page's draw reads no `Backend`, not even under the auto-figures
//! popup ([`figures`]): a read there would repaint it for every order in the terminal.
//!
//! # What it asks of the network
//!
//! Only the chart's own top-up service, only for the history a coin lacks when it comes into a cell
//! ([`load`]). The service remembers what was asked and answered; the grid keeps no record beside it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use moon_chart::auto_figures::rank::fill_cells;
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::config::trade_sounds::exchange_key;
use moon_core::config::{ChartTheme, ScreenerLevels};
use moon_core::feed::ExchangeId;
use moon_core::market::MarketDataSource;
use moon_core::session::CoreId;
use moon_core::venue::{Brand, MarketKind};
use moon_ui::{MoonPalette, v_flex};

use super::auto_figures::{CacheSource, SLICE};
use super::open::open_coin;
use super::tabs::ScreenerPage;
use crate::workspace::DisplayOwner;
use crate::{Backend, design};

mod cell;
mod controls;
mod figures;
mod lines;
mod load;
mod prefs;
mod press;
mod scan;
mod select;

use cell::{CellStyle, LevelCell, OpenCoin, Shown};
use prefs::{Grid, Prefs};
use scan::{LevelScan, TfRows};
use select::{MarketId, Offer, Ranking, to_scan};

/// Between two pulses of the cells.
const PULSE: Duration = Duration::from_secs(1);
/// From the end of one ranking to the start of the next, ms.
const RANK_EVERY_MS: i64 = 60_000;
/// The same after a ranking that had nothing to offer: the cores are still connecting.
const RANK_AGAIN_MS: i64 = 5_000;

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
    brand: Option<Brand>,
    /// Its market-data providers, each with the displayed cores it serves in the trader's order.
    providers: Vec<(CoreId, Vec<CoreId>)>,
}

/// The Levels tab's page.
pub(super) struct LevelView {
    backend: Entity<Backend>,
    focus: FocusHandle,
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
    /// The cells, row by row; as many as `grid` holds once there is something to show.
    cells: Vec<Entity<LevelCell>>,
    ranking: Ranking,
    /// Whether a ranking has answered the exchanges and the volume floor chosen now: until one has,
    /// an empty grid is being worked on, not empty.
    ranked: bool,
    /// `(scanned, total)` of the ranking being worked on.
    progress: Option<(usize, usize)>,
    rank_due_ms: i64,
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
            let _ = this.update(cx, |this, cx| this.set_style(true, cx));
        })
        .detach();
        let mut this = Self {
            backend,
            focus: cx.focus_handle(),
            figures_popup: None,
            rows: rows_of(&prefs),
            grid: fitting(prefs.grid, window, cx),
            prefs,
            style,
            exchanges: Vec::new(),
            cells: Vec::new(),
            ranking: Ranking::default(),
            ranked: false,
            progress: None,
            rank_due_ms: 0,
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
            cx.notify();
        }
        // A theme or a language chosen in the settings window.
        let drawn = &self.style;
        if chart_theme(self.backend.read(cx)) != &drawn.theme
            || *rust_i18n::locale() != *drawn.locale
        {
            self.set_style(self.style.logos_ready, cx);
        }
        // Settings edited elsewhere: Main's rows, from a chart.
        self.adopt(cx);
        self.reread_figures(cx);
        if self.rank_task.is_none() && moon_core::util::time::now_unix_ms_i64() >= self.rank_due_ms
        {
            self.rank(cx);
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
        let sort = prefs.sort;
        // The chosen size, not what the window has room for now: a window made larger shows the rest
        // at once, each on a timeframe that was found for it.
        let cells = self.prefs.grid.cells();
        let shown: Vec<MarketId> = self
            .cells
            .iter()
            .filter_map(|cell| Some(cell.read(cx).holds()?.0.clone()))
            .collect();
        let held = self.ranking.held_over(&shown);
        self.progress = None;
        self.rank_task = Some(cx.spawn(async move |this, cx| {
            let (offers, listed, mut scan, mut reader) = cx
                .background_spawn(async move {
                    let (offers, listed) = offers_of(&source, &chosen, prefs.min_volume);
                    let wanted = to_scan(&offers, prefs.sort, prefs.tf, cells, &shown);
                    let sets = prefs
                        .tf
                        .judged()
                        .iter()
                        .map(|&tf| TfRows::new(&prefs.figures, tf))
                        .collect();
                    let now_ms = moon_core::util::time::now_unix_ms_i64();
                    let scan = LevelScan::new(wanted, sets, held, now_ms);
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
            let mut ranking = cx
                .background_spawn(async move { Ranking::new(offers, scan.into_near(), sort) })
                .await;
            ranking.listed = listed;
            let _ = this.update(cx, |this, cx| this.take_ranking(ranking, cx));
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

    fn take_ranking(&mut self, ranking: Ranking, cx: &mut Context<Self>) {
        let empty = ranking.order.is_empty();
        // Over a listing that has not arrived it is still the first one.
        let listed = ranking.listed;
        let looks_other = self.ranked != listed || empty != self.ranking.order.is_empty();
        self.rank_due_ms = moon_core::util::time::now_unix_ms_i64()
            + if empty { RANK_AGAIN_MS } else { RANK_EVERY_MS };
        self.rank_task = None;
        self.progress = None;
        // A core that reconnects has no listing for a moment: the coins stay, zooms and all.
        if !listed && !self.ranking.order.is_empty() && self.chosen().next().is_some() {
            return;
        }
        self.ranked = listed;
        self.ranking = ranking;
        self.fill(cx);
        if looks_other {
            cx.notify();
        }
    }

    /// Put the best of the ranking into the grid, moving as few cells as possible.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let count = self.grid.cells();
        let held: Vec<Option<(MarketId, TfId)>> = self
            .cells
            .iter()
            .map(|cell| cell.read(cx).holds().map(|(id, tf)| (id.clone(), tf)))
            .collect();
        let (shown, held_tf): (Vec<_>, Vec<_>) = held
            .into_iter()
            .map(|held| held.map_or((None, None), |(id, tf)| (Some(id), Some(tf))))
            .unzip();
        let picked = fill_cells(&self.ranking.order, &shown, count);
        let source = self.source(cx);
        let backend = self.backend.clone();
        let open: OpenCoin = Rc::new(move |target, app| open_coin(&backend, target, app));
        self.cells.truncate(count);
        while self.cells.len() < count {
            let (open, source) = (open.clone(), source.clone());
            let (style, rows) = (self.style.clone(), self.rows_on(TfId::M15));
            self.cells
                .push(cx.new(|_| LevelCell::new(open, source, style, rows)));
        }
        for (ix, pick) in picked.into_iter().enumerate() {
            let next = pick
                .and_then(|at| self.ranking.order.get(at))
                .and_then(|candidate| self.ranking.offer(&candidate.market))
                .map(|offer| {
                    let stays = shown.get(ix).and_then(Option::as_ref) == Some(&offer.id);
                    let held = held_tf.get(ix).copied().flatten().filter(|_| stays);
                    let tf = self.ranking.tf(&offer.id, self.prefs.tf, held);
                    self.shown_as(offer, tf)
                });
            let rows = self.rows_on(next.as_ref().map_or(TfId::M15, |next| next.tf));
            self.cells[ix].update(cx, |cell, cx| cell.show(next, rows, cx));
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
            brand: exchange.and_then(|e| e.brand),
            tf,
        }
    }

    /// The figure rows of a cell on `tf`.
    fn rows_on(&self, tf: TfId) -> Arc<TfRows> {
        match self.rows.get(&tf) {
            Some(rows) => rows.clone(),
            None => Arc::new(TfRows::new(&self.prefs.figures, tf)),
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
        self.adopt(cx);
    }

    /// Act on the settings as they are stored now.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        let next = Prefs::saved(&self.backend.read(cx).layout);
        if next == self.prefs {
            return;
        }
        let was = std::mem::replace(&mut self.prefs, next);
        // Only what the detectors read: a line drawn in another colour is found just the same.
        let mut figures = false;
        for (tf, rows) in rows_of(&self.prefs) {
            if self.rows.get(&tf).is_none_or(|held| *held != rows) {
                figures = true;
                self.rows.insert(tf, rows);
            }
        }
        self.set_style(self.style.logos_ready, cx);
        // What needs no ranking is on screen at once: another timeframe, other figures.
        if (figures || was.tf != self.prefs.tf) && !self.cells.is_empty() {
            self.ranking.forget_levels();
            self.fill(cx);
        }
        if figures || was.reranks(&self.prefs) {
            self.ranked &=
                was.exchange == self.prefs.exchange && was.min_volume == self.prefs.min_volume;
            self.rank_task = None;
            self.rank(cx);
        }
        cx.notify();
    }

    fn resize(&mut self, grid: Grid, cx: &mut Context<Self>) {
        if grid == self.grid {
            return;
        }
        self.grid = grid;
        if !self.ranking.order.is_empty() {
            self.fill(cx);
        }
        cx.notify();
    }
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
        .map(|tf| (tf, Arc::new(TfRows::new(&prefs.figures, tf))))
        .collect()
}

/// The colours the charts are drawn with now: the settings window's draft while one is open.
fn chart_theme(b: &Backend) -> &ChartTheme {
    b.preview.as_ref().unwrap_or(&b.config).chart_theme()
}

/// The style of the cells under `prefs`.
fn style_of(backend: &Entity<Backend>, prefs: &Prefs, logos_ready: bool, cx: &App) -> CellStyle {
    let b = backend.read(cx);
    CellStyle {
        theme: chart_theme(b).clone(),
        figures: prefs.figures.clone(),
        volume_bars: prefs.volume_bars,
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
    min_volume: f64,
) -> (Vec<Offer>, bool) {
    let mut listed = false;
    let mut seen = HashSet::new();
    let mut offers = Vec::new();
    for exchange in exchanges {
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
            self.pulse_task = None;
            self.rank_task = None;
            self.figures_popup = None;
            for cell in &self.cells {
                cell.update(cx, |cell, _| cell.rest());
            }
        }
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
        if grid != self.grid {
            cx.defer_in(window, move |this, _, cx| this.resize(grid, cx));
        }
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(self.controls(p, cx))
            .children(self.nothing_to_pick_by(p, cx))
            .child(self.body(p, cx))
    }
}
