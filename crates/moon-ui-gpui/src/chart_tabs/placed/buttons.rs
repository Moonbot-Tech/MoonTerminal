//! Both headers and every borrowed chart button use this one set of icons and tooltip keys.

use gpui::*;
use rust_i18n::t;

use super::{LiteControl, Placement};
use crate::chart_tabs::{
    auto_figures_popup::{self, AutoFiguresPopupHost, FigureSetHost as _},
    candle_popup, common,
    graphics_popup::{self, GraphicsPopupHost},
    history_popup,
    labels_popup::{self, LabelsPopupHost},
    lite::{strip_button_face, strip_icon_button},
    popup_slot::ChartPopup,
    volumes_popup,
};

/// Retain the native control ids below the per-placement GPUI scope. The open copy alone builds
/// the popup and owns its input fields, even when both headers and a button panel are present.
pub(super) fn popup<H: GraphicsPopupHost + AutoFiguresPopupHost + LabelsPopupHost>(
    host: &H,
    control: LiteControl,
    detached: bool,
    place: Placement,
    window: &mut Window,
    cx: &mut Context<H>,
) -> AnyElement {
    let ids = |dock, other| if detached { other } else { dock };
    let shown = |popup| place.owns(host) && host.popup_shows(popup);
    if control == LiteControl::ChartLayout {
        return common::layout_popup_host(
            host,
            ids("chart-layout", "detached-chart-layout"),
            crate::panels::common::popup_gear_trigger_dense(
                ids("chart-layout-settings", "detached-layout-settings"),
                t!("chart.layout.title").to_string(),
                shown(ChartPopup::Layout),
            ),
            t!("chart.apply_all_tabs_windows").to_string(),
            &place,
            cx,
        )
        .into_any_element();
    }
    let Some((icon, tip)) = strip_button_face(control) else {
        return div().into_any_element();
    };
    let button = |id, popup| strip_icon_button(id, icon, t!(tip).to_string(), shown(popup));
    let popup = match control {
        LiteControl::ChartCandles => candle_popup::candle_popup_host(
            host,
            ids("chart-candles", "detached-chart-candles"),
            button(
                ids("chart-candle-settings", "detached-candle-settings"),
                ChartPopup::Candle,
            ),
            &place,
            cx,
        ),
        LiteControl::ChartGraphics => graphics_popup::graphics_popup_host(
            host,
            ids("chart-graphics", "detached-chart-graphics"),
            button(
                ids("chart-graphics-settings", "detached-graphics-settings"),
                ChartPopup::Graphics,
            ),
            window,
            &place,
            cx,
        ),
        LiteControl::ChartHistory => history_popup::history_popup_host(
            host,
            ids("chart-history", "detached-chart-history"),
            button(
                ids("chart-history-settings", "detached-history-settings"),
                ChartPopup::History,
            ),
            &place,
            cx,
        ),
        LiteControl::ChartLabels => labels_popup::labels_popup_host(
            host,
            ids("chart-labels", "detached-chart-labels"),
            button(
                ids("chart-labels-settings", "detached-labels-settings"),
                ChartPopup::Labels,
            ),
            &place,
            cx,
        ),
        LiteControl::ChartAutoFigures => {
            let view = cx.entity();
            let open = shown(ChartPopup::AutoFigures);
            auto_figures_popup::figure_popover(
                host,
                ids("chart-auto-figures", "detached-chart-auto-figures"),
                button(
                    ids(
                        "chart-auto-figures-settings",
                        "detached-auto-figures-settings",
                    ),
                    ChartPopup::AutoFigures,
                ),
                open,
                move |open, app| {
                    place.report(&view, open, app, |host, cx| {
                        host.report_figure_popup(open, cx)
                    });
                },
                cx,
            )
        }
        LiteControl::ChartVolumes => volumes_popup::volumes_popup_host(
            host,
            ids("chart-volumes", "detached-chart-volumes"),
            button(
                ids("chart-volumes-settings", "detached-volumes-settings"),
                ChartPopup::Volumes,
            ),
            &place,
            cx,
        ),
        _ => return div().into_any_element(),
    };
    popup.into_any_element()
}

/// Keep the actual button face and its tooltip even without a strip. The shield also stops
/// MoonUI's uncontrolled dropdowns from opening and the search input from taking focus.
pub(super) fn disabled(
    face: super::Face,
    backend: &Entity<crate::Backend>,
    palette: moon_ui::MoonPalette,
    cx: &App,
) -> AnyElement {
    use super::Face;
    let (body, tip) = match face {
        Face::Tools(form) => (
            super::fig_tools::fig_tools_preview(backend, form, cx),
            LiteControl::ChartFigTools.label_key(),
        ),
        Face::Timeframes => (
            candle_popup::timeframes_preview(backend, cx),
            "chart.candles.tf",
        ),
        Face::Control(LiteControl::ChartCoinSearch) => (
            div()
                .w(crate::design::font_w_px(cx, 80.))
                .child(
                    // Even a disabled MoonInput registers a tab stop. A preview must
                    // never own a text field or enter the panel's keyboard cycle.
                    moon_ui::MoonButton::new("chart-disabled-search")
                        .small()
                        .full_width()
                        .label(t!("chart.coin.search").to_string())
                        .tab_stop(false)
                        .disabled(true),
                )
                .into_any_element(),
            "chart.coin.search",
        ),
        Face::Control(LiteControl::ChartScale) => (
            crate::controls::scale_dropdown_preview(cx, palette),
            "toolbar.scale",
        ),
        Face::Control(LiteControl::ChartLayout) => (
            crate::panels::common::popup_gear_trigger_dense(
                "chart-layout-settings",
                t!("chart.layout.title").to_string(),
                false,
            )
            .into_any_element(),
            "chart.layout.title",
        ),
        Face::Control(control) => {
            let Some((icon, tip)) = strip_button_face(control) else {
                return div().into_any_element();
            };
            (
                strip_icon_button("chart-disabled-icon", icon, t!(tip).to_string(), false),
                tip,
            )
        }
    };
    moon_ui::h_flex()
        .id("chart-disabled-face")
        .flex_none()
        .relative()
        .opacity(0.5)
        .child(body)
        .child(
            div()
                .id("chart-disabled-tip")
                .absolute()
                .inset_0()
                .occlude()
                .tooltip(crate::panels::common::text_tooltip(t!(tip).to_string())),
        )
        .into_any_element()
}
