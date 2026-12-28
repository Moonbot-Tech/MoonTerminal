//! Live actions that waited out a lost connection are dropped, not delivered late.
//!
//! A core's command queue outlives a disconnect, and MoonProto defers what it is handed until the
//! next Ready. Desired state — settings, strategy edits, subscriptions — is right to arrive late. A
//! trading action is not: a Stop pressed during an outage, or an order priced off a chart minutes
//! ago, would fire whenever the core came back, possibly an hour later. So a live action is
//! delivered only while the connection is operational, only if it was queued after the connection
//! last became operational, and only while it is younger than [`LIVE_TTL`]. Anything else is
//! logged and dropped. Orders and settings mutations that already passed into the settings
//! sequence are dropped there too (`ClientSettingsSequence::drop_lost_connection`), because their
//! old echo can no longer arrive. Run switches and Cancel all also
//! refuse a core that is not connected before queueing (`session::run_dispatch`); the other live
//! actions rely on this gate.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::feed::{CoreCmd, QueuedCmd};

#[cfg(test)]
mod tests;

/// The longest a live action may wait in the queue and still be delivered.
pub(super) const LIVE_TTL: Duration = Duration::from_secs(15);

/// A dropped command still needs an identity, but its payload can contain secrets or settings.
fn command_detail(cmd: &CoreCmd) -> String {
    match cmd {
        CoreCmd::Automation(_) => "Automation".into(),
        CoreCmd::MarketProbe(_) => "MarketProbe".into(),
        CoreCmd::ObserveBook(_) => "ObserveBook".into(),
        CoreCmd::SetMarket { .. } => "SetMarket".into(),
        CoreCmd::StrategiesAction { start_stop, .. } => match start_stop {
            Some(true) => "StrategiesAction Start",
            Some(false) => "StrategiesAction Stop",
            None => "StrategiesAction",
        }
        .into(),
        CoreCmd::DisableRunningStrategy { id, .. } => format!("DisableRunningStrategy id={id}"),
        CoreCmd::EditStrategyFields { .. } => "EditStrategyFields".into(),
        CoreCmd::DeleteStrategy { target, .. } => format!("DeleteStrategy id={}", target.id),
        CoreCmd::DeleteFolder { .. } => "DeleteFolder".into(),
        CoreCmd::CreateStrategies { .. } => "CreateStrategies".into(),
        CoreCmd::RestoreStrategy { id, .. } => format!("RestoreStrategy id={id}"),
        CoreCmd::MoveStrategies { .. } => "MoveStrategies".into(),
        CoreCmd::AddFolder { .. } => "AddFolder".into(),
        CoreCmd::ReorderStrategies { .. } => "ReorderStrategies".into(),
        CoreCmd::TransferAsset { qty, .. } => format!("TransferAsset size={qty}"),
        CoreCmd::RefreshTransferAssets => "RefreshTransferAssets".into(),
        CoreCmd::ConvertDust => "ConvertDust".into(),
        CoreCmd::PlaceOrder {
            market,
            short,
            price,
            size,
            strategy_id,
            ..
        } => format!(
            "PlaceOrder market={market} side={} price={price} size={size} {}",
            if *short { "short" } else { "long" },
            crate::feed::trade::order_strategy(*strategy_id)
        ),
        CoreCmd::PlacePendingOrder {
            market,
            short,
            trigger_price,
            size,
            strategy_id,
            ..
        } => format!(
            "PlacePendingOrder market={market} side={} trigger={trigger_price} size={size} {}",
            if *short { "short" } else { "long" },
            crate::feed::trade::order_strategy(*strategy_id)
        ),
        CoreCmd::MoveOrder { order, .. } => format!("MoveOrder uid={}", order.uid()),
        CoreCmd::CancelOrder { order, .. } => format!("CancelOrder uid={}", order.uid()),
        CoreCmd::ForceCancelOrder { order, .. } => format!("ForceCancelOrder uid={}", order.uid()),
        CoreCmd::SetOrderStop { uid, .. } => format!("SetOrderStop uid={uid}"),
        CoreCmd::MoveOrderStopPrice { uid, .. } => format!("MoveOrderStopPrice uid={uid}"),
        CoreCmd::UpdateOrderStopsForm { uid, .. } => format!("UpdateOrderStopsForm uid={uid}"),
        CoreCmd::SetReportRowsDeleted { .. } => "SetReportRowsDeleted".into(),
        CoreCmd::RequestReportTraces { report_uid, .. } => {
            format!("RequestReportTraces report_uid={report_uid}")
        }
        CoreCmd::RequestOrderLines { market, .. } => format!("RequestOrderLines market={market}"),
        CoreCmd::EditClientSettings(_) => "EditClientSettings".into(),
        CoreCmd::EditCoreConfig { .. } => "EditCoreConfig".into(),
        CoreCmd::RefreshSharedConfig => "RefreshSharedConfig".into(),
        CoreCmd::SetFavMarket { market, .. } => format!("SetFavMarket market={market}"),
        CoreCmd::SyncGroupExit(_) => "SyncGroupExit".into(),
        CoreCmd::SetHedgeMode(_) => "SetHedgeMode".into(),
        CoreCmd::SetLeverage { market, .. } => format!("SetLeverage market={market}"),
        CoreCmd::PanicSellMarket { market, .. } => format!("PanicSellMarket market={market}"),
        CoreCmd::TurnOrderPanicSell { uid, .. } => format!("TurnOrderPanicSell uid={uid}"),
        CoreCmd::SetClickImmunity { target, .. } => match target {
            crate::feed::ImmunityTarget::Order(uid) => format!("SetClickImmunity uid={uid}"),
            crate::feed::ImmunityTarget::Market(market) => {
                format!("SetClickImmunity market={market}")
            }
        },
        CoreCmd::MarketSellPosition { market, .. } => format!("MarketSellPosition market={market}"),
        CoreCmd::LimitClosePosition { market, .. } => format!("LimitClosePosition market={market}"),
        CoreCmd::MarketSellToken { market, qty, .. } => {
            format!("MarketSellToken market={market} size={qty}")
        }
        CoreCmd::LimitSellToken { market, qty, .. } => {
            format!("LimitSellToken market={market} size={qty}")
        }
        CoreCmd::CancelMarketBuys { market, .. } => format!("CancelMarketBuys market={market}"),
        CoreCmd::JoinSells { market, .. } => format!("JoinSells market={market}"),
        CoreCmd::SplitOrder { uid, .. } => format!("SplitOrder uid={uid}"),
        CoreCmd::SplitOrderForMarket { market, .. } => {
            format!("SplitOrderForMarket market={market}")
        }
        CoreCmd::ShiftOrdersPercent { market, .. } => format!("ShiftOrdersPercent market={market}"),
        CoreCmd::MoveOrdersToPrice { market, .. } => format!("MoveOrdersToPrice market={market}"),
        CoreCmd::SellsToZone { market, .. } => format!("SellsToZone market={market}"),
        CoreCmd::RestartNow => "RestartNow".into(),
        CoreCmd::UpdateVersion { .. } => "UpdateVersion".into(),
        CoreCmd::CheckTestBuild => "CheckTestBuild".into(),
        CoreCmd::RestartProcess => "RestartProcess".into(),
        CoreCmd::SetExtremeMemoryMode(_) => "SetExtremeMemoryMode".into(),
        CoreCmd::ChangeConnectionKey { .. } => "ChangeConnectionKey".into(),
        CoreCmd::MoonStreamer(_) => "MoonStreamer".into(),
        CoreCmd::SetSpotCurrency(_) => "SetSpotCurrency".into(),
        CoreCmd::SwitchDex(_) => "SwitchDex".into(),
        CoreCmd::SetAutoDetect(_) => "SetAutoDetect".into(),
        CoreCmd::ResetProfit(_) => "ResetProfit".into(),
        CoreCmd::ResetMarketSession { market, .. } => format!("ResetMarketSession market={market}"),
        CoreCmd::ManageTriggers { .. } => "ManageTriggers".into(),
        CoreCmd::CancelAllOrders => "CancelAllOrders".into(),
        CoreCmd::CancelAllExchangeBuys => "CancelAllExchangeBuys".into(),
        CoreCmd::SetBlacklist { .. } => "SetBlacklist".into(),
        CoreCmd::SetTempBlacklist { .. } => "SetTempBlacklist".into(),
        CoreCmd::SetExcludeBlacklistedDelta(_) => "SetExcludeBlacklistedDelta".into(),
        CoreCmd::SetDeltasByTrades(_) => "SetDeltasByTrades".into(),
        CoreCmd::ChartAlertUpsert {
            market, obj_uid, ..
        } => format!("ChartAlertUpsert market={market} obj_uid={obj_uid}"),
        CoreCmd::ChartAlertDelete {
            market, obj_uid, ..
        } => format!("ChartAlertDelete market={market} obj_uid={obj_uid}"),
        CoreCmd::SetChartText { market, .. } => format!("SetChartText market={market}"),
        CoreCmd::TestProblem { .. } => "TestProblem".into(),
        CoreCmd::ClearProblems => "ClearProblems".into(),
        CoreCmd::RefreshProblems => "RefreshProblems".into(),
        CoreCmd::Telegram(_) => "Telegram".into(),
        CoreCmd::Watchdog(_) => "Watchdog".into(),
        CoreCmd::LinuxUpdate { .. } => "LinuxUpdate".into(),
    }
}

/// Why a live action is not delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stale {
    /// The connection is not operational now.
    NotReady,
    /// It was queued before the connection last became operational: it waited out an outage.
    BeforeReady,
    /// It waited longer than [`LIVE_TTL`].
    TooOld,
}

impl Stale {
    /// Log wording of the reason.
    pub(super) fn text(self) -> &'static str {
        match self {
            Stale::NotReady => "the core is not connected",
            Stale::BeforeReady => "it was queued before the connection came back",
            Stale::TooOld => "it waited longer than the live-action limit",
        }
    }
}

/// Whether a late delivery of `cmd` does harm: a trading or account action, as opposed to desired
/// state that is right to arrive late.
///
/// Exhaustive on purpose: a new command must be classified here, not fall into a default.
pub(super) fn is_live_action(cmd: &CoreCmd) -> bool {
    match cmd {
        CoreCmd::Automation(_) | CoreCmd::MarketProbe(_) | CoreCmd::ObserveBook(_) => true,
        // Checkbox edits alone are configuration; Start/Stop is the engine itself.
        CoreCmd::StrategiesAction { start_stop, .. } => start_stop.is_some(),
        CoreCmd::DisableRunningStrategy { .. }
        | CoreCmd::TransferAsset { .. }
        | CoreCmd::ConvertDust
        | CoreCmd::PlaceOrder { .. }
        | CoreCmd::PlacePendingOrder { .. }
        | CoreCmd::MoveOrder { .. }
        | CoreCmd::CancelOrder { .. }
        | CoreCmd::ForceCancelOrder { .. }
        | CoreCmd::SetOrderStop { .. }
        | CoreCmd::MoveOrderStopPrice { .. }
        | CoreCmd::UpdateOrderStopsForm { .. }
        | CoreCmd::SetHedgeMode(_)
        | CoreCmd::SetLeverage { .. }
        | CoreCmd::PanicSellMarket { .. }
        | CoreCmd::TurnOrderPanicSell { .. }
        // Marked late, it changes which orders a bulk move pressed meanwhile takes.
        | CoreCmd::SetClickImmunity { .. }
        | CoreCmd::MarketSellPosition { .. }
        | CoreCmd::LimitClosePosition { .. }
        | CoreCmd::MarketSellToken { .. }
        | CoreCmd::LimitSellToken { .. }
        | CoreCmd::CancelMarketBuys { .. }
        | CoreCmd::JoinSells { .. }
        | CoreCmd::SplitOrder { .. }
        | CoreCmd::SplitOrderForMarket { .. }
        | CoreCmd::ShiftOrdersPercent { .. }
        | CoreCmd::MoveOrdersToPrice { .. }
        | CoreCmd::SellsToZone { .. }
        | CoreCmd::RestartNow
        // A restart delivered after an outage would stop a process the operator never saw again,
        // at a moment nobody chose; the reconnect may already be to a freshly started one.
        | CoreCmd::RestartProcess
        // Restarts the core into another mode: as late and unseen as a restart.
        | CoreCmd::SetExtremeMemoryMode(_)
        // Its sender decides the outcome by the connections that follow at once; a late delivery
        // would change the key after that decision, behind every terminal's back.
        | CoreCmd::ChangeConnectionKey { .. }
        // Reloads the core's whole market list: as late and unseen as a mode switch.
        | CoreCmd::SetSpotCurrency(_)
        // Moves the core to another book: a late one lands on positions the operator never saw.
        | CoreCmd::SwitchDex(_)
        | CoreCmd::UpdateVersion { .. }
        | CoreCmd::SetAutoDetect(_)
        | CoreCmd::CancelAllOrders
        | CoreCmd::CancelAllExchangeBuys
        // Irreversible one-shots: a late one wipes what accumulated since the press.
        | CoreCmd::ResetProfit(_)
        | CoreCmd::ResetMarketSession { .. }
        // A key armed late lights the coin long after the press and can open orders then.
        | CoreCmd::ManageTriggers { .. }
        | CoreCmd::ClearProblems
        // A ban's duration counts from delivery, so a late one outlasts what was asked for.
        | CoreCmd::SetTempBlacklist { .. }
        // Host-wide maintenance holds every core's entries; a late start would begin it at a
        // moment nobody chose, against a state the reconnect has since replaced.
        | CoreCmd::LinuxUpdate { .. } => true,
        // moonproto forbids replaying an observer change or a cancellation after a reconnect, and
        // the row ids an edit carries belong to the session that issued them. A refresh changes
        // nothing and is right to arrive late.
        CoreCmd::Watchdog(cmd) => cmd.tracked_action().is_some(),
        // A switch moves where the core takes its trades from; a refresh changes nothing.
        CoreCmd::MoonStreamer(cmd) => cmd.is_live_action(),
        // A late check still only reads what is published.
        CoreCmd::CheckTestBuild
        | CoreCmd::SetMarket { .. }
        | CoreCmd::EditStrategyFields { .. }
        | CoreCmd::DeleteStrategy { .. }
        | CoreCmd::DeleteFolder { .. }
        | CoreCmd::CreateStrategies { .. }
        | CoreCmd::RestoreStrategy { .. }
        | CoreCmd::MoveStrategies { .. }
        | CoreCmd::AddFolder { .. }
        | CoreCmd::ReorderStrategies { .. }
        | CoreCmd::RefreshTransferAssets
        | CoreCmd::SetReportRowsDeleted { .. }
        | CoreCmd::RequestReportTraces { .. }
        // A late request after a reconnect is answered with the core's current lines.
        | CoreCmd::RequestOrderLines { .. }
        | CoreCmd::EditClientSettings(_)
        | CoreCmd::EditCoreConfig { .. }
        | CoreCmd::RefreshSharedConfig
        | CoreCmd::SetFavMarket { .. }
        | CoreCmd::SyncGroupExit(_)
        | CoreCmd::SetBlacklist { .. }
        | CoreCmd::SetExcludeBlacklistedDelta(_)
        | CoreCmd::SetDeltasByTrades(_)
        | CoreCmd::ChartAlertUpsert { .. }
        | CoreCmd::ChartAlertDelete { .. }
        | CoreCmd::SetChartText { .. }
        | CoreCmd::TestProblem { .. }
        | CoreCmd::RefreshProblems => false,
        // The reader and login intents are desired state the next snapshot answers; the outgoing-bot
        // and channel actions are one-shot changes a late delivery would make at the wrong moment.
        CoreCmd::Telegram(cmd) => cmd.tracked_action().is_some(),
    }
}

/// Why a live action queued at `queued_at` must not be delivered now, or `None` to deliver it.
///
/// Args:
///     queued_at: When the action entered the queue.
///     ready_since: When the current connection last became operational; `None` while it is not.
///     now: The current instant.
pub(super) fn staleness(
    queued_at: Instant,
    ready_since: Option<Instant>,
    now: Instant,
) -> Option<Stale> {
    let Some(since) = ready_since else {
        return Some(Stale::NotReady);
    };
    if queued_at < since {
        return Some(Stale::BeforeReady);
    }
    (now.saturating_duration_since(queued_at) > LIVE_TTL).then_some(Stale::TooOld)
}

/// Take the next command worth delivering, dropping stale live actions with a log line.
///
/// A stale strategies action loses only its Start/Stop: the checkbox edits it carries are desired
/// state and are still delivered.
///
/// Args:
///     cmd_rx: The core's command queue.
///     ready_since: When the current connection last became operational; `None` while it is not.
///     server_id: Core id, for the log.
///     on_drop: Told about each dropped live action, including a Start/Stop, so a surface waiting on its answer can be
///         told it will not come.
///
/// Returns:
///     The next command, or the queue's own `Empty`/`Disconnected`.
pub(super) fn recv_fresh(
    cmd_rx: &Receiver<QueuedCmd>,
    ready_since: Option<Instant>,
    server_id: u64,
    on_drop: &mut dyn FnMut(&CoreCmd, Stale),
) -> Result<CoreCmd, TryRecvError> {
    loop {
        let QueuedCmd { at, cmd } = cmd_rx.try_recv()?;
        if !is_live_action(&cmd) {
            return Ok(cmd);
        }
        let Some(reason) = staleness(at, ready_since, Instant::now()) else {
            return Ok(cmd);
        };
        let detail = command_detail(&cmd);
        log::warn!(
            "{}: live command dropped, {}: {detail}",
            crate::feed::core_label(server_id),
            reason.text()
        );
        on_drop(&cmd, reason);
        if let CoreCmd::StrategiesAction { checks, .. } = cmd {
            if !checks.is_empty() {
                return Ok(CoreCmd::StrategiesAction {
                    checks,
                    start_stop: None,
                });
            }
        }
    }
}
