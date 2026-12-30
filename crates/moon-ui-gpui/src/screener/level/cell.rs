//! One cell of the grid: a coin, its mini chart, and how near it is to its level.
//!
//! A cell is an entity of its own so that it repaints alone. What makes it: its bars or its lines
//! read anew ([`LevelCell::pulse`] starts that when a bar has closed or a top-up has landed), a live
//! price that moved, an alert set or taken off anywhere, the armed tool, and the pointer. The page's one-second pulse
//! asks each cell and nothing else drives it, so a cell nobody shows costs nothing; the blink of a
//! coin that has just come in ([`super::arrival`]) runs its own short timer and ends.
//!
//! The view opens on the level the coin stands here for, seen from its first touch
//! (`moon_chart::mini_chart::focus_bars`), and stays so wide while the coin is in the cell: a level
//! that comes nearer meanwhile must not zoom the chart under the trader's eyes. In the preview beside
//! the coin table it opens on the last bars instead ([`CellPlace`]).

use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::auto_figures::FoundShape;
use moon_chart::auto_figures::scan::MarketLine;
use moon_chart::mini_chart::{FocusLevel, Viewport, focus_bars, series_slots};
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::config::{ChartTheme, RulerDrag};
use moon_core::market::kline_fill::{self, Priority};
use moon_core::market::{ChartCandle, MarketDataSource};
use moon_core::session::CoreId;
use moon_core::venue::Brand;
use moon_ui::{MoonPalette, MoonSpinner, v_flex};
use rust_i18n::t;

use super::alerts::{Alerts, Hot};
use super::armed::{Armed, Tool};
use super::arrival::Arrival;
use super::host::CellHost;
use super::lines::{NearLevel, any_swept, dress, main_line};
use super::load::{Job, Loaded, load};
use super::press::Press;
use super::scan::TfRows;
use super::select::MarketId;
use crate::chartdx::input::notches::{notches, platform_line_scale};
use crate::design;
use crate::mini_chart::MiniChart;

mod header;
mod pointed;
mod tools;

use tools::Measure;

/// Share of the plot left empty right of the newest bar on the grid.
const BLANK_SHARE: f64 = 0.12;
/// The same in the preview: one coin is looked at there, and the room is for where it may go.
const PREVIEW_BLANK_SHARE: f64 = 0.4;
/// The bars the preview opens on.
const PREVIEW_BARS: f64 = 200.0;
/// How far outside its bars a chart reaches for the nearest level, in ranges of those bars.
const LEVEL_REACH: f64 = 1.0;
/// How many times more bars one wheel notch shows, or fewer.
const ZOOM_STEP: f64 = 1.25;
/// Trackpad travel that zooms as one wheel notch, in pixels.
const NOTCH_PX: f32 = 40.0;
/// After a bar closes, before it is read: the last trades of it are still on their way.
pub(super) const CLOSE_LAG_MS: i64 = 3_000;
/// Before a read that did not happen is tried again.
const RETRY_MS: i64 = 2_000;
/// Between two looks at history the top-up service has not answered for yet: as long as it waits
/// itself before it takes up again what it gave up on. An answer that brought bars is read at once.
const OWED_MS: i64 = kline_fill::RETRY_AFTER.as_millis() as i64;

/// What the cells have in common.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CellStyle {
    pub(super) theme: ChartTheme,
    /// The set the lines were found by: their styles, captions and opacity.
    pub(super) figures: AutoFiguresCfg,
    pub(super) volume_bars: bool,
    /// The modifier that turns a drag into the percent ruler, the chart's own.
    pub(super) ruler_drag: RulerDrag,
    /// Whether the exchange logos are rasterized; until then a cell names its exchange.
    pub(super) logos_ready: bool,
    /// The captions on the lines are words of this language.
    pub(super) locale: String,
}

/// What a cell shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shown {
    pub(super) id: MarketId,
    /// The core the coin is opened on.
    pub(super) core: CoreId,
    pub(super) coin: SharedString,
    pub(super) venue: SharedString,
    pub(super) private_venue: bool,
    pub(super) brand: Option<Brand>,
    pub(super) tf: TfId,
}

/// Where a cell stands. It decides what the chart opens on, what the header has to say, and how soon
/// the history it lacks is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellPlace {
    /// On the grid, for a level: it opens on that level and names its coin.
    Grid,
    /// Beside the coin table ([`super::preview`]), for the coin chosen there: it opens on the last
    /// bars, whatever levels they stand at, and the header over all its charts names the coin.
    Preview,
}

impl CellPlace {
    /// Share of the plot left empty right of the newest bar.
    fn blank_share(self) -> f64 {
        match self {
            Self::Grid => BLANK_SHARE,
            Self::Preview => PREVIEW_BLANK_SHARE,
        }
    }

    /// The bars the view opens on over a coin standing here for `level`.
    fn bars(self, level: Option<FocusLevel>) -> f64 {
        match self {
            Self::Grid => focus_bars(level),
            Self::Preview => PREVIEW_BARS,
        }
    }

    /// The trader waits for the one coin he chose, as for a chart; a grid is filled in its turn.
    fn priority(self) -> Priority {
        match self {
            Self::Grid => Priority::Background,
            Self::Preview => Priority::Now,
        }
    }
}

pub(super) struct LevelCell {
    place: CellPlace,
    host: Rc<dyn CellHost>,
    armed: Entity<Armed>,
    source: MarketDataSource,
    style: Rc<CellStyle>,
    shown: Option<Shown>,
    rows: Arc<TfRows>,
    loaded: Loaded,
    near: Option<NearLevel>,
    /// A read in flight; dropping it cancels its result.
    loading: Option<Task<()>>,
    /// When the bars are read next, Unix ms; zero for at once.
    due_ms: i64,
    chart: MiniChart,
    view: Viewport,
    /// The trader moved the view: new bars no longer reset it.
    moved: bool,
    /// The bars the view opens on ([`focus_bars`]).
    opening: f64,
    /// `opening` was found with the coin's history in and stands until the coin leaves.
    opened: bool,
    press: Option<Press<Shown>>,
    /// The percent ruler over the chart.
    ruler: Option<Measure>,
    alerts: Alerts,
    /// Where the pointer rests over the chart with no button held.
    pointer: Option<Point<Pixels>>,
    /// The line it points at while Ctrl (Command on macOS) is held, by its place in `loaded.lines`.
    pointed: Option<usize>,
    pub(super) arrival: Arrival,
}

impl LevelCell {
    /// An empty cell.
    pub(super) fn new(
        place: CellPlace,
        host: Rc<dyn CellHost>,
        armed: Entity<Armed>,
        source: MarketDataSource,
        style: Rc<CellStyle>,
        rows: Arc<TfRows>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&armed, |this, armed, cx| {
            this.follow_armed(armed.read(cx).tool(), cx);
            cx.notify();
        })
        .detach();
        Self {
            place,
            host,
            armed,
            source,
            style,
            shown: None,
            rows,
            loaded: Loaded::default(),
            near: None,
            loading: None,
            due_ms: 0,
            chart: MiniChart::default(),
            view: Viewport::default(),
            moved: false,
            opening: place.bars(None),
            opened: false,
            press: None,
            ruler: None,
            alerts: Alerts::default(),
            pointer: None,
            pointed: None,
            arrival: Arrival::default(),
        }
    }

    /// The market in the cell and the timeframe it is on.
    pub(super) fn holds(&self) -> Option<(&MarketId, TfId)> {
        self.shown.as_ref().map(|shown| (&shown.id, shown.tf))
    }

    /// Put `shown` into the cell, or empty it. What the cell already shows stays as it is, zoom
    /// included; another coin or timeframe starts from nothing.
    ///
    /// Args:
    ///     rows: The figure rows of its timeframe; other rows read the market again.
    pub(super) fn show(&mut self, shown: Option<Shown>, rows: Arc<TfRows>, cx: &mut Context<Self>) {
        let same = self.holds() == shown.as_ref().map(|shown| (&shown.id, shown.tf));
        if same && self.shown == shown && Arc::ptr_eq(&self.rows, &rows) {
            return;
        }
        self.shown = shown;
        let was = std::mem::replace(&mut self.rows, rows);
        self.loading = None;
        self.due_ms = 0;
        if !same {
            self.loaded = Loaded::default();
            self.near = None;
            self.moved = false;
            self.opening = self.place.bars(None);
            self.opened = false;
            self.alerts = Alerts::default();
            self.pointed = None;
            self.arrival.stop();
            self.drop_ruler(cx);
            // A chart of its own: the last one's scale would price a click on this coin.
            self.chart = MiniChart::default();
            self.redraw();
        } else if was.event != self.rows.event {
            // The coin may stand here for another of its lines now, and the lines read next may be
            // the ones it has.
            self.redraw();
        }
        self.pulse(cx);
        cx.notify();
    }

    /// Open the chart anew, whatever zoom and shift the trader gave it: the grid starts over.
    pub(super) fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        self.drop_ruler(cx);
        let dropped = self.drop_line();
        self.moved = false;
        self.opening = self.focus();
        // With a read still to come the level is judged once more, by what it brings.
        self.opened = self.loaded.settled && self.loading.is_none() && self.due_ms > 0;
        let view = Viewport::latest(self.opening, self.place.blank_share(), self.slots());
        if view != self.view {
            self.view = view;
            self.redraw();
            cx.notify();
        } else if dropped {
            cx.notify();
        }
    }

    /// The line the coin stands on the grid for.
    fn main(&self) -> Option<&MarketLine> {
        main_line(&self.loaded.lines, &self.style.figures, self.rows.event)
            .map(|ix| &self.loaded.lines[ix])
    }

    /// The bars that show the level the coin stands on the grid for.
    fn focus(&self) -> f64 {
        let newest = self.loaded.bars.bars.last().map(|bar| bar.t_open_ms);
        let level = self.main().zip(newest).and_then(|(line, newest)| {
            // An extreme of a period is drawn from the period's start and touched where it was set.
            let touched_ms = match (line.found.shape, line.found.touches.first()) {
                (FoundShape::Squeeze { .. }, _) | (_, None) => line.found.born_ms(),
                (_, Some(first)) => first.t_ms,
            };
            Some(FocusLevel {
                since: (newest - touched_ms) / self.rows.tf.ms() as f64 + 1.0,
                ranked_atr: line.ranked_atr()?,
            })
        });
        self.place.bars(level)
    }

    /// Draw by another style.
    pub(super) fn restyle(&mut self, style: Rc<CellStyle>, cx: &mut Context<Self>) {
        self.style = style;
        self.redraw();
        cx.notify();
    }

    /// The tab went behind another one: stop what is running. The next pulse reads the market anew.
    pub(super) fn rest(&mut self, cx: &mut Context<Self>) {
        self.loading = None;
        self.due_ms = 0;
        // What is received meanwhile leaves memory unseen: what is missing then is asked for anew.
        self.loaded.settled = false;
        self.press = None;
        self.drop_ruler(cx);
        self.drop_line();
        self.heat(Hot::Nothing, cx);
        self.point(None, false, cx);
        self.arrival.stop();
    }

    /// Once a second while the grid is on screen: read the market when a bar has closed or bars
    /// have landed, otherwise follow the live price — and read it anew when that price is past a level
    /// a wick ends ([`any_swept`]).
    pub(super) fn pulse(&mut self, cx: &mut Context<Self>) {
        self.follow_alerts(cx);
        let Some(shown) = &self.shown else {
            return;
        };
        if self.loading.is_some() {
            return;
        }
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        let (key, seen) = self.loaded.topup;
        if now_ms >= self.due_ms || kline_fill::shared().landed(key) != seen {
            return self.load(now_ms, cx);
        }
        if let Ok(price) = self.source.latest_price(shown.core, &shown.id.market)
            && self.loaded.price != Some(price)
        {
            self.loaded.price = Some(price);
            let bars = self.loaded.bars.with_price(price, shown.tf.ms(), now_ms);
            if bars.revision != self.loaded.bars.revision {
                self.set_bars(bars);
            }
            cx.notify();
            if any_swept(&self.loaded.lines, &self.rows.rows, price) {
                self.load(now_ms, cx);
            }
        }
    }

    /// The next read of the coin in the cell.
    fn job(&self, now_ms: i64) -> Option<Job> {
        let shown = self.shown.as_ref()?;
        Some(Job {
            source: self.source.clone(),
            core: shown.core,
            market: shown.id.market.clone(),
            rows: self.rows.clone(),
            ask: !self.loaded.settled,
            priority: self.place.priority(),
            held: self.loaded.bars.bars.clone(),
            now_ms,
        })
    }

    /// Read the market in the background.
    fn load(&mut self, now_ms: i64, cx: &mut Context<Self>) {
        let Some(job) = self.job(now_ms) else {
            return;
        };
        self.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = cx.background_spawn(async move { load(&job) }).await;
            let _ = this.update(cx, |this, cx| this.take(loaded, now_ms, cx));
        }));
    }

    /// Take what a read brought. A repaint only when it differs from what is drawn.
    fn take(&mut self, loaded: Option<Loaded>, read_ms: i64, cx: &mut Context<Self>) {
        self.loading = None;
        let Some(loaded) = loaded else {
            self.due_ms = read_ms + RETRY_MS;
            return;
        };
        let tf_ms = self.rows.tf.ms();
        let closes_ms = (read_ms.div_euclid(tf_ms) + 1) * tf_ms + CLOSE_LAG_MS;
        self.due_ms = match loaded.settled {
            true => closes_ms,
            false => closes_ms.min(read_ms + OWED_MS),
        };
        let first = self.loaded.bars.bars.is_empty();
        let mut changed = first
            || loaded.bars.revision != self.loaded.bars.revision
            || loaded.lines != self.loaded.lines
            || loaded.price_a_day_ago(read_ms) != self.loaded.price_a_day_ago(read_ms);
        let bars = std::mem::replace(&mut self.loaded, loaded).bars;
        if !self.opened {
            let opening = self.focus();
            changed |= opening != self.opening;
            self.opening = opening;
            self.opened = self.loaded.settled;
        }
        if changed {
            // Another line may have taken its place in the list.
            self.pointed = self
                .pointed
                .and(self.pointer)
                .and_then(|at| self.line_under(at));
            self.follow(&bars.bars);
            self.redraw();
            cx.notify();
        }
    }

    /// The live price moved the forming bar, or opened the next one.
    fn set_bars(&mut self, bars: moon_core::market::mini_bars::MiniBars) {
        let old = std::mem::replace(&mut self.loaded.bars, bars);
        self.follow(&old.bars);
        let (bars, view) = (self.loaded.bars.bars.clone(), self.view);
        self.chart.edit(|spec| {
            spec.bars = bars;
            spec.view = view;
        });
    }

    /// The length of the series in bar slots.
    fn slots(&self) -> f64 {
        series_slots(&self.loaded.bars.bars, self.rows.tf.ms())
    }

    /// Keep the view over a series that was `old`: on the newest bars until the trader moves it, on
    /// the bars he moved it to from then on.
    fn follow(&mut self, old: &[ChartCandle]) {
        let len = self.slots();
        if !self.moved {
            self.view = Viewport::latest(self.opening, self.place.blank_share(), len);
            return;
        }
        let newest = |bars: &[ChartCandle]| bars.last().map_or(0.0, |b| b.t_open_ms);
        let added = (newest(&self.loaded.bars.bars) - newest(old)) / self.rows.tf.ms() as f64;
        self.view = self.view.follow(added.max(0.0), len);
    }

    /// Hand the chart everything it shows.
    fn redraw(&mut self) {
        let style = &self.style;
        let now_ms = moon_core::util::time::now_unix_ms_i64() as f64;
        let dressed = dress(
            &self.loaded.lines,
            &style.figures,
            self.rows.event,
            self.pointed,
            &style.theme,
            now_ms,
            self.loaded.tick,
        );
        self.near = dressed.near;
        let price = f64::from(self.loaded.price.unwrap_or_default());
        let level = self.near.and_then(|near| near.price(price, now_ms));
        let caption = t!("alerts.col.alert");
        let mut lines = dressed.figures;
        lines.extend(self.alerts.drawn(&caption, self.loaded.tick));
        self.chart.edit(|spec| {
            spec.bars = self.loaded.bars.bars.clone();
            spec.tf_ms = self.rows.tf.ms();
            spec.view = self.view;
            spec.theme = style.theme.clone();
            spec.lines = lines;
            spec.bands = dressed.bands;
            spec.keep_prices = level.into_iter().collect();
            spec.keep_reach = LEVEL_REACH;
            spec.volume = style.volume_bars;
            spec.axes = true;
            spec.price_tick = self.loaded.tick;
        });
    }

    /// Show another part of the series.
    fn look(&mut self, view: Viewport, cx: &mut Context<Self>) {
        if view == self.view {
            return;
        }
        self.view = view;
        self.moved = true;
        self.chart.edit(|spec| spec.view = view);
        cx.notify();
    }

    /// The wheel zooms around the pointer.
    fn wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        // The lines move away from under the pointer.
        self.point(None, false, cx);
        self.heat(Hot::Nothing, cx);
        let turned = match event.delta {
            ScrollDelta::Lines(lines) => notches(lines.y, platform_line_scale(false)),
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / NOTCH_PX,
        };
        let Some(scale) = self.chart.scale().filter(|_| turned != 0.0) else {
            return;
        };
        let plot = scale.plot();
        let anchor = (f32::from(event.position.x) - plot.left) / plot.width();
        let factor = ZOOM_STEP.powf(-f64::from(turned));
        let view = self.view.zoom(factor, f64::from(anchor), self.slots());
        self.look(view, cx);
    }

    fn press_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.press = None;
        self.point(None, false, cx);
        let cleared = self.clear_measured(cx);
        if self.press_armed(event.position, cx)
            || self.press_ruler(event, cx)
            || cleared
            || self.press_cross(event.position, cx)
        {
            return;
        }
        let slot_px = self
            .chart
            .scale()
            .map(|scale| scale.px_of(self.rows.tf.ms() as f64));
        self.press = self
            .shown
            .clone()
            .map(|shown| Press::new(shown, at(event.position), self.view, slot_px));
        self.take_line(event.position, cx);
    }

    fn press_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // The button came up somewhere this cell was not told of.
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            self.leave_ruler(cx);
            if self.drop_line() {
                cx.notify();
            }
            self.heat(self.under(event.position, cx), cx);
            self.point(Some(event.position), event.modifiers.secondary(), cx);
            return;
        }
        if self.move_ruler(event, cx) {
            return;
        }
        let len = self.slots();
        let view = self
            .press
            .as_mut()
            .zip(self.shown.as_ref())
            .and_then(|(press, shown)| press.drag(shown, at(event.position), len));
        match view {
            Some(_) if self.alerts.held.is_some() => self.drag_line(event.position, cx),
            Some(view) => self.look(view, cx),
            None => {}
        }
    }

    fn press_up(&mut self, cx: &mut Context<Self>) {
        self.leave_ruler(cx);
        if let Some(pressed) = self.press.take().and_then(Press::release) {
            self.alerts.held = None;
            self.host
                .open(pressed.core, pressed.id.market, pressed.tf, cx);
        }
        self.leave_line(cx);
    }
}

/// A pointer position as plain numbers.
fn at(position: Point<Pixels>) -> (f32, f32) {
    (f32::from(position.x), f32::from(position.y))
}

impl Render for LevelCell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::LEVEL_CELL_RENDER);
        self.revalidate(window.modifiers().secondary());
        let p = MoonPalette::active(cx);
        let frame = v_flex()
            .id("level-cell")
            .size_full()
            .overflow_hidden()
            .rounded(design::r_button(cx))
            .border_1()
            .border_color(design::moon(p.border))
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .text_color(design::moon(p.text));
        let Some(shown) = &self.shown else {
            return frame;
        };
        let empty = self.loaded.bars.bars.is_empty();
        frame
            .hover(|cell| cell.border_color(design::moon(p.border_hover)))
            .child(self.header(shown, p, cx))
            .child(
                div()
                    .id("level-cell-chart")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .cursor(match (self.armed.read(cx).tool(), self.alerts.hot) {
                        (Some(Tool::Ruler), _) => CursorStyle::Crosshair,
                        (Some(Tool::Bell), _) if self.alerts.ready => CursorStyle::Crosshair,
                        (Some(Tool::Bell), _) | (_, Hot::Locked) => {
                            CursorStyle::OperationNotAllowed
                        }
                        (_, Hot::Line) => CursorStyle::ResizeUpDown,
                        (_, Hot::Nothing | Hot::Cross(..)) => CursorStyle::PointingHand,
                    })
                    .on_scroll_wheel(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, _, cx| this.press_down(event, cx)),
                    )
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.press_move(event, cx)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.press_up(cx)),
                    )
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !over {
                            this.heat(Hot::Nothing, cx);
                            this.point(None, false, cx);
                        }
                    }))
                    // The next press anywhere else, a header or another chart, takes it off too.
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.clear_measured(cx);
                    }))
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.press = None;
                            this.leave_ruler(cx);
                            this.leave_line(cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event, window, cx| this.alert_menu(event, window, cx)),
                    )
                    .map(|plot| match empty {
                        false => plot.child(self.chart.element().size_full()),
                        // Nothing to draw: reading it now, or waiting for the exchange's answer.
                        true => plot
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(design::ui_font())
                            .text_color(design::moon(p.text_muted))
                            .map(|plot| match self.loading.is_some() {
                                true => plot.child(MoonSpinner::new()),
                                false => plot.child(t!("screener.level.no_candles").to_string()),
                            }),
                    }),
            )
            .children(self.arrival.frame(p, design::r_button(cx)))
            .children(self.card(window, p, cx))
    }
}

#[cfg(test)]
mod tests;
