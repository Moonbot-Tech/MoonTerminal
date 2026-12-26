//! Shared tuner page geometry and classified empty cards.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonPalette, MoonScrollableElement, h_flex, v_flex};
use rust_i18n::t;

use crate::design::{self, moon};

/// All four axes share this font-scaled preferred column width.
pub(super) const SIDE_W: f32 = 540.0;

/// Page padding is shared by the renderer and width-sensitive controls.
const PAGE_PAD: f32 = 10.0;

/// The gap between the page's columns, and the rail with the side column's caret between them.
const PAGE_GAP: f32 = 8.0;
pub(super) const RAIL_W: f32 = 16.0;

/// Height of the lists' half when a narrow dock stacks the page.
pub(super) const STACK_LISTS_H: f32 = 520.0;

/// The same half on a page that opens with its chart under the two lists.
pub(super) const STACK_LISTS_CHART_H: f32 = 900.0;

/// The least the band over the large chart and the row with it are laid at, and on a page of one
/// column the height of the strategies and of the coins, UI-scaled px. What does not fit is reached
/// by the page's own scroll.
const BIG_TOP_MIN_H: f32 = 190.0;
const BIG_CHART_MIN_H: f32 = 320.0;
const BIG_COINS_H: f32 = 340.0;

/// The same column with the coins folded to their title, the strip still under them.
const BIG_FOLDED_H: f32 = 92.0;

/// Stack the page in narrow docks, using the measured panel rather than the window width.
pub(super) fn is_narrow(width: f32, cx: &App) -> bool {
    width > 0.0 && width < f32::from(design::font_w_px(cx, SIDE_W + 240.0))
}

/// Resolve the width the column actually receives before deciding whether grid ranges fit.
pub(super) fn side_width(width: f32, cx: &App) -> Pixels {
    if is_narrow(width, cx) {
        px((width - f32::from(design::ui_px(cx, 2.0 * PAGE_PAD))).max(0.0))
    } else {
        design::font_w_px(cx, SIDE_W)
    }
}

/// The gap between two cards of the page.
pub(super) fn gap(cx: &App) -> Pixels {
    design::ui_px(cx, PAGE_GAP)
}

/// The width of the page inside its padding.
pub(super) fn inner_width(width: f32, cx: &App) -> Pixels {
    (px(width) - design::ui_px(cx, 2.0 * PAGE_PAD)).max(px(0.0))
}

/// The width the lists' half is laid at on a host this wide.
///
/// Args:
///     side: Whether the side column is unfolded.
pub(super) fn left_width(width: f32, side: bool, cx: &App) -> Pixels {
    let pads = 2.0 * PAGE_PAD;
    let taken = if is_narrow(width, cx) {
        design::ui_px(cx, pads)
    } else if side {
        design::ui_px(cx, pads + 2.0 * PAGE_GAP + RAIL_W) + side_width(width, cx)
    } else {
        design::ui_px(cx, pads + PAGE_GAP + RAIL_W)
    };
    (px(width) - taken).max(px(0.0))
}

/// Where the page of one column is scrolled to: kept as long as a frame asks for it.
fn page_scroll(window: &mut Window, cx: &mut App) -> ScrollHandle {
    window
        .use_keyed_state("tuner-page-offset", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone()
}

/// Keep list details beside a bounded right column with scrolling inside Parameters. `stack_h` is
/// the height of `left` in the stacked form of a narrow dock.
pub(super) fn page(
    left: AnyElement,
    stack_h: f32,
    rail: AnyElement,
    side: Option<AnyElement>,
    narrow: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let left = div()
        .min_w_0()
        .when(narrow, |el| {
            el.w_full().h(design::ui_px(cx, stack_h)).flex_none()
        })
        .when(!narrow, |el| el.flex_1().h_full().min_h_0())
        .child(left);
    let side = side.map(|side| {
        let scroll = window
            .use_keyed_state("tuner-side-overflow", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        div()
            .id("tuner-side-host")
            .debug_selector(|| "tuner-side".into())
            .relative()
            .min_w_0()
            .flex_none()
            // Stacked docks scroll the page to this bounded workspace. Leave enough height
            // for the expanded KPI's wrapped rows as well as the Parameters viewport.
            .when(narrow, |el| el.w_full().h(design::ui_px(cx, 1000.0)))
            .when(!narrow, |el| {
                el.w(design::font_w_px(cx, SIDE_W)).h_full().min_h_0()
            })
            .child(
                div()
                    .id("tuner-side-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(side),
            )
            .vertical_scrollbar(&scroll)
    });
    let scroll = page_scroll(window, cx);
    if narrow {
        div()
            .id("tuner-page-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p(design::ui_px(cx, PAGE_PAD))
                    .gap(design::ui_px(cx, 8.0))
                    .child(left)
                    .child(div().h(design::ui_px(cx, 24.0)).child(rail))
                    .children(side),
            )
            .into_any_element()
    } else {
        h_flex()
            .size_full()
            .min_w_0()
            .p(design::ui_px(cx, PAGE_PAD))
            .gap(design::ui_px(cx, PAGE_GAP))
            .child(left)
            .child(rail)
            .children(side)
            .into_any_element()
    }
}

/// The cards of the page with the large chart.
pub(super) struct BigPage {
    /// The strategies, the rail that folds the figures away, and the figures with the parameters'
    /// head.
    pub(super) list: AnyElement,
    pub(super) rail: AnyElement,
    pub(super) side: Option<AnyElement>,
    /// The coins with what stands under them, their width, and whether they are folded.
    pub(super) coins: AnyElement,
    pub(super) under: AnyElement,
    pub(super) coins_w: Pixels,
    pub(super) are_coins_folded: bool,
    pub(super) chart: AnyElement,
}

/// The page with its chart large: the band above is as high as the figures need, the strategies
/// beside them scroll in it, and the chart with the coins beside it has all that is left. A page of
/// one column has the figures under the window's edge, as in its ordinary view, and the chart takes
/// what the strategies and the coins over it leave of the window.
pub(super) fn big_page(
    page: BigPage,
    narrow: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // The ordinary view's scrolls live as long as they are asked for.
    window.use_keyed_state("tuner-side-overflow", cx, |_, _| ScrollHandle::new());
    page_scroll(window, cx);
    let gap = gap(cx);
    let list_h = design::ui_px(cx, BIG_TOP_MIN_H);
    let list = div()
        .relative()
        .min_w_0()
        .child(v_flex().absolute().inset_0().child(page.list));
    let side = page.side.map(|side| {
        div()
            .debug_selector(|| "tuner-side".into())
            .min_w_0()
            .flex_none()
            .map(|el| match narrow {
                true => el.w_full(),
                false => el.w(design::font_w_px(cx, SIDE_W)),
            })
            .child(side)
    });
    let chart = v_flex()
        .debug_selector(|| "tuner-big-chart".into())
        .flex_1()
        .min_w_0()
        .min_h(design::ui_px(cx, BIG_CHART_MIN_H))
        .child(page.chart);
    let coins = v_flex()
        .debug_selector(|| "tuner-big-coins".into())
        .flex_none()
        .w(page.coins_w)
        .min_h_0()
        .gap(gap)
        .child(page.coins)
        .child(page.under);
    // The scrolled box lays its rows out itself: only so does the lower one fill what is left.
    let body = v_flex()
        .id("tuner-big-scroll")
        .size_full()
        .overflow_y_scroll()
        .p(design::ui_px(cx, PAGE_PAD))
        .gap(gap);
    let body = if narrow {
        let coins_h = match page.are_coins_folded {
            true => BIG_FOLDED_H,
            false => BIG_COINS_H,
        };
        let coins_h = design::ui_px(cx, coins_h);
        let least = list_h + coins_h + design::ui_px(cx, BIG_CHART_MIN_H) + gap * 2.0;
        body.child(
            v_flex()
                .w_full()
                .flex_none()
                .h_full()
                .min_h(least)
                .gap(gap)
                .child(list.w_full().flex_none().h(list_h))
                .child(coins.when(!page.are_coins_folded, |el| el.h(coins_h)))
                .child(chart),
        )
        .child(
            div()
                .flex_none()
                .h(design::ui_px(cx, 24.0))
                .child(page.rail),
        )
        .children(side)
    } else {
        body.child(
            div()
                .flex()
                .w_full()
                .flex_none()
                .min_h(list_h)
                .gap(gap)
                .child(list.flex_1())
                .child(page.rail)
                .children(side),
        )
        .child(
            div()
                .flex()
                .w_full()
                .flex_1()
                .gap(gap)
                .child(coins)
                .child(chart),
        )
    };
    body.into_any_element()
}

/// The cards of the page with its sets unfolded.
pub(super) struct SetsPage {
    /// The sets, as high as they are.
    pub(super) sets: AnyElement,
    /// The tapes, and their width beside the chart.
    pub(super) tapes: AnyElement,
    pub(super) tapes_w: Pixels,
    /// The rail the chart is brought back by, shown while there is none.
    pub(super) rail: AnyElement,
    pub(super) chart: Option<AnyElement>,
}

/// The page with its sets unfolded: they stand over the tapes with the chart beside them, which have all
/// that is left of the window, or a height to work at and the page's own scroll. In one column the chart
/// goes under the tapes.
pub(super) fn sets_page(
    page: SetsPage,
    narrow: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // The ordinary view's scrolls live as long as they are asked for.
    window.use_keyed_state("tuner-side-overflow", cx, |_, _| ScrollHandle::new());
    page_scroll(window, cx);
    parameters_scroll(window, cx);
    let scroll = window
        .use_keyed_state("tuner-sets-offset", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let gap = gap(cx);
    let least = design::ui_px(cx, BIG_CHART_MIN_H);
    let has_chart = page.chart.is_some();
    let tapes = v_flex()
        .debug_selector(|| "tuner-sets-tapes".into())
        .min_w_0()
        .min_h_0()
        .map(|el| match has_chart && !narrow {
            true => el.flex_none().w(page.tapes_w),
            false => el.w_full().flex_1().min_h(least),
        })
        .child(page.tapes)
        .children((!has_chart).then_some(page.rail));
    let chart = page.chart.map(|chart| {
        v_flex()
            .debug_selector(|| "tuner-sets-chart".into())
            .flex_1()
            .min_w_0()
            .min_h(least)
            .child(chart)
    });
    let under = div()
        .flex()
        .when(narrow, |el| el.flex_col())
        .w_full()
        .flex_1()
        .min_h(match narrow && has_chart {
            true => least * 2.0 + gap,
            false => least,
        })
        .gap(gap)
        .child(tapes)
        .children(chart);
    // The scrolled box lays its rows out itself: only so does the lower one fill what is left.
    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .id("tuner-sets-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .p(design::ui_px(cx, PAGE_PAD))
                .gap(gap)
                .child(page.sets)
                .child(under),
        )
        .vertical_scrollbar(&scroll)
        .into_any_element()
}

/// Fill the column, reserving a usable workspace that short hosts can reach by outer scrolling.
pub(super) fn side(kpi: AnyElement, params: AnyElement, cx: &App) -> AnyElement {
    v_flex()
        .debug_selector(|| "tuner-side-content".into())
        .size_full()
        .min_h(design::ui_px(cx, 800.0))
        .gap(design::ui_px(cx, 8.0))
        .child(kpi)
        .child(params)
        .into_any_element()
}

/// Keep the run/result bands fixed while the field content scrolls within the remaining height.
pub(super) fn parameters(
    header: AnyElement,
    body: AnyElement,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scroll = parameters_scroll(window, cx);
    parameters_with_scroll(header, body, &scroll, p, cx)
}

/// Where the fields are scrolled to: kept as long as a frame asks for it.
fn parameters_scroll(window: &mut Window, cx: &mut App) -> ScrollHandle {
    window
        .use_keyed_state("tuner-parameters-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone()
}

/// The card with its head alone, its fields folded. They come back scrolled as they were.
pub(super) fn parameters_head(
    header: AnyElement,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    parameters_scroll(window, cx);
    parameters_frame(p, cx)
        .flex_none()
        .child(header)
        .into_any_element()
}

/// The box of the card.
fn parameters_frame(p: MoonPalette, cx: &App) -> Div {
    v_flex()
        .debug_selector(|| "tuner-parameters".into())
        .w_full()
        .min_w_0()
        .rounded(design::r_container(cx))
        .bg(moon(p.panel))
        .border_1()
        .border_color(moon(p.border))
        // Facet skin: the Parameters card rests on the window.
        .when(design::is_facet(cx), |el| {
            design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
        })
        .overflow_hidden()
}

/// Share the production card and scrollbar with geometry tests that drive its scroll handle.
fn parameters_with_scroll(
    header: AnyElement,
    body: AnyElement,
    scroll: &ScrollHandle,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    parameters_frame(p, cx)
        .flex_1()
        .min_h_0()
        .child(div().w_full().flex_none().child(header))
        .child(
            div()
                .debug_selector(|| "tuner-parameters-viewport".into())
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("tuner-parameters-fields")
                        .debug_selector(|| "tuner-parameters-scroll".into())
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .child(div().w_full().child(body)),
                )
                .vertical_scrollbar(scroll),
        )
        .into_any_element()
}

/// Reserve both right-side cards while waiting for a selection or the initial read.
pub(super) fn empty_side(loading: bool, caret: AnyElement, p: MoonPalette, cx: &App) -> AnyElement {
    let message = |key: &str| {
        div()
            .w_full()
            .min_w_0()
            .p(design::ui_px(cx, 28.0))
            .text_center()
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .child(t!(key).to_string())
            .into_any_element()
    };
    let kpi = super::shared::card(
        t!("analytics.tuner.kpi_title").to_string(),
        String::new(),
        message(if loading {
            "common.loading"
        } else {
            "analytics.tuner.pick_strategy"
        }),
        Some(caret),
        p,
        cx,
    );
    let params = super::shared::card(
        t!("analytics.tuner.fields_title").to_string(),
        String::new(),
        message(if loading {
            "common.loading"
        } else {
            "analytics.tuner.no_strategy"
        }),
        None,
        p,
        cx,
    );
    v_flex()
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .child(kpi)
        .child(params)
        .into_any_element()
}

impl super::super::AnalyticsView {
    /// Keep the same KPI disclosure during initial loading and absent selection.
    pub(super) fn tuner_empty_side(
        &self,
        loading: bool,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let caret = super::shared::collapse_caret(
            "an-tuner-kpi-collapse",
            self.is_kpi_folded(),
            t!("analytics.tuner.kpi_collapse").to_string(),
            t!("analytics.tuner.kpi_expand").to_string(),
            p,
            cx.listener(|this, _, _, cx| this.toggle_kpi(cx)),
        );
        empty_side(loading, caret, p, cx)
    }
}

#[cfg(test)]
mod tests;
