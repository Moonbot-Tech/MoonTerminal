//! Compose the trading toolbar: size, leverage with an exchange max-order readout, stop loss, TP/S
//! slots, and Live controls.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::session::CoreId;
use moon_core_settings::{CoreConfigArea, CoreConfigRejection};
use rust_i18n::t;

use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSegment, MoonButtonVariant, MoonMenuItem,
    MoonPalette, MoonText, MoonTheme, MoonToggle, MoonToggleSize, MoonWindowExt as _, h_flex,
};

use super::DASH;
use super::metric::{metric_button, sl_toggle};
use super::strips::{self, sell_strip, size_strip};
use super::{MaxCeiling, STRATEGIES_ICON, TradeMetric, fmt_field2, fmt_field2_signed};
use crate::backend::{ManualSource, ManualStop};
use crate::chrome::lite::{LiteControl, LiteView};
use crate::panels::common::text_tooltip;
use crate::shell::Shell;
use crate::{Backend, design};
use moon_core::util::fmt;

mod compose;
mod cores;
mod editors;
mod faces;
mod fit;
mod launch;
mod ordered;
mod strip;

pub use compose::*;
pub(crate) use cores::*;
pub(in crate::controls) use editors::EditorHost;
pub(crate) use editors::{PresetCell, PresetField, TradePlace};
use faces::{Face, Faces};
pub(crate) use faces::{PlacedSizes, draw_control, header_sizes, stop_width};
use fit::*;
use launch::*;
use strip::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::SCALE_PROBES;

/// Read MAX and its currency at the seeded address. A moving chart must never
/// substitute its limits for those of an open leverage editor.
pub(crate) fn market_limits(
    backend: &Backend,
    target: Option<&super::MetricTarget>,
) -> (Option<moon_core::market::MarketLimits>, String) {
    match target.map(|t| (t.core, t.market.as_deref())) {
        Some((Some(core), Some(market))) => (
            backend.market_limits(core, market),
            moon_core::symbol::resolve_quote(market),
        ),
        _ => (None, String::new()),
    }
}

/// Smallest gap inside a section, in design units, while the gaps between sections can still give:
/// less puts a caption against its value.
const INNER_GAP_MIN: f32 = 3.0;

/// Button widths for this row — the ONE home of these numbers.
///
/// The text-bearing ones are passed through `design::font_w` at the point of use: their consumer
/// (`MoonButton::width`) puts the value into `px(..)` verbatim, so a raw width would squeeze a
/// label that grows with the legacy font-delta channel — the same ailment the preset cells had.
///
/// Icon-only launchers use [`design::glyph_btn_w`], which follows the control tier. The
/// [`ICON_BTN_W`] constant is retained only because a contract test pins its name.
const LEV_W: f32 = 61.6;
/// Base width of the stop-loss metric button.
const SL_W: f32 = 58.0;
/// Base width of the take-profit metric button.
const TP_W: f32 = 74.6;
/// Base width of the Live/Pause button.
const LIVE_W: f32 = 62.0;
/// Font size of the Live/Pause button's state dot.
const LIVE_DOT_FONT: f32 = 9.0;
/// The Live/Pause button's side insets and the gap between its dot and label, unscaled.
const LIVE_CHROME_W: f32 = 24.0;
/// The Live/Pause button's two border pixels, and one for what a fractional scale rounds them up by.
const LIVE_BORDER_W: f32 = 3.0;
/// Unused width constant kept because a theme-contract test pins this name. Live icon-only
/// buttons use [`design::glyph_btn_w`].
#[allow(dead_code)]
pub(crate) const ICON_BTN_W: f32 = 30.0;
/// Font weight used by the toolbar launchers' localized text segments.
const TOOLBAR_LAUNCHER_TEXT_WEIGHT: f32 = 500.0;
/// Two raw one-pixel borders enclosing a labeled Soft button's horizontal content.
const TOOLBAR_LAUNCHER_BORDER_W: f32 = 2.0;
/// Horizontal inset on each side of a labeled launcher. Action/Sm ship with
/// `pad_x = 0` so icon-only targets stay square; labeled buttons must opt into the same
/// 7-unit inset used by other Action labels (`core_settings_popup`, connections tab).
const TOOLBAR_LAUNCHER_PAD_X: f32 = 7.0;
/// Caption of the sell group — unlike `Size` it carries no unit, the cells already show percents.
const SELL_CAPTION: &str = "Sell";
/// Stable unit for group-local manual order-size equivalents.
pub(crate) const SIZE_UNIT: &str = "USDT eq.";

/// The localized labels of the four labeled singleton-window launchers at the row's trailing edge
/// (Profit Monitor has none: it is icon-only at every width).
///
/// Grouped because they are ONE fact — the trailing cluster's text — and the budget reads all
/// four or none of them. Passing them separately also pushed [`row_fit`] past the argument count
/// where a reader stops tracking which string is which.
#[derive(Clone, Copy)]
struct LauncherLabels<'a> {
    screener: &'a str,
    analytics: &'a str,
    strategies: &'a str,
    settings: &'a str,
}

/// Incremental widths of the optional labels above the icon-only row.
#[derive(Clone, Copy, Debug)]
struct LabelWidths {
    /// Complete row width with every optional label removed.
    icon_only: f32,
    /// Width of the compact size unit caption.
    size_unit: f32,
    /// Extra width that expands the unit caption to `Size, USDT eq.`.
    size_noun: f32,
    /// Extra width of the Settings launcher label.
    settings: f32,
    /// Extra width of the Strategies launcher label.
    strategies: f32,
    /// Extra width of the Analytics launcher label.
    analytics: f32,
    /// Width of the Sell caption.
    sell: f32,
    /// Extra width of the caption naming the exchange max-order value.
    ///
    /// The VALUE itself is not on this ladder: it is permanently visible and therefore part of the
    /// unsheddable `controls` budget instead — only the word naming it may go.
    max_order_caption: f32,
    /// Extra width of the Screener launcher label, the first of all to go.
    screener: f32,
}

/// Visibility of every optional label at one available row width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LabelLadder {
    size_unit: bool,
    size_noun: bool,
    settings: bool,
    strategies: bool,
    analytics: bool,
    sell: bool,
    max_order_caption: bool,
    screener: bool,
}

/// One of the trailing window launchers, named in the order they FOLD into the overflow menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launcher {
    Settings,
    Analytics,
    Strategies,
    Screener,
    ProfitMonitor,
}

impl Launcher {
    /// The Lite registry entry for this launcher.
    fn lite_control(self) -> LiteControl {
        match self {
            Launcher::Settings => LiteControl::Settings,
            Launcher::Analytics => LiteControl::Analytics,
            Launcher::Strategies => LiteControl::Strategies,
            Launcher::Screener => LiteControl::Screener,
            Launcher::ProfitMonitor => LiteControl::ProfitMonitor,
        }
    }

    /// Its rung in [`LAUNCHER_FOLD_ORDER`].
    fn rung(self) -> usize {
        LAUNCHER_FOLD_ORDER
            .iter()
            .position(|&l| l == self)
            .unwrap_or_default()
    }
}

/// Fold order: the rightmost launcher goes first, because it is the one that clipped first
/// before the overflow button existed. The index of a launcher here is its fold rung.
const LAUNCHER_FOLD_ORDER: [Launcher; 5] = [
    Launcher::Settings,
    Launcher::Analytics,
    Launcher::Strategies,
    Launcher::Screener,
    Launcher::ProfitMonitor,
];

/// Budget inputs of the overflow fold, on top of the label ladder's icon-only row.
#[derive(Clone, Copy, Debug)]
struct LauncherFoldWidths {
    /// Complete row width with every optional label removed and every launcher visible — the
    /// same figure as [`LabelWidths::icon_only`].
    icon_only: f32,
    /// What one icon-only launcher costs the row: its glyph button plus the gap in front of it.
    launcher: f32,
    /// What the overflow button costs the row: its glyph button plus the gap in front of it.
    overflow: f32,
    /// What a launcher section frees beyond its launchers once the fold empties it: its rule and
    /// the two root gaps beside it, less the in-section gap it never had. Negative on a starved row.
    section: f32,
}

/// How many trailing launchers the row folds into its overflow menu, and the row width it keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LauncherFold {
    /// Count of launchers folded, taken from the head of [`LAUNCHER_FOLD_ORDER`] among the
    /// launchers Lite draws at all ([`Self::visible`]).
    folded: usize,
    /// Which launchers take part, by [`LAUNCHER_FOLD_ORDER`] rung. A launcher Lite hides is not on
    /// the row and not in the overflow menu: it is hidden, not folded.
    visible: [bool; 5],
    /// Budgeted row width after the fold, overflow button included when `folded > 0`.
    width: f32,
    /// Even the fully folded row is wider than the window. [`resolve_row`] treats this as "not
    /// yet": it tightens the preset cells and the gaps in and between sections, then omits whole
    /// trading controls from the tail. The overflow button pins only after that, flush with the
    /// window edge, so it never leaves a sliver of a control beside it.
    pinned: bool,
}

impl LauncherFold {
    /// Whether `launcher` is drawn on the row rather than listed in the overflow menu or hidden.
    fn shows(self, launcher: Launcher) -> bool {
        let rung = launcher.rung();
        // Its place among the launchers that take part: the fold eats them from the head.
        let rank = self.visible[..rung].iter().filter(|&&v| v).count();
        self.visible[rung] && rank >= self.folded
    }

    /// The launchers in the overflow menu, in fold order.
    fn folded_launchers(self) -> impl Iterator<Item = Launcher> {
        LAUNCHER_FOLD_ORDER
            .into_iter()
            .filter(move |l| self.visible[l.rung()])
            .take(self.folded)
    }
}

/// Which of the row's controls this frame draws — all of them in Full mode, Lite's choice in Lite.
///
/// ONE value read by both the row ([`toolbar`]) and its budget ([`row_fit`]), so a control Lite
/// hides cannot be drawn by one and budgeted by the other: a hidden section takes its rule and its
/// gaps out of the budget with it, and the labels it no longer crowds come back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowShape {
    /// The per-core own-sizes switch (still absent without an addressed core).
    own_trade: bool,
    /// Leverage with the exchange MAX readout.
    leverage: bool,
    /// The take-profit button.
    take_profit: bool,
    /// At least one sell-preset button.
    sells: bool,
    /// Live / Pause.
    live: bool,
    /// Each trailing launcher, by [`LAUNCHER_FOLD_ORDER`] rung.
    launchers: [bool; 5],
}

impl RowShape {
    /// Resolve the shape from one frame's Lite view.
    fn of(lite: &LiteView) -> Self {
        Self {
            own_trade: lite.shows(LiteControl::OwnTrade),
            leverage: lite.shows(LiteControl::Leverage),
            take_profit: lite.shows(LiteControl::TakeProfit),
            sells: lite.shows(LiteControl::SellButtons),
            live: lite.shows(LiteControl::Live),
            launchers: LAUNCHER_FOLD_ORDER.map(|l| lite.shows(l.lite_control())),
        }
    }

    /// Whether Lite draws `launcher` at all (it may still fold into the overflow menu).
    fn shows(self, launcher: Launcher) -> bool {
        self.launchers[launcher.rung()]
    }

    /// Apply the tail cut before counting controls, separators or gaps.
    fn after(self, hide: TailHide, sells: usize) -> Self {
        Self {
            own_trade: self.own_trade && !hide.own,
            leverage: self.leverage && !hide.lev,
            take_profit: self.take_profit && !hide.tp,
            sells: self.sells && hide.sell_drop < sells,
            live: self.live && !hide.live,
            launchers: self.launchers,
        }
    }

    /// How many of `pair` Lite draws — a two-launcher section's population.
    fn drawn(self, pair: [Launcher; 2]) -> usize {
        pair.iter().filter(|&&l| self.shows(l)).count()
    }

    /// Row gaps this shape does not draw, out of the twenty-one [`row_fit`] budgets.
    ///
    /// A dropped section takes the two root gaps around its rule and section plus its own inner
    /// gap; a two-control section losing one control loses only the inner gap.
    #[cfg(test)]
    fn dropped_gaps(self) -> f32 {
        let pair = |drawn: usize| match drawn {
            0 => 3.0,
            1 => 1.0,
            _ => 0.0,
        };
        let exit = match (self.take_profit, self.sells) {
            (false, false) => 3.0,
            (true, true) => 0.0,
            _ => 1.0,
        };
        f32::from(u8::from(!self.own_trade))
            + if self.leverage { 0.0 } else { 3.0 }
            + exit
            + if self.live { 0.0 } else { 2.0 }
            + pair(self.drawn([Launcher::ProfitMonitor, Launcher::Screener]))
            + pair(self.drawn([Launcher::Strategies, Launcher::Analytics]))
    }
}

/// The optional labels the row renders at the current window width, already resolved to the values
/// it renders — see [`row_fit`]. `None` means that label does not fit and is not drawn.
struct RowFit {
    /// Actual logical inset on each side after reserving a wider size label.
    inset: Pixels,
    /// Which trailing launchers are drawn and which sit in the overflow menu.
    launchers: LauncherFold,
    size_caption: Option<SharedString>,
    sell_caption: Option<SharedString>,
    /// Complete Screener-button width when its label fits; `None` renders it icon-only.
    screener_width: Option<f32>,
    /// Complete Analytics-button width when its label fits; `None` renders it icon-only.
    analytics_width: Option<f32>,
    /// Complete Strategies-button width when its label fits; `None` renders it icon-only.
    strategies_width: Option<f32>,
    /// Complete Settings-button width when its label fits; `None` renders it icon-only.
    settings_width: Option<f32>,
    /// The caption naming the permanent max-order figure; `None` leaves the value identified by its tooltip.
    max_order_caption: Option<SharedString>,
}

/// Singleton-window entry point shared by every trailing launcher.
type OpenWindow = fn(Entity<Backend>, Option<AnyWindowHandle>, Option<DisplayId>, &mut App);

/// Everything one trailing launcher needs, whether it is drawn on the row or listed in the
/// overflow menu — one description, so the two places cannot open different things.
struct LaunchTarget {
    /// Stable button element identity; doubles as the overflow menu row key.
    id: &'static str,
    /// Localized launcher name: visible label, icon tooltip or menu row text.
    label: String,
    /// MoonUI asset path for the launcher glyph.
    icon: &'static str,
    /// Fixed labeled width, or `None` for an icon-only button.
    labeled_width: Option<f32>,
    /// Group to record before opening a workspace-scoped singleton.
    workspace_owner: Option<String>,
    /// Singleton-window entry point.
    open: OpenWindow,
}

/// Read a launcher's caption and ownership without opening the window.
pub(crate) fn launcher_details(
    window: moon_core::config::presets::actions::WindowAction,
    group: &str,
) -> (String, Option<String>) {
    let target = button_launcher(window, group);
    (target.label, target.workspace_owner)
}

/// Run a user-defined launcher through the same singleton and focus path as a toolbar click.
pub(crate) fn launch_button(
    action: moon_core::config::presets::actions::WindowAction,
    group: &str,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) {
    let target = button_launcher(action, group);
    launch_window(
        target.workspace_owner.as_deref(),
        target.open,
        backend,
        window,
        cx,
    );
}

/// Share the destination and ownership lookup between painting and launching.
fn button_launcher(
    window: moon_core::config::presets::actions::WindowAction,
    group: &str,
) -> LaunchTarget {
    use moon_core::config::presets::actions::WindowAction as W;
    let launcher = match window {
        W::ProfitMonitor => Launcher::ProfitMonitor,
        W::Screener => Launcher::Screener,
        W::Strategies => Launcher::Strategies,
        W::Analytics => Launcher::Analytics,
        W::Settings => Launcher::Settings,
    };
    launch_target(launcher, group, None)
}
