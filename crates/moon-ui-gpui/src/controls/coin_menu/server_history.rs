//! The coin menu's «Загрузить историю с сервера» row, on the chart.
//!
//! It loads the chart's market from Moonbot's ChartServer through the core (7.73 N6): a VPS core
//! keeps minutes of a busy coin, ChartServer holds one to three hours of its trades and about ten
//! hours of its 5-second candles. A chart asks for it on its own when the core's switch «Подгрузка
//! графиков с сервера» (`visual.auto_request_charts`) is on, so the row is offered ONLY while the
//! switch is off — with it on the row would repeat what the archive gate already sends. The
//! switch's own hint in Moonbot promises the manual load from the menu for exactly that unchecked
//! case. A core whose settings have not arrived counts as switched on, Moonbot's default and the
//! gate's own rule, so the row stays hidden until they do. The decision is made when the menu is
//! built (`plan` drops the slot); this module only builds the row once it is shown.
//!
//! The click only sends. The core's answer, merged or refused, comes back a second later and is
//! reported by its own toast (`shell::actions::drain_server_chart_toasts`): a refusal names its
//! reason there — no license for ChartServer downloads, a core older than N6, a busy core.
//!
//! No confirmation and no workspace check: it changes nothing on the core or in any list, it only
//! deepens what this terminal draws.

use gpui::Entity;
use moon_core::market::ServerChartRefusal;
use moon_ui::{MoonMenuItem, MoonNotification, MoonWindowExt as _};
use rust_i18n::t;

use super::CoinMenuCtx;
use crate::Backend;

/// The row's key, stable for the site's atlas.
const KEY: &str = "coin-server-history";

/// Build the row for the clicked chart's market on the clicked core.
///
/// Args:
///     ctx: The clicked chart's context; `ctx.market` is the exchange-native name the core and
///         ChartServer know the market by.
///     backend: Backend entity the click reads.
///     b: The same backend, read while the menu is built, for the core's connection.
///
/// Returns:
///     The active row, or the same row disabled while the core is not connected.
pub(super) fn item(ctx: &CoinMenuCtx, backend: &Entity<Backend>, b: &Backend) -> MoonMenuItem {
    let core = ctx.core;
    let row = MoonMenuItem::with_key(KEY, t!("coin_menu.server_history").to_string());
    if !b.session.core_run_state(core).online {
        return row.disabled(true);
    }
    let backend = backend.clone();
    let market = ctx.market.clone();
    let coin = match ctx.shown_coin() {
        "" => ctx.market.clone(),
        shown => shown.to_string(),
    };
    row.on_click(move |_, window, app| {
        window.close_context_menu(app);
        let sent = backend
            .read(app)
            .session
            .market_source()
            .request_server_chart(core, &market);
        let note = match sent {
            Ok(()) => MoonNotification::info(
                t!("coin_menu.server_history_sent", coin = coin.as_str()).to_string(),
            ),
            Err(refusal) => {
                log::warn!(
                    "coin_menu: ChartServer load {market} on core {} not sent: {refusal:?}",
                    moon_core::feed::core_label(core)
                );
                MoonNotification::warning(match refusal {
                    ServerChartRefusal::NoProvider => {
                        t!("coin_menu.server_history_no_core").to_string()
                    }
                    ServerChartRefusal::NotReady => {
                        t!("coin_menu.server_history_not_ready").to_string()
                    }
                    ServerChartRefusal::Client(error) => {
                        t!("coin_menu.server_history_not_sent", error = error.as_str()).to_string()
                    }
                })
            }
        };
        window.push_notification(note, app);
    })
}
