//! The preview beside the coin table: the coin chosen there, in the cells the Levels grid is made of.
//!
//! One chart, or four timeframes of the coin at once ([`charts`]), under one header that names it, and
//! under them a line with two figures of the coin ([`stats`]). A cell does here what it does on the grid —
//! the lines, the bell, the ruler, an alert dragged by its line, a click that
//! opens the coin — and is told only that it stands beside the table ([`CellPlace::Preview`]). The lines
//! and the turnover bars are the ones the Levels tab is set to; its event is not asked for, or a coin
//! without one would be drawn with no line at all.
//!
//! # What runs, and when
//!
//! Only while the preview is on screen ([`CoinPreview::set_shown`]): a pulse of the cells once a second,
//! the pause between two coins of a trader who runs through the rows, and the correlation being read, once
//! per coin and per five minutes, or a little oftener while there is nothing to tell it from. The table tells it which coin to show and that coin's turnover of
//! the last minute, which repaints the preview's own frame when its printed text changes and no chart. No
//! draw here reads `Backend` (see [`super`]).
//!
//! # What it asks of the network
//!
//! What its cells ask ([`super::load`]): the candles the shown coin lacks, as soon as a chart asks for
//! its own, and no other coin's. The figures under them ask for nothing.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use moon_core::config::WindowLayout;
use moon_core::config::auto_figures::{TfId, TfSource};
use moon_core::session::CoreId;
use moon_core::symbol::strip_contract_suffix;
use moon_core::venue::Brand;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonPalette, MoonSegmentItem,
    MoonSegmentedControl, h_flex, v_flex,
};
use rust_i18n::t;

use super::armed::Armed;
use super::cell::{CellPlace, CellStyle, LevelCell, Shown};
use super::controls::grid_of;
use super::host::CellHost;
use super::prefs::{Prefs, TIMEFRAMES};
use super::scan::TfRows;
use super::select::MarketId;
use super::{PULSE, outdated, rows_of, style_of, take_rows};
use crate::panels::common::text_tooltip;
use crate::panels::tf_source_label;
use crate::screener::table::Entry;
use crate::{Backend, design};

mod charts;
mod stats;

use charts::Charts;
pub(in crate::screener) use charts::{four_timeframes, set_four_timeframe};
use stats::Stats;
pub(in crate::screener) use stats::{set_shows_stats, shows_stats};

/// How long a coin has to stay chosen before it takes the place of one that has only just come: the
/// rows a held key runs through are neither read nor asked about.
const STEP_PAUSE: Duration = Duration::from_millis(200);

/// Design-unit width the coin's name and the buttons before it keep in the header before the controls
/// go under them.
const NAME_W: f32 = 170.0;

/// The trader asked for the row this many rows further, from the preview's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::screener) struct Step(pub(in crate::screener) isize);

/// A coin as the preview is told to show it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::screener) struct PreviewCoin {
    id: MarketId,
    /// The core its data is read through, and a click opens it on.
    core: CoreId,
    coin: SharedString,
    venue: SharedString,
    private_venue: bool,
    brand: Option<Brand>,
}

impl PreviewCoin {
    /// The coin of a table row, or `None` while the core of the row has not named its exchange: there
    /// is nowhere to read its candles from yet.
    pub(in crate::screener) fn of(entry: &Entry) -> Option<Self> {
        Some(Self {
            id: MarketId::new(entry.venue.id?, entry.row.market.clone()),
            core: entry.row.core,
            coin: strip_contract_suffix(&entry.row.coin).to_string().into(),
            venue: entry.venue.label.clone(),
            private_venue: entry.venue.private,
            brand: entry.venue.brand,
        })
    }

    /// The coin as a cell shows it on `tf`.
    fn on(&self, tf: TfId) -> Shown {
        Shown {
            id: self.id.clone(),
            core: self.core,
            coin: self.coin.clone(),
            venue: self.venue.clone(),
            private_venue: self.private_venue,
            brand: self.brand,
            tf,
        }
    }
}

/// The Levels tab's settings as the preview draws by them.
fn prefs_of(layout: &WindowLayout) -> Prefs {
    Prefs {
        event: None,
        ..Prefs::saved(layout)
    }
}

/// The preview of the coin chosen in the table.
pub(in crate::screener) struct CoinPreview {
    backend: Entity<Backend>,
    /// The tool its cells share.
    armed: Entity<Armed>,
    prefs: Prefs,
    style: Rc<CellStyle>,
    rows: HashMap<TfId, Arc<TfRows>>,
    charts: Charts,
    /// The coin on screen.
    coin: Option<PreviewCoin>,
    /// The coin chosen: on screen once the pause is over.
    chosen: Option<PreviewCoin>,
    /// One per chart, none before the first coin.
    cells: Vec<Entity<LevelCell>>,
    /// Whether the table has a row before the coin's and one after it.
    ways: (bool, bool),
    /// Whether the figures under the charts are shown.
    stats_on: bool,
    stats: Stats,
    /// The turnover of the chosen coin's last minute, as the table has it.
    volume: Option<f64>,
    pulse_task: Option<Task<()>>,
    pause_task: Option<Task<()>>,
    /// The correlation being read.
    btc_task: Option<Task<()>>,
    shown: bool,
}

impl CoinPreview {
    /// A preview that is not on screen yet.
    ///
    /// Args:
    ///     page: The keyboard of the tab: an armed tool takes it, so that Esc puts the tool down.
    pub(in crate::screener) fn new(
        backend: Entity<Backend>,
        page: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = prefs_of(&backend.read(cx).layout);
        Self {
            armed: cx.new(|_| Armed::new(page)),
            style: Rc::new(style_of(&backend, &prefs, false, cx)),
            rows: rows_of(&prefs),
            charts: Charts::saved(&backend.read(cx).layout),
            stats_on: shows_stats(&backend.read(cx).layout),
            stats: Stats::default(),
            volume: None,
            prefs,
            backend,
            coin: None,
            chosen: None,
            cells: Vec::new(),
            ways: (false, false),
            pulse_task: None,
            pause_task: None,
            btc_task: None,
            shown: false,
        }
    }

    /// Show `coin`. Another one that comes right after it waits until the trader stops
    /// ([`STEP_PAUSE`]).
    pub(in crate::screener) fn show(&mut self, coin: Option<PreviewCoin>, cx: &mut Context<Self>) {
        if self.chosen == coin {
            return;
        }
        self.chosen = coin;
        if !self.shown {
            return;
        }
        let running = self.pause_task.is_some();
        self.pause_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STEP_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.pause_task = None;
                this.settle(cx);
            });
        }));
        if !running {
            self.settle(cx);
        }
    }

    /// Put the chosen coin on screen.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.coin != self.chosen {
            self.coin = self.chosen.clone();
            self.stats = Stats::default();
            self.btc_task = None;
            self.follow_btc(cx);
            self.fill(cx);
            cx.notify();
        }
    }

    /// Hand every chart the coin on its timeframe. A chart that shows it already stays as it is.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let Some(coin) = &self.coin else {
            self.cells.clear();
            return;
        };
        let timeframes = self.charts.timeframes();
        self.cells.truncate(timeframes.len());
        for (ix, &tf) in timeframes.iter().enumerate() {
            let rows = self.rows[&tf].clone();
            if ix == self.cells.len() {
                let host: Rc<dyn CellHost> = Rc::new(self.backend.clone());
                let source = self.backend.read(cx).session.market_source();
                let (armed, style, rows) = (self.armed.clone(), self.style.clone(), rows.clone());
                self.cells.push(cx.new(|cx| {
                    LevelCell::new(CellPlace::Preview, host, armed, source, style, rows, cx)
                }));
            }
            let next = coin.on(tf);
            self.cells[ix].update(cx, |cell, cx| cell.show(Some(next), rows, cx));
        }
    }

    /// The preview came on screen, or left it: another tab, a window with no room for it, or its
    /// switch. Off screen nothing runs; back, it shows the coin chosen meanwhile.
    pub(in crate::screener) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.settle(cx);
            self.pulse(cx);
            self.pulse_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PULSE).await;
                    if this.update(cx, |this, cx| this.pulse(cx)).is_err() {
                        return;
                    }
                }
            }));
        } else {
            self.pulse_task = None;
            self.pause_task = None;
            self.btc_task = None;
            self.disarm(cx);
            for cell in &self.cells {
                cell.update(cx, |cell, cx| cell.rest(cx));
            }
        }
    }

    /// One second passed.
    fn pulse(&mut self, cx: &mut Context<Self>) {
        self.adopt(cx);
        self.follow_btc(cx);
        for cell in &self.cells {
            cell.update(cx, |cell, cx| cell.pulse(cx));
        }
    }

    /// Act on what was changed elsewhere: the four timeframes and the figures under them in the gear, the
    /// lines and the turnover bars of the Levels tab, the theme, the language, the ruler's modifier.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let (charts, stats_on) = (Charts::saved(&b.layout), shows_stats(&b.layout));
        if (charts, stats_on) != (self.charts, self.stats_on) {
            (self.charts, self.stats_on) = (charts, stats_on);
            self.fill(cx);
            cx.notify();
        }
        let b = self.backend.read(cx);
        let prefs = prefs_of(&b.layout);
        if prefs == self.prefs && !outdated(&self.style, b) {
            return;
        }
        self.prefs = prefs;
        self.restyle(self.style.logos_ready, cx);
        if take_rows(&mut self.rows, &self.prefs) {
            self.fill(cx);
        }
    }

    /// The exchange logos are rasterized: the header may draw one.
    pub(in crate::screener) fn logos_ready(&mut self, cx: &mut Context<Self>) {
        self.restyle(true, cx);
    }

    /// Hand the cells a new style when anything in it moved.
    fn restyle(&mut self, logos_ready: bool, cx: &mut Context<Self>) {
        let style = style_of(&self.backend, &self.prefs, logos_ready, cx);
        if style == *self.style {
            return;
        }
        self.style = Rc::new(style);
        for cell in &self.cells {
            let style = self.style.clone();
            cell.update(cx, |cell, cx| cell.restyle(style, cx));
        }
        cx.notify();
    }

    /// Whether there is a row to step back to and one to step on to.
    pub(in crate::screener) fn set_ways(&mut self, ways: (bool, bool), cx: &mut Context<Self>) {
        if self.ways != ways {
            self.ways = ways;
            cx.notify();
        }
    }

    /// The key that shows what a line is was pressed or let go.
    pub(in crate::screener) fn modifier(&mut self, held: bool, cx: &mut Context<Self>) {
        for cell in &self.cells {
            cell.update(cx, |cell, cx| cell.modifier(held, cx));
        }
    }

    /// Put down an armed tool.
    ///
    /// Returns:
    ///     Whether one was armed.
    pub(in crate::screener) fn disarm(&mut self, cx: &mut Context<Self>) -> bool {
        self.armed.update(cx, |armed, cx| armed.disarm(cx))
    }

    /// Show other charts of the coin, and keep the choice.
    fn choose(&mut self, charts: Charts, cx: &mut Context<Self>) {
        if self.charts == charts {
            return;
        }
        self.charts = charts;
        self.backend.update(cx, |b, _| {
            charts.store(b.layout.screener_coins.get_or_insert_default());
            b.layout_dirty = true;
        });
        self.fill(cx);
        cx.notify();
    }

    /// The coin and its exchange, the way to its neighbours in the table, and what is charted. On a
    /// narrow preview the second half goes under the first.
    fn header(&self, coin: &PreviewCoin, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let gap = design::ui_px(cx, 6.0);
        let logo = self
            .style
            .logos_ready
            .then_some(coin.brand)
            .flatten()
            .and_then(crate::media::exchange_logos::exchange_logo);
        let name = h_flex()
            .id("screener-preview-name")
            .flex_1()
            .min_w_0()
            .gap(gap)
            .items_center()
            .tooltip(text_tooltip(format!("{} · {}", coin.coin, coin.venue)))
            .children(logo.map(|logo| img(logo).flex_none().size(design::ui_px(cx, 14.0))))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(coin.coin.clone())
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(crate::problem_report::covers::covered_if(
                coin.private_venue,
                div()
                    .flex_shrink_1()
                    .min_w_0()
                    .truncate()
                    .text_color(design::moon(p.text_muted))
                    .child(coin.venue.clone()),
            ));
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .px(design::ui_px(cx, 8.0))
            .pt(design::ui_px(cx, 6.0))
            .gap(gap)
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(design::ui_px(cx, NAME_W))
                    .gap(gap)
                    .items_center()
                    .child(self.way(-1, self.ways.0, cx))
                    .child(self.way(1, self.ways.1, cx))
                    .child(name),
            )
            .child(self.counts(cx))
            // Four charts have no timeframe in common, and each names its own.
            .children((!self.charts.four).then(|| self.timeframes(cx)))
    }

    /// The button to the coin one row up (`by` below zero) or down.
    fn way(&self, by: isize, open: bool, cx: &Context<Self>) -> impl IntoElement {
        let (id, icon, tip) = match by < 0 {
            true => (
                "screener-preview-back",
                "icons/chevron-left.svg",
                t!("screener.preview.back"),
            ),
            false => (
                "screener-preview-next",
                "icons/chevron-right.svg",
                t!("screener.preview.next"),
            ),
        };
        MoonButton::new(id)
            .icon(icon)
            .tooltip(tip.to_string())
            .variant(MoonButtonVariant::Soft)
            .size(MoonButtonSize::density(cx))
            .padding_x(4.0)
            .disabled(!open)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Step(by))))
            .render()
    }

    /// One chart or four.
    fn counts(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let items = [("1", false), ("4", true)].map(|(label, four)| {
            MoonSegmentItem::new("", label)
                .fit_width(cx, 24.0, 40.0)
                .selected(four == self.charts.four)
        });
        div()
            .id("screener-preview-count")
            .flex_none()
            .tooltip(text_tooltip(t!("screener.preview.count").to_string()))
            .child(
                MoonSegmentedControl::new("screener-preview-four")
                    .items(items)
                    .on_click(move |ix, _, _, app| {
                        view.update(app, |this, cx| {
                            let charts = Charts {
                                four: ix == 1,
                                ..this.charts
                            };
                            this.choose(charts, cx);
                        });
                    })
                    .render(),
            )
    }

    /// The timeframe of the one chart.
    fn timeframes(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let items = TIMEFRAMES.map(|tf| {
            MoonSegmentItem::new("", tf_source_label(TfSource::Fixed(tf)))
                .fit_width(cx, 30.0, 90.0)
                .selected(tf == self.charts.tf)
        });
        div().flex_none().child(
            MoonSegmentedControl::new("screener-preview-tf")
                .items(items)
                .on_click(move |ix, _, _, app| {
                    if let Some(&tf) = TIMEFRAMES.get(ix) {
                        view.update(app, |this, cx| {
                            this.choose(Charts { tf, ..this.charts }, cx);
                        });
                    }
                })
                .render(),
        )
    }
}

impl EventEmitter<Step> for CoinPreview {}

impl Render for CoinPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let page = v_flex()
            .size_full()
            .overflow_hidden()
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(design::moon(p.text));
        match &self.coin {
            Some(coin) => page
                .child(self.header(coin, p, cx))
                .child(grid_of(&self.cells, self.charts.cols(), cx))
                .children(self.stats_on.then(|| self.stats_line(p, cx))),
            None => page
                .items_center()
                .justify_center()
                .p(design::ui_px(cx, 16.0))
                .text_color(design::moon(p.text_muted))
                .child(
                    div()
                        .text_center()
                        .child(t!("screener.preview.choose").to_string()),
                ),
        }
    }
}
