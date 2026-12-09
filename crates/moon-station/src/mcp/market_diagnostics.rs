//! Grant-owned, bounded receipts. Only the Station bridge may consult the session.

use std::{
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use moon_core::automation::markets::{MarketProbeReceipt, MarketProbeScope};
use serde_json::{Value, json};

use super::{auth, bridge::ActionIdentity};

const WAIT: Duration = Duration::from_secs(8);
const COOLDOWN: Duration = Duration::from_secs(20);
const RETENTION: Duration = Duration::from_secs(180);
const LIMIT: usize = 64;
const POLL_AFTER_MS: u64 = 1000;

struct Diagnostic<S> {
    core: u64,
    tool: &'static str,
    market: Option<String>,
    caller: ActionIdentity,
    scope: S,
    receipt: Receipt,
}

struct Receipt {
    started: Instant,
    reply: Option<mpsc::Receiver<MarketProbeReceipt>>,
    result: Value,
}

impl Receipt {
    /// A completed observation stays historical after a boundary. A still-unobserved one needs
    /// valid connection evidence before the feed reply can be consumed.
    fn observe(&mut self, current: bool, now: Instant) {
        let Some(reply) = &self.reply else { return };
        let result = if current {
            match reply.try_recv() {
                Ok(MarketProbeReceipt::Ready(evidence)) => {
                    json!({"status":"ready","evidence":evidence})
                }
                Ok(MarketProbeReceipt::Failed(reason)) => {
                    json!({"status":"failed","reason":reason})
                }
                Ok(MarketProbeReceipt::Unknown(reason)) => {
                    json!({"status":"unknown","reason":reason})
                }
                Ok(MarketProbeReceipt::StatsBusy) => json!({"status":"busy",
                    "reason":"Another stats refresh is still pending on this SDK client."}),
                Ok(MarketProbeReceipt::StatsBlocked) => {
                    json!({"status":"blocked_stats_correlation",
                    "reason":"A previous refresh has no completion attributable on this SDK client. Stats remain unknown for that request.",
                    "recovery":"A late completion drains the outstanding request or normal lifecycle replaces the SDK client. A timeout or same-client reconnect does not release it. Do not reconnect a core to retry this read."})
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    json!({"status":"unknown","reason":"feed closed before a receipt"})
                }
                Err(mpsc::TryRecvError::Empty) if now.duration_since(self.started) >= WAIT => {
                    json!({"status":"unknown","reason":"diagnostic deadline without a timely receipt"})
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        } else {
            json!({"status":"unknown","reason":"core incarnation or connection changed before the receipt was observed"})
        };
        self.result = result;
        self.reply = None;
    }
}

pub(super) struct Diagnostics<S = MarketProbeScope> {
    // A replacement request cannot discard the earlier grant's receipt.
    active: BTreeMap<String, Diagnostic<S>>,
}

impl<S> Default for Diagnostics<S> {
    fn default() -> Self {
        Self {
            active: BTreeMap::new(),
        }
    }
}

impl<S> Diagnostics<S> {
    /// Start one finite probe using the bridge's scoped dispatcher.
    pub fn start(
        &mut self,
        caller: &ActionIdentity,
        core: u64,
        tool: &'static str,
        market: Option<&str>,
        dispatch: impl FnOnce(Instant) -> Result<(S, mpsc::Receiver<MarketProbeReceipt>)>,
    ) -> Result<Value> {
        let now = Instant::now();
        self.active
            .retain(|_, d| now.duration_since(d.receipt.started) < RETENTION);
        if let Some((id, earlier)) = self.active.iter().find(|(_, d)| {
            d.core == core && d.tool == tool && now.duration_since(d.receipt.started) < COOLDOWN
        }) {
            let retry_after_ms = COOLDOWN
                .saturating_sub(now.duration_since(earlier.receipt.started))
                .as_millis() as u64;
            let mut answer = json!({"core":core.to_string(),"result":{"status":"rate_limited","retry_after_ms":retry_after_ms}});
            if &earlier.caller == caller && earlier.market.as_deref() == market {
                answer["next_poll"] = followup(tool, core, id);
            }
            return Ok(with_market(answer, market));
        }
        if self.active.len() >= LIMIT {
            return Ok(with_market(
                json!({"core":core.to_string(),"result":{"status":"busy","reason":"Station diagnostic receipt capacity reached"}}),
                market,
            ));
        }
        let id = auth::random()?;
        let (scope, reply) = dispatch(now + WAIT)?;
        self.active.insert(
            id.clone(),
            Diagnostic {
                core,
                tool,
                market: market.map(str::to_owned),
                caller: caller.clone(),
                scope,
                receipt: Receipt {
                    started: now,
                    reply: Some(reply),
                    result: json!({"status":"pending"}),
                },
            },
        );
        Ok(with_market(
            json!({"request_id":id,"core":core.to_string(),"result":{"status":"pending"},
            "receipt_retention_seconds":RETENTION.as_secs(),"wait_seconds":WAIT.as_secs(),
            "poll_after_ms":POLL_AFTER_MS,"next_poll":followup(tool, core, &id)}),
            market,
        ))
    }

    /// Poll only this grant's receipt for this core and tool, even after the core is unavailable.
    pub fn poll(
        &mut self,
        caller: &ActionIdentity,
        core: u64,
        tool: &str,
        id: &str,
        is_current: impl FnOnce(&S) -> bool,
    ) -> Result<Value> {
        let now = Instant::now();
        let d = self
            .active
            .get_mut(id)
            .filter(|d| {
                d.core == core
                    && d.tool == tool
                    && &d.caller == caller
                    && now.duration_since(d.receipt.started) < RETENTION
            })
            .context("diagnostic request unknown or expired for this caller and core")?;
        let current = is_current(&d.scope);
        d.receipt.observe(current, now);
        let mut answer = json!({"request_id":id,"core":core.to_string(),"result":d.receipt.result,
            "same_connection":current});
        if d.receipt.reply.is_some() {
            answer["poll_after_ms"] = json!(POLL_AFTER_MS);
            answer["next_poll"] = followup(d.tool, core, id);
        }
        if d.tool == "market_stats_refresh" && d.receipt.result["status"] == "ready" && current {
            answer["readback"] = json!({"tool":"market_catalogue","arguments":{"core":core.to_string(),"columns":["volume_24h","delta_1h"]}});
        }
        Ok(with_market(answer, d.market.as_deref()))
    }
}

fn with_market(mut answer: Value, market: Option<&str>) -> Value {
    if let Some(market) = market {
        answer["market"] = json!(market);
    }
    answer
}

/// The same continuation can be sent after an initial reply, a pending poll or a duplicate start.
fn followup(tool: &str, core: u64, id: &str) -> Value {
    json!({"tool":tool,"arguments":{"core":core.to_string(),"request_id":id}})
}

#[cfg(test)]
mod tests;
