//! Lite mode in the main window: the control registry, what one frame shows, and the flash.
//!
//! The persisted half lives in `moon_core::config::lite` (`WindowLayout::lite_for`);
//! this module is everything the UI needs on top of it.
//!
//! # The registry
//!
//! [`LiteControl`] is one table of every control Lite can hide or count, in the order the
//! "Controls display" popup lists them. Each entry answers five questions — its screen strip
//! ([`LiteSection`]), its label key, its newcomer default, whether it is a whole control or a
//! counted strip ([`LiteKind`]), and how to draw its live preview ([`LiteControl::preview`]). The
//! popup, the click on a preview and every renderer read the table; none of them keeps a list of
//! its own. A control Lite never hides is not in the table at all (see [`LiteControl::kind`]).
//!
//! ADDING A SECTION touches the registry and the strip's own renderer; the popup, the preview
//! click and the flash need nothing new. The steps, none of which the compiler forces beyond the
//! `match` arms:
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
//! 6. a control the window WIDTH can drop: its predicate in `Shell::lite_fits`, so a click on its
//!    preview says "too narrow" instead of flashing nothing;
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
//! # The flash
//!
//! A reveal is GENERIC: [`LiteBus`] (a GPUI global) holds which controls flash, in which windows
//! ([`RevealScope`]) and since when. Two things start one: a click on a control's picture in the
//! popup — «Show», as the views' comments call it — flashes that control in the popup's window;
//! the switch from Lite to Full ([`set_mode`]) flashes every control Lite kept off screen, in
//! every window. Any view can read it through
//! [`LiteView`], observe it with `cx.observe_global::<LiteBus>()`, and drive its repaint for the
//! flash with [`arm_reveal_repaint`] — the 10 Hz [`crate::pulse::PULSE_TICK`] chain, never a vblank
//! animation, and nothing at all once the flash is over. A control hidden in Lite is drawn while
//! it flashes and hides again after.
//!
//! A Lite configuration change notifies the same global's observers, which is how a flipped flag
//! reaches exactly the views that observe it and nothing else (no backend notify).
//!
//! # The tour's hold
//!
//! The newcomer tour (`crate::tour`) points at one control per step for as long as the step is
//! open. [`LiteView`] reads that hold ([`crate::tour::hold_in`]) with the reveal: a held control is
//! drawn even when Lite hides it, and [`LiteView::mark_target`] frames it — the flash ring blinking
//! for the flash, then lit steadily until the step moves on — and reports where it was painted. The
//! tour publishes every step change on [`LiteBus`], so the same observers repaint.

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::lite::{SELL_BUTTONS_MAX, SIZE_BUTTONS_MAX};
use moon_core::config::{LiteCfg, WindowLayout};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonInputState, MoonPalette,
    MoonPopoverPlacement, MoonToggle, MoonToggleLabelSide,
};
use rust_i18n::t;

use crate::shell::Shell;
use crate::tour::{TourHold, TourTarget};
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
    /// Shown or hidden as a whole.
    Toggle,
    /// A strip of numbered buttons of which Lite shows the first N, `min..=max`.
    Count { min: usize, max: usize },
}

/// One control of the main window that Lite can hide, count or point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LiteControl {
    /// Header: the AUTO/MANUAL workspace picker.
    WorkspaceMode,
    /// Header: the core's quote-currency / deployer badge.
    MarketBadge,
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
    pub(crate) const ALL: [LiteControl; 32] = [
        LiteControl::WorkspaceMode,
        LiteControl::MarketBadge,
        LiteControl::CoreGear,
        LiteControl::Balance,
        LiteControl::ManualStrategy,
        LiteControl::Ticker,
        LiteControl::Quiet,
        LiteControl::Clock,
        LiteControl::OwnTrade,
        LiteControl::SizeButtons,
        LiteControl::Leverage,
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
            LiteControl::MarketBadge => "header.market_badge",
            LiteControl::CoreGear => "header.core_gear",
            LiteControl::Balance => "header.balance",
            LiteControl::ManualStrategy => "header.manual_strategy",
            LiteControl::Ticker => "header.ticker",
            LiteControl::Quiet => "header.quiet",
            LiteControl::Clock => "header.clock",
            LiteControl::OwnTrade => "toolbar.own_trade",
            LiteControl::SizeButtons => "toolbar.size_buttons",
            LiteControl::Leverage => "toolbar.leverage",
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
            | LiteControl::MarketBadge
            | LiteControl::CoreGear
            | LiteControl::Balance
            | LiteControl::ManualStrategy
            | LiteControl::Ticker
            | LiteControl::Quiet
            | LiteControl::Clock => LiteSection::Header,
            LiteControl::OwnTrade
            | LiteControl::SizeButtons
            | LiteControl::Leverage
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
            LiteControl::MarketBadge => "lite.control.market_badge",
            LiteControl::CoreGear => "lite.control.core_gear",
            LiteControl::Balance => "lite.control.balance",
            LiteControl::ManualStrategy => "lite.control.manual_strategy",
            LiteControl::Ticker => "lite.control.ticker",
            LiteControl::Quiet => "lite.control.quiet",
            LiteControl::Clock => "lite.control.clock",
            LiteControl::OwnTrade => "lite.control.own_trade",
            LiteControl::SizeButtons => "lite.control.size_buttons",
            LiteControl::Leverage => "lite.control.leverage",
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
    /// What Lite never hides is not in the registry at all, so no stored choice can address it and
    /// the popup has no row for it: the developer's list — the core selector a newcomer trades on,
    /// the emulator/real tag that says whether it trades real money, and the stop loss ("the stop
    /// is always there") — plus the logo, the Lite button, the update button and the window buttons.
    /// The order-size strip is listed, but as a count that never drops below one.
    pub(crate) fn kind(self) -> LiteKind {
        match self {
            LiteControl::SizeButtons => LiteKind::Count {
                min: moon_core::config::lite::SIZE_BUTTONS_MIN,
                max: SIZE_BUTTONS_MAX,
            },
            LiteControl::SellButtons => LiteKind::Count {
                min: moon_core::config::lite::SELL_BUTTONS_MIN,
                max: SELL_BUTTONS_MAX,
            },
            _ => LiteKind::Toggle,
        }
    }

    /// Whether the newcomer set shows the control — what a brand-new profile starts with and what
    /// «Reset to default» restores (`LiteCfg::reset_to_newcomer` clears every override back to
    /// these). The developer's set of 19.12; counts have their defaults in `moon-core`.
    pub(crate) fn lite_default(self) -> bool {
        match self {
            LiteControl::MarketBadge
            | LiteControl::Balance
            | LiteControl::SizeButtons
            | LiteControl::Leverage
            | LiteControl::Live
            | LiteControl::Screener
            | LiteControl::Strategies
            | LiteControl::Settings
            | LiteControl::ChartCoinSearch
            | LiteControl::ChartScale => true,
            LiteControl::WorkspaceMode
            | LiteControl::CoreGear
            | LiteControl::ManualStrategy
            | LiteControl::Ticker
            | LiteControl::Quiet
            | LiteControl::Clock
            | LiteControl::OwnTrade
            | LiteControl::SellButtons
            | LiteControl::TakeProfit
            | LiteControl::ProfitMonitor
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
/// the controls flashing in THIS window right now.
#[derive(Clone, Debug, Default)]
pub(crate) struct LiteView {
    /// The configuration while Lite is on; `None` is Full mode.
    cfg: Option<LiteCfg>,
    /// The controls flashing in this window ([`LiteControl::bit`] each) and when their flash
    /// started.
    reveal: Option<(u64, Instant)>,
    /// Controls drawn this frame because a popup of theirs is open ([`LiteControl::bit`] each):
    /// a popover is anchored to its trigger, so a popup opened from another entry point — a
    /// chart's filter line opening core settings, a click on a flashing control — keeps its
    /// trigger on screen until it closes. Set by the owner before the frame is drawn
    /// ([`Self::pin`]).
    pinned: u64,
    /// The control the newcomer tour points at in this window, if any (see "The tour's hold").
    tour: Option<TourHold>,
}

impl LiteView {
    /// Resolve persisted controls before adding window-specific highlights.
    pub(crate) fn for_group(layout: &WindowLayout, group: &str) -> Self {
        Self {
            cfg: layout.lite_for(group).filter(|cfg| cfg.on).cloned(),
            ..Self::default()
        }
    }

    /// Resolve the view for one window's frame.
    ///
    /// Args:
    ///     backend: Owner of the persisted layout.
    ///     group: Group that owns the rendered controls.
    ///     window: The window being rendered; a reveal aimed at another window is ignored.
    ///     cx: Application context holding the reveal global.
    pub(crate) fn resolve(
        backend: &Backend,
        group: &str,
        window: AnyWindowHandle,
        cx: &App,
    ) -> Self {
        Self {
            reveal: reveal_in(window, cx).map(|r| (r.controls, r.at)),
            tour: crate::tour::hold_in(window, cx),
            ..Self::for_group(&backend.layout, group)
        }
    }

    /// Whether Lite is on this frame (`false` is Full).
    pub(crate) fn is_lite(&self) -> bool {
        self.cfg.is_some()
    }

    /// Draw `control` this frame whatever Lite says, because a popup of its is open.
    pub(crate) fn pin(&mut self, control: LiteControl) {
        self.pinned |= control.bit();
    }

    /// Whether the newcomer tour's open step points at `control` in this window.
    pub(crate) fn held(&self, control: LiteControl) -> bool {
        self.tour
            .as_ref()
            .is_some_and(|hold| hold.target == TourTarget::Lite(control))
    }

    /// Whether `control` is drawn in this frame.
    ///
    /// Full mode draws everything. Lite draws a control it shows, a control currently flashing
    /// after a click on its picture in the popup, a control whose popup is open, and the control
    /// the tour's open step points at.
    pub(crate) fn shows(&self, control: LiteControl) -> bool {
        match control.kind() {
            LiteKind::Count { .. } => match control {
                LiteControl::SellButtons => self.sell_buttons() > 0,
                _ => true,
            },
            LiteKind::Toggle => match &self.cfg {
                None => true,
                Some(cfg) => {
                    cfg.shows(control.key(), control.lite_default())
                        || self.flashing(control)
                        || self.pinned & control.bit() != 0
                        || self.held(control)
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
    ///
    /// A Lite set with no sell button at all also draws all six while the tour's step points at
    /// the strip, so the step has something to point at; a set that shows some keeps its count.
    pub(crate) fn sell_buttons(&self) -> usize {
        match &self.cfg {
            Some(cfg)
                if !self.flashing(LiteControl::SellButtons)
                    && !(self.held(LiteControl::SellButtons) && cfg.sell_buttons() == 0) =>
            {
                cfg.sell_buttons()
            }
            _ => SELL_BUTTONS_MAX,
        }
    }

    /// Whether `control` is flashing in this window now.
    pub(crate) fn flashing(&self, control: LiteControl) -> bool {
        self.reveal.is_some_and(|(controls, at)| {
            controls & control.bit() != 0 && at.elapsed() < crate::pulse::FLASH
        })
    }

    /// Wrap a drawn control in its flash ring while it flashes, or in the tour's frame while the
    /// tour's open step points at it ([`Self::mark_target`]); otherwise hand it back untouched.
    ///
    /// The ring is an absolutely positioned layer over the control, so flashing moves nothing.
    pub(crate) fn mark(&self, control: LiteControl, el: impl IntoElement, cx: &App) -> AnyElement {
        self.mark_target(TourTarget::Lite(control), el, cx)
    }

    /// [`Self::mark`] for any control the tour can point at, a registry control or not.
    ///
    /// The control the tour's open step points at is framed by the tour ([`crate::tour::frame`]),
    /// which also records where it was painted; otherwise a registry control flashes as
    /// [`Self::mark`] describes, and anything else is handed back untouched.
    pub(crate) fn mark_target(
        &self,
        target: TourTarget,
        el: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        if let Some(hold) = self.tour.as_ref().filter(|hold| hold.target == target) {
            return crate::tour::frame(hold, el, cx);
        }
        let TourTarget::Lite(control) = target else {
            return el.into_any_element();
        };
        match self.reveal {
            Some((controls, at)) if controls & control.bit() != 0 => match flash_ring(at, cx) {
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

/// Rendered width of the header's Lite button, for `shell::ticker`'s hand-summed popup offset.
///
/// The button is an icon-only MoonButton at the control tier ([`header_lite_gear`]): square, its
/// width IS its height — the same term `chrome::quiet::header_quiet_width` counts for the sleep
/// gear. The name keeps "gear" from the button's first face; `shell::ticker` and the theme contract
/// call it by that name.
///
/// Args:
///     cx: Application context used to read the active UI scale.
pub(crate) fn header_lite_gear_width(cx: &App) -> f32 {
    design::action_control_h_value(cx)
}

/// The header's bare eye button that opens the "Controls display" popup, the rightmost readout.
///
/// The eye is open while Full shows everything and crossed out while Lite hides controls, and the
/// tooltip names the mode; no label and no switch — the Full/Lite switch lives inside the popup
/// ([`lite_mode_toggle`]). It is not a registry control and no window width drops it, because it is
/// the one way back out of Lite. It is drawn by the header, which Shell repaints on every Lite
/// change (`Shell::on_lite_bus`), so a mode switch redraws it and nothing else does. The popup hangs
/// from the button's right edge (`BottomEnd`), so at the right end of the header it opens leftward
/// onto the window; the open state lives on Shell and the content is built only while it is open.
///
/// Args:
///     shell: Shell holding the popup's open state.
///     lite: Whether Lite is on this frame ([`LiteView::is_lite`]).
///     open: Whether the popup is open.
///     content: Lazily built popup content, present only while `open`.
///
/// Returns:
///     The button with its popover.
pub(crate) fn header_lite_gear(
    shell: Entity<Shell>,
    lite: bool,
    open: bool,
    content: Option<AnyElement>,
) -> AnyElement {
    let (icon, tip) = if lite {
        ("icons/eye-off.svg", t!("lite.button_tip_lite"))
    } else {
        ("icons/eye.svg", t!("lite.button_tip_full"))
    };
    // Built like `panels::common::popup_gear_trigger` — Ghost at rest, Blue and selected while its
    // popup is open — with the mode's eye in place of the gear.
    let trigger = MoonButton::new("header-lite-gear")
        .leading_icon(MoonButtonIconSlot::new(icon))
        .tooltip(tip.to_string())
        .variant(if open {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(open)
        .render();
    crate::chrome::terminal_chrome::header_gear_popover(
        "header-lite-gear",
        MoonPopoverPlacement::BottomEnd,
        crate::shell::lite_popup::CONTENT_W,
        open,
        content,
        trigger,
        move |open, window, cx| {
            shell.update(cx, |s, cx| s.set_lite_settings_open(open, window, cx));
        },
    )
    // The mode switch, checkboxes, steppers, names and pictures live inside; only a name or a
    // picture, ✕, the button and an outside click close it.
    .close_on_content_click(false)
    .into_any_element()
}

/// The popup's «Lite» switch: on is Lite, off is Full.
///
/// Styled like the sleep toggle (`chrome::quiet`): its fixed label on the left, the state carried
/// by the label and track colours. Switching goes through [`set_mode`], which flashes what Full
/// brings back.
///
/// Args:
///     backend: Owner of the persisted Lite configuration.
///     group: Window that owns the visibility choice.
///     cx: Application context.
///
/// Returns:
///     The labelled switch with its explaining tooltip.
pub(crate) fn lite_mode_toggle(backend: &Entity<Backend>, group: &str, cx: &App) -> AnyElement {
    let lite = backend
        .read(cx)
        .layout
        .lite_for(group)
        .is_some_and(|cfg| cfg.on);
    let group = group.to_owned();
    let p = MoonPalette::active(cx);
    let switch_backend = backend.clone();
    div()
        .id("lite-mode-tip")
        .flex_none()
        .flex()
        .items_center()
        .tooltip(crate::panels::common::text_tooltip(
            t!("lite.switch_tip").to_string(),
        ))
        .child(
            MoonToggle::new("lite-mode")
                .label(t!("lite.lite").to_string())
                .label_side(MoonToggleLabelSide::Left)
                .mono(false)
                // Not a caution state (Lite hides controls, it withholds nothing), so not the
                // sleep toggle's amber: on, the label takes the blue the switch fills with; off,
                // the chrome's ordinary toggle label.
                .label_color(if lite {
                    p.blue
                } else {
                    design::chrome_toggle_label_color(p, false, false)
                })
                .checked(lite)
                .when_some(
                    design::chrome_toggle_tone(lite, false, design::theme_installs_roles(cx)),
                    |t, tone| t.tone(tone),
                )
                .on_change(move |checked, window, app| {
                    set_mode(
                        &switch_backend,
                        &group,
                        *checked,
                        window.window_handle(),
                        app,
                    )
                }),
        )
        .into_any_element()
}

/// Switch between Lite (`lite`) and Full, and flash every control the switch to Full brings back.
///
/// Only the initiating window flashes on the transition to Full.
///
/// Args:
///     backend: Owner of the persisted Lite configuration.
///     group: Window that owns the visibility choice.
///     lite: The mode asked for.
///     window: Window that requested the change.
///     cx: Application context.
pub(crate) fn set_mode(
    backend: &Entity<Backend>,
    group: &str,
    lite: bool,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let appearing = if lite {
        0
    } else {
        hidden_mask(backend.read(cx).layout.lite_for(group))
    };
    backend.update(cx, |b, cx| b.edit_lite(group, |cfg| cfg.on = lite, cx));
    if appearing != 0 {
        cx.default_global::<LiteBus>().reveal = Some(Reveal {
            controls: appearing,
            scope: RevealScope::Window(window),
            at: Instant::now(),
        });
    }
}

/// The registry controls the stored section keeps off screen, one [`LiteControl::bit`] each: a
/// toggle it hides, and a count strip it cuts below its full length. `0` in Full mode.
fn hidden_mask(stored: Option<&LiteCfg>) -> u64 {
    let Some(cfg) = stored.filter(|cfg| cfg.on) else {
        return 0;
    };
    LiteControl::ALL
        .into_iter()
        .filter(|&control| match control.kind() {
            LiteKind::Toggle => stored_hides(stored, control),
            LiteKind::Count { max, .. } => match control {
                LiteControl::SellButtons => cfg.sell_buttons() < max,
                _ => cfg.size_buttons() < max,
            },
        })
        .fold(0, |mask, control| mask | control.bit())
}

/// Half-period of the flash blink. Five blinks over the 2 s flash read as "here it is" without
/// strobing; at the 100 ms repaint tick each phase is a few frames long.
const BLINK: Duration = Duration::from_millis(200);

/// The blinking ring drawn over a flashing control, or `None` once the flash is over.
fn flash_ring(at: Instant, cx: &App) -> Option<Div> {
    let elapsed = at.elapsed();
    (elapsed < crate::pulse::FLASH).then(|| ring(blink_lit(elapsed), cx))
}

/// Whether the blink is in its lit phase `elapsed` after the flash started.
pub(crate) fn blink_lit(elapsed: Duration) -> bool {
    (elapsed.as_millis() / BLINK.as_millis()).is_multiple_of(2)
}

/// The ring itself, lit or dimmed: an absolutely positioned layer the caller lays over a control.
pub(crate) fn ring(lit: bool, cx: &App) -> Div {
    let p = MoonPalette::active(cx);
    let pad = design::ui_px(cx, 3.0);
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
        .when(!lit, |ring| ring.opacity(0.2))
}

/// Which windows a reveal flashes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RevealScope {
    /// The window whose popup asked: a click on one control's picture.
    Window(AnyWindowHandle),
}

/// One reveal: which controls flash, where, since when.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reveal {
    /// The controls being pointed at, one [`LiteControl::bit`] each.
    pub controls: u64,
    /// Which windows flash them.
    pub scope: RevealScope,
    /// When the flash started.
    pub at: Instant,
}

impl Reveal {
    /// Whether the flash is still running.
    pub(crate) fn live(&self) -> bool {
        self.at.elapsed() < crate::pulse::FLASH
    }

    /// Whether the flash shows in `window`.
    fn aims_at(&self, window: AnyWindowHandle) -> bool {
        match self.scope {
            RevealScope::Window(target) => target == window,
        }
    }
}

/// The Lite publication channel, observed with `cx.observe_global::<LiteBus>()`: every touch of
/// it notifies its observers — a configuration change and a reveal starting or ending alike.
///
/// It carries the reveal and nothing else. The configuration is NOT copied here: it lives in
/// `WindowLayout::lite_for`, and observers read it from there on the notification.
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
    start_reveal_mask(control.bit(), window, cx);
}

/// Start a reveal of the `controls` mask ([`LiteControl::bit`] each) in `window`, replacing any in
/// flight, and notify every observer.
///
/// An empty mask is a reveal that flashes no registry control but still drives the flash repaint
/// of the window's Shell for its length: the tour pointing at a control outside the registry (the
/// eye, the stop loss) blinks its own ring on those repaints.
pub(crate) fn start_reveal_mask(controls: u64, window: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<LiteBus>().reveal = Some(Reveal {
        controls,
        scope: RevealScope::Window(window),
        at: Instant::now(),
    });
}

/// The live reveal that flashes in `window`, if any.
pub(crate) fn reveal_in(window: AnyWindowHandle, cx: &App) -> Option<Reveal> {
    cx.try_global::<LiteBus>()?
        .reveal
        .filter(|r| r.aims_at(window) && r.live())
}

/// Resolve visibility independently of a temporary flash or the group's shortcut policy.
pub(crate) fn config_hides(backend: &Backend, group: &str, control: LiteControl) -> bool {
    stored_hides(backend.layout.lite_for(group), control)
}

/// [`config_hides`] on the stored section itself.
pub(crate) fn stored_hides(stored: Option<&LiteCfg>, control: LiteControl) -> bool {
    matches!(control.kind(), LiteKind::Toggle)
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
/// `armed` borrows the owner's "a chain is running" flag so a second reveal during a flash cannot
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
/// re-render the chart strip — and drives its flash while a reveal points into it.
#[derive(Debug, Default)]
pub(crate) struct LiteHost {
    /// Whether a flash repaint chain is running (see [`arm_reveal_repaint`]).
    pub armed: bool,
    /// Which of the view's controls the last notification found drawn, and which of them the tour
    /// held, one bit each; `None` until the first notification, which therefore always repaints.
    shown: Option<(u64, u64)>,
}

impl LiteHost {
    /// React to one [`LiteBus`] notification.
    ///
    /// Args:
    ///     this: The observing view.
    ///     cx: Its context.
    ///     backend: Owner of the persisted layout.
    ///     group: Accessor for the observing view's current group.
    ///     window: The view's window; a reveal aimed elsewhere neither repaints nor flashes here.
    ///     controls: The registry controls the view draws.
    ///     host: Accessor of the view's own `LiteHost`, a non-capturing closure.
    pub(crate) fn on_bus<T: 'static>(
        this: &mut T,
        cx: &mut Context<T>,
        backend: &Entity<Backend>,
        group: fn(&T) -> &str,
        window: AnyWindowHandle,
        controls: &[LiteControl],
        host: fn(&mut T) -> &mut LiteHost,
    ) {
        let view = LiteView::resolve(backend.read(cx), group(this), window, cx);
        let mask_of = |pick: &dyn Fn(LiteControl) -> bool| {
            controls
                .iter()
                .enumerate()
                .filter(|(_, c)| pick(**c))
                .fold(0u64, |mask, (bit, _)| mask | (1 << bit))
        };
        // The hold counts apart from `shows`: a control the tour points at may be drawn already,
        // and its frame still has to appear and go.
        let shown = (mask_of(&|c| view.shows(c)), mask_of(&|c| view.held(c)));
        let flashing = controls.iter().any(|&control| view.flashing(control));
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
