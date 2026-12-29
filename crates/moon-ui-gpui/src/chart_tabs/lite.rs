//! Lite mode on the chart hosts: the strip's popup buttons, their previews for the "Controls
//! display" popup, and closing a popup whose button Lite has just taken away.
//!
//! The registry is `chrome::lite`; this module is the chart strip's part of it (steps 3 and 5 of
//! that module's list). Both hosts — the tab strip ([`super::ChartTabs`]) and a detached chart
//! window ([`super::DetachedChartHost`]) — gate their buttons on the same [`LiteView`] and close
//! popups through the same [`close_hidden_popup`], so the two cannot drift.

use gpui::*;
use moon_ui::{MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonInput, MoonSize};
use rust_i18n::t;

use super::common::CoinPopupHost;
use super::graphics_popup::GraphicsPopupHost;
use super::popup_slot::ChartPopup;
use crate::chrome::lite::{LiteControl, LitePreviewCtx, LiteView};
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

/// Icon and tooltip key of the all-cores history switch: the real button and its preview.
pub(super) const ALL_CORES_FACE: (&str, &str) =
    ("icons/network.svg", "chart.history.all_cores.tip");
/// Icon and tooltip key of Gather Windows: the real button and its preview.
pub(super) const GATHER_FACE: (&str, &str) =
    ("icons/window-restore.svg", "chart.gather_windows.tip");

/// The icon and tooltip key of each strip popup button, in one place for both hosts and the
/// previews. `None` for a strip control that is not one of these buttons.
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

/// Build the preview of one chart-strip control for the Lite popup.
///
/// Args:
///     control: A [`LiteControl`] of the chart-strip section.
///     ctx: What the popup gathered for its previews.
///     cx: Application context.
///
/// Returns:
///     The control as the strip draws it, or `None` when the strip draws nothing for it now: the
///     all-cores switch outside the Auto Overview, Gather Windows with no detached chart window,
///     the drawing tools on a strip too narrow for even their mark.
///     «Show» reads the same answer.
pub(crate) fn lite_preview(
    control: LiteControl,
    ctx: &LitePreviewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    let b = ctx.backend.read(cx);
    // Buttons or what they fold into, whichever the strip has room for now.
    let fold = super::strip_fit::drawn(ctx.group, cx);
    match control {
        LiteControl::ChartFigTools => fold
            .tools()
            .map(|form| super::fig_tools::fig_tools_preview(ctx.backend, form, cx)),
        LiteControl::ChartCandles if fold.shows_timeframes() => {
            let (icon, tip) = strip_button_face(control)?;
            Some(
                design::chrome_section(cx)
                    .child(strip_icon_button(
                        "lite-strip-preview",
                        icon,
                        t!(tip).to_string(),
                        false,
                    ))
                    .child(super::candle_popup::timeframes_preview(ctx.backend, cx))
                    .into_any_element(),
            )
        }
        LiteControl::ChartCoinSearch => Some(
            div()
                .w(design::font_w_px(cx, 80.0))
                .child(crate::problem_report::covers::covered_input(
                    ctx.search_input,
                    MoonInput::new("tabs-coin-search")
                        .state(ctx.search_input)
                        .placeholder(t!("chart.coin.search").to_string())
                        .size(design::INPUT_SIZE),
                ))
                .into_any_element(),
        ),
        LiteControl::ChartScale => Some(crate::controls::scale_dropdown_preview(cx, ctx.p)),
        LiteControl::ChartLayout => Some(
            crate::panels::common::popup_gear_trigger_dense(
                "chart-layout-settings",
                t!("chart.layout.title").to_string(),
                false,
            )
            .into_any_element(),
        ),
        LiteControl::ChartAllCores if !b.is_auto_overview_scope(ctx.group) => None,
        LiteControl::ChartGather
            if !b
                .detached_chart_windows
                .iter()
                .any(|(g, _)| g.as_str() == ctx.group) =>
        {
            None
        }
        _ => {
            let (icon, tip) = strip_button_face(control)?;
            Some(strip_icon_button(
                "lite-strip-preview",
                icon,
                t!(tip).to_string(),
                false,
            ))
        }
    }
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
/// (a «Show» flash, switching to Full). Each popup leaves through the funnel its own dismissal
/// uses, so ⚙ commits its fields and a field that held the keyboard hands it back. The market
/// field is released too when Lite hides it while focused, or every hotkey would die with the
/// focus on an element that is no longer in the frame.
///
/// Args:
///     host: The chart host rendering this frame.
///     lite: What this frame draws.
///     window: The host's window.
///     cx: Host context.
pub(super) fn close_hidden_popup<H>(
    host: &mut H,
    lite: &LiteView,
    window: &mut Window,
    cx: &mut Context<H>,
) where
    H: GraphicsPopupHost + CoinPopupHost,
{
    if !lite.shows(LiteControl::ChartCoinSearch) {
        crate::controls::coin_search::release_focus(host.coin_field(), window, cx);
    }
    let Some(popup) = host.popup_slot().current() else {
        return;
    };
    if lite.shows(popup_control(popup)) {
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
