//! What every service-settings action shares, whichever block it belongs to — the observers
//! (`feed::live::watchdog`) or the outgoing Telegram bot (`feed::live::telegram`): the
//! acknowledgement the core answers each one with, and the report that one was dropped unsent.

use moonproto::state::{ServiceSettingsResult, ServiceSettingsState};

use crate::feed::{CoreCmd, CoreServiceResult, FeedMsg, ServiceDomain};

/// Report a command that failed before the trading client could accept it.
pub(super) fn command_failed(
    tx: &crate::feed::FeedTx,
    key: &'static str,
    target: String,
    error: String,
) {
    let kind = crate::feed::EngineActionKind::Command { key, target };
    let _ = tx.send(FeedMsg::EngineActions(vec![
        crate::feed::EngineActionResult::not_sent(kind, error),
    ]));
}

/// Label the same entry identically whether it failed before or after the settings barrier.
pub(super) fn entry_key(short: bool, pending: bool) -> &'static str {
    match (short, pending) {
        (false, false) => "hotkeys.cmd.new_long",
        (true, false) => "hotkeys.cmd.new_short",
        (false, true) => "hotkeys.cmd.pending_long",
        (true, true) => "hotkeys.cmd.pending_short",
    }
}

/// Return the refusal owed to the caller when a live command never left the queue.
/// Requests with a dedicated completion keep that route. Ordinary trading actions use the
/// same per-core notifications as account commands.
pub(super) fn dropped(cmd: &CoreCmd, reason: &str) -> Option<FeedMsg> {
    not_sent(cmd, format!("dropped: {reason}"))
}

/// A synchronous rejection has no later client event. Reuse the dropped command's identity.
pub(super) fn report_rejection<T, E: std::fmt::Display>(
    tx: &crate::feed::FeedTx,
    cmd: &CoreCmd,
    result: &Result<T, E>,
) {
    if let Err(error) = result {
        if let Some(msg) = not_sent(cmd, error.to_string()) {
            let _ = tx.send(msg);
        }
    }
}

fn not_sent(cmd: &CoreCmd, error: String) -> Option<FeedMsg> {
    use crate::feed::{EngineActionKind as K, EngineActionResult, ImmunityTarget};
    let action = |key, target: String| K::Command { key, target };
    let kind = match cmd {
        CoreCmd::LinuxUpdate { .. } => return Some(FeedMsg::LinuxUpdateSent(Err(error))),
        CoreCmd::UpdateVersion {
            addressed: true, ..
        } => return Some(FeedMsg::CoreUpdateSent(Err(error))),
        CoreCmd::RestartProcess => return Some(FeedMsg::CoreRestartSent(Err(error))),
        CoreCmd::Watchdog(cmd) => {
            return Some(FeedMsg::ServiceRequest {
                action: cmd.tracked_action()?,
                sent: Err(error),
            });
        }
        CoreCmd::Telegram(cmd) => {
            return Some(FeedMsg::ServiceRequest {
                action: cmd.tracked_action()?,
                sent: Err(error),
            });
        }
        CoreCmd::SetExtremeMemoryMode(on) => K::ExtremeMemoryMode { on: *on },
        CoreCmd::MoonStreamer(stream) => K::MoonStreamer(stream.action()),
        CoreCmd::SetSpotCurrency(currency) => K::SpotCurrency {
            currency: currency.clone(),
        },
        CoreCmd::SwitchDex(deployer) => K::DexSwitch {
            deployer: deployer.clone(),
        },
        CoreCmd::ManageTriggers { arm, keys, .. } => K::TriggerKeys {
            arm: *arm,
            keys: keys.clone(),
        },
        CoreCmd::SetHedgeMode(on) => K::SetHedgeMode { on: *on },
        CoreCmd::SetLeverage { market, leverage } => K::SetLeverage {
            market: market.clone(),
            leverage: *leverage,
        },
        CoreCmd::TransferAsset {
            asset,
            qty,
            from,
            to,
        } => K::TransferAsset {
            asset: asset.clone(),
            qty: *qty,
            from: *from,
            to: *to,
        },
        CoreCmd::ConvertDust => K::ConvertDust,
        CoreCmd::CancelAllOrders => K::CancelAllOrders,
        CoreCmd::CancelAllExchangeBuys => action("core_settings.exch_cancel", String::new()),
        CoreCmd::StrategiesAction { start_stop, .. } => action(
            if (*start_stop)? {
                "core_run.trading_start"
            } else {
                "core_run.trading_stop"
            },
            String::new(),
        ),
        CoreCmd::SetAutoDetect(on) => action(
            if *on {
                "core_run.auto_on"
            } else {
                "core_run.auto_off"
            },
            String::new(),
        ),
        CoreCmd::PlaceOrder { market, short, .. } => {
            action(entry_key(*short, false), market.clone())
        }
        CoreCmd::PlacePendingOrder { market, short, .. } => {
            action(entry_key(*short, true), market.clone())
        }
        CoreCmd::CancelOrder { order } => {
            action("chart.order_menu.cancel", order.uid().to_string())
        }
        CoreCmd::ForceCancelOrder { order } => action(
            "chart.order_menu.force_cancel_send",
            order.uid().to_string(),
        ),
        CoreCmd::MoveOrder { order, .. } => {
            action("shell.engine_action.move", order.uid().to_string())
        }
        CoreCmd::MoveOrdersToPrice { market, .. } | CoreCmd::ShiftOrdersPercent { market, .. } => {
            action("shell.engine_action.move", market.clone())
        }
        CoreCmd::SetOrderStop { uid, .. }
        | CoreCmd::UpdateOrderStopsForm { uid, .. }
        | CoreCmd::MoveOrderStopPrice { uid, .. } => action("orders.edit.stops", uid.to_string()),
        CoreCmd::SetClickImmunity { target, .. } => action(
            "chart.order_menu.immune",
            match target {
                ImmunityTarget::Market(market) => market.clone(),
                ImmunityTarget::Order(uid) => uid.to_string(),
            },
        ),
        CoreCmd::PanicSellMarket { market, .. } => action("hotkeys.cmd.panic_sell", market.clone()),
        CoreCmd::TurnOrderPanicSell { uid, .. } => {
            action("hotkeys.cmd.panic_sell", uid.to_string())
        }
        CoreCmd::MarketSellPosition { market } => {
            action("hotkeys.cmd.panic_sell_one", market.clone())
        }
        CoreCmd::MarketSellToken { market, .. } => action("assets.market_sell", market.clone()),
        CoreCmd::LimitClosePosition { market, .. } => {
            action("shell.engine_action.limit_close", market.clone())
        }
        CoreCmd::LimitSellToken { market, .. } => {
            action("shell.engine_action.limit_sell", market.clone())
        }
        CoreCmd::CancelMarketBuys { market } => K::CancelMarketBuys {
            markets: market.clone(),
        },
        CoreCmd::JoinSells { market, .. } => action("chart.order_menu.join_sells", market.clone()),
        CoreCmd::SplitOrder { uid, .. } => action("hotkeys.cmd.split_order_x", uid.to_string()),
        CoreCmd::SplitOrderForMarket { market, .. } => {
            action("hotkeys.cmd.split_order_x", market.clone())
        }
        CoreCmd::SellsToZone { market, .. } => action("hotkeys.cmd.sells_to_rect", market.clone()),
        CoreCmd::SetTempBlacklist { .. } => action("coin_menu.blacklist", String::new()),
        CoreCmd::RestartNow => action("core_settings.restart", String::new()),
        CoreCmd::ResetProfit(_) => action("shell.engine_action.reset_profit", String::new()),
        CoreCmd::ResetMarketSession { market } => action("coin_menu.reset_session", market.clone()),
        CoreCmd::ClearProblems => action("shell.engine_action.clear_problems", String::new()),
        CoreCmd::UpdateVersion { .. } => action("shell.engine_action.update", String::new()),
        // These commands complete through their own reply channels.
        CoreCmd::Automation(_)
        | CoreCmd::MarketProbe(_)
        | CoreCmd::ObserveBook(_)
        | CoreCmd::DisableRunningStrategy { .. }
        | CoreCmd::ChangeConnectionKey { .. } => return None,
        // Desired state survives an outage and never reaches this gate.
        other => {
            debug_assert!(!super::stale::is_live_action(other));
            return None;
        }
    };
    if kind.is_silent() {
        return None;
    }
    Some(FeedMsg::EngineActions(vec![EngineActionResult::not_sent(
        kind, error,
    )]))
}

/// Project one acknowledgement, for any service block.
///
/// The request id travels as a decimal string (moonproto compares it with the id's string form);
/// one this build cannot read answers nothing this terminal waits on.
pub(super) fn result_from_proto(result: &ServiceSettingsResult) -> CoreServiceResult {
    CoreServiceResult {
        domain: match result.state {
            ServiceSettingsState::Watchdog(_) => ServiceDomain::Watchdog,
            ServiceSettingsState::Telegram(_) => ServiceDomain::Telegram,
        },
        request_id: result.request_id.trim().parse().ok(),
        applied: result.applied,
        error: result.error.clone(),
    }
}

#[cfg(test)]
mod tests;
