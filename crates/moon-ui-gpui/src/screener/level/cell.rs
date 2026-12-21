//! One cell of the grid: a coin, its mini chart, and how near it is to its level.
//!
//! A cell is an entity of its own so that it repaints alone. What makes it: its bars or its lines
//! read anew ([`LevelCell::pulse`] starts that when a bar has closed or a top-up has landed), a live
//! price that moved, and the pointer. The page's one-second pulse asks each cell and nothing else
//! drives it, so a cell nobody shows costs nothing.

use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::mini_chart::{Viewport, series_slots};
use moon_core::config::ChartTheme;
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::market::kline_fill;
use moon_core::market::{ChartCandle, MarketDataSource};
use moon_core::session::CoreId;
use moon_core::util::fmt;
use moon_core::venue::Brand;
use moon_ui::{MoonPalette, MoonSpinner, h_flex, v_flex};
use rust_i18n::t;

use super::lines::{NearLevel, dress};
use super::load::{Job, Loaded, load};
use super::press::Press;
use super::scan::TfRows;
use super::select::MarketId;
use crate::chartdx::auto_figures_sync::caption::tf_key;
use crate::chartdx::input::notches::{notches, platform_line_scale};
use crate::design;
use crate::mini_chart::MiniChart;
use crate::panels::common::text_tooltip;

/// Bars a chart opens on.
const SHOWN_BARS: f64 = 120.0;
/// Share of the plot left empty right of the newest bar.
const BLANK_SHARE: f64 = 0.12;
/// How far outside its bars a chart reaches for the nearest level, in ranges of those bars.
const LEVEL_REACH: f64 = 1.0;
/// How many times more bars one wheel notch shows, or fewer.
const ZOOM_STEP: f64 = 1.25;
/// Trackpad travel that zooms as one wheel notch, in pixels.
const NOTCH_PX: f32 = 40.0;
/// After a bar closes, before it is read: the last trades of it are still on their way.
const CLOSE_LAG_MS: i64 = 3_000;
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
    pub(super) brand: Option<Brand>,
    pub(super) tf: TfId,
}

/// What a click on a coin does.
pub(super) type OpenCoin = Rc<dyn Fn((CoreId, String), &mut App)>;

pub(super) struct LevelCell {
    open: OpenCoin,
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
    press: Option<Press<Shown>>,
}

impl LevelCell {
    /// An empty cell.
    pub(super) fn new(
        open: OpenCoin,
        source: MarketDataSource,
        style: Rc<CellStyle>,
        rows: Arc<TfRows>,
    ) -> Self {
        Self {
            open,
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
            press: None,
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
            self.redraw();
        } else if was.event != self.rows.event {
            // The coin may stand here for another of its lines now, and the lines read next may be
            // the ones it has.
            self.redraw();
        }
        self.pulse(cx);
        cx.notify();
    }

    /// Drop the zoom and the shift the trader gave the chart: the grid starts over.
    pub(super) fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        if !std::mem::take(&mut self.moved) {
            return;
        }
        self.view = Viewport::latest(SHOWN_BARS, BLANK_SHARE, self.slots());
        self.redraw();
        cx.notify();
    }

    /// Draw by another style.
    pub(super) fn restyle(&mut self, style: Rc<CellStyle>, cx: &mut Context<Self>) {
        self.style = style;
        self.redraw();
        cx.notify();
    }

    /// The tab went behind another one: stop what is running. The next pulse reads the market anew.
    pub(super) fn rest(&mut self) {
        self.loading = None;
        self.due_ms = 0;
        self.press = None;
    }

    /// Once a second while the grid is on screen: read the market when a bar has closed or bars
    /// have landed, otherwise follow the live price.
    pub(super) fn pulse(&mut self, cx: &mut Context<Self>) {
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
        let changed = first
            || loaded.bars.revision != self.loaded.bars.revision
            || loaded.lines != self.loaded.lines
            || loaded.price_a_day_ago(read_ms) != self.loaded.price_a_day_ago(read_ms);
        let bars = std::mem::replace(&mut self.loaded, loaded).bars;
        if changed {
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
            self.view = Viewport::latest(SHOWN_BARS, BLANK_SHARE, len);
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
            &style.theme,
            now_ms,
            self.loaded.tick,
        );
        self.near = dressed.near;
        let price = f64::from(self.loaded.price.unwrap_or_default());
        let level = self.near.and_then(|near| near.price(price, now_ms));
        self.chart.edit(|spec| {
            spec.bars = self.loaded.bars.bars.clone();
            spec.tf_ms = self.rows.tf.ms();
            spec.view = self.view;
            spec.theme = style.theme.clone();
            spec.lines = dressed.figures;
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

    fn press_down(&mut self, event: &MouseDownEvent) {
        let slot_px = self
            .chart
            .scale()
            .map(|scale| scale.px_of(self.rows.tf.ms() as f64));
        self.press = self
            .shown
            .clone()
            .map(|shown| Press::new(shown, at(event.position), self.view, slot_px));
    }

    fn press_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // The button came up somewhere this cell was not told of.
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let len = self.slots();
        let view = self
            .press
            .as_mut()
            .zip(self.shown.as_ref())
            .and_then(|(press, shown)| press.drag(shown, at(event.position), len));
        if let Some(view) = view {
            self.look(view, cx);
        }
    }

    fn press_up(&mut self, cx: &mut Context<Self>) {
        if let Some(pressed) = self.press.take().and_then(Press::release) {
            (self.open)((pressed.core, pressed.id.market), cx);
        }
    }

    /// The line over the chart: whose it is on the left, where its price stands on the right.
    fn header(&self, shown: &Shown, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let logo = self
            .style
            .logos_ready
            .then_some(shown.brand)
            .flatten()
            .and_then(crate::media::exchange_logos::exchange_logo);
        let venue = shown.venue.clone();
        let edge = design::ui_px(cx, 12.0);
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        let price = self.loaded.price.map(f64::from).filter(|p| *p > 0.0);
        let change = price
            .zip(self.loaded.price_a_day_ago(now_ms))
            .and_then(|(price, before)| fmt::signed_pct((price / before - 1.0) * 100.0, 2));
        let distance = price
            .zip(self.near)
            .and_then(|(price, near)| near.distance(price, now_ms as f64))
            .and_then(distance_text);
        h_flex()
            .flex_none()
            .w_full()
            .h(design::fit_h_px(cx, 20.0, 14.0, 3.0))
            .px(design::ui_px(cx, 6.0))
            .gap(design::ui_px(cx, 6.0))
            .items_center()
            .child(
                h_flex()
                    .id("level-cell-coin")
                    .min_w_0()
                    .gap(design::ui_px(cx, 4.0))
                    .items_center()
                    .tooltip(text_tooltip(venue.clone()))
                    .map(|name| match logo {
                        Some(logo) => name.child(img(logo).flex_none().size(edge)),
                        None => name.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(design::t_caption(cx))
                                .text_color(design::moon(p.text_muted))
                                .child(venue),
                        ),
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(shown.coin.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(design::moon(p.text_muted))
                            .child(t!(tf_key(shown.tf)).to_string()),
                    ),
            )
            .child(div().flex_1())
            .children(change.map(|(text, sign)| {
                div()
                    .id("level-cell-change")
                    .flex_none()
                    .text_color(design::moon(design::delta_tone(sign).color(p)))
                    .tooltip(text_tooltip(t!("screener.level.change_tip").to_string()))
                    .child(text)
            }))
            .children(distance.map(|text| {
                div()
                    .id("level-cell-distance")
                    .flex_none()
                    .tooltip(text_tooltip(t!("screener.level.distance_tip").to_string()))
                    .child(text)
            }))
    }
}

/// A pointer position as plain numbers.
fn at(position: Point<Pixels>) -> (f32, f32) {
    (f32::from(position.x), f32::from(position.y))
}

/// The distance to a level as the header prints it: `0.42% · 1.30 ATR`, without the sign — which
/// side it is on is on the chart below. ATR is written so in every language.
fn distance_text((pct, atr): (f64, Option<f64>)) -> Option<String> {
    let pct = fmt::signed_pct(pct.abs(), 2)?.0;
    let pct = pct.trim_start_matches('+');
    Some(match atr.map(f64::abs).filter(|atr| atr.is_finite()) {
        Some(atr) => format!("{pct} · {atr:.2} ATR"),
        None => pct.to_string(),
    })
}

impl Render for LevelCell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::LEVEL_CELL_RENDER);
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
                    .cursor_pointer()
                    .on_scroll_wheel(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, _, _| this.press_down(event)),
                    )
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.press_move(event, cx)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.press_up(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.press = None),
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
    }
}

#[cfg(test)]
mod tests;
