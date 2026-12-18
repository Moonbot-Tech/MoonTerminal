//! Price-scale (Y) dropdowns for chart tabs, AddToChart stacks, and trade-detail windows.

use gpui::*;
use rust_i18n::t;

use moon_ui::{
    MoonButtonSegment, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonMenuItem, MoonPalette,
    MoonSize, MoonTooltipView,
};

/// Price-scale (Y) presets matching egui `dock/controls.rs::SCALES` one-for-one.
///
/// `None` means Auto. The first tuple element is a STABLE, hidden menu-item key. Percentage
/// labels are universal and displayed as written, while the Auto label comes from the locale.
const SCALES: [(&str, Option<f32>); 6] = [
    ("auto", None),
    ("50%", Some(0.50)),
    ("20%", Some(0.20)),
    ("10%", Some(0.10)),
    ("5%", Some(0.05)),
    ("2%", Some(0.02)),
];

/// Returns `pct` when it is Auto or an exact dropdown preset; otherwise Auto.
///
/// `layout.toml` is hand-editable. `de_lenient` keeps any f32 that parses, including zero,
/// negatives, NaN, and values that are not a zoom step. Applying those would pin the chart at an
/// extreme window while [`scale_label`] still renders Auto. The dropdown is the only producer of
/// a remembered value; anything else is treated as "nothing was saved".
pub(crate) fn remembered_scale(pct: Option<f32>) -> Option<f32> {
    if SCALES.iter().any(|(_, value)| *value == pct) {
        pct
    } else {
        None
    }
}

/// Returns a preset label for a scale step.
///
/// `None`, or a custom dragged scale that does not exactly match a numeric step, returns the
/// localized Auto label. Numeric presets use their percentage labels from `SCALES`.
fn scale_label(scale: Option<f32>) -> String {
    SCALES
        .iter()
        .find(|(_, value)| *value == scale && value.is_some())
        .map(|(label, _)| (*label).to_string())
        .unwrap_or_else(|| t!("toolbar.scale_auto").to_string())
}

/// Returns the next price-scale step for the Scale +/- shortcuts.
///
/// `SCALES` is the single ordering source: Auto → 50% → 20% → 10% → 5% → 2%, with increasing
/// indices zooming IN. The ends clamp without wrapping. Exact preset values match directly; a
/// custom dragged value starts from its nearest numeric step.
///
/// `scale_up` is the PERCENTAGE going up — a wider visible band, which is zooming OUT — because that
/// is what Moonbot's own "Scale +" does: its Ctrl+Q walks the scale 1% → 2% → 3% → 5%, checked
/// against Moonbot on 2026-09-10. The parameter used to be `zoom_in` and the two hotkeys passed it
/// the other way round, so both shortcuts did the opposite of their label. Nothing caught it: the
/// only reader is the pair of hotkey handlers, and no test pinned the direction until now.
pub(crate) fn step_scale(current: Option<f32>, scale_up: bool) -> Option<f32> {
    let idx = SCALES
        .iter()
        .position(|(_, v)| *v == current)
        .unwrap_or_else(|| match current {
            None => 0,
            Some(cur) => SCALES
                .iter()
                .enumerate()
                .filter_map(|(i, (_, v))| v.map(|v| (i, (v - cur).abs())))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
                .unwrap_or(0),
        });
    let next = if scale_up {
        // Toward Auto, which heads the list: a bigger percentage sits at a LOWER index.
        idx.saturating_sub(1)
    } else {
        (idx + 1).min(SCALES.len() - 1)
    };
    SCALES[next].1
}

/// Builds the shared price-scale dropdown.
///
/// Tab and AddToChart-stack variants differ only in IDs and the `on_pick` destination; every
/// caller passes the same `MoonSize::Xs` trigger. Appearance, tooltip, magnifier, and the
/// localized short Auto marker are shared; the tooltip names the caller's scale semantics.
fn scale_dropdown(
    _cx: &App,
    scale: Option<f32>,
    tip_id: &'static str,
    tip_key: &'static str,
    dropdown_id: &'static str,
    item_key_prefix: &'static str,
    trigger_size: MoonButtonSize,
    p: MoonPalette,
    on_pick: impl Fn(Option<f32>, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let selected_label = scale_label(scale);
    let mut items = Vec::with_capacity(SCALES.len());
    for (key, pct) in SCALES {
        let on_pick = on_pick.clone();
        items.push(
            MoonMenuItem::with_key(format!("{item_key_prefix}-{key}"), scale_label(pct))
                .selected(scale == pct)
                .checked(scale == pct)
                .on_click(move |_, _, cx| on_pick(pct, cx)),
        );
    }

    // Use a magnifier instead of the word "SCALE" and a localized short Auto marker for compactness;
    // expose the full localized "Scale" label through the tooltip.
    let trigger_val = if scale.is_none() {
        t!("toolbar.scale_auto_short").to_string()
    } else {
        selected_label
    };
    div()
        .id(tip_id)
        .tooltip(move |_window, cx| {
            cx.new(|_| MoonTooltipView::new(t!(tip_key).to_string()))
                .into()
        })
        .child(
            MoonDropdown::new(dropdown_id)
                // Narrowed 20% from 72: the trigger only ever carries the magnifier plus "A" or a
                // three-character percentage, so the freed width goes to the tab strip beside it.
                .trigger_width_scaled(58.0)
                .trigger_variant(MoonButtonVariant::Neutral)
                .trigger_size(trigger_size)
                .fit_menu_width(116.0, 560.0)
                .segment(
                    MoonButtonSegment::new("🔍")
                        .color(p.text_muted)
                        .weight(400.0),
                )
                .segment(
                    MoonButtonSegment::new(trigger_val)
                        .color(p.text)
                        .weight(500.0),
                )
                .items(items),
        )
}

/// Builds the main window's chart-tab-strip scale dropdown beside the layout-settings button.
///
/// Applies the selection ONLY to the active Main, AddToChart, or Custom tab without changing other
/// tabs or windows. Persistence covers Main and AddToChart; the current `persist_scales` path omits
/// Custom tabs.
pub(crate) fn scale_dropdown_for_tabs(
    cx: &App,
    scale: Option<f32>,
    tabs: Entity<crate::chart_tabs::ChartTabs>,
    p: MoonPalette,
) -> AnyElement {
    scale_dropdown(
        cx,
        scale,
        "tabs-scale-tip",
        "toolbar.scale",
        "tabs-scale-dropdown",
        "scale-tab",
        MoonSize::Xs.into(),
        p,
        move |pct, cx| {
            tabs.update(cx, |t, tcx| t.pick_active_scale(pct, tcx));
        },
    )
    .into_any_element()
}

/// The chart-tab strip's scale dropdown as a picture, for the Lite popup's preview.
///
/// The strip's own builder with the same ids and size; a pick does nothing, and the popup's
/// shield keeps the menu from opening anyway. The face shows Auto: the value is per chart tab,
/// and the popup belongs to the header, not to a tab.
pub(crate) fn scale_dropdown_preview(cx: &App, p: MoonPalette) -> AnyElement {
    scale_dropdown(
        cx,
        None,
        "tabs-scale-tip",
        "toolbar.scale",
        "tabs-scale-dropdown",
        "scale-tab",
        MoonSize::Xs.into(),
        p,
        |_pct, _cx| {},
    )
    .into_any_element()
}

/// Builds the trade-detail window's own price-scale dropdown.
///
/// The TRIGGER states what was PICKED; the badge from `scale_badge_pct`, which the window's shipped
/// caption set carries, states the window on screen in every mode, a pinned step included. The
/// two agree under a clean pin and part only while a manual zoom moves the window off the step.
///
/// Shares [`scale_dropdown`]'s `MoonSize::Xs` trigger: this sits in a window header beside a
/// title cluster, which is the tab strip's proportions and not a toolbar's.
///
/// Args:
///     cx: Application context used to create the shared dropdown.
///     scale: Configured scale, or `None` for Auto.
///     view: Trade window receiving a selected scale.
///     p: Current Moon palette.
///
/// Returns:
///     The trade-window scale dropdown element.
pub(crate) fn scale_dropdown_for_trade_window(
    cx: &App,
    scale: Option<f32>,
    view: Entity<crate::trade_window::TradeWindowView>,
    p: MoonPalette,
) -> AnyElement {
    scale_dropdown(
        cx,
        scale,
        "trade-window-scale-tip",
        "trade_window.scale.tip",
        "trade-window-scale-dropdown",
        "scale-trade",
        MoonSize::Xs.into(),
        p,
        move |pct, cx| {
            view.update(cx, |this, vcx| this.pick_scale(pct, vcx));
        },
    )
    .into_any_element()
}

/// Builds an AddToChart-stack scale dropdown that updates every contained `ChartPanel`.
///
/// This preserves the Delphi model of one graph as one entity while keeping scale control unified
/// for the window/tab.
pub(crate) fn scale_dropdown_for_add_stack(
    cx: &App,
    scale: Option<f32>,
    stack: Entity<crate::chart_tabs::AddChartStack>,
    p: MoonPalette,
) -> AnyElement {
    scale_dropdown(
        cx,
        scale,
        "detached-stack-scale-tip",
        "toolbar.scale",
        "detached-stack-scale-dropdown",
        "scale-stack",
        MoonSize::Xs.into(),
        p,
        move |pct, cx| {
            // A pick is a command: it must reach the panels even when it names the step already
            // shown, which is how a vertical drag is undone (`stack::force_panels_scale`).
            stack.update(cx, |st, scx| st.force_scale(pct, scx));
        },
    )
    .into_any_element()
}

#[cfg(test)]
mod tests;
