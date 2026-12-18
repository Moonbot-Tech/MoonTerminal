//! Lite mode in the main window: the control registry, what one frame shows, and the «Show» flash.
//!
//! The persisted half lives in `moon_core::config::lite` (`WindowLayout::lite`, the one truth);
//! this module is everything the UI needs on top of it.
//!
//! # The registry
//!
//! [`LiteControl`] is one table of every control Lite can hide or count, in the order the
//! "Controls display" popup lists them. Each entry answers five questions — its screen strip
//! ([`LiteSection`]), its label key, its newcomer default, whether it can be hidden at all
//! ([`LiteKind`]), and how to draw its live preview ([`LiteControl::preview`]). The popup, the
//! «Show» action and every renderer read the table; none of them keeps a list of its own.
//!
//! ADDING A SECTION touches the registry and the strip's own renderer; the popup, «Show» and the
//! flash need nothing new. The steps, none of which the compiler forces beyond the `match` arms:
//!
//! 1. a [`LiteSection`] variant with its title key, listed in [`LiteSection::ALL`];
//! 2. the controls as [`LiteControl`] variants, listed in [`LiteControl::ALL`], with an arm in each
//!    of `key`, `section`, `label_key`, `kind` and `lite_default`;
//! 3. a preview arm: a `lite_preview(control, ctx, cx)` function beside the strip's own renderer,
//!    called from [`LiteControl::preview`];
//! 4. in the renderer, gate the control on [`LiteView::shows`] and wrap it in [`LiteView::mark`];
//!    a view that is not the Shell observes [`LiteBus`] and hands each notification to
//!    [`LiteHost::on_bus`], which repaints it only when its own controls changed and drives its
//!    flash ([`arm_reveal_repaint`]);
//! 5. a control that owns a popup: close it when hidden, in `Shell::reconcile_lite_hidden_popups`
//!    (or the owning view's twin), or the popup springs back open at the next flash;
//! 6. a control the window WIDTH can drop: its predicate in `Shell::lite_presence`, so «Show» says
//!    "too narrow" instead of flashing nothing;
//! 7. the label and section keys in `locales/<lang>/lite.<lang>.yml`, all eight languages.
//!
//! Stable ids (`key`) are persisted: never rename one, only add.
//!
//! # One frame's answer
//!
//! [`LiteView`] is resolved once per render from the layout and the reveal state, and handed to
//! every renderer of that frame, so the header, the toolbar and the ticker popup's offset cannot
//! disagree about what is on screen.
//!
//! # «Show» and the flash
//!
//! A reveal is GENERIC: [`LiteBus`] (a GPUI global) holds which control flashes in which window
//! and since when. Any view can read it through [`LiteView`], observe it with
//! `cx.observe_global::<LiteBus>()`, and drive its repaint for the flash with
//! [`arm_reveal_repaint`] — the 10 Hz [`crate::pulse::PULSE_TICK`] chain, never a vblank
//! animation. A control hidden in Lite is drawn while it flashes and hides again after.
//!
//! A Lite configuration change notifies the same global's observers, which is how a flipped flag
//! reaches exactly the views that observe it and nothing else (no backend notify).

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::LiteCfg;
use moon_core::config::lite::{SELL_BUTTONS_MAX, SIZE_BUTTONS_MAX};
use moon_ui::{
    MoonInputState, MoonPalette, MoonPopoverPlacement, MoonTheme, MoonToggle, MoonToggleLabelSide,
    MoonToggleSize, h_flex,
};
use rust_i18n::t;

use crate::shell::Shell;
use crate::{Backend, design};

/// One screen strip of controls, a group in the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LiteSection {
    /// The window header (title bar row).
    Header,
    /// The trading toolbar under it.
    Toolbar,
    /// The right cluster of the chart tab strip, and its twin in a detached chart window.
    ChartStrip,
    /// Controls that live inside a dock panel's own toolbar.
    Panels,
}

impl LiteSection {
    /// Every section, in popup order.
    pub(crate) const ALL: [LiteSection; 4] = [
        LiteSection::Header,
        LiteSection::Toolbar,
        LiteSection::ChartStrip,
        LiteSection::Panels,
    ];

    /// Locale key of the popup group title.
    pub(crate) fn title_key(self) -> &'static str {
        match self {
            LiteSection::Header => "lite.section.header",
            LiteSection::Toolbar => "lite.section.toolbar",
            LiteSection::ChartStrip => "lite.section.chart_strip",
            LiteSection::Panels => "lite.section.panels",
        }
    }
}

/// How a control takes part in Lite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiteKind {
    /// Shown or hidden as a whole. `hideable: false` is listed for «Show» but always drawn.
    Toggle { hideable: bool },
    /// A strip of numbered buttons of which Lite shows the first N, `min..=max`.
    Count { min: usize, max: usize },
}

/// One control of the main window that Lite can hide, count or point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LiteControl {
    /// Header: the AUTO/MANUAL workspace picker.
    WorkspaceMode,
    /// Header: the active-core selector. Never hidden.
    CoreSelector,
    /// Header: the core's quote-currency / deployer badge.
    MarketBadge,
    /// Header: the emulator / real trading tag. Never hidden.
    TradeModeTag,
    /// Header: the core-settings gear.
    CoreGear,
    /// Header: the balance readout.
    Balance,
    /// Header: the manual-strategy switch and quick-select buttons.
    ManualStrategy,
    /// Header: the rate ticker.
    Ticker,
    /// Header: the sleep toggle and its gear.
    Quiet,
    /// Header: the clock.
    Clock,
    /// Toolbar: the per-core own-sizes switch.
    OwnTrade,
    /// Toolbar: the order-size buttons F1-F6.
    SizeButtons,
    /// Toolbar: leverage with the exchange MAX readout.
    Leverage,
    /// Toolbar: the stop-loss toggle and value. Never hidden.
    StopLoss,
    /// Toolbar: the take-profit button.
    TakeProfit,
    /// Toolbar: the sell presets S1-S6.
    SellButtons,
    /// Toolbar: Live / Pause.
    Live,
    /// Toolbar launcher: Profit Monitor.
    ProfitMonitor,
    /// Toolbar launcher: Screener.
    Screener,
    /// Toolbar launcher: Strategies.
    Strategies,
    /// Toolbar launcher: Analytics.
    Analytics,
    /// Toolbar launcher: Settings.
    Settings,
    /// Chart strip: the drawing-tool picker and its ⚙.
    ChartFigTools,
    /// Chart strip: the market search field.
    ChartCoinSearch,
    /// Chart strip: the all-cores history switch, drawn only in the Auto Overview.
    ChartAllCores,
    /// Chart strip: the scale dropdown.
    ChartScale,
    /// Chart strip: Gather Windows, drawn only while the group has detached chart windows.
    ChartGather,
    /// Chart strip: candles and trades display.
    ChartCandles,
    /// Chart strip: chart graphics.
    ChartGraphics,
    /// Chart strip: closed-trade history.
    ChartHistory,
    /// Chart strip: chart labels.
    ChartLabels,
    /// Chart strip: auto figures.
    ChartAutoFigures,
    /// Chart strip: volume indicators.
    ChartVolumes,
    /// Chart strip: the ⚙ layout settings («empty screen» settings).
    ChartLayout,
    /// Detects panel: the ⚙ that opens the detect cards' view settings.
    DetectsGear,
}

impl LiteControl {
    /// Every control, in the order the popup lists them (by section, then left to right).
    pub(crate) const ALL: [LiteControl; 35] = [
        LiteControl::WorkspaceMode,
        LiteControl::CoreSelector,
        LiteControl::MarketBadge,
        LiteControl::TradeModeTag,
        LiteControl::CoreGear,
        LiteControl::Balance,
        LiteControl::ManualStrategy,
        LiteControl::Ticker,
        LiteControl::Quiet,
        LiteControl::Clock,
        LiteControl::OwnTrade,
        LiteControl::SizeButtons,
        LiteControl::Leverage,
        LiteControl::StopLoss,
        LiteControl::TakeProfit,
        LiteControl::SellButtons,
        LiteControl::Live,
        LiteControl::ProfitMonitor,
        LiteControl::Screener,
        LiteControl::Strategies,
        LiteControl::Analytics,
        LiteControl::Settings,
        LiteControl::ChartFigTools,
        LiteControl::ChartCoinSearch,
        LiteControl::ChartAllCores,
        LiteControl::ChartScale,
        LiteControl::ChartGather,
        LiteControl::ChartCandles,
        LiteControl::ChartGraphics,
        LiteControl::ChartHistory,
        LiteControl::ChartLabels,
        LiteControl::ChartAutoFigures,
        LiteControl::ChartVolumes,
        LiteControl::ChartLayout,
        LiteControl::DetectsGear,
    ];

    /// This control's bit in a per-control mask: its position in [`Self::ALL`].
    pub(crate) fn bit(self) -> u64 {
        let ix = LiteControl::ALL
            .iter()
            .position(|c| *c == self)
            .unwrap_or_default();
        1 << ix
    }

    /// The chart-strip controls, left to right. The docked strip keys its Lite repaint on these;
    /// a detached chart window on the subset it draws (`chart_tabs::lite::detached_strip`).
    pub(crate) const CHART_STRIP: [LiteControl; 12] = [
        LiteControl::ChartFigTools,
        LiteControl::ChartCoinSearch,
        LiteControl::ChartAllCores,
        LiteControl::ChartScale,
        LiteControl::ChartGather,
        LiteControl::ChartCandles,
        LiteControl::ChartGraphics,
        LiteControl::ChartHistory,
        LiteControl::ChartLabels,
        LiteControl::ChartAutoFigures,
        LiteControl::ChartVolumes,
        LiteControl::ChartLayout,
    ];

    /// Stable persisted id. Never rename: a saved choice is keyed by it.
    pub(crate) fn key(self) -> &'static str {
        match self {
            LiteControl::WorkspaceMode => "header.workspace_mode",
            LiteControl::CoreSelector => "header.core_selector",
            LiteControl::MarketBadge => "header.market_badge",
            LiteControl::TradeModeTag => "header.trade_mode",
            LiteControl::CoreGear => "header.core_gear",
            LiteControl::Balance => "header.balance",
            LiteControl::ManualStrategy => "header.manual_strategy",
            LiteControl::Ticker => "header.ticker",
            LiteControl::Quiet => "header.quiet",
            LiteControl::Clock => "header.clock",
            LiteControl::OwnTrade => "toolbar.own_trade",
            LiteControl::SizeButtons => "toolbar.size_buttons",
            LiteControl::Leverage => "toolbar.leverage",
            LiteControl::StopLoss => "toolbar.stop_loss",
            LiteControl::TakeProfit => "toolbar.take_profit",
            LiteControl::SellButtons => "toolbar.sell_buttons",
            LiteControl::Live => "toolbar.live",
            LiteControl::ProfitMonitor => "toolbar.profit_monitor",
            LiteControl::Screener => "toolbar.screener",
            LiteControl::Strategies => "toolbar.strategies",
            LiteControl::Analytics => "toolbar.analytics",
            LiteControl::Settings => "toolbar.settings",
            LiteControl::ChartFigTools => "chart.fig_tools",
            LiteControl::ChartCoinSearch => "chart.coin_search",
            LiteControl::ChartAllCores => "chart.history_all_cores",
            LiteControl::ChartScale => "chart.scale",
            LiteControl::ChartGather => "chart.gather_windows",
            LiteControl::ChartCandles => "chart.candles",
            LiteControl::ChartGraphics => "chart.graphics",
            LiteControl::ChartHistory => "chart.history",
            LiteControl::ChartLabels => "chart.labels",
            LiteControl::ChartAutoFigures => "chart.auto_figures",
            LiteControl::ChartVolumes => "chart.volumes",
            LiteControl::ChartLayout => "chart.layout",
            LiteControl::DetectsGear => "panels.detects_gear",
        }
    }

    /// The strip the control stands in.
    pub(crate) fn section(self) -> LiteSection {
        match self {
            LiteControl::WorkspaceMode
            | LiteControl::CoreSelector
            | LiteControl::MarketBadge
            | LiteControl::TradeModeTag
            | LiteControl::CoreGear
            | LiteControl::Balance
            | LiteControl::ManualStrategy
            | LiteControl::Ticker
            | LiteControl::Quiet
            | LiteControl::Clock => LiteSection::Header,
            LiteControl::OwnTrade
            | LiteControl::SizeButtons
            | LiteControl::Leverage
            | LiteControl::StopLoss
            | LiteControl::TakeProfit
            | LiteControl::SellButtons
            | LiteControl::Live
            | LiteControl::ProfitMonitor
            | LiteControl::Screener
            | LiteControl::Strategies
            | LiteControl::Analytics
            | LiteControl::Settings => LiteSection::Toolbar,
            LiteControl::ChartFigTools
            | LiteControl::ChartCoinSearch
            | LiteControl::ChartAllCores
            | LiteControl::ChartScale
            | LiteControl::ChartGather
            | LiteControl::ChartCandles
            | LiteControl::ChartGraphics
            | LiteControl::ChartHistory
            | LiteControl::ChartLabels
            | LiteControl::ChartAutoFigures
            | LiteControl::ChartVolumes
            | LiteControl::ChartLayout => LiteSection::ChartStrip,
            LiteControl::DetectsGear => LiteSection::Panels,
        }
    }

    /// Locale key of the control's name in the popup.
    pub(crate) fn label_key(self) -> &'static str {
        match self {
            LiteControl::WorkspaceMode => "lite.control.workspace_mode",
            LiteControl::CoreSelector => "lite.control.core_selector",
            LiteControl::MarketBadge => "lite.control.market_badge",
            LiteControl::TradeModeTag => "lite.control.trade_mode",
            LiteControl::CoreGear => "lite.control.core_gear",
            LiteControl::Balance => "lite.control.balance",
            LiteControl::ManualStrategy => "lite.control.manual_strategy",
            LiteControl::Ticker => "lite.control.ticker",
            LiteControl::Quiet => "lite.control.quiet",
            LiteControl::Clock => "lite.control.clock",
            LiteControl::OwnTrade => "lite.control.own_trade",
            LiteControl::SizeButtons => "lite.control.size_buttons",
            LiteControl::Leverage => "lite.control.leverage",
            LiteControl::StopLoss => "lite.control.stop_loss",
            LiteControl::TakeProfit => "lite.control.take_profit",
            LiteControl::SellButtons => "lite.control.sell_buttons",
            LiteControl::Live => "lite.control.live",
            LiteControl::ProfitMonitor => "lite.control.profit_monitor",
            LiteControl::Screener => "lite.control.screener",
            LiteControl::Strategies => "lite.control.strategies",
            LiteControl::Analytics => "lite.control.analytics",
            LiteControl::Settings => "lite.control.settings",
            LiteControl::ChartFigTools => "lite.control.chart_fig_tools",
            LiteControl::ChartCoinSearch => "lite.control.chart_coin_search",
            LiteControl::ChartAllCores => "lite.control.chart_all_cores",
            LiteControl::ChartScale => "lite.control.chart_scale",
            LiteControl::ChartGather => "lite.control.chart_gather",
            LiteControl::ChartCandles => "lite.control.chart_candles",
            LiteControl::ChartGraphics => "lite.control.chart_graphics",
            LiteControl::ChartHistory => "lite.control.chart_history",
            LiteControl::ChartLabels => "lite.control.chart_labels",
            LiteControl::ChartAutoFigures => "lite.control.chart_auto_figures",
            LiteControl::ChartVolumes => "lite.control.chart_volumes",
            LiteControl::ChartLayout => "lite.control.chart_layout",
            LiteControl::DetectsGear => "lite.control.detects_gear",
        }
    }

    /// How the control takes part in Lite.
    ///
    /// The never-hidden ones are the developer's list: the core a newcomer trades on, whether it
    /// trades real money, and the stop loss — "the stop is always there". The logo, the Full/Lite
    /// switch, the update button and the window buttons are not listed at all: there is nothing a
    /// newcomer needs to find there.
    pub(crate) fn kind(self) -> LiteKind {
        match self {
            LiteControl::CoreSelector | LiteControl::TradeModeTag | LiteControl::StopLoss => {
                LiteKind::Toggle { hideable: false }
            }
            LiteControl::SizeButtons => LiteKind::Count {
                min: moon_core::config::lite::SIZE_BUTTONS_MIN,
                max: SIZE_BUTTONS_MAX,
            },
            LiteControl::SellButtons => LiteKind::Count {
                min: moon_core::config::lite::SELL_BUTTONS_MIN,
                max: SELL_BUTTONS_MAX,
            },
            _ => LiteKind::Toggle { hideable: true },
        }
    }

    /// Whether the newcomer set shows the control. Counts have their defaults in `moon-core`.
    pub(crate) fn lite_default(self) -> bool {
        match self {
            LiteControl::CoreSelector
            | LiteControl::TradeModeTag
            | LiteControl::Balance
            | LiteControl::Clock
            | LiteControl::SizeButtons
            | LiteControl::Leverage
            | LiteControl::StopLoss
            | LiteControl::TakeProfit
            | LiteControl::Live
            | LiteControl::Strategies
            | LiteControl::Settings
            | LiteControl::ChartCoinSearch
            | LiteControl::ChartScale => true,
            LiteControl::WorkspaceMode
            | LiteControl::MarketBadge
            | LiteControl::CoreGear
            | LiteControl::ManualStrategy
            | LiteControl::Ticker
            | LiteControl::Quiet
            | LiteControl::OwnTrade
            | LiteControl::SellButtons
            | LiteControl::ProfitMonitor
            | LiteControl::Screener
            | LiteControl::Analytics
            | LiteControl::ChartFigTools
            | LiteControl::ChartAllCores
            | LiteControl::ChartGather
            | LiteControl::ChartCandles
            | LiteControl::ChartGraphics
            | LiteControl::ChartHistory
            | LiteControl::ChartLabels
            | LiteControl::ChartAutoFigures
            | LiteControl::ChartVolumes
            | LiteControl::ChartLayout
            | LiteControl::DetectsGear => false,
        }
    }

    /// The control's live preview for the popup row: the SAME component the strip draws, at the
    /// current values, theme and locale. The popup makes it non-interactive.
    ///
    /// Returns:
    ///     `None` when the control has nothing to draw right now (no core, Overview scope, a core
    ///     with no manual strategies, ...).
    pub(crate) fn preview(self, ctx: &LitePreviewCtx<'_>, cx: &App) -> Option<AnyElement> {
        match self.section() {
            LiteSection::Header => crate::chrome::terminal_chrome::lite_preview(self, ctx, cx),
            LiteSection::Toolbar => crate::controls::toolbar::lite_preview(self, ctx, cx),
            LiteSection::ChartStrip => crate::chart_tabs::lite_preview(self, ctx, cx),
            // The Detects gear is the section's one control.
            LiteSection::Panels => Some(crate::panels::detects_lite_gear_preview()),
        }
    }
}

/// Everything a preview builder may need, gathered once by the popup.
pub(crate) struct LitePreviewCtx<'a> {
    /// Window group the popup belongs to.
    pub group: &'a str,
    /// Shared terminal state.
    pub backend: &'a Entity<Backend>,
    /// The popup's Shell, for builders whose real control takes one.
    pub shell: Entity<Shell>,
    /// Shell's order-size editor state, which the strip builder takes but a preview never opens.
    pub size_input: &'a Entity<MoonInputState>,
    /// Shell's sell-preset editor state, likewise never opened by a preview.
    pub sell_input: &'a Entity<MoonInputState>,
    /// A never-focused input state for the market-search picture.
    pub search_input: &'a Entity<MoonInputState>,
    /// The toolbar's exchange MAX readout for the current target.
    pub max_order: crate::controls::MaxCeiling,
    /// Quote token the MAX readout is denominated in.
    pub quote: &'a str,
    /// Active palette.
    pub p: MoonPalette,
}

/// One render's answer to "what does the main window show": Full, or Lite with its choices, plus
/// the control flashing in THIS window right now.
#[derive(Clone, Debug, Default)]
pub(crate) struct LiteView {
    /// The configuration while Lite is on; `None` is Full mode.
    cfg: Option<LiteCfg>,
    /// The control flashing in this window and when its flash started.
    reveal: Option<(LiteControl, Instant)>,
    /// Controls drawn this frame because a popup of theirs is open ([`LiteControl::bit`] each):
    /// a popover is anchored to its trigger, so a popup opened from another entry point — a
    /// chart's filter line opening core settings, a click on a flashing control — keeps its
    /// trigger on screen until it closes. Set by the owner before the frame is drawn
    /// ([`Self::pin`]).
    pinned: u64,
}

impl LiteView {
    /// Resolve the view for one window's frame.
    ///
    /// Args:
    ///     backend: Owner of the persisted layout.
    ///     window: The window being rendered; a reveal started in another window is ignored.
    ///     cx: Application context holding the reveal global.
    pub(crate) fn resolve(backend: &Backend, window: AnyWindowHandle, cx: &App) -> Self {
        Self {
            // Filtered before the clone: Full mode copies nothing.
            cfg: backend.layout.lite.as_ref().filter(|cfg| cfg.on).cloned(),
            reveal: reveal_in(window, cx).map(|r| (r.control, r.at)),
            pinned: 0,
        }
    }

    /// Draw `control` this frame whatever Lite says, because a popup of its is open.
    pub(crate) fn pin(&mut self, control: LiteControl) {
        self.pinned |= control.bit();
    }

    /// Whether `control` is drawn in this frame.
    ///
    /// Full mode draws everything. Lite draws a control it shows, a control that cannot be hidden,
    /// the control currently flashing after «Show», and a control whose popup is open.
    pub(crate) fn shows(&self, control: LiteControl) -> bool {
        match control.kind() {
            LiteKind::Toggle { hideable: false } => true,
            LiteKind::Count { .. } => match control {
                LiteControl::SellButtons => self.sell_buttons() > 0,
                _ => true,
            },
            LiteKind::Toggle { hideable: true } => match &self.cfg {
                None => true,
                Some(cfg) => {
                    cfg.shows(control.key(), control.lite_default())
                        || self.flashing(control)
                        || self.pinned & control.bit() != 0
                }
            },
        }
    }

    /// Order-size buttons drawn this frame: all six in Full or while the strip flashes.
    pub(crate) fn size_buttons(&self) -> usize {
        match &self.cfg {
            Some(cfg) if !self.flashing(LiteControl::SizeButtons) => cfg.size_buttons(),
            _ => SIZE_BUTTONS_MAX,
        }
    }

    /// Sell-preset buttons drawn this frame: all six in Full or while the strip flashes.
    pub(crate) fn sell_buttons(&self) -> usize {
        match &self.cfg {
            Some(cfg) if !self.flashing(LiteControl::SellButtons) => cfg.sell_buttons(),
            _ => SELL_BUTTONS_MAX,
        }
    }

    /// Whether `control` is flashing in this window now.
    pub(crate) fn flashing(&self, control: LiteControl) -> bool {
        self.reveal
            .is_some_and(|(c, at)| c == control && at.elapsed() < crate::pulse::FLASH)
    }

    /// Wrap a drawn control in its flash ring while it flashes; otherwise hand it back untouched.
    ///
    /// The ring is an absolutely positioned layer over the control, so flashing moves nothing.
    pub(crate) fn mark(&self, control: LiteControl, el: impl IntoElement, cx: &App) -> AnyElement {
        match self.reveal {
            Some((c, at)) if c == control => match flash_ring(at, cx) {
                Some(ring) => div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(el)
                    .child(ring)
                    .into_any_element(),
                None => el.into_any_element(),
            },
            _ => el.into_any_element(),
        }
    }
}

/// The toggle's fixed label, drawn in both states.
fn toggle_label() -> String {
    t!("lite.lite").to_string()
}

/// Rendered width of the header's Lite cluster: the toggle (label + gap + track), the chrome gap
/// and the square gear.
///
/// Fixed for the reason `chrome::quiet::header_quiet_width` gives: the label is the same word in
/// both states and the state rides the colours, so a click never resizes the header row.
///
/// Args:
///     cx: Application context used to measure the active typography and UI scale.
pub(crate) fn header_lite_width(cx: &App) -> f32 {
    let m = MoonToggleSize::density_default(&MoonTheme::active_tokens(cx)).reference_metrics();
    design::ui_text_width_zoomed(cx, &toggle_label(), m.font_size, m.label_weight, false)
        + design::ui_value(cx, m.gap)
        + design::ui_value(cx, m.track_width)
        + design::ui_value(cx, design::CHROME_GAP)
        // `popup_gear_trigger` is icon-only at the control tier: square, its width IS its height.
        + design::action_control_h_value(cx)
}

/// The header's «Lite» toggle and the ⚙ that opens the "Controls display" popup.
///
/// Built like the sleep cluster (`chrome::quiet`): a toggle with its fixed label on the left, the
/// state carried by the label and track colours, a fixed width ([`header_lite_width`]); the gear's
/// open state lives on Shell, the popover hangs from the gear, and the content is built only while
/// it is open. On is Lite, off is Full.
///
/// Args:
///     backend: Owner of the persisted Lite configuration.
///     shell: Shell holding the popup's open state.
///     open: Whether the popup is open.
///     content: Lazily built popup content, present only while `open`.
///     cx: Application context.
///
/// Returns:
///     The toggle-plus-gear cluster.
pub(crate) fn header_lite_cluster(
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    open: bool,
    content: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let lite = backend
        .read(cx)
        .layout
        .lite
        .as_ref()
        .is_some_and(|cfg| cfg.on);
    let p = MoonPalette::active(cx);
    let switch_backend = backend.clone();
    h_flex()
        .flex_none()
        .items_center()
        .w(px(header_lite_width(cx)))
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .child(
            div()
                .id("header-lite-tip")
                .flex()
                .items_center()
                .tooltip(crate::panels::common::text_tooltip(
                    t!("lite.switch_tip").to_string(),
                ))
                .child(
                    MoonToggle::new("header-lite-mode")
                        .label(toggle_label())
                        .label_side(MoonToggleLabelSide::Left)
                        .mono(false)
                        // Not a caution state (Lite hides controls, it withholds nothing), so not
                        // the sleep toggle's amber: on, the label takes the blue the switch fills
                        // with; off, the chrome's ordinary toggle label.
                        .label_color(if lite {
                            p.blue
                        } else {
                            design::chrome_toggle_label_color(p, false, false)
                        })
                        .checked(lite)
                        .when_some(
                            design::chrome_toggle_tone(
                                lite,
                                false,
                                design::theme_installs_roles(cx),
                            ),
                            |t, tone| t.tone(tone),
                        )
                        .on_change(move |checked, _window, app| {
                            let on = *checked;
                            switch_backend.update(app, |b, cx| b.edit_lite(|cfg| cfg.on = on, cx));
                        }),
                ),
        )
        .child(
            crate::chrome::terminal_chrome::header_gear_popover(
                "header-lite-gear",
                MoonPopoverPlacement::BottomStart,
                crate::shell::lite_popup::CONTENT_W,
                open,
                content,
                crate::panels::common::popup_gear_trigger(
                    "header-lite-gear",
                    t!("lite.gear_tip").to_string(),
                    open,
                ),
                move |open, window, cx| {
                    shell.update(cx, |s, cx| s.set_lite_settings_open(open, window, cx));
                },
            )
            // Toggles, steppers and «?» live inside; only «?», ✕, the gear and an outside click
            // close it.
            .close_on_content_click(false),
        )
        .into_any_element()
}

/// Half-period of the flash blink. Five blinks over the 2 s flash read as "here it is" without
/// strobing; at the 100 ms repaint tick each phase is a few frames long.
const BLINK: Duration = Duration::from_millis(200);

/// The blinking ring drawn over a flashing control, or `None` once the flash is over.
fn flash_ring(at: Instant, cx: &App) -> Option<Div> {
    let elapsed = at.elapsed();
    if elapsed >= crate::pulse::FLASH {
        return None;
    }
    let lit = (elapsed.as_millis() / BLINK.as_millis()).is_multiple_of(2);
    let p = MoonPalette::active(cx);
    let pad = design::ui_px(cx, 3.0);
    Some(
        div()
            .absolute()
            .top(-pad)
            .left(-pad)
            .right(-pad)
            .bottom(-pad)
            .rounded(design::r_button(cx))
            .border_2()
            .border_color(rgb(p.accent))
            .bg(design::moon_alpha(p.accent, 0.18))
            .when(!lit, |ring| ring.opacity(0.2)),
    )
}

/// One reveal: which control flashes, in which window, since when.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reveal {
    /// The control being pointed at.
    pub control: LiteControl,
    /// The window whose popup asked for it.
    pub window: AnyWindowHandle,
    /// When the flash started.
    pub at: Instant,
}

impl Reveal {
    /// Whether the flash is still running.
    pub(crate) fn live(&self) -> bool {
        self.at.elapsed() < crate::pulse::FLASH
    }
}

/// The Lite publication channel, observed with `cx.observe_global::<LiteBus>()`: every touch of
/// it notifies its observers — a configuration change and a reveal starting or ending alike.
///
/// It carries the reveal and nothing else. The configuration is NOT copied here: it lives in
/// `WindowLayout::lite`, and observers read it from there on the notification.
#[derive(Default)]
pub(crate) struct LiteBus {
    /// The reveal in flight, if any.
    reveal: Option<Reveal>,
}

impl Global for LiteBus {}

/// Tell every observer the Lite configuration changed.
///
/// GPUI's `default_global` queues the global's observer notification on every call, creating the
/// global on first use (moon-gpui `App::default_global`): that queued notification IS the
/// publication, so there is no counter to advance.
pub(crate) fn publish_change(cx: &mut App) {
    cx.default_global::<LiteBus>();
}

/// Start flashing `control` in `window`, replacing any reveal in flight.
pub(crate) fn start_reveal(control: LiteControl, window: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<LiteBus>().reveal = Some(Reveal {
        control,
        window,
        at: Instant::now(),
    });
}

/// The live reveal aimed at `window`, if any.
pub(crate) fn reveal_in(window: AnyWindowHandle, cx: &App) -> Option<Reveal> {
    cx.try_global::<LiteBus>()?
        .reveal
        .filter(|r| r.window == window && r.live())
}

/// Whether Lite is on and its configuration hides `control` — the rule a hotkey follows.
///
/// A «Show» flash does not count: it draws the control for two seconds so the operator can find
/// it, not so its keys come back. A control that cannot be hidden is never hidden here either.
pub(crate) fn config_hides(backend: &Backend, control: LiteControl) -> bool {
    stored_hides(backend.layout.lite.as_ref(), control)
}

/// [`config_hides`] on the stored section itself.
fn stored_hides(stored: Option<&LiteCfg>, control: LiteControl) -> bool {
    matches!(control.kind(), LiteKind::Toggle { hideable: true })
        && stored.is_some_and(|cfg| cfg.on && !cfg.shows(control.key(), control.lite_default()))
}

/// Clear a finished reveal and report whether one is still running.
///
/// Reading does not notify; only the clearing write does, so observers hear "it ended" once.
fn settle_reveal(cx: &mut App) -> bool {
    match cx.try_global::<LiteBus>().and_then(|bus| bus.reveal) {
        Some(reveal) if reveal.live() => true,
        Some(_) => {
            cx.default_global::<LiteBus>().reveal = None;
            false
        }
        None => false,
    }
}

/// Repaint `this` every [`crate::pulse::PULSE_TICK`] while a reveal runs, then once more to erase
/// the ring, and clear the finished reveal.
///
/// `armed` borrows the owner's "a chain is running" flag so a second «Show» during a flash cannot
/// stack a second chain. Call it where the flash STARTS (the observer of [`LiteBus`]), never from
/// `render`.
pub(crate) fn arm_reveal_repaint<T: 'static>(
    this: &mut T,
    cx: &mut Context<T>,
    armed: impl Fn(&mut T) -> &mut bool + Copy + 'static,
) {
    if std::mem::replace(armed(this), true) {
        return;
    }
    crate::pulse::arm_every(crate::pulse::PULSE_TICK, cx, move |this, cx| {
        cx.notify();
        let live = settle_reveal(cx);
        if !live {
            *armed(this) = false;
        }
        live
    });
}

/// Lite bookkeeping for a view that is not the Shell but draws registry controls of its own: the
/// chart tab strip, a detached chart window, the Detects panel.
///
/// Such a view observes [`LiteBus`] and hands each notification to [`LiteHost::on_bus`], which
/// repaints it only when what IT draws changed — a header checkbox flipped in the popup does not
/// re-render the chart strip — and drives its flash while «Show» points into it.
#[derive(Debug, Default)]
pub(crate) struct LiteHost {
    /// Whether a flash repaint chain is running (see [`arm_reveal_repaint`]).
    pub armed: bool,
    /// Which of the view's controls the last notification found drawn, one bit each; `None`
    /// until the first notification, which therefore always repaints.
    shown: Option<u64>,
}

impl LiteHost {
    /// React to one [`LiteBus`] notification.
    ///
    /// Args:
    ///     this: The observing view.
    ///     cx: Its context.
    ///     backend: Owner of the persisted layout.
    ///     window: The view's window; a reveal aimed elsewhere neither repaints nor flashes here.
    ///     controls: The registry controls the view draws.
    ///     host: Accessor of the view's own `LiteHost`, a non-capturing closure.
    pub(crate) fn on_bus<T: 'static>(
        this: &mut T,
        cx: &mut Context<T>,
        backend: &Entity<Backend>,
        window: AnyWindowHandle,
        controls: &[LiteControl],
        host: fn(&mut T) -> &mut LiteHost,
    ) {
        let view = LiteView::resolve(backend.read(cx), window, cx);
        let shown = controls
            .iter()
            .enumerate()
            .filter(|(_, c)| view.shows(**c))
            .fold(0u64, |mask, (bit, _)| mask | (1 << bit));
        let flashing = view
            .reveal
            .is_some_and(|(control, _)| controls.contains(&control));
        if host(this).shown.replace(shown) != Some(shown) || flashing {
            cx.notify();
        }
        if flashing {
            arm_reveal_repaint(this, cx, move |this| &mut host(this).armed);
        }
    }
}

#[cfg(test)]
mod tests;
