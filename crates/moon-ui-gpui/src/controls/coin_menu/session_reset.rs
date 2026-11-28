//! The coin menu's "Reset session on market" row (#1165).
//!
//! It asks the clicked row's core to reset that one market's session: the per-coin session profit
//! the Screener's `Session` column shows — which the strategy filters `SessionProfitMin` and
//! `SessionProfitMax` read, so a coin outside that range stays out of trading until it moves — and
//! the strategy session on the same coin. The hourly screenshot counter is left alone, as MoonBot's
//! own menu item leaves it. Nothing local is zeroed: the column changes when the core broadcasts
//! its state.
//!
//! No confirmation, like the other per-coin commands of this menu (cancel, join, split, the
//! blacklist rows): it touches one coin, and a reset counter is what the trader asked for. The
//! forced cancellation asks first because its consequence differs from what its label says; this
//! one does exactly what it says. A toast reports "sent", because the core's answer is the column.
//!
//! No core-build gate. MoonProto documents the command only as needing "a core with session-reset
//! support"; it is UI command 50, which entered MoonProto on 2026-10-17, before the 7.73 N1
//! commands (UI 62 and 63), and every minimum core the SDK has named since then is newer than N1.

use gpui::{App, Entity, Window};
use moon_core::session::CoreId;
use moon_ui::{MoonMenuItem, MoonNotification, MoonWindowExt as _};
use rust_i18n::t;

use super::{CoinMenuCtx, workspace_action_allows_cores};
use crate::Backend;

/// The row's key, stable for the site's atlas.
const KEY: &str = "coin-reset-session";

/// Whether the row is live for `market` on `core` now: the core is connected, the menu's workspace
/// still authorizes it, and the core's catalog does not say the market is absent. Anything else
/// shows the row disabled rather than offering a click that does nothing — a disconnected core's
/// queue would drop the reset, and a name the core never listed resets nothing while the toast
/// says "sent". That last case is real: an Assets wallet row with no catalog market carries a
/// display-only `<coin><quote>` fallback (`panels/assets/collect.rs`).
///
/// The catalog is the core's `assets.markets`, the set the Assets panel's own Sell gate reads. An
/// empty set means the catalog has not arrived, not that the market is missing, so it does not
/// disable the row.
fn offered(b: &Backend, group: Option<&str>, core: CoreId, market: &str) -> bool {
    let listed =
        b.session.store().core(core).is_some_and(|data| {
            data.assets.markets.is_empty() || data.assets.markets.contains(market)
        });
    b.session.core_run_state(core).online
        && listed
        && workspace_action_allows_cores(b, group, &[core])
}

/// Build the row for the clicked market of the clicked core.
///
/// Args:
///     ctx: The clicked surface's context; `ctx.market` is the name the core's catalog lists the
///         market under, which is what the core matches the reset by.
///     backend: Backend entity the click re-reads.
///     b: The same backend, read while the menu is built, for the connection and workspace.
///
/// Returns:
///     The active row, or the same row disabled when the core cannot take the command now.
pub(super) fn item(ctx: &CoinMenuCtx, backend: &Entity<Backend>, b: &Backend) -> MoonMenuItem {
    let core = ctx.core;
    let row = MoonMenuItem::with_key(KEY, t!("coin_menu.reset_session").to_string());
    if !offered(b, ctx.workspace_group.as_deref(), core, &ctx.market) {
        return row.disabled(true);
    }
    let backend = backend.clone();
    let market = ctx.market.clone();
    let coin = match ctx.shown_coin() {
        "" => ctx.market.clone(),
        shown => shown.to_string(),
    };
    let core_name = ctx.core_name.clone();
    let workspace_group = ctx.workspace_group.clone();
    row.on_click(move |_, window, app| {
        window.close_context_menu(app);
        let sent = backend.update(app, |b, _| {
            // Re-validated against the LIVE workspace: the menu may have stayed open while an
            // Auto workspace moved the core out of this group's scope.
            if !workspace_action_allows_cores(b, workspace_group.as_deref(), &[core]) {
                return None;
            }
            Some(b.session.reset_market_session(core, &market))
        });
        match sent {
            None => {}
            Some(Ok(())) => notify(
                MoonNotification::info(
                    t!(
                        "coin_menu.reset_session_sent",
                        coin = coin.as_str(),
                        core = core_name.as_str()
                    )
                    .to_string(),
                ),
                window,
                app,
            ),
            Some(Err(err)) => {
                log::warn!(
                    "coin_menu: reset session {market} on core {} failed: {err:#}",
                    moon_core::feed::core_label(core)
                );
                notify(
                    MoonNotification::warning(
                        t!("coin_menu.reset_session_failed", core = core_name.as_str()).to_string(),
                    ),
                    window,
                    app,
                );
            }
        }
    })
}

/// Show the outcome toast.
fn notify(note: MoonNotification, window: &mut Window, app: &mut App) {
    window.push_notification(note, app);
}
