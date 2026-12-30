//! The toolbar row composition.

use super::*;
use crate::chrome::controls::ControlHost;
use crate::controls::MetricTarget;
use moon_core::config::presets::sections::bars::BarId;
use std::rc::{Rc, Weak};

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{ToolbarDraw, ToolbarProbe, size_rejection};

/// Editors whose anchors disappeared in the same fit pass that builds this row.
#[derive(Default, PartialEq)]
pub(crate) struct FoldedEditors {
    pub(crate) size: bool,
    pub(crate) sell: bool,
    pub(crate) metric: bool,
}

/// The complete comparison key for a trading face, including a change of market
/// that happens to keep the same leverage, exchange ceiling and quote.
#[derive(PartialEq)]
pub struct ToolbarInputs {
    pub(super) scope: (bool, Option<CoreId>),
    pub(super) state: RowState,
    pub(super) slots: crate::backend::bars::TradeSlots,
    pub(super) sell_rejection: Option<SharedString>,
    pub(super) leverage: Option<MetricTarget>,
    pub(super) ceiling: MaxCeiling,
    pub(super) quote: String,
    notation: fmt::Notation,
}

/// Visitors can measure under a shell lease, or later in another region's deferred
/// layout. Only this render owns the lookup. A retained comparison key cannot extend it.
struct TradingFrame {
    window: AnyWindowHandle,
    backend: EntityId,
    group: String,
    inputs: Rc<ToolbarInputs>,
}

/// A peer window, detached chart or subsequent effect must resolve its own addresses.
struct ActiveFrame(Weak<TradingFrame>);
impl Global for ActiveFrame {}

impl ToolbarInputs {
    /// Publish this window's read through layout and paint only. Inherited rows have no visitors.
    pub(crate) fn for_window(
        backend: &Entity<Backend>,
        group: &str,
        window: AnyWindowHandle,
        stored: bool,
        cx: &mut App,
    ) -> Rc<Self> {
        let inputs = Rc::new(Self::read(backend, group, cx));
        if stored {
            let frame = Rc::new(TradingFrame {
                window,
                backend: backend.entity_id(),
                group: group.to_owned(),
                inputs: inputs.clone(),
            });
            cx.set_global(ActiveFrame(Rc::downgrade(&frame)));
            cx.defer(move |_| drop(frame));
        }
        inputs
    }

    /// A visitor must never read the shell or reuse another group's selection.
    pub(crate) fn for_host(
        host: &ControlHost<'_>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> Rc<Self> {
        if let Some(frame) = cx.try_global::<ActiveFrame>().and_then(|f| f.0.upgrade())
            && frame.window == host.window
            && frame.backend == backend.entity_id()
            && frame.group == host.group
        {
            return frame.inputs.clone();
        }
        Rc::new(Self::read(backend, host.group, cx))
    }

    /// Resolve once before deciding whether the toolbar needs another layout.
    fn read(backend: &Entity<Backend>, group: &str, cx: &App) -> Self {
        #[cfg(test)]
        if let Some(probe) = cx.try_global::<ToolbarProbe>() {
            probe.reads.set(probe.reads.get() + 1);
        }
        let manual_core = effective_manual_strategy_core(backend, group, cx);
        // The core whose manual config governs the toolbar's sizes and exits, independent of
        // manual-strategy applicability above: a chart can be addressed for one without being
        // addressed for the other, and neither gate may be built from the other's result — see
        // `chart_display_core`'s doc.
        let display_core = effective_chart_display_core(backend, group, cx);
        let b = backend.read(cx);
        let state = RowState::read(b, group, display_core, manual_core);
        // The chart supplies the market, but only the scope supplies the address for Apply.
        // Reading limits at the chart's core could advertise a cap on another exchange.
        let leverage = TradeMetric::Lev.target(b, group);
        let (limits, quote) = market_limits(b, leverage.as_ref());
        #[cfg(test)]
        let limits = limits.or_else(|| {
            let target = leverage.as_ref()?;
            let (core, market, limits) = cx.try_global::<ToolbarProbe>()?.limits.get()?;
            (target.core == Some(core) && target.market.as_deref() == Some(market))
                .then_some(limits)
        });
        let sell_rejection = display_core
            .and_then(|id| b.session.store().core(id))
            .and_then(|data| data.core_config_edit.as_ref())
            .and_then(|edit| core_config_rejection_caption(edit.mismatches.as_ref()));
        Self {
            scope: (b.is_auto_overview_scope(group), b.scoped_trade_core(group)),
            state,
            slots: b.trade_slots(group),
            sell_rejection,
            leverage,
            ceiling: MaxCeiling::of(limits),
            quote,
            notation: fmt::notation(),
        }
    }
}

impl MaxCeiling {
    /// Only a binding account cap is private. The exchange's own maximum is public.
    pub(crate) fn toolbar_readout(self, text: String, color: u32, cx: &App) -> AnyElement {
        let value = strip_text(text, color, cx);
        if matches!(self, Self::CapBinds { .. }) {
            crate::problem_report::covers::covered_sum(value)
        } else {
            value.into_any_element()
        }
    }
}

/// Hover and header selection must resolve to the same size core in both fit and paint.
fn displayed_size_core(b: &Backend, group: &str, display_core: Option<CoreId>) -> Option<CoreId> {
    b.header_chart_core(group).or(display_core)
}

/// Charge the editor only for the controls left after all optional sections have folded.
/// A normal render never measures this additional row.
pub(crate) fn fixed_width(
    backend: &Entity<Backend>,
    group: &str,
    lite: &LiteView,
    window: AnyWindowHandle,
    cx: &App,
) -> f32 {
    #[cfg(test)]
    SCALE_PROBES.with(|count| count.set(count.get() + 1));
    let b = backend.read(cx);
    let core = displayed_size_core(b, group, effective_chart_display_core(backend, group, cx));
    let (values, selected, _) = b.effective_order_size_state(group, core);
    if !lite.is_native(&BarId::Trading) {
        return super::ordered::fixed_width(backend, group, lite, window, (values, selected), cx);
    }
    let mut shape = RowShape::of(lite);
    shape.own_trade &= core.is_some();
    minimum_width(cx, strips::size_labels(values), selected, shape)
}

/// Keep native fitting for untouched trading rows, even in a preset with other edited rows.
/// Custom rows pack their own placements, including copies and visiting controls.
#[allow(clippy::too_many_arguments)]
pub fn toolbar(
    inputs: Rc<ToolbarInputs>,
    backend: &Entity<Backend>,
    group: &str,
    size_edit: Option<usize>,
    sell_edit: Option<usize>,
    shell: &Entity<Shell>,
    metric_popup: Option<TradeMetric>,
    chrome_width: f32,
    own_scale: bool,
    lite: &LiteView,
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, FoldedEditors) {
    let phase_us = crate::diag::timer();
    let (overview, focus_core) = {
        let b = backend.read(cx);
        // Overview has a group but never a private-size or leverage control for its first core.
        let overview = b.is_auto_overview_scope(group);
        let focus_core = if overview {
            None
        } else {
            b.active_trade_core(group)
        };
        (overview, focus_core)
    };
    #[cfg(test)]
    if let Some(probe) = cx.try_global::<ToolbarProbe>() {
        probe.record(focus_core, &inputs.state, inputs.ceiling);
    }
    let p = MoonPalette::active(cx);
    let faces = Faces::new(inputs, backend, group, Some(shell), p);
    let state = &faces.inputs.state;
    let mut row = h_flex()
        .id("toolbar")
        .relative()
        .w_full()
        .h(px(design::toolbar_height(cx)))
        .flex_none()
        .items_center()
        .px(design::ui_px(cx, design::HEADER_PAD_X))
        .bg(rgb(p.shell_high))
        .border_b_1()
        .border_color(rgb(p.border));
    let facet = design::is_facet(cx);
    if facet {
        row = design::facet_bottom_rule(
            row.bg(design::facet_toolbar_fill(p))
                .child(design::facet_band_lights(design::FacetBandRow::Toolbar, cx)),
            design::facet_ink(p, design::FACET_CHROME_RULE),
        );
    }
    crate::diag::record_us(&crate::diag::TOOLBAR_DATA_US, phase_us);
    if !lite.is_native(&BarId::Trading) {
        return (
            super::ordered::row(row, &faces, lite, chrome_width, window, cx),
            FoldedEditors {
                sell: sell_edit.is_some() && state.tp_target.is_none(),
                ..Default::default()
            },
        );
    }
    let phase_us = crate::diag::timer();
    let mut shape = RowShape::of(lite);
    shape.own_trade &= !overview && state.size_core.is_some();
    let max_order_caption = t!("toolbar.max_order_short").to_string();
    let screener_label = t!("toolbar.screener").to_string();
    let analytics_label = t!("toolbar.analytics").to_string();
    let strategies_label = t!("toolbar.strategies").to_string();
    let settings_label = t!("shell.settings_btn").to_string();
    let first = strips::SizeFocus::origin("native-size-origin", window, cx);
    let focus = strips::SizeFocus::at(&first, state.size_sel, size_edit, cx);
    let resolved = resolve_row(
        cx,
        chrome_width,
        strips::size_labels(state.size_values),
        strips::sell_labels(state.sell_pcts),
        lite.size_buttons(),
        own_scale,
        lite.sell_buttons(),
        focus,
        LauncherLabels {
            screener: &screener_label,
            analytics: &analytics_label,
            strategies: &strategies_label,
            settings: &settings_label,
        },
        &max_order_caption,
        &faces.max_value,
        shape,
    );
    let fit = &resolved.fit;
    let size_cells = &resolved.size;
    size_cells.remember(&first, cx);
    let sell_cells = &resolved.sell;
    let folded_editors = FoldedEditors {
        size: size_edit.is_some_and(|ix| !size_cells.contains(ix)),
        sell: sell_edit.is_some_and(|ix| {
            !resolved.draws_sells()
                || state.manual_on
                || state.tp_target.is_none()
                || ix >= sell_cells.count()
        }),
        metric: metric_popup.is_some_and(|metric| match metric {
            TradeMetric::Lev => !resolved.draws_lev(),
            TradeMetric::Sl => !resolved.draws_sl(),
            TradeMetric::Tp => !resolved.draws_tp(),
        }),
    };
    crate::diag::record_us(&crate::diag::TOOLBAR_FIT_US, phase_us);
    let phase_us = crate::diag::timer();

    // A section carries the gap INSIDE it; the boundary between two sections is drawn by the RULE
    // standing between them, not by a wider gap. Shared with the header — see
    // `design::chrome_section`. A starved row lowers that inner gap first and the one between
    // sections after it; a wide row keeps `CHROME_GAP` for both.
    let inner_gap = resolved.inner_gap;
    let section = || design::chrome_section(cx).gap(design::ui_px(cx, inner_gap));

    let face = |button| faces.element(button, inner_gap, None);
    let row = row
        .gap(design::ui_px(cx, resolved.rule_gap))
        .children(
            resolved
                .draws_own()
                .then(|| {
                    own_trade_toggle(
                        state.size_core,
                        state.size_source == ManualSource::CoreOwn,
                        backend,
                        design::theme_installs_roles(cx),
                    )
                })
                .flatten()
                .map(|toggle| lite.toolbar_button(LiteControl::OwnTrade, toggle, cx)),
        )
        .when(resolved.draws_size(), |row| {
            row.child(section().child(lite.toolbar_button(
                LiteControl::SizeButtons,
                face(Face::Sizes(
                    size_cells.clone(),
                    fit.size_caption.clone(),
                    None,
                )),
                cx,
            )))
        })
        .when(resolved.draws_lev(), |row| {
            row.child(design::chrome_divider(cx, p))
                .child(lite.toolbar_button(
                    LiteControl::Leverage,
                    face(Face::Leverage {
                        caption: fit.max_order_caption.clone(),
                        max: resolved.draws_max(),
                        has_core: focus_core.is_some(),
                        value_color: design::readout_color(p, state.lev_value.is_some()),
                        max_color: design::readout_color(p, faces.max_order.value().is_some()),
                    }),
                    cx,
                ))
        })
        .when(resolved.draws_sl_section(), |row| {
            row.child(design::chrome_divider(cx, p))
                .child(lite.native_trading(
                    moon_core::config::presets::sections::bars::controls::STOP,
                    lite.mark_target(
                        crate::tour::TourTarget::StopLoss,
                        face(Face::Stop {
                            toggle: resolved.draws_sl_toggle(),
                            value: resolved.draws_sl(),
                            color: if state.sl_present {
                                design::danger_color(p)
                            } else {
                                design::readout_color(p, false)
                            },
                        }),
                        cx,
                    ),
                ))
        })
        .when(resolved.draws_exit(), |row| {
            let tp_button = resolved
                .draws_tp()
                .then(|| lite.toolbar_button(LiteControl::TakeProfit, face(Face::TakeProfit), cx));
            let sell_block = resolved.draws_sells().then(|| {
                lite.toolbar_button(
                    LiteControl::SellButtons,
                    face(Face::Sells(sell_cells.clone(), fit.sell_caption.clone())),
                    cx,
                )
            });
            row.child(design::chrome_divider(cx, p))
                .child(section().children(tp_button).children(sell_block))
        })
        .when(resolved.draws_live(), |row| {
            row.child(design::chrome_divider(cx, p))
                .child(lite.toolbar_button(
                    LiteControl::Live,
                    section().child(live_button(backend, state.follow, state.per_chart, p, cx)),
                    cx,
                ))
        });
    crate::diag::record_us(&crate::diag::TOOLBAR_TRADE_US, phase_us);
    let phase_us = crate::diag::timer();
    // Trailing edge: Profit Monitor + Screener, then Strategies + Analytics, then Settings. A
    // launcher the row cannot hold folds into the overflow button at the very end (`row_fit`), so
    // none of them can be pushed past the window's edge.
    let folds = fit.launchers;
    let launch = |launcher: Launcher| {
        let labeled_width = match launcher {
            Launcher::Screener => fit.screener_width,
            Launcher::Strategies => fit.strategies_width,
            Launcher::Analytics => fit.analytics_width,
            Launcher::Settings => fit.settings_width,
            Launcher::ProfitMonitor => None,
        };
        launch_target(launcher, group, labeled_width)
    };
    let button = |launcher: Launcher| {
        folds.shows(launcher).then(|| {
            lite.toolbar_button(
                launcher.lite_control(),
                open_window_button(launch(launcher), backend.clone(), p, cx),
                cx,
            )
        })
    };
    // A launcher Lite hides is in neither place; one it shows but the width folded is in the menu.
    let folded_launchers: Vec<Launcher> = folds.folded_launchers().collect();
    // A reveal of a folded launcher points to the overflow button that holds it.
    let folded_flashing = folded_launchers
        .iter()
        .map(|l| l.lite_control())
        .find(|&control| lite.flashing(control) || lite.held(control));
    let folded: Vec<LaunchTarget> = folded_launchers
        .iter()
        .rev()
        .map(|&launcher| launch(launcher))
        .collect();
    #[cfg(test)]
    let menu = folded.iter().map(|target| target.id).collect();
    let shows_any = |set: &[Launcher]| set.iter().any(|&l| folds.shows(l));
    let row = row
        .child(div().flex_1())
        .when(
            shows_any(&[Launcher::ProfitMonitor, Launcher::Screener]),
            |row| {
                row.child(design::chrome_divider(cx, p)).child(
                    section()
                        // Launcher captions are control captions, so they read in the UI face. It
                        // is set on the section rather than per button because `MoonButton` can
                        // only force MONO on its own segments -- it has no proportional prop, and
                        // inherits otherwise. Paired with `launcher_label_width`, which measures
                        // the same family.
                        .font_family(design::ui_font())
                        .children(button(Launcher::ProfitMonitor))
                        .children(button(Launcher::Screener)),
                )
            },
        )
        .when(
            shows_any(&[Launcher::Strategies, Launcher::Analytics]),
            |row| {
                row.child(design::chrome_divider(cx, p)).child(
                    section()
                        // The UI face, as for the Screener's section above.
                        .font_family(design::ui_font())
                        .children(button(Launcher::Strategies))
                        .children(button(Launcher::Analytics)),
                )
            },
        )
        // The Settings section holds the Settings button, the overflow button, or both — the
        // overflow button takes the slot Settings vacates when it folds first. In Full it always
        // exists; Lite can hide Settings, and then the section (and its rule) exists only while
        // the overflow button has something to hold.
        .when(
            folds.shows(Launcher::Settings) || !folded.is_empty(),
            |row| {
                row.child(design::chrome_divider(cx, p)).child(
                    section()
                        // The trading controls alone still outgrow the window after the tail pass.
                        // The section (by then the overflow button alone) is laid flush with the
                        // window edge, its own padding keeping the button inset, so nothing paints
                        // between the button and the edge.
                        .when(folds.pinned, |section| {
                            pin_overflow_section(section, facet, p, cx)
                        })
                        .children(button(Launcher::Settings).map(|settings| {
                            div()
                                // The UI face, as for the other labeled launchers above.
                                .font_family(design::ui_font())
                                .child(settings)
                        }))
                        .when(!folded.is_empty(), |section| {
                            let section = section.debug_selector(|| "folded-launchers".into());
                            if let Some(editor) = &lite.editor {
                                let ids = folded_launchers
                                    .iter()
                                    .rev()
                                    .filter_map(|launcher| {
                                        let key = launcher.lite_control().key();
                                        lite.row(&BarId::Trading)
                                            .iter()
                                            .find(|item| item.key() == key)
                                            .map(|item| item.place().clone())
                                    })
                                    .collect();
                                let trigger =
                                    crate::chrome::controls::more_button("toolbar-overflow", p, cx);
                                return section
                                    .child(editor.more(lite, "trading", ids, trigger, window, cx));
                            }
                            let overflow = overflow_button(folded, backend.clone(), p, cx);
                            section.child(match folded_flashing {
                                Some(control) => lite.mark(control, overflow, cx),
                                None => overflow,
                            })
                        }),
                )
            },
        );
    crate::diag::record_us(&crate::diag::TOOLBAR_LAUNCH_US, phase_us);
    #[cfg(test)]
    let row =
        crate::chrome::tests::record::trading(row, menu, size_cells.count(), sell_cells.count());
    (row.into_any_element(), folded_editors)
}

/// Pin the overflow section flush with the window edge.
///
/// The row's own padding would leave a strip past a button inset by [`design::HEADER_PAD_X`].
/// The section takes that padding itself and paints the row's background across it, so a clipped
/// tail cannot show between the button and the edge.
///
/// Args:
///     section: The settings / overflow section, still in normal flow.
///     facet: Whether the Facet skin is active.
///     p: Active palette.
///     cx: Application context for scaled padding.
///
/// Returns:
///     The section absolutely positioned at the row's right edge.
pub(crate) fn pin_overflow_section(section: Div, facet: bool, p: MoonPalette, cx: &App) -> Div {
    let section = section
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .pl(design::ui_px(cx, design::CHROME_GAP))
        .pr(design::ui_px(cx, design::HEADER_PAD_X))
        .bg(rgb(p.shell_high))
        .border_l_1()
        .border_color(rgb(p.border));
    if facet {
        design::facet_left_rule(
            section.bg(design::facet_toolbar_fill(p)),
            design::facet_ink(p, design::FACET_CHROME_RULE),
        )
    } else {
        section
    }
}

/// The Live / Pause button.
///
/// Args:
///     backend: Shared terminal state; the click toggles Follow on it.
///     follow: Whether the charts follow the market now.
///     per_chart: Whether Live is controlled independently for each chart.
///     p: Active palette.
///     cx: Application context for the scope read and scaled width.
pub(super) fn live_button(
    backend: &Entity<Backend>,
    follow: bool,
    per_chart: bool,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let live_tip = if per_chart {
        t!("toolbar.live_tip_each").to_string()
    } else {
        t!("toolbar.live_tip").to_string()
    };
    let backend_live = backend.downgrade();
    live_button_face(follow, p)
        .width(live_button_width(cx))
        // Keep the localized interaction hint reachable without adding another row label.
        .tooltip(live_tip)
        .on_click(move |_, _, cx| {
            let _ = backend_live.update(cx, |b, bcx| {
                b.toggle_follow();
                bcx.notify();
            });
        })
        .render()
        .into_any_element()
}

/// The Live / Pause button's dot and label, at the width its text takes: [`live_button_width`]
/// sizes the button for both states of this face.
pub(super) fn live_button_face(follow: bool, p: MoonPalette) -> MoonButton {
    let live_tone = if follow {
        design::positive_color(p)
    } else {
        p.text_muted
    };
    let live_label = if follow {
        t!("toolbar.live").to_string()
    } else {
        t!("toolbar.pause").to_string()
    };
    // Under the per-chart Live scope the segment shows the clock alone, not any one chart's
    // state, and its tooltip says so (#688).
    MoonButton::new("live")
        .variant(MoonButtonVariant::Soft)
        .segment(
            MoonButtonSegment::new("●")
                .color(live_tone)
                .font_size(LIVE_DOT_FONT)
                .weight(700.0),
        )
        .segment(
            MoonButtonSegment::new(live_label)
                .color(live_tone)
                .weight(500.0),
        )
}

/// Keep the same launcher and route on the row and in its overflow menu.
///
/// Args:
///     launcher: Which launcher.
///     group: Window group recorded as the owner of a workspace-scoped singleton.
///     labeled_width: Its labeled width when the label fits, `None` for an icon-only button.
pub(super) fn launch_target(
    launcher: Launcher,
    group: &str,
    labeled_width: Option<f32>,
) -> LaunchTarget {
    match launcher {
        Launcher::ProfitMonitor => LaunchTarget {
            id: "toolbar-profit-monitor",
            label: t!("toolbar.profit_monitor").to_string(),
            icon: "icons/trending-up.svg",
            labeled_width: None,
            workspace_owner: None,
            open: crate::analytics::profit_monitor::open,
        },
        Launcher::Screener => LaunchTarget {
            id: "toolbar-screener",
            label: t!("toolbar.screener").to_string(),
            icon: "icons/chart-pie.svg",
            labeled_width,
            workspace_owner: None,
            open: crate::screener::open,
        },
        Launcher::Strategies => LaunchTarget {
            id: "toolbar-strategies",
            label: t!("toolbar.strategies").to_string(),
            icon: super::STRATEGIES_ICON,
            labeled_width,
            workspace_owner: Some(group.to_string()),
            open: crate::strategies::open,
        },
        Launcher::Analytics => LaunchTarget {
            id: "toolbar-analytics",
            label: t!("toolbar.analytics").to_string(),
            icon: "icons/layout-dashboard.svg",
            labeled_width,
            workspace_owner: Some(group.to_string()),
            open: crate::analytics::open,
        },
        Launcher::Settings => LaunchTarget {
            id: "toolbar-settings",
            label: t!("shell.settings_btn").to_string(),
            icon: "icons/settings.svg",
            labeled_width,
            workspace_owner: None,
            open: crate::settings::open,
        },
    }
}

/// Everything the row reads from the backend about sizes, exits and leverage, resolved in one
/// borrow.
///
/// The displayed values and write targets must change together.
#[derive(Clone, PartialEq)]
pub(super) struct RowState {
    /// Whether the charts follow the market (Live) rather than being paused.
    pub follow: bool,
    pub per_chart: bool,
    /// Whether a strip write right now lands on the source this row displays (goal A2 FIX-3).
    pub write_matches_display: bool,
    /// The marked chart can own sizes while exits still follow the trading core.
    pub size_core: Option<CoreId>,
    pub size_matches_display: bool,
    /// The six effective order sizes.
    pub size_values: [f64; 6],
    /// The selected size slot, zero-based.
    pub size_sel: usize,
    /// Which generation the sizes come from.
    pub size_source: ManualSource,
    /// Retained edit for the core shown by the size strip.
    pub core_config_edit: Option<moon_core_settings::CoreConfigEditRow>,
    /// The TP button's readout.
    pub tp_value: String,
    /// Whether TP is the engaged exit (no S slot, no manual strategy).
    pub tp_engaged: bool,
    /// The SL button's readout.
    pub sl_value: String,
    /// Whether the stop's value is known.
    pub sl_present: bool,
    /// Whether the stop is switched on.
    pub sl_on: bool,
    /// The leverage readout, `None` when unset.
    pub lev_value: Option<String>,
    /// The six sell-preset percentages.
    pub sell_pcts: [f64; 6],
    /// The engaged sell-preset slot, one-based.
    pub sell_slot: Option<usize>,
    /// Whether a manual strategy owns the sell price.
    pub manual_on: bool,
    /// Live only when the displayed address and the write address agree.
    pub sl_target: Option<MetricTarget>,
    pub tp_target: Option<MetricTarget>,
    /// Why the leverage readout is a dash, when it is.
    pub lev_unset_tip: Option<String>,
}

impl RowState {
    /// Read the row's state for one group.
    ///
    /// Args:
    ///     b: Backend snapshot.
    ///     group: Window group whose row is drawn.
    ///     display_core: The hover-aware core whose manual config governs sizes and exits.
    ///     manual_core: The core whose manual-strategy mode applies.
    pub(super) fn read(
        b: &Backend,
        group: &str,
        display_core: Option<CoreId>,
        manual_core: Option<CoreId>,
    ) -> Self {
        // Check each strip against its own write destination, including on hover.
        let write_matches_display = b.manual_display_matches_write(group, display_core);
        let size_core = displayed_size_core(b, group, display_core);
        let size_matches_display = b
            .manual()
            .manual_display_matches_write(b.size_core(group), size_core);
        // Sizes: [`Backend::effective_order_size_state`] is the one resolver every manual-trading
        // reader shares, so the row cannot reach a different "which core, which source" conclusion
        // than the choke point every write goes through. Both of its sources are local config this
        // terminal owns, so there is no freshness to report and nothing to wait for.
        let (size_values, size_sel, size_source) = b.effective_order_size_state(group, size_core);
        // Exits (TP/SL/sell presets): the exit twin of the sizes resolver above, resolved through
        // the same per-core-or-group choice so the two halves cannot disagree about the source.
        let (exit, _exit_source) = b.effective_group_exit(group, display_core);
        let core_config_edit = size_core
            .and_then(|core| b.session.store().core(core))
            .and_then(|data| data.core_config_edit.clone());
        // With IgnoreSellPrice on, the saved TP or selected S preset travels with
        // the order. Otherwise the strategy owns the sell, including a zero SellPrice
        // that delegates to the core's main target.
        let manual_on = manual_core.is_some_and(|core| b.manual().strategy_owns_sell(core));
        let (manual_stop, manual_exit) = b.manual_stop_and_exit(manual_core);
        let strategy_tp = manual_exit
            .filter(|_| manual_on)
            .and_then(|ms| ms.take_profit_pct);
        let tp_value = match strategy_tp {
            None if manual_on => DASH.to_string(),
            Some(0.0) => t!("toolbar.tp_core").to_string(),
            _ => format!(
                "{}%",
                fmt_field2(strategy_tp.unwrap_or(exit.take_profit_pct) as f32)
            ),
        };
        let tp_engaged = exit.fixed_sell_slot.is_none() && !manual_on;
        let active = b.active_trade_core(group);
        let tp_target = (write_matches_display
            && !manual_on
            && (active == manual_core || TradeMetric::Tp.target(b, group).is_some()))
        .then(|| MetricTarget::saved(b, active));
        let sl_target = (write_matches_display && !manual_stop.locked())
            .then(|| MetricTarget::stop_for(b, active, manual_core.zip(manual_exit)))
            .filter(|shown| {
                active == manual_core || MetricTarget::stop(b, group).0.as_ref() == Some(shown)
            });
        // SL is signed: `+1.00%` / `-20.00%`, avoiding `--` from manually prefixing a negative
        // value. The strategy stores its stop as a positive distance, so it is negated on the way
        // in and this reads the way the toolbar's own stop does. A DASH where the strategy owns the
        // stop and its value cannot be read: the saved generation would look like an answer here,
        // and it is not the number the order carries.
        let sl_on = manual_stop.stop_on(
            manual_exit
                .map(|ms| ms.stop_on)
                .unwrap_or(exit.stop_loss_enabled),
        );
        // Threaded alongside `sl_value` rather than re-derived from it below, so the readout's
        // colour and tooltip cannot disagree with the dash by matching different text later.
        let sl_present = !matches!(manual_stop, ManualStop::Unknown);
        let sl_value = match manual_stop {
            ManualStop::Strategy { pct, .. } => format!("{}%", fmt_field2_signed(pct)),
            ManualStop::Unknown => DASH.to_string(),
            ManualStop::Free => format!(
                "{}%",
                fmt_field2_signed(
                    manual_exit
                        .map(|ms| ms.stop_pct)
                        .unwrap_or(exit.stop_loss_pct)
                )
            ),
        };
        // Leverage belongs to the addressed chart's market.
        // `seed_value` rather than `current`: it carries the same "0 means not set" rule the
        // popup's own open guard uses, so the dash and the disabled button cannot disagree with it.
        let lev_value = TradeMetric::Lev
            .seed_value(b, group)
            .map(|l| format!("×{}", l as i32));
        let lev_unset_tip = TradeMetric::Lev
            .unset_tooltip_key(b, group)
            .map(|key| t!(key).to_string());
        Self {
            follow: b.follow,
            per_chart: b
                .preview
                .as_ref()
                .unwrap_or(&b.config)
                .live_scope
                .per_chart(),
            size_core,
            size_matches_display,
            write_matches_display,
            size_values,
            size_sel,
            size_source,
            core_config_edit,
            tp_value,
            tp_engaged,
            sl_value,
            sl_present,
            sl_on,
            lev_value,
            sell_pcts: exit.fixed_sell_pcts,
            sell_slot: exit.fixed_sell_slot,
            manual_on,
            sl_target,
            tp_target,
            lev_unset_tip,
        }
    }
}
