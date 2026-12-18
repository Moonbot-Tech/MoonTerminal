//! Live previews of the toolbar's controls for the Lite "Controls display" popup.
//!
//! Each preview is the row's OWN builder fed the row's own state ([`RowState`]), so it follows the
//! theme, the locale and the current values exactly as the row does. The popup lays a click
//! shield over it; the builders themselves are not told they are previews. Their element ids sit
//! under the popup row's own id, so GPUI keys their state apart from the real controls'.

use super::*;

/// Build the preview of one toolbar control.
///
/// Args:
///     control: A [`LiteControl`] of the toolbar section.
///     ctx: What the popup gathered for its previews.
///     cx: Application context.
///
/// Returns:
///     The control as the row draws it, or `None` when the row has nothing to draw for it now —
///     the own-sizes switch without an addressed core, for one.
pub(crate) fn lite_preview(
    control: LiteControl,
    ctx: &crate::chrome::lite::LitePreviewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    let group = ctx.group;
    let backend = ctx.backend;
    let p = ctx.p;
    let manual_core = effective_manual_strategy_core(backend, group, cx);
    let display_core = effective_chart_display_core(backend, group, cx);
    let (has_core, state) = {
        let b = backend.read(cx);
        let has_core = !b.is_auto_overview_scope(group) && b.active_trade_core(group).is_some();
        (
            has_core,
            RowState::read(b, group, display_core, manual_core),
        )
    };
    let lite_cfg = backend.read(cx).lite_cfg();
    let roles = design::theme_installs_roles(cx);
    match control {
        LiteControl::OwnTrade => own_trade_toggle(
            display_core,
            state.size_source == ManualSource::CoreOwn,
            backend,
            roles,
        ),
        LiteControl::SizeButtons => {
            // The count Lite WILL show, not the six Full shows: the stepper beside this preview
            // edits exactly that number.
            let cells = strips::FittedCells::fit(
                cx,
                strips::size_labels(state.size_values),
                lite_cfg.size_buttons(),
            );
            Some(
                size_strip(
                    &cells,
                    state.size_sel,
                    None,
                    ctx.size_input,
                    backend.clone(),
                    Some(group.to_string()),
                    SIZE_UNIT,
                )
                .into_any_element(),
            )
        }
        LiteControl::SellButtons => {
            // Zero buttons draws nothing on the row; the preview still shows what the first one
            // would look like, faded, so the stepper has something to grow.
            let count = lite_cfg.sell_buttons();
            let cells =
                strips::FittedCells::fit(cx, strips::sell_labels(state.sell_pcts), count.max(1));
            let strip = sell_strip(
                &cells,
                state.sell_slot.filter(|_| !state.manual_on),
                None,
                ctx.sell_input,
                backend.clone(),
                Some(group.to_string()),
            );
            Some(
                div()
                    .when(count == 0, |d| d.opacity(0.4))
                    .child(strip)
                    .into_any_element(),
            )
        }
        LiteControl::Leverage => {
            let lev_present = state.lev_value.is_some();
            let available = TradeMetric::Lev.available_with(
                has_core,
                state.sl_on,
                state.manual_on,
                state.sl_locked,
            ) && lev_present;
            let max_order = ctx.max_order;
            let max_value =
                max_order.format_compact(|v| fmt::short(v, fmt::Form::Label), ctx.quote);
            Some(
                design::chrome_section(cx)
                    .child(metric_button(
                        TradeMetric::Lev,
                        state.lev_value.unwrap_or_else(|| "—".to_string()),
                        design::readout_color(p, lev_present),
                        design::font_w(cx, LEV_W),
                        false,
                        false,
                        available,
                        None,
                        None,
                        ctx.shell.clone(),
                        p,
                        cx,
                    ))
                    .child(strip_text(
                        max_value,
                        design::readout_color(p, max_order.value().is_some()),
                        cx,
                    ))
                    .into_any_element(),
            )
        }
        LiteControl::StopLoss => {
            let available = TradeMetric::Sl.available_with(
                has_core,
                state.sl_on,
                state.manual_on,
                state.sl_locked,
            );
            Some(
                design::chrome_section(cx)
                    .child(sl_toggle(
                        state.sl_on,
                        state.sl_locked,
                        backend.clone(),
                        group.to_string(),
                        roles,
                    ))
                    .child(metric_button(
                        TradeMetric::Sl,
                        state.sl_value,
                        if state.sl_present {
                            design::danger_color(p)
                        } else {
                            design::readout_color(p, false)
                        },
                        design::font_w(cx, SL_W),
                        false,
                        false,
                        available,
                        None,
                        None,
                        ctx.shell.clone(),
                        p,
                        cx,
                    ))
                    .into_any_element(),
            )
        }
        LiteControl::TakeProfit => {
            let available = TradeMetric::Tp.available_with(
                has_core,
                state.sl_on,
                state.manual_on,
                state.sl_locked,
            );
            Some(
                metric_button(
                    TradeMetric::Tp,
                    state.tp_value,
                    p.blue,
                    design::font_w(cx, TP_W),
                    false,
                    state.tp_engaged,
                    available,
                    None,
                    None,
                    ctx.shell.clone(),
                    p,
                    cx,
                )
                .into_any_element(),
            )
        }
        LiteControl::Live => Some(live_button(backend, state.follow, p, cx)),
        LiteControl::ProfitMonitor => Some(launcher_preview(Launcher::ProfitMonitor, ctx, cx)),
        LiteControl::Screener => Some(launcher_preview(Launcher::Screener, ctx, cx)),
        LiteControl::Strategies => Some(launcher_preview(Launcher::Strategies, ctx, cx)),
        LiteControl::Analytics => Some(launcher_preview(Launcher::Analytics, ctx, cx)),
        LiteControl::Settings => Some(launcher_preview(Launcher::Settings, ctx, cx)),
        _ => None,
    }
}

/// A launcher as the row draws it with its label: the icon a newcomer will look for, and the name.
fn launcher_preview(
    launcher: Launcher,
    ctx: &crate::chrome::lite::LitePreviewCtx<'_>,
    cx: &App,
) -> AnyElement {
    let target = launch_target(launcher, ctx.group, None);
    let labeled = match launcher {
        // The two the row draws icon-only keep that face here too.
        Launcher::ProfitMonitor | Launcher::Screener => None,
        _ => Some(launcher_label_width(cx, &target.label)),
    };
    let target = LaunchTarget {
        labeled_width: labeled,
        ..target
    };
    div()
        .font_family(design::ui_font())
        .child(open_window_button(target, ctx.backend.clone(), ctx.p, cx))
        .into_any_element()
}
