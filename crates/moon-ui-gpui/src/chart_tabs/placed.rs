//! Place a chart's existing controllers in any row. GPUI lays out children after their parent's
//! render lease ends, so even a strip can safely lend its own view to a mounted trigger.

mod buttons;
mod lifetime;

use gpui::*;
use moon_core::config::ChartBucket;
use moon_ui::MoonPalette;

use super::{
    ChartTabs, DetachedChartHost,
    active::Strip,
    auto_figures_popup::AutoFiguresPopupHost,
    candle_popup,
    common::{CoinPopupHost, LayoutPopupHost as _},
    fig_tools,
    graphics_popup::{self, GraphicsPopupHost},
    labels_popup::LabelsPopupHost,
};
use crate::{
    Backend,
    chrome::{controls::PopupAnchor, lite::LiteControl},
    controls,
};

pub(crate) use super::{
    candle_popup::timeframes_width,
    fig_tools::{FigForm, fig_tools_width},
};
pub(super) use lifetime::{Pending, Placement};

/// MoonUI keeps its layer constants private. Use the first slot above its MoonPopover
/// (30,000), leaving the higher nested-menu band (31,000) clear for child pickers.
const PLACED_OVERLAY: usize = 30_001;

/// Float custom overlays at the last painted trigger, above the window's scrolling and clipping
/// ancestors. Standard settings buttons do this themselves through MoonPopover.
pub(super) fn below(bounds: Bounds<Pixels>, content: impl IntoElement + 'static) -> AnyElement {
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .position(bounds.bottom_right())
            .offset(point(px(0.), px(2.)))
            .snap_to_window_with_margin(px(4.))
            .child(content),
    )
    .with_priority(PLACED_OVERLAY)
    .into_any_element()
}

/// Inputs of a closed face, kept separate so that changing a scale alone does not force
/// unrelated rows to repaint. A mounted editor supplies its own transient state.
#[derive(Default, PartialEq)]
pub(crate) struct FaceFacts {
    timeframe: Option<u32>,
    tools: Option<fig_tools::FigState>,
    scale: Option<f32>,
    all_cores: bool,
    query: Option<SharedString>,
}

impl FaceFacts {
    /// Measure exactly what the trigger will display, including the preview of a covered strip.
    pub(crate) fn read(
        control: &str,
        strip: Option<&Strip>,
        b: &Backend,
        cx: &App,
    ) -> Option<Self> {
        match strip {
            Some(Strip::Docked(view)) => Self::from_host(
                control,
                Some(view.read(cx)),
                ChartTabs::active_scale_value,
                b,
                cx,
            ),
            Some(Strip::Detached(view)) => Self::from_host(
                control,
                Some(view.read(cx)),
                DetachedChartHost::active_scale_value,
                b,
                cx,
            ),
            None => Self::from_host(control, None, ChartTabs::active_scale_value, b, cx),
        }
    }

    /// Keep a detached scale and query separate from its lender's, even at the same origin.
    fn from_host<H: CoinPopupHost + GraphicsPopupHost + candle_popup::CandlePopupHost>(
        control: &str,
        host: Option<&H>,
        scale: fn(&H, &App) -> Option<f32>,
        b: &Backend,
        cx: &App,
    ) -> Option<Self> {
        use moon_core::config::presets::sections::bars::controls as keys;
        if host.is_some_and(|h| h.popup_slot().current().is_some()) {
            return None;
        }
        let mut facts = Self::default();
        if control == keys::TIMEFRAMES {
            facts.timeframe = Some(host.map_or_else(
                || {
                    b.layout
                        .candle_view_for(moon_core::config::ChartTabKind::Main)
                        .tf_min
                },
                |h| h.candle_view_current(cx).tf_min,
            ));
        } else {
            match LiteControl::from_key(control)? {
                LiteControl::ChartFigTools => facts.tools = Some(fig_tools::FigState::read(b)),
                LiteControl::ChartScale => facts.scale = host.and_then(|h| scale(h, cx)),
                LiteControl::ChartAllCores => {
                    facts.all_cores = host.is_some_and(|h| h.graphics_cfg(cx).history_all_cores)
                }
                LiteControl::ChartCoinSearch => {
                    facts.query = host.map(|h| h.coin_field().read(cx).value())
                }
                _ => {}
            }
        }
        Some(facts)
    }
}

/// The chart that owns a control can survive the removal of its button or a tab change.
#[derive(Clone)]
pub(crate) enum Owner {
    Unavailable(WeakEntity<Backend>),
    Docked(WeakEntity<ChartTabs>, (u32, ChartBucket)),
    Detached(WeakEntity<DetachedChartHost>, (u32, ChartBucket)),
}

/// A timeframe strip is independent of the candle settings button. Tools have multiple densities.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Face {
    Timeframes,
    Tools(FigForm),
    Control(LiteControl),
}

/// A candidate carries no subscriptions, fields or popup state until a row actually mounts it.
#[derive(IntoElement)]
pub(crate) struct Trigger {
    pub owner: Owner,
    /// ControlHost supplies the owning group even if a panel paints in another window.
    pub target_window: AnyWindowHandle,
    /// Settings follow the active stack, even as the pointer crosses its tiles.
    pub foreign: Option<String>,
    /// Only the strip’s original field shares the tab shortcut’s focus handle.
    pub primary_search: bool,
    pub anchor: PopupAnchor,
    pub face: Face,
    pub palette: MoonPalette,
}

impl RenderOnce for Trigger {
    /// Resolve after the row has finished borrowing its host, including during native strip layout.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let face = match &self.owner {
            Owner::Unavailable(backend) => backend
                .upgrade()
                .map(|b| buttons::disabled(self.face, &b, self.palette, cx)),
            Owner::Docked(view, key) => view.upgrade().and_then(|owner| {
                let chart = owner.read(cx);
                let external = chart.window_handle != window.window_handle();
                if external && let Some(face) = self.disabled_when_edited(chart.backend(), cx) {
                    return Some(face);
                }
                let face = self.mount(
                    owner.clone(),
                    key,
                    ChartTabs::active_scale_value,
                    ChartTabs::pick_active_scale,
                    window,
                    cx,
                )?;
                if external && matches!(self.face, Face::Control(LiteControl::ChartCoinSearch)) {
                    let list = owner.update(cx, |chart, cx| {
                        chart.market_list(Some(&self.anchor.key), self.palette, px(0.), window, cx)
                    });
                    return Some(
                        div()
                            .flex_none()
                            .child(face)
                            .children(list)
                            .into_any_element(),
                    );
                }
                Some(face)
            }),
            Owner::Detached(view, key) => view.upgrade().and_then(|owner| {
                if let Some(face) = self.disabled_when_edited(owner.read(cx).backend(), cx) {
                    return Some(face);
                }
                let face = self.mount(
                    owner.clone(),
                    key,
                    DetachedChartHost::active_scale_value,
                    DetachedChartHost::pick_scale,
                    window,
                    cx,
                )?;
                if self.foreign.is_some()
                    && matches!(self.face, Face::Control(LiteControl::ChartCoinSearch))
                {
                    let list = owner.update(cx, |chart, cx| {
                        chart.market_list(Some(&self.anchor.key), self.palette, px(0.), window, cx)
                    });
                    return Some(
                        div()
                            .flex_none()
                            .child(face)
                            .children(list)
                            .into_any_element(),
                    );
                }
                Some(face)
            }),
        };
        face.unwrap_or_else(|| div().into_any_element())
    }
}

impl Trigger {
    /// A panel outside the editor's shield can take keyboard focus before a callback
    /// checks the placement. Never mount a live field for an edited target.
    fn disabled_when_edited(&self, backend: &Entity<Backend>, cx: &App) -> Option<AnyElement> {
        crate::shell::editor::gate::is_edited(backend.read(cx), self.target_window)
            .then(|| buttons::disabled(self.face, backend, self.palette, cx))
    }

    /// Route every host through the same faces and writers. The scale reader and setter are the
    /// only per-host operations here which the chart popup traits do not already expose.
    fn mount<H>(
        &self,
        view: Entity<H>,
        key: &(u32, ChartBucket),
        scale: fn(&H, &App) -> Option<f32>,
        pick: fn(&mut H, Option<f32>, &mut Context<H>),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement>
    where
        H: CoinPopupHost + GraphicsPopupHost + AutoFiguresPopupHost + LabelsPopupHost,
    {
        if view.read(cx).spec_key() != *key {
            return None;
        }
        let place = Placement::mount(self, &view, key, window, cx);
        let detached = matches!(self.owner, Owner::Detached(..));
        let id = |dock, other| if detached { other } else { dock };
        Some(view.update(cx, |host, cx| {
            match self.face {
                Face::Timeframes => candle_popup::render_timeframes(
                    host,
                    id("chart-timeframes", "detached-chart-timeframes"),
                    place,
                    cx,
                ),
                Face::Tools(form) => div()
                    .id(("chart-fig-tools", place.id()))
                    .flex_none()
                    .child(fig_tools::render_fig_tools(
                        host,
                        id("", "detached-"),
                        form,
                        place,
                        cx,
                    ))
                    .into_any_element(),
                Face::Control(LiteControl::ChartAllCores) => {
                    graphics_popup::all_cores_toggle_button(
                        &view,
                        id("chart-history-all-cores", "detached-history-all-cores"),
                        host.graphics_cfg(cx).history_all_cores,
                        place,
                    )
                    .render()
                    .into_any_element()
                }
                Face::Control(LiteControl::ChartCoinSearch) => {
                    place.field(host, id("tabs-coin-search", "detached-coin-search"), cx)
                }
                Face::Control(LiteControl::ChartScale) => {
                    let current = scale(host, cx);
                    let owner = view.downgrade();
                    let scope = place.id();
                    let on_pick = move |pct, app: &mut App| {
                        if let Some(owner) =
                            owner.upgrade().filter(|owner| place.accepts(owner, app))
                        {
                            owner.update(app, |host, cx| pick(host, pct, cx));
                        }
                    };
                    let dropdown = if detached {
                        controls::scale_dropdown_for_add_stack(cx, current, on_pick, self.palette)
                    } else {
                        controls::scale_dropdown_for_tabs(cx, current, on_pick, self.palette)
                    };
                    div()
                        .id(("chart-scale", scope))
                        .child(dropdown)
                        .into_any_element()
                }
                Face::Control(control) => {
                    buttons::popup(host, control, detached, place, window, cx)
                }
            }
        }))
    }
}
