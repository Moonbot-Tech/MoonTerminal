//! The toolbar row composition.

use super::*;
use crate::controls::MetricTarget;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{ToolbarDraw, ToolbarProbe, size_rejection};

/// All live trading facts used by the row, including the two independently
/// addressed configuration rejection tooltips and the scope of Live.
#[derive(Clone, PartialEq)]
pub struct ToolbarInputs {
    scope: (bool, Option<CoreId>),
    state: RowState,
    sell_rejection: Option<SharedString>,
}

impl ToolbarInputs {
    /// Resolve once before deciding whether the toolbar needs another layout.
    pub(crate) fn read(backend: &Entity<Backend>, group: &str, cx: &App) -> Self {
        let manual_core = effective_manual_strategy_core(backend, group, cx);
        // The core whose manual config governs the toolbar's sizes and exits, independent of
        // manual-strategy applicability above: a chart can be addressed for one without being
        // addressed for the other, and neither gate may be built from the other's result — see
        // `chart_display_core`'s doc.
        let display_core = effective_chart_display_core(backend, group, cx);
        let b = backend.read(cx);
        let state = RowState::read(b, group, display_core, manual_core);
        let sell_rejection = display_core
            .and_then(|id| b.session.store().core(id))
            .and_then(|data| data.core_config_edit.as_ref())
            .and_then(|edit| core_config_rejection_caption(edit.mismatches.as_ref()));
        Self {
            scope: (b.is_auto_overview_scope(group), b.scoped_trade_core(group)),
            state,
            sell_rejection,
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
    cx: &App,
) -> f32 {
    #[cfg(test)]
    SCALE_PROBES.with(|count| count.set(count.get() + 1));
    let b = backend.read(cx);
    let core = displayed_size_core(b, group, effective_chart_display_core(backend, group, cx));
    let (values, selected, _) = b.effective_order_size_state(group, core);
    let mut shape = RowShape::of(lite);
    shape.own_trade &= core.is_some();
    minimum_width(cx, strips::size_labels(values), selected, shape)
}

/// The toolbar strip: an ordinary `Shell` child between the header and the dock, not a dock panel.
/// It reads size and exit state from the window group, plus leverage and manual strategy from the
/// active core. While a chart is hovered, manual-strategy applicability follows that chart's core
/// so the row describes the order target under the pointer.
///
/// `chrome_width` is the window width. The row's controls are all `flex_none`, so nothing shrinks:
/// its optional labels collapse against that width by an explicit priority ([`row_fit`]), because
/// the row would otherwise push the trailing window buttons off the edge.
///
/// The row fills itself with `shell_high` and closes the chrome block with a solid bottom border.
/// Under the Facet skin the fill is the lower half of the top-lit band the header starts, and
/// that border becomes a rule that fades toward the window edges.
///
/// Args:
///     inputs: Current trading facts shared with the shell's redraw decision.
///     backend: Shared terminal state and singleton-window registry.
///     group: Main-window group whose trading controls are rendered.
///     size_first: The first visible slot at this window's trading-row placement.
///     size_edit: Active manual-size editor text and cell index, when any.
///     size_input: Shared input state for the active size editor.
///     sell_edit: Active sell-percentage editor text and cell index, when any.
///     sell_input: Shared input state for the active sell editor.
///     shell: Owning shell entity receiving toolbar actions.
///     metric_popup: Active trade metric and its popup contents, when open.
///     max_order: The `MAX` ceiling for the active leverage target — the lower of the per-order
///         cap and the position cap at the applied leverage.
///     quote: Quote token displayed beside a present ceiling.
///     chrome_width: Available toolbar width in logical pixels.
///     own_scale: Keep one selected size and both stops when a preset owns the zoom.
///     lite: This frame's Lite view: which controls are drawn and which one flashes.
///     cx: Application context used for state reads and rendering.
///
/// Returns:
///     The complete responsive trading toolbar row.
// `use<>` on the return type: the row holds no input lifetime, and saying so is what lets a caller
// build it inside a scope narrower than the tree it is added to — the diagnostic timer around this
// call in `shell::render` is exactly that. Without it Rust 2024 captures every argument lifetime.
#[allow(clippy::too_many_arguments)]
pub fn toolbar(
    inputs: ToolbarInputs,
    backend: &Entity<Backend>,
    group: &str,
    size_first: &std::cell::Cell<usize>,
    size_edit: Option<usize>,
    size_input: &Entity<MoonInputState>,
    sell_edit: Option<usize>,
    sell_input: &Entity<MoonInputState>,
    shell: &Entity<Shell>,
    metric_popup: Option<(TradeMetric, AnyElement)>,
    max_order: MaxCeiling,
    quote: &str,
    chrome_width: f32,
    own_scale: bool,
    lite: &LiteView,
    cx: &App,
) -> impl IntoElement + use<> {
    let phase_us = crate::diag::timer();
    // Which metric is open and what its popup contains are ONE fact — `Shell` derives both from the
    // same field — so they arrive as one value: passed separately, a caller could name an open
    // metric with no content and the row would light a button over an empty popover. The content
    // does not clone, so it goes to exactly one button.
    let (lev_popup, sl_popup, tp_popup) = match metric_popup {
        Some((TradeMetric::Lev, content)) => (Some(content), None, None),
        Some((TradeMetric::Sl, content)) => (None, Some(content), None),
        Some((TradeMetric::Tp, content)) => (None, None, Some(content)),
        None => (None, None, None),
    };
    let (overview, focus_core) = {
        let b = backend.read(cx);
        // Whether the header scope names one account at all. Read ONCE here so the leverage
        // button, the max-order readout and this row's own core cannot reach three different
        // conclusions about the same scope; the leverage ADDRESS is gated one level down, in
        // `TradeMetric`, so `Shell`'s open-popup guard shares the decision rather than copying it.
        let overview = b.is_auto_overview_scope(group);
        // Group-local size and exit controls do not move with this selection. Leverage reads a
        // core only when the visible scope names one; manual strategy still uses the active trade
        // core. In Overview, `active_trade_core` would answer with the group's first core and the
        // row would present that server's leverage as the group's.
        let focus_core = if overview {
            None
        } else {
            b.active_trade_core(group)
        };
        (overview, focus_core)
    };
    #[cfg(test)]
    if let Some(probe) = cx.try_global::<ToolbarProbe>() {
        probe.record(focus_core, &inputs.state, max_order);
    }
    let ToolbarInputs {
        state,
        sell_rejection,
        ..
    } = inputs;
    let RowState {
        follow,
        per_chart,
        size_matches_display,
        size_core,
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
        sell_pcts,
        sell_slot,
        manual_on,
        sl_target,
        tp_target,
        lev_unset_tip,
    } = state;
    let p = MoonPalette::active(cx);
    // `p.blue` in both themes, not the light theme's `p.accent`: the light Blue button uses
    // `p.accent` as its opaque fill, so repeating that token for the TP segment would merge the
    // percentage into its selected background.
    let tp_color = p.blue;
    let sl_color = design::danger_color(p);

    // Whether each metric can be edited at all. Derived through `TradeMetric` from the state this
    // block already read, so the row and the `Shell` state that outlives an open popup cannot come
    // to different conclusions about the same metric.
    //
    // Leverage alone needs a live value. Group-owned TP and SL are complete even before a core
    // connects, so their availability depends only on manual-strategy and SL-toggle state.
    let has_core = focus_core.is_some();
    let sl_locked = sl_target.is_none();
    let lev_available = TradeMetric::Lev.available_with(has_core, sl_on, manual_on, sl_locked)
        && lev_value.is_some();
    let tp_available = tp_target.is_some() || tp_popup.is_some();
    let sl_available =
        sl_popup.is_some() || TradeMetric::Sl.available_with(has_core, sl_on, manual_on, sl_locked);
    let lev_present = lev_value.is_some();
    let lev_str = lev_value.unwrap_or_else(|| "—".to_string());
    let tp_tip = (!manual_on).then(|| {
        if tp_engaged {
            t!("toolbar.tp_main_active_hint").to_string()
        } else {
            t!(
                "toolbar.tp_fixed_active_hint",
                n = sell_slot.unwrap_or_default()
            )
            .to_string()
        }
    });
    // Unlike Lev (`lev_unset_tip`) and MAX (`max_order_tip`), the SL dash used to carry no
    // explanation at all — muting it without saying why still leaves the operator guessing.
    let sl_unset_tip = (!sl_present).then(|| t!("toolbar.sl_unset_tip").to_string());

    // Cells are fitted BEFORE rendering: both the strip itself and the row budget that decides the
    // labels' fate read them. One computation, one source.
    crate::diag::record_us(&crate::diag::TOOLBAR_DATA_US, phase_us);
    let phase_us = crate::diag::timer();
    // Lite limits the number of cells. Fit and paint the same window around the active size.
    let mut shape = RowShape::of(lite);
    shape.own_trade &= size_core.is_some();
    // Two whole-block notices, in priority order. The strips going non-interactive comes first: it
    // explains why nothing on this row can be clicked (goal A2 FIX-3). A core-config rejection is
    // next — the numbers on the row are local config with nothing to be stale about, but the gear
    // popup's write to this core can still have been refused, and this tooltip is where that fact
    // surfaces.
    let size_rejection = core_config_rejection_caption(
        core_config_edit
            .as_ref()
            .and_then(|row| row.mismatches.as_ref()),
    );
    let manual_block_tip = |matches: bool, rejection: Option<SharedString>| {
        (!matches)
            .then(|| SharedString::from(t!("toolbar.core_manual_mismatch").to_string()))
            .or(rejection)
    };
    // The exchange ceiling on an order, kept permanently on the row rather than only inside the
    // leverage popover: it bounds every order the row above it composes, and a cap you have to open
    // a popup to see is a cap you check after sizing rather than before. It is the LOWER of the
    // per-order cap and the position cap at the applied leverage (#1067) — the one that actually
    // stops a larger order — and the hover names which. Compact here, both figures exact in the
    // popover, all from one read.
    let max_order_caption = t!("toolbar.max_order_short").to_string();
    // A cap is one exchange account's rule. `Shell` resolved this readout through
    // `TradeMetric::Lev.target`, which already answers `None` in Overview — but `None` there means
    // `NoData`, whose hover text says the limits have not loaded yet. That is a false explanation
    // for a dash the scope caused, so the state is named explicitly instead: value and tooltip then
    // come from ONE value and cannot disagree about why the figure is absent.
    let max_order = if overview {
        MaxCeiling::out_of_scope()
    } else {
        max_order
    };
    let max_order_value = max_order.format_compact(|v| fmt::short(v, fmt::Form::Label), quote);
    let max_order_tip = max_order.tooltip(quote);
    let screener_label = t!("toolbar.screener").to_string();
    let analytics_label = t!("toolbar.analytics").to_string();
    let strategies_label = t!("toolbar.strategies").to_string();
    let settings_label = t!("shell.settings_btn").to_string();
    let resolved = resolve_row(
        cx,
        chrome_width,
        strips::size_labels(size_values),
        strips::sell_labels(sell_pcts),
        lite.size_buttons(),
        size_first.get(),
        size_sel,
        size_edit,
        own_scale,
        lite.sell_buttons(),
        LauncherLabels {
            screener: &screener_label,
            analytics: &analytics_label,
            strategies: &strategies_label,
            settings: &settings_label,
        },
        &max_order_caption,
        &max_order_value,
        shape,
    );
    let fit = &resolved.fit;
    let size_cells = &resolved.size;
    // Neither a trial contraction nor a hidden strip can move the next click.
    if let Some(first) = size_cells.first_slot() {
        size_first.set(first);
    }
    let sell_cells = &resolved.sell;
    crate::diag::record_us(&crate::diag::TOOLBAR_FIT_US, phase_us);
    let phase_us = crate::diag::timer();

    // A section carries the gap INSIDE it; the boundary between two sections is drawn by the RULE
    // standing between them, not by a wider gap. Shared with the header — see
    // `design::chrome_section`. A starved row lowers that inner gap first and the one between
    // sections after it; a wide row keeps `CHROME_GAP` for both.
    let inner_gap = resolved.inner_gap;
    let section = || design::chrome_section(cx).gap(design::ui_px(cx, inner_gap));

    let mut row = h_flex()
        .id("toolbar")
        // Anchors the overflow section when it pins itself to the right edge (`LauncherFold`).
        .relative()
        .w_full()
        .h(px(design::toolbar_height(cx)))
        .flex_none()
        .items_center()
        .gap(design::ui_px(cx, resolved.rule_gap))
        .px(design::ui_px(cx, design::HEADER_PAD_X))
        .bg(rgb(p.shell_high))
        // The bottom border bounds the whole chrome block (header + toolbar share one background)
        // against the transparent dock region below — it is not a seam between the two rows, which
        // is why the header carries none.
        .border_b_1()
        .border_color(rgb(p.border));
    // Facet skin: the row is the lower half of the top-lit band the header starts, and the rule
    // that bounds the chrome block fades toward the window edges instead of running solid. The
    // fill stays opaque — the group window's root paints nothing behind this row.
    let facet = design::is_facet(cx);
    if facet {
        // The lower half of the band's ambient light goes in first, under the row's contents;
        // the row is already `relative`.
        row = design::facet_bottom_rule(
            row.bg(design::facet_toolbar_fill(p))
                .child(design::facet_band_lights(design::FacetBandRow::Toolbar, cx)),
            design::facet_ink(p, design::FACET_CHROME_RULE),
        );
    }

    row = row
        // §0 SOURCE. Leftmost, before everything it governs: this switch decides WHICH generation
        // of sizes and exits the rest of the row shows and edits, so it reads as the row's subject
        // rather than as one more control inside the size group.
        .children(
            resolved
                .draws_own()
                .then(|| {
                    own_trade_toggle(
                        size_core,
                        size_source == ManualSource::CoreOwn,
                        backend,
                        design::theme_installs_roles(cx),
                    )
                })
                .flatten()
                .map(|toggle| lite.mark(LiteControl::OwnTrade, toggle, cx)),
        )
        // §1 ORDER SIZE. Follows the switch: it is the quantity the other three sections modify —
        // leverage scales it, the stop bounds it, and TP/S define its target exit.
        .when(resolved.draws_size(), |row| {
            row.child(section().child(lite.mark(
                LiteControl::SizeButtons,
                captioned_strip(
                    "toolbar-size-caption",
                    fit.size_caption.clone(),
                    p,
                    size_strip(
                        size_cells,
                        size_sel,
                        size_edit,
                        size_input,
                        backend.clone(),
                        // `None` disables the strip when the displayed core and the write target
                        // disagree (goal A2 FIX-3) — a live control must not mutate a source other
                        // than the one this row just showed.
                        size_matches_display.then(|| {
                            (
                                group.to_string(),
                                size_core.filter(|_| size_source == ManualSource::CoreOwn),
                            )
                        }),
                        shell.clone(),
                    ),
                    manual_block_tip(size_matches_display, size_rejection),
                    inner_gap,
                    cx,
                ),
                cx,
            )))
        })
        // §2 LEVERAGE — its own section rather than an appendix to size: a leverage edit goes TO
        // THE EXCHANGE (`session.set_leverage`, behind an explicit Apply button in the popup),
        // whereas an order size is a local preset in the config. Different blast radius, different
        // group. Lite can hide the whole section, its rule with it (`RowShape`).
        .when(resolved.draws_lev(), |row| {
            row.child(design::chrome_divider(cx, p)).child(
                lite.mark(
                    LiteControl::Leverage,
                    section()
                        .child(metric_button(
                            TradeMetric::Lev,
                            None,
                            lev_str,
                            design::readout_color(p, lev_present),
                            design::font_w(cx, LEV_W),
                            lev_popup.is_some(),
                            false,
                            lev_available,
                            lev_unset_tip.map(SharedString::from),
                            lev_popup,
                            shell.clone(),
                            p,
                            cx,
                        ))
                        // The exchange max order joins THIS section rather than opening one of its own: it
                        // constrains the same "how large, at what leverage" decision the section already
                        // owns, and a section of its own would need a rule plus a root gap — the rule is
                        // pinned by `toolbar_row_budget_counts_every_rule_it_draws` and the gap count is
                        // guarded by nothing at all.
                        .when(resolved.draws_max(), |section| {
                            section
                                .children(
                                    fit.max_order_caption
                                        .clone()
                                        .map(|text| strip_caption(text, p, cx)),
                                )
                                // The VALUE stays while the tail pass has not omitted MAX. Only its
                                // caption yields to width before that — the tooltip still names the
                                // figure once the word is gone. Omitting MAX removes both, whole.
                                .child(
                                    div()
                                        .id("toolbar-max-order")
                                        .flex_none()
                                        .child(max_order.toolbar_readout(
                                            max_order_value.clone(),
                                            design::readout_color(p, max_order.value().is_some()),
                                            cx,
                                        ))
                                        .tooltip(crate::panels::common::text_tooltip(
                                            max_order_tip.clone(),
                                        )),
                                )
                        }),
                    cx,
                ),
            )
        })
        // §3 RISK: the on/off toggle (`panic_if_price_drop`) plus the value button and its popup.
        // Never hidden by Lite, so not a Lite control: the stop is always on screen. The newcomer
        // tour points at it all the same (`tour::TourTarget::StopLoss`). The tail pass may omit
        // the value, then the toggle, and drops the rule only once both are gone.
        .when(resolved.draws_sl_section(), |row| {
            row.child(design::chrome_divider(cx, p)).child(
                lite.mark_target(
                    crate::tour::TourTarget::StopLoss,
                    section()
                        // Disabled only where the stop is not this terminal's to move: with a manual
                        // strategy selected and Moonbot's own rule in force, this reports the strategy's
                        // `UseStopLoss`. Turn that rule off in the MS popup and it is editable again.
                        .when(resolved.draws_sl_toggle(), |section| {
                            section.child(sl_toggle(
                                sl_on,
                                sl_target.clone(),
                                backend.clone(),
                                group.to_string(),
                                design::theme_installs_roles(cx),
                            ))
                        })
                        .when(resolved.draws_sl(), |section| {
                            section.child(metric_button(
                                TradeMetric::Sl,
                                sl_target,
                                sl_value,
                                if sl_present {
                                    sl_color
                                } else {
                                    design::readout_color(p, false)
                                },
                                design::font_w(cx, SL_W),
                                sl_popup.is_some(),
                                false,
                                sl_available,
                                sl_unset_tip.map(SharedString::from),
                                sl_popup,
                                shell.clone(),
                                p,
                                cx,
                            ))
                        }),
                    cx,
                ),
            )
        })
        // §4 EXIT: TP and the S-slot strip are one and the same sell target, and exactly one of
        // them is lit. Hence ONE section: a rule between them would claim they are separate things.
        // Lite may hide TP, show zero S buttons, or both — the section, and its rule, go only when
        // neither is left.
        .when(resolved.draws_exit(), |row| {
            let sell_block = resolved.draws_sells().then(|| {
                let strip = sell_strip(
                    sell_cells,
                    sell_slot.filter(|_| !manual_on),
                    sell_edit.filter(|_| !manual_on),
                    sell_input,
                    backend.clone(),
                    // Disabled only where a click would reach nothing: a manual strategy owning
                    // the sell price. A displayed core disagreeing with the write target disables
                    // it too (goal A2 FIX-3).
                    tp_target
                        .as_ref()
                        .map(|target| (group.to_string(), target.core)),
                    shell.clone(),
                );
                lite.mark(
                    LiteControl::SellButtons,
                    captioned_strip(
                        "toolbar-sell-caption",
                        fit.sell_caption.clone(),
                        p,
                        strip,
                        manual_block_tip(write_matches_display, sell_rejection),
                        inner_gap,
                        cx,
                    ),
                    cx,
                )
            });
            let tp_button = resolved.draws_tp().then(|| {
                lite.mark(
                    LiteControl::TakeProfit,
                    metric_button(
                        TradeMetric::Tp,
                        tp_target,
                        tp_value,
                        tp_color,
                        design::font_w(cx, TP_W),
                        tp_popup.is_some(),
                        tp_engaged && !manual_on,
                        tp_available,
                        tp_tip.map(SharedString::from),
                        tp_popup,
                        shell.clone(),
                        p,
                        cx,
                    ),
                    cx,
                )
            });
            row.child(design::chrome_divider(cx, p))
                .child(section().children(tp_button).children(sell_block))
        });
    // Scale is configured per tab in the chart-tab strip beside the settings button; see
    // controls::scale_dropdown_for_tabs / chart_tabs::ChartTabs::pick_active_scale.

    // §5 SESSION — Live is fenced off from the trading parameters to its left: it governs whether
    // the chart follows the market, not anything about an order.
    row = row.when(resolved.draws_live(), |row| {
        row.child(design::chrome_divider(cx, p)).child(lite.mark(
            LiteControl::Live,
            section().child(live_button(backend, follow, per_chart, p, cx)),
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
            lite.mark(
                launcher.lite_control(),
                open_window_button(launch(launcher), backend.clone(), p, cx),
                cx,
            )
        })
    };
    // A launcher Lite hides is in neither place; one it shows but the width folded is in the menu.
    let folded_launchers: Vec<Launcher> = folds.folded_launchers().collect();
    // «Show» on a folded launcher points at the overflow button that holds it, and so does the
    // tour's step on it, for as long as the step is open.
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
    row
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
/// One builder for the row and the Lite popup's preview, so the two cannot draw different buttons.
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
    let backend_live = backend.clone();
    live_button_face(follow, p)
        .width(live_button_width(cx))
        // Keep the localized interaction hint reachable without adding another row label.
        .tooltip(live_tip)
        .on_click(move |_, _, cx| {
            backend_live.update(cx, |b, bcx| {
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

/// Describe one trailing launcher — the same description on the row, in the overflow menu and in
/// the Lite popup's preview, so the three cannot open different things.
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
/// Shared by the row and by the Lite popup's previews (`toolbar::lite_preview`), so a preview of
/// the TP button prints the very value the button does — including the manual strategy's overlay
/// and the locked stop — rather than a second, simpler reading of the same config.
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
