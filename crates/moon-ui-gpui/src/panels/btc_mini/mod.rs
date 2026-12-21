//! BTC mini dock panel: BTC's price line with a one-line caption (price · 1h · 24h); a click
//! opens BTC on the window's chart.
//!
//! The panel reads BTC from the chart core when that core lists it, else from the first connected
//! core of the window's workspace that does. It holds exactly one chart-market interest for its
//! pick, released on a switch, when no core lists BTC, and when the panel goes away. Pure pick,
//! hold and caption rules live in [`facts`].

mod facts;

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::ConnStatus;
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

/// How many 5-minute bars the line reads: one day.
const LINE_BARS: usize = 288;
/// How often the line is re-read while the pick is unchanged.
const LINE_REFRESH_MS: f64 = 30_000.0;

/// What a shown line was read from.
#[derive(Clone, Debug, PartialEq)]
struct LineKey {
    core: CoreId,
    market: String,
    provider: Option<CoreId>,
}

/// The BTC mini dock panel.
pub struct BtcMiniPanel {
    backend: Entity<Backend>,
    group: String,
    focus: FocusHandle,
    dock: Option<WeakEntity<DockArea>>,
    held: Held,
    /// Close prices of the last line read for the held pick, oldest first.
    line: Rc<Vec<f32>>,
    line_read_ms: f64,
    /// What the shown line was read from: core, market and the provider core serving it. A
    /// provider change under the same core and symbol (another exchange tape) drops the line.
    line_key: Option<LineKey>,
    line_task: Option<Task<()>>,
    gate: RenderGate,
}

impl BtcMiniPanel {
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
            line: Rc::new(Vec::new()),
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
            self.line = Rc::new(Vec::new());
            self.line_read_ms = f64::NEG_INFINITY;
        }
        self.refresh_line(cx);
    }

    /// The key a line read for the held pick now would carry.
    fn current_line_key(&self, cx: &App) -> Option<LineKey> {
        let (core, market) = self.held.current()?.clone();
        let provider = self
            .backend
            .read(cx)
            .session
            .market_source()
            .provider_of_market(core, &market);
        Some(LineKey {
            core,
            market,
            provider,
        })
    }

    /// Re-read the held pick's line off the UI thread when it is due; a shown line whose provider
    /// moved is dropped first.
    fn refresh_line(&mut self, cx: &mut Context<Self>) {
        if self.line_key.is_some() && self.line_key != self.current_line_key(cx) {
            self.line = Rc::new(Vec::new());
            self.line_key = None;
            self.line_read_ms = f64::NEG_INFINITY;
        }
        self.read_line(cx);
    }

    /// Re-read the held pick's line off the UI thread when it is due.
    fn read_line(&mut self, cx: &mut Context<Self>) {
        let now = moon_chart::paint::now_unix_ms();
        if self.line_task.is_some() || now - self.line_read_ms < LINE_REFRESH_MS {
            return;
        }
        let Some((core, market)) = self.held.current().cloned() else {
            return;
        };
        self.line_read_ms = now;
        let source = self.backend.read(cx).session.market_source();
        let key = LineKey {
            core,
            market: market.clone(),
            provider: source.provider_of_market(core, &market),
        };
        let request = source.prepare_detect_snapshot(core, &market, LINE_BARS);
        self.line_task = Some(cx.spawn(async move |this, cx| {
            let line = cx
                .background_spawn(async move { request.build().line })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.line_task = None;
                // A line read for a pick or provider that has since moved is dropped, and the
                // read for the current one starts at once rather than on the next refresh.
                if this.current_line_key(cx).as_ref() == Some(&key) {
                    this.line = Rc::new(line);
                    this.line_key = Some(key);
                    cx.notify();
                } else {
                    this.line_read_ms = f64::NEG_INFINITY;
                    this.read_line(cx);
                }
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
    /// A header, tab controls and a drag handle like every ordinary panel.
    fn show_dock_header(&self, _cx: &App) -> bool {
        true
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
        .gap_1()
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

/// Reserve one full line at the caption's body size in the host window's text style.
pub(super) fn caption_row(
    price: String,
    d1h: Figure,
    d24h: Figure,
    p: MoonPalette,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let tip = caption_text(&price, &d1h, &d24h);
    let size = design::t_body(cx);
    let mut style = window.text_style();
    style.font_size = size.into();
    // Segments wrap onto lines the fixed one-line height clips, so a narrow panel drops whole
    // segments from the right instead of cutting through a number; the tooltip has them all.
    h_flex()
        .id("btc-mini-caption")
        .debug_selector(|| "btc-mini-caption".into())
        .w_full()
        .flex_none()
        .flex_wrap()
        .h(style.line_height_in_pixels(window.rem_size()))
        .gap_x_2()
        .items_center()
        .overflow_hidden()
        .text_size(size)
        .tooltip(move |_window, cx| {
            cx.new(|_| moon_ui::MoonTooltipView::new(tip.clone()))
                .into()
        })
        .child(
            div()
                .debug_selector(|| "btc-mini-caption-price".into())
                .flex_none()
                .font_family(design::mono())
                .text_color(rgb(p.text))
                // The tab already names the coin; the caption is price · 1h · 24h.
                .child(price),
        )
        .child(figure(t!("dock.coins.d1h").to_string(), d1h, p))
        .child(figure(t!("dock.coins.d24h").to_string(), d24h, p))
}

impl Render for BtcMiniPanel {
    /// Keep the caption above the flexible chart, or explain why no BTC market is available.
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
        let ticker = self
            .backend
            .read(cx)
            .session
            .market_source()
            .measured_ticker(core, &market);
        let (price, d1h, d24h) = match ticker {
            Some(t) => facts::caption(t.last, t.delta_1h, t.delta_24h),
            None => ("—".to_string(), None, None),
        };
        let theme = self.backend.read(cx).config.chart_theme().clone();
        let up = self.line.last() >= self.line.first();
        let color = design::rgb_to_u32(if up {
            theme.candle_up
        } else {
            theme.candle_down
        });
        let line = crate::panels::price_line::line_canvas(&self.line, rgb(color));
        v_flex()
            .id("btc-mini")
            .size_full()
            .p_2()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
            .child(caption_row(price, d1h, d24h, p, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .when_some(line, |d, line| d.child(line)),
            )
    }
}

#[cfg(test)]
mod tests;
