//! Measure the time from cancellation of an explicitly identified test BUY to the
//! chart frame showing its removal. This stage never creates an order.

use gpui::Context;
use moon_core::feed::{OrderRow, OrderTarget};
use moon_core::session::order_lines::OrderCloseReason;
use moon_core::util::now_unix_ms_i64;

use crate::Backend;
use crate::firetest::Runtime;
use crate::firetest::config::Script;
use crate::firetest::logging::firetest_info;
use crate::firetest::plan::StageStep;

#[cfg(test)]
mod tests;

/// A sent cancellation is never repeated, even if the next order snapshot is delayed.
pub(in crate::firetest) struct OrderCancelRun {
    uid: u64,
    submitted_ms: i64,
}

/// Resolve only the requested resting entry. Preserve the observed phase for the client.
fn test_buy(orders: &[OrderRow], uid: u64, market: &str) -> Result<Option<OrderTarget>, String> {
    let mut matches = orders.iter().filter(|row| row.uid == uid);
    let Some(row) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some()
        || row.market != market
        || row.is_short
        || row.status != "BuySet"
        || row.job_is_done
        || row.pending
        || row.filled
        || row.fill_pct != 0.0
        || row.target.uid() != uid
    {
        return Err(format!(
            "order_cancel_lag: {market} uid={uid} is not a unique unfilled test BUY. Check open orders."
        ));
    }
    Ok(Some(row.target))
}

/// Opening Main is asynchronous and a trader can select a different chart before dispatch.
fn same_main(target: Option<(u64, String)>, core: u64, market: &str) -> bool {
    target.is_some_and(|(id, name)| id == core && name == market)
}

/// Do not time the removal of an entry Main has not shown yet.
fn shows_buy(probe: &crate::chartdx::OrderRenderProbe, cache: u64, store: u64) -> bool {
    probe.has_order
        && cache != u64::MAX
        && store != u64::MAX
        && probe.gpu_ms >= probe.order_lines_sync_ms
        && probe.present_ms > 0.0
        && probe.order_lines_rev == cache
        && probe.gpu_rev == store
        && probe.present_rev == store
}

/// The first sampled frame may already include a later turn. A reset pane starts
/// at MAX and an old frame on a reused pane predates this cancellation.
fn display_delay(
    probe: &crate::chartdx::OrderRenderProbe,
    closed_rev: u64,
    closed_ms: f64,
) -> Option<(f64, bool)> {
    let ready = (closed_rev..u64::MAX).contains(&probe.gpu_rev)
        && (closed_rev..u64::MAX).contains(&probe.present_rev)
        && probe.present_ms >= closed_ms;
    ready.then_some((
        probe.present_ms - closed_ms,
        probe.present_rev != closed_rev,
    ))
}

/// Stage `order_cancel_lag`.
pub(in crate::firetest) fn run(
    runtime: &mut Runtime,
    backend: &mut Backend,
    _cx: &mut Context<Backend>,
) -> StageStep {
    match runtime.tick_order_cancel_lag(backend) {
        Ok(true) => StageStep::Next,
        Ok(false) => StageStep::Stay,
        Err(error) => StageStep::Fail(error),
    }
}

impl Runtime {
    /// Fail closed if the requested core, market or Main chart changed during warm-up.
    fn tick_order_cancel_lag(&mut self, backend: &mut Backend) -> Result<bool, String> {
        let Script::OrderCancelLag { core, uid } = self.config.script else {
            return Err("order cancellation requires the dedicated script".into());
        };
        let group = self.opened_group.as_deref().ok_or("no test group")?;
        let market = self.config.market.trim();
        let target = backend.main_chart_target(group);
        let data = backend
            .session
            .store()
            .core(core)
            .ok_or("test core disappeared")?;
        if self.opened_incarnation != Some(data.operation_incarnation())
            || !backend.session.core_run_state(core).online
            || !backend.workspace_action_allows_core(Some(group), core)
            || !same_main(target, core, market)
        {
            return Err(format!(
                "order_cancel_lag: target changed for core={core} market={market} uid={uid}. Check open orders."
            ));
        }
        let probe = self
            .probe
            .as_ref()
            .and_then(|(_, chart)| chart.order_render_probe(core, market, uid))
            .ok_or("order_cancel_lag: the test chart is no longer visible. Check open orders.")?;
        let Some(run) = &self.order_cancel else {
            let Some(order) = test_buy(&data.orders, uid, market)? else {
                self.wait_log(&format!("order_cancel_lag waiting for core={core} market={market} uid={uid}. Check open orders if it does not arrive."));
                return Ok(false);
            };
            if !data
                .order_lines
                .order_state(uid)
                .is_some_and(|state| state.active && state.fill_pct <= 0.0)
            {
                return Err(format!(
                    "order_cancel_lag: uid={uid} has no active chart line. Check open orders."
                ));
            }
            if !shows_buy(&probe, data.order_lines_rev, data.order_lines.rev) {
                self.wait_log("order_cancel_lag waiting for the open BUY to be drawn");
                return Ok(false);
            }
            let submitted_ms = now_unix_ms_i64();
            if let Err(error) = backend.session.cancel_order(core, order) {
                return Err(format!("order_cancel_lag uid={uid} not sent: {error:#}"));
            }
            self.order_cancel = Some(OrderCancelRun { uid, submitted_ms });
            firetest_info(&format!(
                "[firetest] order_cancel_lag cancel core={core} market={market} uid={uid}"
            ));
            return Ok(false);
        };
        let Some(state) = data.order_lines.order_state(run.uid) else {
            self.wait_log("order_cancel_lag waiting for the tracked order");
            return Ok(false);
        };
        let (Some(closed_ms), Some(closed_rev)) = (state.closed_store_ms, state.closed_rev) else {
            self.wait_log("order_cancel_lag waiting for cancellation");
            return Ok(false);
        };
        if state.closed_reason != Some(OrderCloseReason::Cancel) {
            return Err(format!(
                "order_cancel_lag uid={uid} closed with {:?}, expected Cancel",
                state.closed_reason
            ));
        }
        let Some((display_lag_ms, upper_bound)) = display_delay(&probe, closed_rev, closed_ms)
        else {
            self.wait_log("order_cancel_lag waiting for a frame with the cancelled order");
            return Ok(false);
        };
        let cancel_to_visible_ms = (probe.present_ms - run.submitted_ms as f64).max(0.0);
        firetest_info(&format!(
            "[firetest] order_cancel_lag result uid={uid} core={core} market={market} closed_order_lines_rev={closed_rev} probe_cache_rev={} present_rev={} upper_bound={upper_bound} display_lag_ms={display_lag_ms:.1} cancel_to_visible_ms={cancel_to_visible_ms:.1}",
            probe.order_lines_rev, probe.present_rev
        ));
        if display_lag_ms > self.config.order_cancel_max_display_lag_ms {
            if upper_bound {
                // Another revision reached the screen before the sample. Its time
                // cannot prove that the first frame missed the budget.
                self.finish();
                firetest_info(
                    "[firetest] result=INCONCLUSIVE order_cancel_lag only a later frame was sampled",
                );
                std::process::exit(3);
            }
            return Err(format!(
                "order_cancel_lag display_lag_ms {display_lag_ms:.1} > {:.1}",
                self.config.order_cancel_max_display_lag_ms
            ));
        }
        Ok(true)
    }
}
