//! Both the docked strip and a detached chart use the same visibility and dismissal rules.

use gpui::*;
use moon_core::config::presets::sections::bars::BarId;
use moon_ui::{MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonSize};

use super::common::CoinPopupHost;
use super::graphics_popup::GraphicsPopupHost;
use super::popup_slot::ChartPopup;
use crate::chrome::lite::{LiteControl, LiteView};
use crate::design;

/// One icon-only popup button of the strip's view group, as both chart hosts draw it.
///
/// Icon-only on purpose (see the cluster note in `strip.rs`): MoonUI squares a button only when
/// it has no label. Selected and Blue while its popup is open.
///
/// Args:
///     id: Element id, distinct per host.
///     icon: Path of the icon in MoonUI's asset set.
///     tip: Localized tooltip naming the action.
///     open: Whether the button's popup is showing.
///
/// Returns:
///     The rendered button.
pub(super) fn strip_icon_button(
    id: &'static str,
    icon: &'static str,
    tip: String,
    open: bool,
) -> AnyElement {
    MoonButton::new(id)
        .leading_icon(MoonButtonIconSlot::new(icon))
        .tooltip(tip)
        .size(MoonSize::Xs)
        .variant(if open {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(open)
        .render()
        .into_any_element()
}

/// The strip controls a detached chart window's header draws: the docked strip's set without
/// Gather Windows, which only the docked strip carries. The window keys its Lite repaint on these,
/// so a flip of that one does not redraw it.
///
/// Derived from `CHART_STRIP` rather than kept as a second list, so a strip control added later
/// reaches the detached window's repaint by default.
pub(super) fn detached_strip() -> Vec<LiteControl> {
    LiteControl::CHART_STRIP
        .into_iter()
        .filter(|c| *c != LiteControl::ChartGather)
        .collect()
}

/// Icon and tooltip key of the all-cores history switch.
pub(super) const ALL_CORES_FACE: (&str, &str) =
    ("icons/network.svg", "chart.history.all_cores.tip");
/// Icon and tooltip key of Gather Windows.
pub(crate) const GATHER_FACE: (&str, &str) =
    ("icons/window-restore.svg", "chart.gather_windows.tip");

/// The icon and tooltip key of each strip popup button, shared by both hosts. `None` for a strip control that is not one of these buttons.
pub(super) fn strip_button_face(control: LiteControl) -> Option<(&'static str, &'static str)> {
    Some(match control {
        LiteControl::ChartCandles => ("icons/chart-candlestick.svg", "chart.candles.title"),
        LiteControl::ChartGraphics => ("icons/palette.svg", "chart.graphics.title"),
        LiteControl::ChartHistory => ("icons/book-open.svg", "chart.history.title"),
        LiteControl::ChartLabels => ("icons/chart-labels.svg", "chart_labels.title"),
        LiteControl::ChartAutoFigures => ("icons/trending-up.svg", "auto_figures.button_tip"),
        // TEMPORARY icon from the shipped set, until MoonUI carries a volumes glyph of its own.
        LiteControl::ChartVolumes => ("icons/panel-left.svg", "chart.volumes.tip"),
        LiteControl::ChartAllCores => ALL_CORES_FACE,
        LiteControl::ChartGather => GATHER_FACE,
        _ => return None,
    })
}

/// The strip control whose button owns `popup`.
fn popup_control(popup: ChartPopup) -> LiteControl {
    match popup {
        ChartPopup::Layout => LiteControl::ChartLayout,
        ChartPopup::Candle => LiteControl::ChartCandles,
        ChartPopup::Graphics => LiteControl::ChartGraphics,
        ChartPopup::History => LiteControl::ChartHistory,
        ChartPopup::Labels => LiteControl::ChartLabels,
        ChartPopup::AutoFigures => LiteControl::ChartAutoFigures,
        ChartPopup::Volumes => LiteControl::ChartVolumes,
        ChartPopup::FigStyle => LiteControl::ChartFigTools,
        ChartPopup::Coin => LiteControl::ChartCoinSearch,
    }
}

/// Close the host's popup when Lite no longer draws the button that owns it.
///
/// A popover closes only through its own `on_open_change`, which a trigger that is not rendered
/// cannot fire; left open in the slot, it would spring back the next time the button is drawn
/// (for instance, switching to Full). Each popup leaves through the funnel its own dismissal
/// uses, so ⚙ commits its fields and a field that held the keyboard hands it back. The market
/// field is released too when Lite hides it while focused, or every hotkey would die with the
/// focus on an element that is no longer in the frame.
///
/// Args:
///     host: The chart host rendering this frame.
///     lite: What this frame draws.
///     fold: The form of this host's tools, or no strip at all.
///     window: The host's window.
///     cx: Host context.
pub(super) fn close_hidden_popup<H>(
    host: &mut H,
    lite: &LiteView,
    fold: Option<super::strip_fit::StripFold>,
    window: &mut Window,
    cx: &mut Context<H>,
) where
    H: GraphicsPopupHost + CoinPopupHost,
{
    // A placed trigger has its own lifecycle, independent of the native strip or its fit.
    // Removing that trigger releases the mount even when a sibling remains visible.
    if host.placement().is_some_and(|place| place.remote()) {
        return;
    }
    if fold.is_none() || !lite.shows(LiteControl::ChartCoinSearch) {
        crate::controls::coin_search::release_focus(host.coin_field(), window, cx);
    }
    let Some(popup) = host.popup_slot().current() else {
        return;
    };
    if fold.is_some_and(|f| {
        !lite.is_native(&BarId::Chart) || popup != ChartPopup::FigStyle || f.tools().is_some()
    }) && lite.shows(popup_control(popup))
    {
        return;
    }
    match popup {
        ChartPopup::Layout => host.close_layout_popup(window, cx),
        ChartPopup::Graphics => host.close_graphics_popup(window, cx),
        other => host.close_chart_popup(other, cx),
    }
}

/// The chart host's strip sections as Lite draws them this frame: each `chrome_section` with the
/// `chrome_divider` before it, present only when the section has something in it, so a hidden
/// group leaves no stray rule behind.
///
/// Args:
///     sections: The sections left to right; an empty one is `None`.
///     p: Active palette, for the dividers.
///     cx: Application context.
///
/// Returns:
///     The sections joined by one divider between each two that are drawn.
pub(super) fn join_sections(
    sections: impl IntoIterator<Item = Option<AnyElement>>,
    p: moon_ui::MoonPalette,
    cx: &App,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for section in sections.into_iter().flatten() {
        if !out.is_empty() {
            out.push(design::chrome_divider(cx, p).into_any_element());
        }
        out.push(section);
    }
    out
}

/// A strip section from its drawn controls: `None` when Lite left it empty.
///
/// The host arms the press that ends a market search on the sections that carry it, in its own
/// render, where `theme_contract::windowing` reads that wiring.
///
/// Args:
///     items: The section's controls, already gated and marked.
///     cx: Application context.
pub(super) fn section(items: Vec<AnyElement>, cx: &App) -> Option<Div> {
    (!items.is_empty()).then(|| design::chrome_section(cx).children(items))
}

#[cfg(test)]
mod tests;
