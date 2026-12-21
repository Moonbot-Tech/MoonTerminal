//! BTC mini dock panel: BTC's price line with a one-line caption (price · 1h · 24h); a click
//! opens BTC on the window's chart.
//!
//! The panel reads BTC from the chart core when that core lists it, else from the first connected
//! core of the window's workspace that does. It holds exactly one chart-market interest for its
//! pick, released on a switch, when no core lists BTC, and when the panel goes away. Pure pick,
//! hold and caption rules live in [`facts`].

mod facts;
mod history;
mod plot;

use std::rc::Rc;

use gpui::*;
use history::{History, Line};
use moon_core::feed::ConnStatus;
use moon_core::market::MeasuredTicker;
use moon_core::session::CoreId;
use moon_core::util::fmt::DeltaSign;
use moon_ui::{DockArea, MoonPalette, Panel, PanelEvent, PanelState, h_flex, v_flex};
use rust_i18n::t;

use crate::Backend;
use crate::design;
use crate::panels::RenderGate;
use crate::panels::common::GateStep;
use facts::{Candidate, Figure, Held};

/// Stable panel identity: the persistence key preset files refer to. Never translated.
pub(crate) const PANEL_NAME: &str = "BtcMini";

/// The panel gate repaints on a new second. Coalesce extra catalog and backend wakes.
const LINE_REFRESH_MS: f64 = 500.0;

/// What a shown line was read from.
#[derive(Clone, Debug, PartialEq)]
struct LineKey {
    core: CoreId,
    market: String,
    provider: CoreId,
    generation: u64,
    archive: u64,
}

/// The BTC mini dock panel.
pub struct BtcMiniPanel {
    backend: Entity<Backend>,
    group: String,
    focus: FocusHandle,
    dock: Option<WeakEntity<DockArea>>,
    held: Held,
    /// The reader moves to the executor during each refresh. Only the small line stays here.
    history: Option<Box<History>>,
    line: Rc<Line>,
    line_read_ms: f64,
    /// What the shown line was read from: core, market and the provider core serving it. A
    /// provider change under the same core and symbol (another exchange tape) drops the line.
    line_key: Option<LineKey>,
    line_task: Option<Task<()>>,
    gate: RenderGate,
}

impl BtcMiniPanel {
    /// Only the compact built-in devotes the entire standalone slot to the labelled plot.
    pub(crate) fn standalone_header(preset: &moon_core::config::presets::PresetId) -> bool {
        preset.0 != "builtin.style_moonbot"
    }

    /// Build the panel for one window group.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&backend, |this, _, cx| this.tick(cx)).detach();
        // Market data and catalog changes do not always notify the backend: observe their own
        // revisions (as the Screener does), so a catalog arrival re-picks and a quiet market still
        // refreshes its caption and line.
        let (market_data, catalog) = {
            let b = backend.read(cx);
            (b.market_data_revision(), b.market_catalog_revision())
        };
        cx.observe(&market_data, |this, _, cx| this.tick(cx))
            .detach();
        cx.observe(&catalog, |this, _, cx| {
            this.repick(cx);
            cx.notify();
        })
        .detach();
        // The release path reads only this panel's own fields through `this`, never the entity.
        cx.on_release(|this, cx| {
            if let Some((core, market)) = this.held.take() {
                this.backend
                    .update(cx, |b, _| b.release_chart_market(core, &market));
            }
        })
        .detach();
        let mut this = Self {
            backend,
            group,
            focus: cx.focus_handle(),
            dock: None,
            held: Held::default(),
            history: None,
            line: Rc::default(),
            line_read_ms: f64::NEG_INFINITY,
            line_key: None,
            line_task: None,
            gate: RenderGate::default(),
        };
        this.repick(cx);
        this
    }

    /// The window's cores in workspace order, each with its BTC market and connection.
    fn candidates(&self, b: &Backend) -> Vec<Candidate> {
        let source = b.session.market_source();
        let store = b.session.store();
        b.group_workspace_scope(&self.group)
            .ids()
            .iter()
            .map(|&core| {
                let connected = store
                    .core(core)
                    .is_some_and(|d| d.status == ConnStatus::Ready);
                let quote = b
                    .config
                    .servers
                    .iter()
                    .find(|s| s.id == core)
                    .map(|s| s.market.clone())
                    .unwrap_or_default();
                Candidate {
                    core,
                    connected,
                    // Only a connected core's own catalog may answer: never sample data.
                    // The core's OWN catalog must carry it: a Compact core loads only its
                    // whitelist, and its provider listing BTC does not make it openable there.
                    btc_market: connected
                        .then(|| source.resolve_market(core, &quote, "BTC"))
                        .flatten()
                        .filter(|market| {
                            source
                                .compact_catalog(core)
                                .is_none_or(|own| own.carries(market))
                        }),
                }
            })
            .collect()
    }

    /// Gated backend notify: re-pick, and repaint for the caption's live figures.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let sig = self.held.current().map_or(0, |(c, _)| *c + 1);
        match self.gate.step(sig, moon_chart::paint::now_unix_ms()) {
            GateStep::Idle => {}
            GateStep::Rebuild | GateStep::Repaint => {
                self.repick(cx);
                cx.notify();
            }
        }
    }

    /// Re-pick the core and market; move the held interest and re-read the line when they change.
    fn repick(&mut self, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let chart = b.main_chart_target_ref(&self.group).map(|(core, _)| core);
        let pick = facts::pick_btc(chart, &self.candidates(b));
        let change = self.held.switch(pick);
        if change.release.is_some() || change.retain.is_some() {
            self.backend.update(cx, |b, _| {
                if let Some((core, market)) = &change.release {
                    b.release_chart_market(*core, market);
                }
                if let Some((core, market)) = &change.retain {
                    b.retain_chart_market(*core, market);
                }
            });
        }
        self.refresh_line(cx);
    }

    /// The key a line read for the held pick now would carry.
    fn current_line_key(&self, cx: &App) -> Option<LineKey> {
        let (core, market) = self.held.current()?.clone();
        let rev = self
            .backend
            .read(cx)
            .session
            .market_source()
            .market_revisions(core, &market)?;
        Some(LineKey {
            core,
            market,
            provider: rev.provider,
            generation: rev.generation,
            // A merged archive prepends older trades that an incremental cursor cannot see.
            archive: rev.archive,
        })
    }

    /// Re-read the held pick's line off the UI thread when it is due; a shown line whose provider
    /// moved is dropped first.
    fn refresh_line(&mut self, cx: &mut Context<Self>) {
        let key = self.current_line_key(cx);
        if self.line_key != key {
            self.line = Rc::default();
            self.history = None;
            self.line_key.clone_from(&key);
            self.line_read_ms = f64::NEG_INFINITY;
        }
        let Some(key) = key else { return };
        let now = moon_chart::paint::now_unix_ms();
        if self.line_task.is_some() || now - self.line_read_ms < LINE_REFRESH_MS {
            return;
        }
        self.line_read_ms = now;
        let source = self.backend.read(cx).session.market_source();
        let mut history = self.history.take().unwrap_or_default();
        self.line_task = Some(cx.spawn(async move |this, cx| {
            let (key, history, line) = cx
                .background_spawn(async move {
                    let line = history.read(&source, &key, now as i64);
                    (key, history, line)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.line_task = None;
                // A line read for a pick or provider that has since moved is dropped, and the
                // read for the current one starts at once rather than on the next refresh.
                if this.current_line_key(cx).as_ref() == Some(&key) {
                    this.history = Some(history);
                    this.line = Rc::new(line);
                    this.line_key = Some(key);
                } else {
                    this.line_read_ms = f64::NEG_INFINITY;
                    this.refresh_line(cx);
                }
                cx.notify();
            });
        }));
    }

    /// Open the shown BTC on the window's chart, selecting a foreign core first as the Detects
    /// cards do.
    fn open(&mut self, cx: &mut Context<Self>) {
        let Some((core, market)) = self.held.current().cloned() else {
            return;
        };
        let group = self.group.clone();
        self.backend.update(cx, |b, bcx| {
            if crate::panels::DetectsPanel::prepare_card_navigation(b, &group, core, bcx)
                && b.open_on_main_if_authorized(Some(&group), (core, market), false)
            {
                bcx.notify();
            }
        });
    }
}

impl EventEmitter<PanelEvent> for BtcMiniPanel {}

impl Focusable for BtcMiniPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for BtcMiniPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if self.gate.set_active(active) {
            self.repick(cx);
            cx.notify();
        }
    }
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    /// In the compact Moonbot layout the pair already identifies this standalone slot.
    /// Keep the drag handle and panel controls in custom workspaces.
    fn show_dock_header(&self, cx: &App) -> bool {
        let backend = self.backend.read(cx);
        let mode = backend.workspace_mode(&self.group).into();
        Self::standalone_header(&backend.presets.active(&self.group, mode))
    }
    fn detachable(&self, _cx: &App) -> bool {
        true
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group(PANEL_NAME, &self.group)
    }
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dock = Some(dock_area);
    }
}

/// One signed caption figure, toned by sign; the dash when unknown.
fn figure(label: String, value: Figure, p: MoonPalette) -> Div {
    let (text, color) = match value {
        Some((text, DeltaSign::Positive)) => (text, design::positive_color(p)),
        Some((text, DeltaSign::Negative)) => (text, design::danger_color(p)),
        Some((text, _)) => (text, p.text_muted),
        None => ("—".to_string(), p.text_muted),
    };
    h_flex()
        .flex_none()
        .gap(px(2.))
        .child(
            div()
                .font_family(design::ui_font())
                .text_color(rgb(p.text_muted))
                .child(label),
        )
        .child(
            div()
                .font_family(design::mono())
                .text_color(rgb(color))
                .child(text),
        )
}

/// The whole caption as one line of text, for the tooltip of a narrowed caption.
pub(super) fn caption_text(price: &str, d1h: &Figure, d24h: &Figure) -> String {
    let fig = |f: &Figure| f.as_ref().map_or("—".to_string(), |(t, _)| t.clone());
    format!(
        "{price} · {} {} · {} {}",
        t!("dock.coins.d1h"),
        fig(d1h),
        t!("dock.coins.d24h"),
        fig(d24h)
    )
}

/// Reserve a full line at the caption's actual font size so the bottom of the price stays visible.
fn caption_row(
    pair: String,
    price: String,
    d1h: Figure,
    d24h: Figure,
    p: MoonPalette,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let tip = caption_text(&format!("{pair} {price}"), &d1h, &d24h);
    let size = design::t_caption(cx);
    let mut style = window.text_style();
    style.font_size = size.into();
    h_flex()
        .id("btc-mini-caption")
        .debug_selector(|| "btc-mini-caption".into())
        .w_full()
        .flex_none()
        .whitespace_nowrap()
        .h(style.line_height_in_pixels(window.rem_size()))
        .gap(px(3.))
        .items_center()
        .overflow_hidden()
        .text_size(size)
        .tooltip(move |_window, cx| {
            cx.new(|_| moon_ui::MoonTooltipView::new(tip.clone()))
                .into()
        })
        .child(
            div()
                .debug_selector(|| "btc-pair".into())
                .min_w(px(0.))
                .truncate()
                .font_family(design::mono())
                .text_color(rgb(p.text))
                .child(pair),
        )
        .child(
            div()
                .debug_selector(|| "btc-mini-caption-price".into())
                .flex_none()
                .font_family(design::mono())
                .text_color(rgb(p.text))
                .font_weight(FontWeight::SEMIBOLD)
                .child(price),
        )
        .child(div().text_color(rgb(p.text_muted)).child("·"))
        .child(figure(t!("dock.coins.d1h").to_string(), d1h, p))
        .child(div().text_color(rgb(p.text_muted)).child("·"))
        .child(
            figure(t!("dock.coins.d24h").to_string(), d24h, p)
                .debug_selector(|| "btc-caption-end".into()),
        )
}

/// The caption and the plot share a price grid and the newest retained print. The ticker
/// still supplies the signed changes, and a price while the trade history is loading.
fn body(
    pair: String,
    ticker: Option<MeasuredTicker>,
    line: Rc<Line>,
    tick: Option<f64>,
    color: u32,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let p = MoonPalette::active(cx);
    let last = line
        .samples
        .last()
        .map(|s| f64::from(s.1))
        .or_else(|| ticker.map(|t| t.last));
    let (price, d1h, d24h) = facts::caption(
        last.unwrap_or_default(),
        tick,
        ticker.and_then(|t| t.delta_1h),
        ticker.and_then(|t| t.delta_24h),
    );
    let mut legend = t!("dock.btc_mini.ticks").to_string();
    if line.day.is_some() && !line.samples.is_empty() {
        legend.push_str(" · ");
        legend.push_str(&t!("dock.btc_mini.reference"));
    }
    v_flex()
        .id("btc-mini")
        .size_full()
        .overflow_hidden()
        .px_1p5()
        .gap(px(1.))
        .child(caption_row(pair, price, d1h, d24h, p, window, cx))
        .child(plot::chart(line, tick, color, cx))
        .child(
            div()
                .debug_selector(|| "btc-legend".into())
                .flex_none()
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .line_height(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .whitespace_nowrap()
                .child(legend),
        )
}

impl Render for BtcMiniPanel {
    /// Resolve labels on the same core as the trade tape without requesting another feed.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let Some((core, market)) = self.held.current().cloned() else {
            return v_flex().id("btc-mini").size_full().p_2().child(
                div()
                    .debug_selector(|| "btc-mini-empty".into())
                    .font_family(design::ui_font())
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("dock.btc_mini.empty").to_string()),
            );
        };
        let backend = self.backend.read(cx);
        let source = backend.session.market_source();
        let theme = backend.config.chart_theme();
        let up = self.line.samples.last().map(|s| s.1) >= self.line.samples.first().map(|s| s.1);
        let color = design::rgb_to_u32(if up {
            theme.candle_up
        } else {
            theme.candle_down
        });
        body(
            source.market_label(core, &market).pair(),
            source.measured_ticker(core, &market),
            self.line.clone(),
            source.price_tick(core, &market),
            color,
            window,
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
    }
}

#[cfg(test)]
mod tests;
