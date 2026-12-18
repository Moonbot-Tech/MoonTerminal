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
    let (overview, scoped, balance, trade_emu) = {
        let b = backend.read(cx);
        let overview = b.is_auto_overview_scope(group);
        let scoped = (!overview).then(|| b.active_trade_core(group)).flatten();
        let (balance, trade_emu) = scoped_readouts(b, scoped);
        (overview, scoped, balance, trade_emu)
    };
    match control {
        LiteControl::WorkspaceMode => {
            Some(workspace_mode_selector(group, backend, shell, false, p, cx))
        }
        LiteControl::CoreSelector => Some(core_selector(group, backend, shell, false, p, cx)),
        LiteControl::MarketBadge => {
            crate::chrome::market_badge::market_badge(scoped, backend, shell, false, p, cx)
        }
        LiteControl::TradeModeTag => header_trade_mode_tag(trade_emu),
        LiteControl::CoreGear => (!overview).then(|| gear_trigger().render().into_any_element()),
        LiteControl::Balance => (!overview).then(|| {
            balance_label(group.to_string(), backend.clone(), balance, true, p, cx)
                .into_any_element()
        }),
        LiteControl::ManualStrategy => (!overview)
            .then(|| {
                crate::controls::manual_strategy_controls(
                    group, backend, &shell, None, false, None, p, cx,
                )
            })
            .flatten(),
        LiteControl::Ticker => Some(
            ticker_readout(
                group.to_string(),
                backend.read(cx).header_ticker(),
                true,
                backend,
                shell,
                p,
                cx,
            )
            .into_any_element(),
        ),
        LiteControl::Quiet => Some(crate::chrome::quiet::header_quiet_cluster(
            backend, shell, false, None, p, cx,
        )),
        LiteControl::Clock => Some(crate::chrome::clock::header_clock(backend, p, cx)),
        _ => None,
    }
}
