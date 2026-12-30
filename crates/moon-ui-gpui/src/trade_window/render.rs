//! Chrome, layout and the state overlays of the trade-detail window.
//!
//! Every state renders inside the SAME frame: header, chart area, figures rail. Only the chart
//! area changes, so a state transition reads as the chart answering rather than as the window
//! rebuilding itself, and the trade's own numbers stay legible throughout — including while the
//! fetch is still running and while it has failed outright.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::market::trade_replay::{
    TickStatus, TickThinning, TradeReplayEmpty, TradeReplayFailure, TradeReplaySource,
};
use moon_ui::{
    MoonButton, MoonPalette, MoonSize, MoonWindowFrame, MoonWindowFrameControls, h_flex, v_flex,
};
use rust_i18n::t;

use super::{TradeWindowState, TradeWindowView, figures, strategy, traces};
use crate::design;
use crate::design::moon;

/// Preserve the core's reported exchange caption when no directory brand exists.
pub(super) fn no_route_brand(
    brand: Option<moon_core::venue::Brand>,
    venue: Option<&moon_core::venue::CoreVenue>,
) -> String {
    brand.map_or_else(
        || crate::controls::venue_section_label(venue),
        |brand| brand.display().to_string(),
    )
}

/// The tick part of the window's caption: who answered, and how the prints were fitted into the
/// budget — a reader zooming into the entry must know whether what they see there is every print.
///
/// Args:
///     thinning: How the series was fitted.
///     core: Whether the core's archive answered, rather than the venue.
pub(super) fn tick_caption(thinning: TickThinning, core: bool) -> String {
    match (thinning, core) {
        (TickThinning::Raw, true) => t!("trade_window.source.core_ticks"),
        (TickThinning::Raw, false) => t!("trade_window.source.ticks"),
        (TickThinning::Edges { bucket_ms }, true) => t!(
            "trade_window.source.core_ticks_edges_bucketed",
            secs = bucket_ms / 1_000
        ),
        (TickThinning::Edges { bucket_ms }, false) => t!(
            "trade_window.source.ticks_edges_bucketed",
            secs = bucket_ms / 1_000
        ),
        (TickThinning::Whole { bucket_ms }, true) => t!(
            "trade_window.source.core_ticks_bucketed",
            secs = bucket_ms / 1_000
        ),
        (TickThinning::Whole { bucket_ms }, false) => t!(
            "trade_window.source.ticks_bucketed",
            secs = bucket_ms / 1_000
        ),
    }
    .to_string()
}

/// Append the venue limitation to held prints only where no public lead is available.
pub(super) fn lead_caption(base: &str, brand: &str) -> String {
    let reason = t!("trade_window.source.no_public_lead", brand = brand);
    format!("{base}. {reason}")
}

/// Show the expected venue publication time on both candle and partial-tick answers.
fn archive_pending_caption(retry_at_ms: i64) -> String {
    t!(
        "analytics.ticks.tape_archive_pending",
        expected = jiff::Timestamp::from_millisecond(retry_at_ms)
            .map(|time| time.strftime("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|_| retry_at_ms.to_string())
    )
    .to_string()
}

/// Width below which the figures rail moves from a side column to a wrapped header strip.
///
/// A panel owes a DEFINED narrow behaviour, and a horizontal scrollbar is not one. Below this the
/// rail would squeeze the chart into a sliver; above it a side column keeps the numbers beside the
/// picture where they are compared.
///
/// The arithmetic, recorded so it is not re-derived: the rail's own `RAIL_W` (200, in `figures`)
/// plus the narrowest chart still worth drawing (360). It happens to be the value this constant
/// already carried, so widening the rail did not move it.
///
/// One honest caveat: `window.rs` opens this window with a `MIN_W` of 720, so the OS should
/// never hand us a viewport under that and this branch is unreachable in practice. It stays
/// because the floor is the platform's promise rather than ours — a window manager that ignores a
/// minimum size must still get a defined layout, not a rail one character wide. Do NOT raise this
/// to or past 720: that would flip EVERY window to the wrapped strip.
const NARROW_W: f32 = 560.0;

/// Nominal header height before UI scaling.
const HEADER_H: f32 = 34.0;

/// Strength of the highlight ink along the top of the title bar under the Facet skin: the value
/// the group window's header and the detached chart window's title bar start from, so every
/// chart window is lit alike.
const FACET_TITLE_LIGHT: f32 = 0.06;

/// Measure of the state sentence in the empty chart area, in logical pixels before the font scale.
///
/// PIXELS, which is what [`design::font_w_px`] takes — it returns font-scaled pixels and has never
/// taken a character count. Reading it as one is what put `44.0` here and rendered the sentence as
/// a 44-pixel column of single words, breaking mid-word. The value is a readable measure for the
/// longest string the dictionary holds for these states, so the sentence wraps into two or three
/// lines at word boundaries.
const MESSAGE_MAX_W: f32 = 360.0;

/// Whether the figures rail wraps into a header strip instead of standing as a side column.
///
/// A free function, and a pure one, so the DECISION can be exercised without a window: a test that
/// only compared the constants would stay green through an inverted comparison or a flipped
/// branch, which is exactly the mutation this layout rule needs to be able to fail on.
///
/// Args:
///     viewport_w: The window's current width in logical pixels.
///
/// Returns:
///     `true` when the rail must wrap.
pub(super) fn rail_wraps(viewport_w: f32) -> bool {
    viewport_w < NARROW_W
}

/// Build the same compact focus control for the real view and its headless header check.
///
/// Args:
///     period: For a ticker, whether the chart was brought to its whole period; `None` for a trade.
fn focus_button(period: Option<bool>) -> MoonButton {
    let (label, tip) = match period {
        Some(true) => ("backtest_chart.period", "backtest_deals.period_back"),
        Some(false) => ("backtest_chart.period", "backtest_chart.period.tip"),
        None => ("trade_window.focus", "trade_window.focus.tip"),
    };
    MoonButton::new("trade-window-focus")
        .size(MoonSize::Xs)
        .label(t!(label).to_string())
        .tooltip(t!(tip).to_string())
        .selected(period == Some(true))
}

/// Lay out title and controls without letting a long trade name squeeze the native buttons.
///
/// The settings and scale slots are supplied by the view; a headless layout test can exercise
/// this same row without constructing a backend or fetching a trade. Embedded panes omit chrome.
///
/// Under the Facet skin the row is lit from above and settles into the chart ground below it,
/// closed by a rule that fades toward its ends. It stays opaque: the trade window's root paints
/// no fill behind it, so that the chart's own pass shows under the scene.
fn trade_header(
    title: String,
    embedded: bool,
    focus: AnyElement,
    settings: AnyElement,
    scale: AnyElement,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let frame = MoonWindowFrame::detached_chart("trade-window-frame", 0.0)
        .header_height(HEADER_H)
        .controls(MoonWindowFrameControls::MinimizeMaximizeClose)
        .show_controls(design::show_custom_window_controls());
    let title_el = match embedded {
        true => div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(design::t_body(cx))
            .text_color(moon(p.text))
            .child(title)
            .into_any_element(),
        false => frame
            .title_cluster(title, cx)
            .h_full()
            .flex_1()
            .min_w_0()
            .items_center()
            .into_any_element(),
    };
    h_flex()
        .h(design::fit_h_px(cx, HEADER_H, 13.0, 10.5))
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .pl(design::ui_px(
            cx,
            if embedded {
                8.0
            } else {
                design::titlebar_leading_inset()
            },
        ))
        .pr(design::ui_px(cx, 6.0))
        .border_b_1()
        .border_color(moon(p.border))
        .bg(moon(p.shell_high))
        .child(crate::problem_report::covers::covered_whole(title_el))
        .child(design::chrome_section(cx).child(focus))
        .child(design::chrome_section(cx).child(settings))
        .child(design::chrome_divider(cx, p))
        .child(design::chrome_section(cx).child(scale))
        // Use the same frame for the title's native drag/double-click zone and the buttons.
        // Fixed controls leave truncation to the title at the minimum supported window width.
        .when(!embedded && design::show_custom_window_controls(), |el| {
            el.child(frame.visual_controls(cx).flex_none())
        })
        // Facet skin. The rule is one more child, out of flow, and it goes last: the row's own
        // children keep the positions the layout test indexes them by.
        .when(design::is_facet(cx), |this| {
            design::facet_bottom_rule(
                this.bg(design::facet_band(
                    design::facet_lit(p, p.chart_bg, FACET_TITLE_LIGHT),
                    moon(p.chart_bg),
                )),
                design::facet_ink(p, design::FACET_CHROME_RULE),
            )
        })
}

impl Render for TradeWindowView {
    /// Render the focused trade with resizable chart space and native window controls.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A pane leaves the keyboard to the window it sits in: no focus of its own to restore,
        // no keys, no window chrome (`Host::Embedded`).
        let embedded = self.host.embedded();
        if !embedded {
            crate::hotkeys::restore_root_focus(&self.focus, window, cx);
        }
        let p = MoonPalette::active(cx);
        // The body is unfilled: the chart's gutters and the gaps show the clear colour.
        if let super::Host::Window { ground, .. } = &mut self.host {
            ground.sync(p.chart_bg, window, cx);
        }
        let narrow = rail_wraps(f32::from(window.viewport_size().width));
        let title = match &self.ticker {
            Some(ticker) => ticker.title(),
            None => format!("{} · {}", self.record.coin, self.stamps.1),
        };
        if self.ticker.is_some() {
            // A resize changes the interval on screen and notifies nobody.
            let view = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| this.follow_view(cx));
            });
        }
        let settings = self.settings_popup_host(cx).into_any_element();
        let scale =
            crate::controls::scale_dropdown_for_trade_window(cx, self.scale(cx), cx.entity(), p);
        let tool = self.ticker.as_ref().and_then(|ticker| ticker.tool(cx));
        let scale = design::chrome_section(cx)
            .child(scale)
            .children(tool)
            .into_any_element();
        // The figures, the lines and the strategy are a trade's.
        let hide_rail = self.hide_rail || self.ticker.is_some();
        let focus = focus_button(self.ticker.as_ref().map(|ticker| ticker.is_whole()))
            .disabled(self.overlays_chart())
            .on_click(cx.listener(|this, _, _, cx| this.focus_trade(cx)))
            .render()
            .into_any_element();
        let header = trade_header(title, embedded, focus, settings, scale, cx);
        // Built per branch rather than cloned: `AnyElement` is single-use by construction, which
        // is also what keeps a stray second mount from silently sharing element ids.
        let body = self.chart_area(p, window, cx);
        // Built once per render and placed in whichever of the two rail positions is live.
        let mut strategy = self.strategy_block(cx).map(|block| {
            crate::problem_report::covers::covered_whole(strategy::render_block(
                &block,
                &cx.entity(),
                p,
                cx,
            ))
        });
        // The orders block closes the rail; built once per render like the strategy block, and
        // for the same reason — it carries a click onto the view.
        let mut orders = Some(traces::render_block(
            &self.traces,
            self.neighbours_drawn,
            &cx.entity(),
            p,
            cx,
        ));
        // A modifier held for a MOUSE gesture is a prefix too, and releasing it must not fire a
        // lone-modifier binding. Window-level and in the capture phase: the chart consumes its own
        // presses, so a bubble listener on this root would never see them.
        //
        // Registered through a paint-phase hook rather than called here: `on_mouse_event`
        // belongs to paint and `render` runs a phase earlier (`window::input_hook`).
        let modifier_hook = {
            let view = cx.entity();
            crate::window::input_hook::window_mouse_hook(
                move |_e: &MouseDownEvent, phase, _window: &mut Window, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, _| this.modifier_watch.interrupt());
                    }
                },
            )
        };
        v_flex()
            .size_full()
            .relative()
            // Escape is taken in the CAPTURE phase so it wins over anything a descendant may grow
            // later and so it is settled before the hotkey table can see it; the configured
            // hotkeys ride the bubble phase, like every other window root in the app.
            .when(!embedded, |el| {
                el.track_focus(&self.focus)
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        crate::hotkeys::trace_key_arrived(ev);
                        this.modifier_watch.interrupt();
                        this.on_key(ev, window, cx);
                    }))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        this.on_hotkey(ev, window, cx)
                    }))
                    .on_modifiers_changed(cx.listener(
                        |this, ev: &ModifiersChangedEvent, window, cx| {
                            this.on_modifier_hotkey(ev, window, cx)
                        },
                    ))
            })
            .child(header)
            .when(narrow && !hide_rail, |el| {
                el.child(figures::rail(
                    &self.record,
                    &self.stamps,
                    strategy.take(),
                    orders.take(),
                    true,
                    p,
                    cx,
                ))
            })
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    // The chart renders in its own GPU pass UNDER the GPUI scene, so nothing here
                    // may paint an opaque background over the chart body.
                    .child(div().flex_1().min_w_0().h_full().relative().child(body))
                    .when(!narrow && !hide_rail, |el| {
                        el.child(figures::rail(
                            &self.record,
                            &self.stamps,
                            strategy.take(),
                            orders.take(),
                            false,
                            p,
                            cx,
                        ))
                    }),
            )
            .when(!embedded, |el| el.child(modifier_hook))
            .when(!embedded, |el| {
                el.children(crate::problem_report::covers::host_stamp(
                    &self.backend,
                    crate::problem_report::covers::Host::Trade,
                    window,
                    cx,
                ))
            })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod leak_fixture;

/// The time axis uses the monitor's density. Convert it to content pixels before adding
/// the caption's UI gap, as for the news and warning cards over a live chart.
fn caption_bottom(window: &Window, cx: &App) -> Pixels {
    px(moon_chart::TIME_AXIS_H / window.content_zoom()) + design::ui_px(cx, 6.0)
}

impl TradeWindowView {
    /// Capture the replay itself and its public overlay when a report is opened from another window.
    pub(crate) fn report_object(
        &self,
        cx: &App,
    ) -> Option<(
        moon_core::problem_report::input::Trade,
        moon_core::problem_report::input::DealDisplay,
    )> {
        if self.ticker.is_some() {
            return None;
        }
        let axis = super::display_axis(self.backend.read(cx));
        let mut details = self.report_details;
        if let Some(detail) = &mut details {
            detail.copy = self.report_source.as_ref().and_then(|block| {
                crate::panels::instance::twin_label::copy_number(&block.group, &block.name, cx)
            });
        }
        let trade = super::report::trade(&self.record, details, &axis);
        let mut display = super::report::display(&self.state);
        display.local_screen = self
            .overlays_chart()
            .then(|| self.overlay_message(MoonPalette::active(cx)).0);
        Some((trade, display))
    }

    /// The chart, or the overlay that stands in for it.
    ///
    /// Args:
    ///     p: Active palette.
    ///     window: Host whose content zoom places the caption over the time axis.
    ///     cx: View context.
    ///
    /// Returns:
    ///     The chart area's content.
    fn chart_area(&self, p: MoonPalette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.overlays_chart() {
            // EXHAUSTIVE over `Ready`, with no catch-all arm. The `_ =>` that used to stand here is
            // exactly what let the caption claim "minute candles" over five-minute bars: a
            // catch-all cannot be wrong about a state it never looked at, so it was never checked.
            // The timeframe now comes from the rows themselves.
            //
            // The number goes straight into the placeholder rather than through
            // `moon_core::util::fmt`: that module formats amounts — grouping, decimals, compaction
            // — and a timeframe of 1 to 60 has nothing to group. Do not "fix" this into `fmt`.
            let caption = match &self.state {
                TradeWindowState::Ready {
                    source: source @ (TradeReplaySource::Ticks | TradeReplaySource::CoreTicks),
                    tf_min,
                    thinning,
                    partial,
                    ends,
                    tick_status,
                    brand,
                } => {
                    let base = tick_caption(*thinning, *source == TradeReplaySource::CoreTicks);
                    let base = match tick_status {
                        TickStatus::Streaming => {
                            format!("{base}, {}", t!("trade_window.source.loading_more"))
                        }
                        TickStatus::RateLimited { retry_in_s } => {
                            format!(
                                "{base}. {}",
                                t!("trade_window.state.rate_limited", secs = retry_in_s)
                            )
                        }
                        TickStatus::Failed => {
                            format!("{base}. {}", t!("trade_window.state.failed"))
                        }
                        TickStatus::ArchivePending { retry_at_ms } => {
                            format!("{base}. {}", archive_pending_caption(*retry_at_ms))
                        }
                        _ => base,
                    };
                    if *tick_status == TickStatus::NoRoute {
                        lead_caption(
                            &base,
                            &no_route_brand(
                                *brand,
                                self.backend.read(cx).session.core_venues().get(&self.core),
                            ),
                        )
                    } else if *tick_status == TickStatus::ContextUnavailable {
                        format!("{base}, {}", t!("trade_window.source.context_unavailable"))
                    } else if *partial && !matches!(tick_status, TickStatus::ArchivePending { .. })
                    {
                        // The join happens IN CODE, so no locale value carries a separator glyph.
                        // Every sibling Russian caption in `trade_window.yml` joins its two halves
                        // with an em dash, never the ASCII hyphen the other locales use — so the
                        // glyph itself must follow the active locale, not just the words either
                        // side of it. Two stretches (a long position) name where the ticks ARE,
                        // since "the edges" would misdescribe a middle made of bars.
                        let context = if *ends {
                            t!("trade_window.source.ticks_ends", min = tf_min).to_string()
                        } else {
                            t!("trade_window.source.ticks_gaps", min = tf_min).to_string()
                        };
                        let sep = match rust_i18n::locale().as_ref() {
                            "ru" => "—",
                            _ => "-",
                        };
                        format!("{base} {sep} {context}")
                    } else {
                        base
                    }
                }
                TradeWindowState::Ready {
                    source: TradeReplaySource::Klines1m,
                    tf_min,
                    tick_status,
                    brand,
                    ..
                } => match tick_status {
                    TickStatus::AwaitingCore => {
                        t!("trade_window.source.awaiting_core", min = tf_min).to_string()
                    }
                    TickStatus::Pending | TickStatus::Streaming => {
                        t!("trade_window.source.candles_ticks_pending", min = tf_min).to_string()
                    }
                    TickStatus::Disabled => {
                        t!("trade_window.source.candles_ticks_disabled", min = tf_min).to_string()
                    }
                    TickStatus::NoRoute => t!(
                        "trade_window.source.candles_no_route",
                        min = tf_min,
                        brand = no_route_brand(
                            *brand,
                            self.backend.read(cx).session.core_venues().get(&self.core)
                        )
                    )
                    .to_string(),
                    TickStatus::ArchivePending { retry_at_ms } => {
                        archive_pending_caption(*retry_at_ms)
                    }
                    TickStatus::OutOfRetention { retention_ms } => t!(
                        "trade_window.source.candles_retention",
                        min = tf_min,
                        hours = retention_ms / 3_600_000
                    )
                    .to_string(),
                    TickStatus::NoTrades => {
                        t!("trade_window.source.candles_no_trades", min = tf_min).to_string()
                    }
                    TickStatus::RateLimited { retry_in_s } => t!(
                        "trade_window.source.candles_rate_limited",
                        min = tf_min,
                        secs = retry_in_s
                    )
                    .to_string(),
                    TickStatus::Failed => {
                        t!("trade_window.source.candles_failed", min = tf_min).to_string()
                    }
                    // Unreachable: `Served` only ever rides a `Ticks` source (see `TickStatus`'s
                    // own doc comment), never a `Klines1m` one. Answered rather than panicked, the
                    // way the `Loading | Empty | Failed` arm below answers its own unreachable
                    // case.
                    TickStatus::Served | TickStatus::ContextUnavailable => String::new(),
                },
                // Unreachable: the caller checked `overlays_chart` first. Answered rather than
                // panicked, for the same reason `overlay_message` answers its own unreachable arm.
                TradeWindowState::Loading
                | TradeWindowState::Empty(_)
                | TradeWindowState::Failed(_) => String::new(),
            };
            let private_venue = self.ticker.is_none()
                && matches!(
                    &self.state,
                    TradeWindowState::Ready {
                        tick_status: TickStatus::NoRoute,
                        brand: None,
                        ..
                    }
                )
                && self
                    .backend
                    .read(cx)
                    .session
                    .core_venues()
                    .get(&self.core)
                    .is_some_and(crate::problem_report::covers::private_venue);
            let caption = match &self.ticker {
                Some(ticker) => ticker.caption(),
                None => caption,
            };
            // The saved chart's line rides the same caption: what is on screen, and why the core's
            // own record of the trade is or is not part of it.
            let caption = match self.saved_chart_note() {
                Some(note) => format!("{caption}, {note}"),
                None => caption,
            };
            return div()
                .size_full()
                .relative()
                .child(self.panel.clone())
                // The caption is a requirement, not decoration: a one-minute picture of a
                // forty-second scalp is an honest answer only while it says which it is.
                //
                // `t_body`, NOT `t_caption`: this is the one line saying WHAT is on screen —
                // ticks, bucketed ticks, or candles and the reason for them — so it must not be
                // the smallest text in the window. It now matches the figures rail's VALUES
                // (`figures.rs`, `t_body`) rather than its field labels, which is the right
                // company for it. A design step, never a hard-coded size, so the legacy
                // font-delta channel and the UI scale keep carrying it.
                .child(
                    div()
                        .absolute()
                        .left(design::ui_px(cx, 8.0))
                        // Above the time axis, whose labels it would otherwise print over.
                        .bottom(caption_bottom(window, cx))
                        .text_size(design::t_body(cx))
                        .text_color(moon(p.text_muted))
                        .child(crate::problem_report::covers::covered_if(
                            private_venue,
                            caption,
                        )),
                )
                .into_any_element();
        }
        let (message, tone) = self.overlay_message(p);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(design::ui_px(
                cx,
                if self.state.reportable() { 14. } else { 8. },
            ))
            .child(
                div()
                    .max_w(design::font_w_px(cx, MESSAGE_MAX_W))
                    .text_center()
                    .text_size(design::t_body(cx))
                    .text_color(tone)
                    .child(message),
            )
            .when_some(self.saved_chart_note(), |el, note| {
                el.child(
                    div()
                        .max_w(design::font_w_px(cx, MESSAGE_MAX_W))
                        .text_center()
                        .text_size(design::t_body(cx))
                        .text_color(moon(p.text_muted))
                        .child(note),
                )
            })
            .when(self.state.reportable(), |el| {
                el.child(
                    h_flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(design::ui_px(cx, 8.0))
                        .when(self.state.retryable(), |row| {
                            row.child(
                                MoonButton::new("trade-window-retry")
                                    .outline()
                                    .label(t!("trade_window.retry").to_string())
                                    .on_click(cx.listener(|this, _, _window, cx| this.retry(cx)))
                                    .render(),
                            )
                        })
                        .child(
                            MoonButton::new("trade-window-report")
                                .outline()
                                .mono(false)
                                .size(moon_ui::MoonButtonSize::Custom {
                                    height: 28.
                                        - (design::fit_h_value(cx, 16., 16., 0.) - 16.).max(0.),
                                    radius: 5.,
                                    font_size: design::body_font_base(cx, -1.),
                                    line_height: 16.,
                                    gap: 6.,
                                })
                                .padding_x(10.)
                                .icon(crate::problem_report::REPORT_ICON)
                                .label(t!("problem_report.report").to_string())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some((trade, display)) = this.report_object(cx) {
                                        let uid = trade.order.uid;
                                        let coin = trade.order.coin.clone();
                                        crate::problem_report::report_object(
                                            moon_core::problem_report::input::Origin::Deal {
                                                trade,
                                                display,
                                            },
                                            Some(uid),
                                            coin,
                                            window,
                                            cx,
                                        );
                                    } else {
                                        crate::problem_report::report_object(
                                            moon_core::problem_report::input::Origin::Ticker,
                                            None,
                                            None,
                                            window,
                                            cx,
                                        );
                                    }
                                }))
                                .render(),
                        ),
                )
            })
            .into_any_element()
    }

    /// The sentence for the current non-chart state, and the tone to draw it in.
    ///
    /// Every arm is a DIFFERENT thing to tell the user; collapsing them into one "no data" is
    /// exactly the silent blank this window exists to replace.
    ///
    /// Args:
    ///     p: Active palette.
    ///
    /// Returns:
    ///     Localized message and its colour.
    fn overlay_message(&self, p: MoonPalette) -> (String, Hsla) {
        match &self.state {
            TradeWindowState::Loading => (
                t!("trade_window.state.loading").to_string(),
                moon(p.text_muted),
            ),
            // Unreachable: the caller checks `overlays_chart` first. Answered rather than
            // panicked, because a future state added above must not be able to crash a window.
            TradeWindowState::Ready { .. } => (String::new(), moon(p.text_muted)),
            TradeWindowState::Empty(empty) => {
                let text = match empty {
                    TradeReplayEmpty::NoDataInWindow => {
                        t!("trade_window.empty.no_data").to_string()
                    }
                    TradeReplayEmpty::NoEndpoint { brand } => {
                        // The brand crosses from moon-core as an ENUM and becomes text here; the
                        // sentence around it is the dictionary's.
                        t!("trade_window.empty.no_endpoint", brand = brand.display()).to_string()
                    }
                    TradeReplayEmpty::CoreNotConnected => {
                        t!("trade_window.empty.core_offline").to_string()
                    }
                    TradeReplayEmpty::DegenerateWindow => {
                        t!("trade_window.empty.bad_window").to_string()
                    }
                };
                (text, moon(p.text_muted))
            }
            TradeWindowState::Failed(failure) => {
                let text = match failure {
                    TradeReplayFailure::RateLimited { retry_in_s } => {
                        t!("trade_window.state.rate_limited", secs = retry_in_s).to_string()
                    }
                    // The transport's own words never reach the user; they went to the log.
                    TradeReplayFailure::Transient { .. } => {
                        t!("trade_window.state.failed").to_string()
                    }
                    TradeReplayFailure::UnknownSymbol => {
                        t!("trade_window.state.unknown_symbol").to_string()
                    }
                };
                (text, moon(p.amber))
            }
        }
    }
}
