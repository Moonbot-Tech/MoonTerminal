//! Live previews of the header's controls for the Lite "Controls display" popup.
//!
//! Each preview calls the header's OWN builder with every popup closed, so it follows the theme,
//! the locale and the current values exactly as the header does. The popup lays a click shield
//! over it; the builders are not told they are previews. Their element ids sit under the popup
//! row's own id, so GPUI keys their state (popover focus, toggle animation) apart from the real
//! controls'.

use super::*;

/// Build the preview of one header control.
///
/// Args:
///     control: A [`LiteControl`] of the header section.
///     ctx: What the popup gathered for its previews.
///     cx: Application context.
///
/// Returns:
///     The control as the header draws it, or `None` when the header has nothing to draw for it
///     now — a per-core readout in the Auto Overview, a core with no manual strategies.
pub(crate) fn lite_preview(
    control: LiteControl,
    ctx: &crate::chrome::lite::LitePreviewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    let group = ctx.group;
    let backend = ctx.backend;
    let shell = ctx.shell.clone();
    let p = ctx.p;
    // The same Overview gate the header applies before any per-core readout.
    let (overview, scoped, balance) = {
        let b = backend.read(cx);
        let overview = b.is_auto_overview_scope(group);
        let scoped = (!overview).then(|| b.active_trade_core(group)).flatten();
        let (balance, _) = scoped_readouts(b, scoped);
        (overview, scoped, balance)
    };
    match control {
        LiteControl::WorkspaceMode => {
            Some(workspace_mode_selector(group, backend, shell, None, cx))
        }
        LiteControl::MarketBadge => {
            crate::chrome::market_badge::market_badge(scoped, backend, shell, false, p, cx)
        }
        LiteControl::CoreGear => (!overview).then(|| gear_trigger().render().into_any_element()),
        LiteControl::Balance => (!overview).then(|| {
            // The shield owns hover. Never show a clipped fraction of the total.
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .font_family(design::mono())
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text_soft))
                .child(
                    balance
                        .map(|(state, free, _)| {
                            if state.is_current() {
                                format!("{} USDT", fmt::usd_grouped(free))
                            } else {
                                t!("assets.balance_stale").to_string()
                            }
                        })
                        .unwrap_or_else(|| "—".to_string()),
                )
                .into_any_element()
        }),
        LiteControl::ManualStrategy => (!overview)
            .then(|| {
                crate::controls::manual_strategy_controls(
                    group, backend, &shell, None, false, None, p, cx,
                )
            })
            .flatten()
            .map(|(row, _)| row),
        LiteControl::Ticker => Some({
            let sel = backend.read(cx).header_ticker();
            let ticker = Ticker::read(sel.as_ref(), backend.read(cx));
            ticker_trigger(
                group.to_string(),
                sel,
                ticker_readout(&ticker, false, p, cx),
                backend,
                shell,
            )
            .into_any_element()
        }),
        LiteControl::Quiet => Some(crate::chrome::quiet::header_quiet_cluster(
            backend, shell, false, None, p, cx,
        )),
        LiteControl::Clock => Some(crate::chrome::clock::header_clock(backend, p, cx)),
        _ => None,
    }
}

/// A compact preview still exposes both complete amounts and the freshness marker on hover.
pub(crate) fn preview_balance_tip(
    ctx: &crate::chrome::lite::LitePreviewCtx<'_>,
    cx: &App,
) -> String {
    let b = ctx.backend.read(cx);
    let (balance, _) = scoped_readouts(b, b.active_trade_core(ctx.group));
    balance_preview_text(balance)
}

/// Keep the same precision as the header for arbitrarily large totals.
pub(super) fn balance_preview_text(balance: Option<(BalanceState, f64, f64)>) -> String {
    let Some((state, free, total)) = balance else {
        return t!("header.balance_tip").to_string();
    };
    let stale = if state.is_current() {
        String::new()
    } else {
        format!(" {}", t!("assets.balance_stale"))
    };
    format!(
        "{} / {} USDT{stale}",
        fmt::usd_grouped(free),
        fmt::usd_grouped(total)
    )
}
