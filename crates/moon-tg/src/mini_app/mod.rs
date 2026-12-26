//! Mini App routes: report, core status, open orders, the Detects feed, owner money commands, the
//! chart's owner trading (`trade`), the chart's live push feed (`live`), and notification settings.
//!
//! The session check stays in `dispatch.rs` so its authorization text stays byte-identical.
//! Every route here goes through [`mini_access`]. Report, trades and chart reads leave the owner
//! thread; chart replies recheck both the grant and core visibility.

use std::collections::HashMap;

use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::session::CoreId;
use moon_core::session::core_order::{CoreOrder, exchange_sections, natural_cmp};
use moon_core::telegram::web::{MiniAppApiError, MiniAppApiRequest};
use moon_core::venue::CoreVenue;

use crate::TgHost;
use crate::labels::section_label;

pub(crate) mod cache;
pub(crate) mod charts;
mod commands;
mod detects;
pub(crate) mod dto;
mod history;
mod live;
pub(crate) mod order_capture;
pub(crate) mod order_handoff;
pub(crate) mod read_clock;
mod reads;
mod settings;
mod strategy_params;
pub(crate) mod trade;

pub(crate) use reads::warm_trades;
pub(crate) use settings::{chat_notify, create_chat_settings, save_chat_notify};
pub use settings::{check_notify_rows, notify_rows, save_notify_rows};

/// Answer one Mini App request. The live session check is handled by the caller.
pub(crate) fn dispatch(host: &mut dyn TgHost, request: MiniAppApiRequest) {
    match request {
        MiniAppApiRequest::TradeTicks {
            chat_id,
            core,
            rec_id,
            new_rec_id,
            range,
            reply,
            ..
        } => charts::mini_trade_ticks(
            host,
            chat_id,
            core,
            crate::report::TradeKey { rec_id, new_rec_id },
            range,
            reply,
        ),
        MiniAppApiRequest::OrderTicks {
            chat_id,
            core,
            uid,
            since_ms,
            reply,
            ..
        } => charts::mini_order_ticks(host, chat_id, core, uid, since_ms, reply),
        MiniAppApiRequest::LiveOpen {
            chat_id,
            core,
            market,
            reply,
            ..
        } => live::mini_live_open(host, chat_id, core, market, reply),
        MiniAppApiRequest::CoinTicks {
            chat_id,
            core,
            market,
            tf,
            since_ms,
            session_from_ms,
            reply,
            ..
        } => charts::mini_coin_ticks(
            host,
            chat_id,
            core,
            market,
            charts::CoinRead {
                tf,
                since_ms,
                session_from_ms,
            },
            reply,
        ),
        MiniAppApiRequest::CoinHistory {
            chat_id,
            core,
            market,
            page,
            reply,
            ..
        } => history::mini_coin_history(host, chat_id, core, market, page, reply),
        MiniAppApiRequest::Detects {
            chat_id,
            show_add_to_chart,
            reply,
            ..
        } => {
            let _ = reply.try_send(detects::mini_detects(host, chat_id, show_add_to_chart));
        }
        MiniAppApiRequest::Report {
            chat_id,
            period,
            reply,
            ..
        } => reads::mini_report(host, chat_id, period, reply),
        MiniAppApiRequest::Cores { chat_id, reply, .. } => {
            let _ = reply.try_send(reads::mini_cores(host, chat_id));
        }
        MiniAppApiRequest::Orders { chat_id, reply, .. } => {
            reads::mini_orders(host, chat_id, reply);
        }
        MiniAppApiRequest::CancelOrder {
            chat_id,
            core,
            uid,
            phase,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_cancel_order(
                host, chat_id, core, uid, &phase,
            ));
        }
        MiniAppApiRequest::PanicSell {
            chat_id,
            core,
            market,
            on,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_panic_sell(host, chat_id, core, market, on));
        }
        MiniAppApiRequest::CoreSwitch {
            chat_id,
            core,
            switch,
            on,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_core_switch(host, chat_id, core, switch, on));
        }
        MiniAppApiRequest::CoresSwitch {
            chat_id,
            cores,
            switch,
            on,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_cores_switch(
                host, chat_id, &cores, switch, on,
            ));
        }
        MiniAppApiRequest::CancelAllOrders {
            chat_id,
            core,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_cancel_all(host, chat_id, core));
        }
        MiniAppApiRequest::Trades { chat_id, reply, .. } => {
            reads::mini_trades(host, chat_id, reply);
        }
        MiniAppApiRequest::Strategies { chat_id, reply, .. } => {
            let _ = reply.try_send(reads::mini_strategies(host, chat_id));
        }
        MiniAppApiRequest::StrategyToggle {
            chat_id,
            core,
            id,
            on,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_strategy_toggle(host, chat_id, core, id, on));
        }
        MiniAppApiRequest::StrategyParams {
            chat_id,
            core,
            ids,
            reply,
            ..
        } => {
            let _ = reply.try_send(strategy_params::mini_strategy_params(
                host, chat_id, core, &ids,
            ));
        }
        MiniAppApiRequest::StrategyEdit {
            chat_id,
            core,
            targets,
            fields,
            reply,
            ..
        } => {
            let _ = reply.try_send(strategy_params::mini_strategy_edit(
                host, chat_id, core, &targets, &fields,
            ));
        }
        MiniAppApiRequest::CoreReconnect {
            chat_id,
            core,
            reply,
            ..
        } => {
            let _ = reply.try_send(commands::mini_core_reconnect(host, chat_id, core));
        }
        MiniAppApiRequest::ChartMarket {
            chat_id,
            core,
            market,
            reply,
            ..
        } => {
            let _ = reply.try_send(trade::mini_chart_market(host, chat_id, core, &market));
        }
        MiniAppApiRequest::MarketsSearch {
            chat_id,
            core,
            query,
            reply,
            ..
        } => {
            let _ = reply.try_send(trade::mini_markets_search(host, chat_id, core, &query));
        }
        MiniAppApiRequest::ChartIntent {
            chat_id,
            intent,
            reply,
            ..
        } => {
            let _ = reply.try_send(trade::mini_chart_intent(host, chat_id, &intent));
        }
        MiniAppApiRequest::ChartTrade {
            chat_id,
            intent,
            command,
            reply,
            ..
        } => {
            let _ = reply.try_send(trade::mini_chart_trade(host, chat_id, intent, command));
        }
        MiniAppApiRequest::Session { reply, .. } => {
            let _ = reply.try_send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::Notify { chat_id, reply, .. } => {
            let _ = reply.try_send(settings::mini_notify(host, chat_id));
        }
        MiniAppApiRequest::NotifySave {
            chat_id,
            settings,
            revision,
            reply,
            ..
        } => {
            let _ = reply.try_send(settings::mini_notify_save(
                host, chat_id, settings, revision,
            ));
        }
    }
}

/// Live Mini App gate: the feature is on, and `report_access` still pairs this chat.
/// Pairing is that function's own check.
///
/// `None` means the request is refused. A viewer grant may list no cores; that is still
/// `Some`, and the reads then return empty data instead of every core.
fn mini_access(host: &dyn TgHost, chat_id: i64) -> Option<TelegramReportAccess> {
    if !host.config().telegram.mini_app_enabled {
        return None;
    }
    host.config().telegram.report_access(chat_id)
}

/// Owner gate for a money command.
///
/// Args:
///     chat_id: Paired chat that sent the command.
///
/// Returns:
///     `Ok(())` for the owner. A viewer is `Forbidden`. No grant is `Rejected`.
fn mini_owner(host: &dyn TgHost, chat_id: i64) -> Result<(), MiniAppApiError> {
    match mini_access(host, chat_id) {
        Some(TelegramReportAccess::Owner) => Ok(()),
        Some(TelegramReportAccess::Viewer(_)) => Err(MiniAppApiError::Forbidden),
        None => Err(MiniAppApiError::Rejected),
    }
}

/// Sessions this grant may see, in Mini App order. An empty viewer list keeps none.
///
/// Returns `(id, name, exchange section caption)` ordered by [`by_section`].
pub(crate) fn visible_cores(
    host: &dyn TgHost,
    access: &TelegramReportAccess,
) -> Vec<(u64, String, String)> {
    let order = CoreOrder::new(host.config());
    let cores: Vec<(u64, String)> = order
        .from_sessions(host.session().sessions(), |session| match access {
            TelegramReportAccess::Owner => true,
            TelegramReportAccess::Viewer(ids) => ids.contains(&session.id),
        })
        .into_iter()
        .collect();
    by_section(
        cores,
        host.session().core_venues(),
        |(id, _)| *id,
        |(_, name)| name,
    )
    .into_iter()
    .map(|(section, (id, name))| (id, name, section))
    .collect()
}

/// Order per-core rows the way every Mini App list shows them.
///
/// Rows are grouped into the terminal's exchange sections, in the terminal's section order
/// ([`exchange_sections`]), and sorted by name inside each section with numbers compared as
/// numbers ([`natural_cmp`]), so "Account 9" comes before "Account 10".
///
/// Args:
///     rows: Per-core rows in any order.
///     venues: Live venue of each core id.
///     id: Core id of one row.
///     name: Display name of one row.
///
/// Returns:
///     Each row paired with its section caption, in display order.
pub(crate) fn by_section<T>(
    rows: Vec<T>,
    venues: &HashMap<CoreId, CoreVenue>,
    id: impl Fn(&T) -> u64,
    name: impl Fn(&T) -> &str,
) -> Vec<(String, T)> {
    let sections: Vec<(String, Vec<usize>)> = exchange_sections(
        rows.iter()
            .enumerate()
            .map(|(index, row)| (index, venues.get(&id(row)))),
    )
    .into_iter()
    .map(|(venue, mut members)| {
        members.sort_by(|&a, &b| natural_cmp(name(&rows[a]), name(&rows[b])));
        (section_label(venue), members)
    })
    .collect();
    let mut slots: Vec<Option<T>> = rows.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(slots.len());
    for (label, members) in sections {
        for index in members {
            if let Some(row) = slots[index].take() {
                out.push((label.clone(), row));
            }
        }
    }
    out
}

/// Requested cores that are visible, without repeats, in `visible` order.
///
/// Args:
///     requested: Core ids the page asked for.
///     visible: Cores the chat may command, in canonical order.
///
/// Returns:
///     The ids to send; unknown ids never appear.
pub(crate) fn scope_targets(requested: &[u64], visible: &[CoreId]) -> Vec<CoreId> {
    let mut targets: Vec<CoreId> = Vec::new();
    for id in visible {
        if requested.contains(id) && !targets.contains(id) {
            targets.push(*id);
        }
    }
    targets
}

#[cfg(test)]
mod tests;
