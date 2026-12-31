//! Lite mode in the main window: the control registry, what one frame shows, and the flash.
//!
//! The backend resolves a preset's rows or its inherited Lite settings on change.
//! This module adds only frame-local reveals and popover pins to that shared projection.
//!
//! # The registry
//!
//! [`LiteControl`] describes each control with a legacy visibility setting or count.
//! The editor groups unplaced controls by [`LiteSection`] and reuses the same label and
//! numeric bounds as the row renderers. Each real placement supplies its own preview.
//! Register a new entry in [`LiteControl::ALL`], the section and label mappings, and all
//! eight dictionaries. A host must also release any popup when its trigger disappears.
//!
//! Stable ids (`key`) are persisted: never rename one, only add.
//!
//! # One frame's answer
//!
//! [`LiteView`] is resolved once per render from the cached rows and the reveal state, and handed to
//! every renderer of that frame so all hosts agree which controls to show.
//!
//! # The flash
//!
//! A reveal is GENERIC: [`LiteBus`] (a GPUI global) holds which controls flash, in which windows
//! ([`RevealScope`]) and since when. The tour drives its blink here. A switch from Lite to
//! Full also flashes every newly visible control in the initiating window. Views read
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
//! The newcomer tour skips hidden controls. [`LiteView::mark_target`] records the painted
//! target and frames it until the step changes. The ring blinks during a reveal, then
//! stays lit. Each change of step wakes observers through [`LiteBus`].

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::WindowLayout;
use moon_core::config::lite::{SELL_BUTTONS_MAX, SIZE_BUTTONS_MAX};
use moon_core::config::presets::sections::bars::{BarId, Item, controls};
use moon_ui::{MoonPalette, MoonPopoverChrome, MoonPopoverPlacement};
use rust_i18n::t;

use crate::backend::bars::BarLayout;
use crate::shell::Shell;
use crate::tour::{TourHold, TourTarget};
use crate::{Backend, design};

/// Home strip of a control on the editor shelf.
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
    /// Every section, in shelf order.
    pub(crate) const ALL: [LiteSection; 4] = [
        LiteSection::Header,
        LiteSection::Toolbar,
        LiteSection::ChartStrip,
        LiteSection::Panels,
    ];

    /// Locale key of the shelf group title.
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
    /// Chart strip: the drawing tools, as buttons or as the picker, and the ⚙ of the one in hand.
    ChartFigTools,
    /// Chart strip: the market search field.
    ChartCoinSearch,
    /// Chart strip: the all-cores history switch, drawn only in the Auto Overview.
    ChartAllCores,
    /// Chart strip: the scale dropdown.
    ChartScale,
    /// Chart strip: Gather Windows, drawn only while the group has detached chart windows.
    ChartGather,
    /// Chart strip: candles and trades display — its button, and the timeframe buttons, which are
    /// one row of that button's popup set out on the strip and fold back into it. One control, not
    /// two: whoever hid candles in Lite must not get half of them back.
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
    /// Filter the native header by the space left at this window width.
    pub(crate) fn fits(self, fit: &crate::chrome::terminal_chrome::HeaderFit) -> bool {
        match self {
            Self::ManualStrategy => fit.manual,
            Self::Ticker => fit.ticker,
            Self::Clock => fit.clock,
            Self::Quiet => fit.quiet,
            Self::MarketBadge => fit.badges,
            Self::Balance => fit.balance,
            _ => true,
        }
    }

    /// Keep the display order aligned with the variants used for the reveal mask.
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

    /// The mask is local to this process. Each unit variant has a distinct bit.
    pub(crate) const fn bit(self) -> u64 {
        1 << self as u8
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

    /// Resolve a managed control, leaving fixed and newer faces to their own renderers.
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|control| control.key() == key)
    }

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

    /// Locale key for the control's caption in the preset editor.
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

    /// Inherited visibility uses a toggle or a bounded count. The core selector, trade mode
    /// and stop loss have no overrides. The size strip always retains at least one slot.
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

    /// Whether a new Lite preset shows the control before any overrides.
    pub(crate) fn lite_default(self) -> bool {
        match self {
            LiteControl::WorkspaceMode
            | LiteControl::MarketBadge
            | LiteControl::Balance
            | LiteControl::SizeButtons
            | LiteControl::Leverage
            | LiteControl::Live
            | LiteControl::Screener
            | LiteControl::Strategies
            | LiteControl::Settings
            | LiteControl::ChartCoinSearch
            | LiteControl::ChartScale => true,
            LiteControl::CoreGear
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
}

/// Cloning a frame shares its ordered rows without copying the maps or individual controls.
#[derive(Clone, Debug)]
pub(crate) struct LiteView {
    bars: Rc<BarLayout>,
    /// Only a mounted editor owns hit rectangles. Width probes never update them.
    pub(crate) editor: Option<crate::shell::editor::buttons::Tracking>,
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
    /// Resolve a standalone inherited layout, without writing the projection to its journal.
    pub(crate) fn for_group(layout: &WindowLayout, group: &str) -> Self {
        Self::from_rows(Rc::new(BarLayout::inherited(layout.lite_for(group), 0)))
    }

    /// The draft and its previews do not inherit an active window's temporary reveals.
    pub(crate) fn from_rows(bars: Rc<BarLayout>) -> Self {
        Self {
            bars,
            editor: None,
            pinned: 0,
            tour: None,
            reveal: None,
        }
    }

    /// Borrow the configured order, keeping repeated controls and their individual slot counts.
    pub(crate) fn row(&self, bar: &BarId) -> &[Item] {
        self.bars.row(bar)
    }

    /// Only a typed row button can address a reusable definition.
    pub(crate) fn link(
        &self,
        row: &BarId,
        place: &str,
    ) -> Option<moon_core::config::presets::library::LibraryId> {
        self.bars.link(row, place)
    }

    /// Keep a placement's identity across wrapping and folding without introducing a layout node.
    pub(crate) fn editor_button(&self, place: &str, body: AnyElement) -> AnyElement {
        match &self.editor {
            Some(marks) => marks.button(place, body),
            None => body,
        }
    }

    /// A legacy toolbar has one implicit placement of each of its keys.
    pub(crate) fn toolbar_button(
        &self,
        control: LiteControl,
        el: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let body = self.mark(control, el, cx);
        self.native_trading(control.key(), body)
    }

    /// The stop field is a tour target in its own right and has no LiteControl.
    pub(crate) fn native_trading(&self, key: &str, body: AnyElement) -> AnyElement {
        if let Some(editor) = &self.editor
            && let Some(item) = self
                .row(&BarId::Trading)
                .iter()
                .find(|item| item.key() == key)
        {
            return editor.button(item.place().as_str(), body);
        }
        body
    }

    /// The whitespace of an empty row is still a valid destination.
    pub(crate) fn editor_lane(&self, row: BarId, body: AnyElement) -> AnyElement {
        match &self.editor {
            Some(marks) => marks.lane(row, body),
            None => body,
        }
    }

    /// Return the effective placements, including controls on covered tabs and disabled strips.
    pub(crate) fn placements(&self) -> &moon_core::config::presets::sections::bars::BarsSection {
        &self.bars.effective.rows
    }

    /// Live rows and draft previews use the same per-row fit decision.
    pub(crate) fn is_native(&self, bar: &BarId) -> bool {
        self.bars.is_native(bar)
    }

    /// Drafts use the same zero revision for inherited and edited rows. Fit the actual snapshot.
    pub(crate) fn stored(&self) -> bool {
        self.bars.effective.stored
    }

    /// Only a reveal, a tour or an open popup can add controls to an inherited row.
    pub(crate) fn has_temporary_controls(&self) -> bool {
        self.pinned != 0 || self.marking()
    }

    /// A temporary reveal can add a missing button, never a second copy of a relocated one.
    pub(super) fn revealed_only(&self, control: LiteControl) -> bool {
        !self.bars.shows(control) && self.shows(control)
    }

    /// A replayed panel only needs placement marks during a tour or an active reveal.
    pub(crate) fn marking(&self) -> bool {
        self.tour.is_some() || self.reveal.is_some()
    }

    /// A closed More button must point to the same target as its folded contents.
    pub(crate) fn pointing_at(&self, key: &str) -> Option<LiteControl> {
        LiteControl::from_key(key).filter(|&control| self.flashing(control) || self.held(control))
    }

    /// A temporary reveal can restore a missing control, but must follow a moved one.
    pub(crate) fn moved(&self, control: LiteControl) -> bool {
        self.bars.only_elsewhere(control)
    }

    /// Reordering two visible places can change the drawing without changing the visible set.
    pub(crate) fn revision(&self) -> u64 {
        self.bars.revision
    }

    /// Legacy candles carry their timeframe row through a reveal. An explicit row can move either.
    pub(crate) fn timeframes(&self) -> bool {
        if self.stored() {
            self.row(&BarId::Chart)
                .iter()
                .any(|item| item.key() == controls::TIMEFRAMES)
        } else {
            self.shows(LiteControl::ChartCandles)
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
        if let Some(view) = crate::shell::editor::drawing_lite(window, cx) {
            return view;
        }
        Self {
            reveal: reveal_in(window, cx).map(|r| (r.controls, r.at)),
            tour: crate::tour::hold_in(window, cx),
            ..Self::from_rows(backend.bars(group))
        }
    }

    /// Draw `control` this frame whatever Lite says, because a popup of its is open.
    pub(crate) fn pin(&mut self, control: LiteControl) {
        self.pinned |= control.bit();
    }

    /// An external request can pin a control whose configured row is currently covered.
    pub(crate) fn pinned(&self, control: LiteControl) -> bool {
        self.pinned & control.bit() != 0
    }

    /// Whether the newcomer tour's open step points at `control` in this window.
    pub(crate) fn held(&self, control: LiteControl) -> bool {
        self.tour
            .as_ref()
            .is_some_and(|hold| hold.target == TourTarget::Lite(control))
    }

    /// Whether `control` is drawn in this frame.
    ///
    /// A reveal or an open popup may temporarily expose a hidden face.
    pub(crate) fn shows(&self, control: LiteControl) -> bool {
        match control.kind() {
            LiteKind::Count { .. } => match control {
                LiteControl::SellButtons => self.sell_buttons() > 0,
                _ => true,
            },
            LiteKind::Toggle => {
                // A popup opened from another surface needs its anchor even if the preset
                // moved the normal trigger. A flash or tour alone must not duplicate it.
                if self.pinned(control) {
                    return true;
                }
                if self.bars.only_elsewhere(control) {
                    return false;
                }
                self.bars.shows(control) || self.flashing(control)
            }
        }
    }

    /// Order-size buttons drawn this frame: all six in Full or while the strip flashes.
    pub(crate) fn size_buttons(&self) -> usize {
        if self.flashing(LiteControl::SizeButtons) {
            SIZE_BUTTONS_MAX
        } else {
            self.bars.toolbar_slots.0
        }
    }

    /// Sell-preset buttons drawn this frame: all six in Full or while the strip flashes.
    pub(crate) fn sell_buttons(&self) -> usize {
        if self.bars.only_elsewhere(LiteControl::SellButtons) {
            return 0;
        }
        let count = self.bars.toolbar_slots.1;
        if self.flashing(LiteControl::SellButtons) {
            SELL_BUTTONS_MAX
        } else {
            count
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
        #[cfg(test)]
        let el = super::tests::record::target(target, el);
        if let Some(hold) = &self.tour {
            return crate::tour::frame(hold, target, el, cx);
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

/// Bound only the preset name. The shared pill supplies padding and the dropdown glyph.
pub(super) fn preset_trigger(
    name: String,
    highlight: bool,
    open: bool,
    width: f32,
    cx: &App,
) -> impl IntoElement {
    let p = MoonPalette::active(cx);
    let (label, _) = design::fit_text(
        &name,
        crate::chrome::terminal_chrome::header_label_cap(width, 120., cx),
        |text| design::ui_text_width_zoomed(cx, text, design::BODY_TEXT, 500., true),
    );
    crate::chrome::terminal_chrome::workspace_pill("header-preset-pill", label, p, cx)
        .id("header-preset-tip")
        .tooltip(crate::panels::common::text_tooltip(
            t!("presets.tooltip", name = name).to_string(),
        ))
        .when(highlight && !open, |el| {
            let pad = design::ui_px(cx, 3.);
            el.child(
                div()
                    .absolute()
                    .top(-pad)
                    .bottom(-pad)
                    .left(-pad)
                    .right(-pad)
                    .rounded(design::ui_px(cx, 8.))
                    .border(pad)
                    .border_color(rgb(p.accent)),
            )
        })
}

/// Anchor the picker to the active preset beside the persistent mode selector.
pub(crate) fn header_preset_picker(
    shell: Entity<Shell>,
    name: String,
    highlight: bool,
    content: Option<AnyElement>,
    width: f32,
    cx: &App,
) -> AnyElement {
    let open = content.is_some();
    let content_width = crate::shell::lite_popup::popup_width(width, cx) - 14.;
    let menu_open = shell.read(cx).new_preset_menu_open();
    crate::chrome::terminal_chrome::header_gear_popover(
        "header-presets",
        MoonPopoverPlacement::BottomStart,
        content_width,
        content,
        preset_trigger(name, highlight, open, width, cx),
        move |open, window, cx| {
            shell.update(cx, |s, cx| s.set_preset_picker_open(open, window, cx))
        },
    )
    .chrome(MoonPopoverChrome::Picker)
    .content_width(content_width)
    .close_on_content_click(false)
    .overlay_closable(!menu_open)
    .into_any_element()
}

/// Controls revealed by switching to Full, including partially shortened slot strips.
pub(crate) fn hidden_mask(rows: &BarLayout) -> u64 {
    LiteControl::ALL
        .into_iter()
        .filter(|&control| match control.kind() {
            LiteKind::Toggle => !rows.shows(control),
            LiteKind::Count { max, .. } => match control {
                LiteControl::SellButtons => rows.slots.1 < max,
                _ => rows.slots.0 < max,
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
        .debug_selector(|| "lite-reveal-ring".into())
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
    /// Only the originating window receives this reveal.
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
/// Observers read the window's current projection on notification. Only the reveal lives here.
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

/// Start a reveal of the `controls` mask ([`LiteControl::bit`] each) in `window`, replacing any in
/// flight, and notify every observer.
///
/// An empty mask is a reveal that flashes no registry control but still drives the flash repaint
/// of the window's Shell for its length: the tour pointing at a control outside the registry (the
/// preset selector, the stop loss) blinks its own ring on those repaints.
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
/// repaints it only when what IT draws changed — a header placement change does not
/// re-render the chart strip — and drives its flash while a reveal points into it.
#[derive(Debug, Default)]
pub(crate) struct LiteHost {
    /// Whether a flash repaint chain is running (see [`arm_reveal_repaint`]).
    pub armed: bool,
    /// Which of the view's controls the last notification found drawn, and which of them the tour
    /// held, one bit each; `None` until the first notification, which therefore always repaints.
    shown: Option<(u64, u64, u64)>,
}

impl LiteHost {
    /// Add each visitor once, even when a panel has more copies than there are mask bits.
    /// Retain the native registry so a reveal can temporarily restore a missing control.
    pub(crate) fn controls(
        backend: &Backend,
        group: &str,
        row: &BarId,
        mut native: Vec<LiteControl>,
    ) -> Vec<LiteControl> {
        for item in backend.bars(group).row(row) {
            if item.shown()
                && let Some(control) = LiteControl::from_key(item.key())
                && !native.contains(&control)
            {
                native.push(control);
            }
        }
        native
    }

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
        let shown = (
            view.revision(),
            mask_of(&|c| view.shows(c)),
            mask_of(&|c| view.held(c)),
        );
        let flashing = controls.iter().any(|&control| view.flashing(control));
        // The first paint of each step inventories all targets, including the ones in this
        // host if a different strip currently owns the highlight.
        if host(this).shown.replace(shown) != Some(shown) || flashing || view.tour.is_some() {
            cx.notify();
        }
        if flashing {
            arm_reveal_repaint(this, cx, move |this| &mut host(this).armed);
        }
    }
}

#[cfg(test)]
mod tests;
