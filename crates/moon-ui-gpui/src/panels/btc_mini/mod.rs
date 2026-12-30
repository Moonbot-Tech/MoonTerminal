//! Mini dock panel: switch between BTC and ETH in the header. Clicking the price line or
//! its caption opens the selected market on the window's chart.
//!
//! The panel reads the asset from the chart core when that core lists it, else from the first connected
//! core of the window's workspace that does. It holds exactly one chart-market interest for its
//! pick, released on a switch, when no core lists it, and when the panel goes away. Pure pick,
//! hold and caption rules live in [`facts`].

mod facts;
mod history;
mod plot;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use moon_core::config::presets::ids::BlockKind;
use std::rc::Rc;

use gpui::*;
use history::{History, Line};
use moon_core::config::layout::MiniCoin;
use moon_core::feed::ConnStatus;
use moon_core::market::MeasuredTicker;
use moon_core::session::CoreId;
use moon_core::util::fmt::DeltaSign;
use moon_ui::{
    MoonButton, MoonButtonSegment, MoonPalette, MoonSegmentItem, MoonSegmentedControl, Panel,
    PanelEvent, PanelState, h_flex, v_flex,
};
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

/// The mini chart keeps its selection even when the chosen coin has no live market.
pub struct BtcMiniPanel {
    block: BlockCx,
    backend: Entity<Backend>,
    group: String,
    focus: FocusHandle,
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
    /// Build the panel for one window group.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(backend, BlockCx::first(BlockKind::BtcMini, &group), cx)
    }

    /// Resolve a preview's own coin before acquiring any market interest.
    pub(crate) fn for_block(
        backend: Entity<Backend>,
        block: BlockCx,
        cx: &mut Context<Self>,
    ) -> Self {
        let group = block.group.clone();
        cx.observe(&backend, |this, _, cx| this.tick(cx))
            .until_release(cx);
        // Market data and catalog changes do not always notify the backend: observe their own
        // revisions (as the Screener does), so a catalog arrival re-picks and a quiet market still
        // refreshes its caption and line.
        let (market_data, catalog, workspace) = {
            let b = backend.read(cx);
            (
                b.market_data_revision(),
                b.market_catalog_revision(),
                b.workspace_revision(),
            )
        };
        cx.observe(&market_data, |this, _, cx| this.tick(cx))
            .until_release(cx);
        cx.observe(&catalog, |this, _, cx| {
            this.repick(cx);
            cx.notify();
        })
        .until_release(cx);
        // A rail change must release the old interest even between rate-limited price ticks.
        cx.observe(&workspace, |this, _, cx| {
            this.repick(cx);
            cx.notify();
        })
        .until_release(cx);
        // The release path reads only this panel's own fields through `this`, never the entity.
        cx.on_release(|this, cx| {
            if !this.block.is_preview()
                && let Some((core, market)) = this.held.take()
            {
                this.backend
                    .update(cx, |b, _| b.release_chart_market(core, &market));
            }
        })
        .detach();
        let held = Held::restore(&backend.read(cx).layout, &group);
        let mut this = Self {
            block,
            backend,
            group,
            focus: cx.focus_handle(),
            held,
            history: None,
            line: Rc::default(),
            line_read_ms: f64::NEG_INFINITY,
            line_key: None,
            line_task: None,
            gate: RenderGate::default(),
        };
        this.set_block(this.block.clone(), cx);
        this
    }

    /// Retain the selected market without writing a preset change back to the layout.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        self.block = block;
        self.held.coin = self.selected_coin(self.backend.read(cx));
        self.repick(cx);
        cx.notify();
    }

    /// Group choice remains the default until this preset names a coin.
    fn selected_coin(&self, b: &Backend) -> MiniCoin {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        match self.block.entry(b).and_then(|e| e.settings.as_ref()) {
            Some(BlockSettings::BtcMini(mini)) => mini.coin,
            _ => b.layout.mini_coin(&self.group),
        }
    }

    /// Constrain candidates to the selected rail core before preferring the chart's market.
    fn candidates(&self, b: &Backend, coin: MiniCoin) -> Vec<Candidate> {
        let source = b.session.market_source();
        let store = b.session.store();
        b.effective_workspace_scope(&self.group, crate::workspace::RetainedCoreScope::All)
            .ids()
            .iter()
            .map(|&core| {
                let connected = store
                    .core(core)
                    .is_some_and(|d| d.status == ConnStatus::Ready);
                Candidate::resolve(core, connected, coin, |symbol, exact_quote| {
                    let market = if let Some(quote) = exact_quote {
                        source.catalog_lookup(core)?.exact_pair(symbol, quote)?
                    } else {
                        let quote = b
                            .config
                            .servers
                            .iter()
                            .find(|s| s.id == core)
                            .map_or("", |s| s.market.as_str());
                        source.resolve_market(core, quote, symbol)?
                    };
                    // A Compact core may list only a subset of its provider's markets.
                    source
                        .compact_catalog(core)
                        .is_none_or(|own| own.carries(&market))
                        .then_some(market)
                })
            })
            .collect()
    }

    /// Gated backend notify: re-pick, and repaint for the caption's live figures.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.selected_coin(self.backend.read(cx)) != self.held.coin {
            self.set_block(self.block.clone(), cx);
            return;
        }
        let sig = self.held.current().map_or(0, |(c, _)| *c + 1);
        match self.gate.step(sig, moon_chart::paint::now_unix_ms()) {
            GateStep::Idle => {}
            GateStep::Rebuild | GateStep::Repaint => {
                self.repick(cx);
                cx.notify();
            }
        }
    }

    /// A hidden scene reader catches up once, on reveal.
    fn repick(&mut self, cx: &mut Context<Self>) {
        if self.block.preview_covered() {
            self.gate.defer_if_inactive();
            return;
        }
        self.select(self.held.coin, cx);
    }

    /// A preview reads the existing feed. Only live panels own a subscription or saved selection.
    fn select(&mut self, coin: MiniCoin, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let chart = b.main_chart_target_ref(&self.group).map(|(core, _)| core);
        let pick = facts::pick_market(chart, &self.candidates(b, coin));
        if self.block.is_preview() {
            self.held.switch(pick);
        } else if coin != self.held.coin || pick.as_ref() != self.held.current() {
            self.backend.update(cx, |b, bcx| {
                let change = if self.block.writes_block(b) {
                    use moon_core::config::presets::sections::blocks::{BlockSettings, BtcBlock};
                    if coin != self.held.coin {
                        b.edit_block(
                            &self.group,
                            &self.block.name,
                            |entry| {
                                entry.settings = Some(BlockSettings::BtcMini(BtcBlock { coin }));
                            },
                            bcx,
                        );
                        self.held.coin = coin;
                    }
                    self.held.switch(pick)
                } else {
                    self.held
                        .select(coin, pick, &self.group, &mut b.layout, &mut b.layout_dirty)
                };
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
        // The line's own "now", on the clock a scene run holds; the refresh above asks for time past.
        let at = crate::chartdx::now_unix_ms() as i64;
        let source = self.backend.read(cx).session.market_source();
        let mut history = self.history.take().unwrap_or_default();
        self.line_task = Some(cx.spawn(async move |this, cx| {
            let (key, history, line) = cx
                .background_spawn(async move {
                    let line = history.read(&source, &key, at);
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

    /// Open the shown market on the window's chart, selecting a foreign core first as the Detects
    /// cards do.
    fn open(&mut self, cx: &mut Context<Self>) {
        if self.block.is_preview() {
            return;
        }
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
    /// Keep a weak view for the scene without changing the dock's ownership.
    fn on_added_to(
        &mut self,
        dock: gpui::WeakEntity<moon_ui::DockArea>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::panels::instance::live::attached(&self.block.name, &dock, cx);
    }

    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
    /// Only a background tab needs a ticker. The active toolbar already names both choices.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(dock_label(self.held.coin, &self.gate))
    }
    /// The overflow menu has no coin selector, so even the active row needs its ticker.
    fn overflow_label(&self, _cx: &App) -> Option<SharedString> {
        Some(self.held.coin.symbol().into())
    }
    /// A scene owns its pending line read only while displayed.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        crate::panels::instance::live::set_active(active, cx);
        if self.block.is_preview() && !active {
            self.line_task = None;
            self.gate.set_active(false);
            self.gate.defer_if_inactive();
            return;
        }
        if self.gate.set_active(active) {
            self.repick(cx);
            cx.notify();
        }
    }
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    /// Respect the title choice of this instance when it stands alone.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }
    fn detachable(&self, _cx: &App) -> bool {
        true
    }
    /// The detached title and the dock toolbar share the same two choices.
    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = cx.weak_entity();
        let control = selector(self.held.coin, cx, move |coin, window, cx| {
            let _ = panel.update(cx, |this, cx| {
                if this.held.coin != coin {
                    this.select(coin, cx);
                    cx.notify();
                }
            });
            // Both the dock tab and the detached title are rendered by the parent.
            window.refresh();
        });
        h_flex()
            .id(self.block.element_id("mini-coin-selector"))
            .child(control)
    }
    /// The Moon dock draws a text-only tab and hosts active controls in this same row.
    fn toolbar_buttons(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        Some(vec![self.title(window, cx).into_any_element()])
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group(PANEL_NAME, &self.group)
    }
}

/// An explicit empty label keeps the drag handle without MoonUI falling back to the panel ID.
fn dock_label(coin: MiniCoin, gate: &RenderGate) -> SharedString {
    if gate.is_active() {
        SharedString::default()
    } else {
        coin.symbol().into()
    }
}

/// Keep MoonUI's active underline. Focusable ghost buttons in the replacement slots
/// save the normal eight-pixel side insets so the narrow dock still has a drag handle.
fn selector(
    selected: MiniCoin,
    cx: &App,
    select: impl Fn(MiniCoin, &mut Window, &mut App) + 'static,
) -> MoonSegmentedControl {
    let mut tabs = MoonSegmentedControl::new("mini-coin");
    let select = Rc::new(select);
    let p = MoonPalette::active(cx);
    for (index, coin) in [MiniCoin::Btc, MiniCoin::Eth].into_iter().enumerate() {
        let active = coin == selected;
        let select = select.clone();
        let width = design::mono_caption_text_width(cx, coin.symbol(), 600.).ceil()
            + design::ui_value(cx, 4.);
        let button = MoonButton::new(("mini-coin-choice", index))
            .ghost()
            .xsmall()
            .tab_stop(true)
            .full_width()
            .padding_x(0.)
            .segment(
                MoonButtonSegment::new(coin.symbol())
                    .mono(true)
                    .weight(if active { 600. } else { 400. })
                    .color(if active { p.text } else { p.text_muted }),
            )
            .on_click(move |_, window, cx| select(coin, window, cx));
        tabs = tabs
            .item(MoonSegmentItem::new("", "").width(width).selected(active))
            .replace_item(index, button);
    }
    tabs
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
        .tooltip(crate::panels::common::text_tooltip_value(tip))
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

/// A core may carry ETH in another quote while the requested pair is unavailable.
fn empty_text(coin: MiniCoin) -> String {
    let symbol = coin.symbol();
    let label = facts::exact_quote(coin)
        .map_or_else(|| symbol.to_owned(), |quote| format!("{symbol}-{quote}"));
    t!("dock.btc_mini.empty", coin = label).to_string()
}

impl BtcMiniPanel {
    /// The line follows the block's saved chart colours, independently of a Settings draft.
    pub(crate) fn line_color(&self, backend: &Backend, up: bool, window: &Window) -> u32 {
        let theme = backend
            .scene_look(&self.block.group, window)
            .saved_chart_theme(&backend.config);
        design::rgb_to_u32(if up {
            theme.candle_up
        } else {
            theme.candle_down
        })
    }
}

impl Render for BtcMiniPanel {
    /// Resolve labels on the same core as the trade tape without requesting another feed.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let Some((core, market)) = self.held.current().cloned() else {
            return v_flex()
                .id(self.block.element_id("btc-mini"))
                .size_full()
                .p_2()
                .child(
                    div()
                        .debug_selector(|| "btc-mini-empty".into())
                        .font_family(design::ui_font())
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text_muted))
                        .child(empty_text(self.held.coin)),
                );
        };
        let backend = self.backend.read(cx);
        let source = backend.session.market_source();
        let up = self.line.samples.last().map(|s| s.1) >= self.line.samples.first().map(|s| s.1);
        let color = self.line_color(backend, up, window);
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

#[cfg(test)]
mod leak_fixture;
