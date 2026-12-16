//! Station-owner tool state: previews, receipts, diagnostic leases and a bounded event journal.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::order_trace::{Bind, Located};
use moon_core::automation::reports::deal::ReportDeal;
use moon_core::automation::{
    Action, Authorization, Receipt, SentRevision, StrategyMatch, Submission,
    markets::{MarketCatalogueQuery, MarketProbeKind},
};
use moon_core::config::AppConfig;
use moon_core::feed::ConnStatus;
use moon_core::session::{
    SessionManager,
    store::{CoreData, CoreStore},
};
use moon_core::station_api::mcp::{AuditEntry, Scope, TracedOrder};
use serde_json::{Value, json};

use super::{
    Caller, OwnerReply, Shared, auth,
    capture::Captures,
    market_diagnostics::Diagnostics,
    tools::{number, optional_number, string},
};

/// Operation handles belong to the authenticated caller, never to the transport address or
/// a caller-supplied identity. Each kind of identity is a namespace of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ActionIdentity {
    Mcp(String),
    Unix(u32),
    /// A Windows user, by security identifier (`local::Peer`).
    Windows(String),
}

/// A transport-verified actor with a live scope check and an admission journal.
pub trait ActionAccess: Send + Sync {
    /// Exact authenticated identity in this transport namespace.
    fn identity(&self) -> ActionIdentity;
    /// Recheck current authority before dispatch.
    fn check(&self, scope: Scope, core: u64) -> Result<()>;
    /// Record admission before dispatch.
    fn audit(&self, entry: AuditEntry) -> Result<()>;
    /// Record the latest observed outcome in the caller’s private journal.
    fn audit_outcome(&self, operation: &str, outcome: &str) -> Result<()>;
    /// Recover a historical result under the same caller’s current permissions.
    fn operation_receipt(&self, _id: &str) -> Result<Option<AuditEntry>> {
        Ok(None)
    }
    /// Keep the order an `order_place` created on the operation's journal entry, so the
    /// operation ID still finds its trade after a Station restart.
    fn audit_order(&self, _operation: &str, _order: &TracedOrder) -> Result<()> {
        Ok(())
    }
}

/// Keep the same live grant and audit checks for existing MCP callers.
struct McpAccess {
    auth: Arc<Mutex<auth::Auth>>,
    who: auth::Principal,
}

impl ActionAccess for McpAccess {
    fn operation_receipt(&self, id: &str) -> Result<Option<AuditEntry>> {
        Ok(self
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .operation_receipt(&self.who, id, auth::now())?
            .cloned())
    }

    fn identity(&self) -> ActionIdentity {
        ActionIdentity::Mcp(self.who.grant_id.clone())
    }

    fn check(&self, scope: Scope, core: u64) -> Result<()> {
        self.auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .check(&self.who, scope, &[core], auth::now())?;
        Ok(())
    }

    /// Record admission in the existing MCP authorization store under the grant ID.
    fn audit(&self, mut entry: AuditEntry) -> Result<()> {
        entry.grant_id.clone_from(&self.who.grant_id);
        self.auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .audit(entry)
    }

    /// Update the existing MCP journal after the owner observes the result.
    fn audit_outcome(&self, operation: &str, outcome: &str) -> Result<()> {
        self.auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .audit_outcome(operation, outcome)
    }

    /// Store the matched order on the operation's MCP journal entry.
    fn audit_order(&self, operation: &str, order: &TracedOrder) -> Result<()> {
        self.auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .audit_order(operation, order)
    }
}

/// How an `order_place` operation follows the order it created.
///
/// MoonProto does not echo the client order ID, so the order is named by watching the market:
/// the one new order on the requested side after dispatch. While the creating core process is
/// connected its entry creation is kept current, since the core re-stamps it when it re-places
/// the entry, and that instant is what finds the order or its report row after a core restart.
enum Trace {
    /// Not seen yet. `baseline` lists the market's orders before dispatch; `seen_rev` is the
    /// order-table revision last searched.
    Awaiting {
        market: String,
        short: bool,
        strategy: Option<u64>,
        baseline: Vec<u64>,
        seen_rev: u64,
    },
    /// The order this operation created. `followed` holds while the core may still re-place its
    /// entry; it ends once the core finished the order or dropped it from the list.
    Bound {
        order: TracedOrder,
        seen_rev: u64,
        followed: bool,
    },
    /// No single order can be named, for this reason.
    Unresolved(String),
}

/// What `operation_get` answers about an order operation's trade.
enum DealStep {
    /// Answered from the live order list.
    Done(Value),
    /// Needs the report replica, which is read off the owner thread.
    Report(Box<DealRead>),
}

/// A report lookup for one traced order, prepared on the owner and run on a blocking worker.
struct DealRead {
    scope: moon_core::automation::reports::Scope,
    order: TracedOrder,
    coins: Vec<String>,
    /// The live order when the core lists it as finished; the answer if no report row exists.
    finished: Option<Value>,
}

impl DealRead {
    /// Read the replica and decide the trade's state; every failure is an unknown, never an error
    /// that would hide the rest of the receipt.
    fn run(self) -> Value {
        let mut deal = match moon_core::automation::reports::deal::traced(
            &self.scope,
            &self.order,
            &self.coins,
        ) {
            Ok(ReportDeal::Found(deal)) => deal,
            Ok(ReportDeal::NotFound) => match self.finished {
                Some(order) => json!({"status":"finished","source":"live_order","order":order,
                    "report":"No report row carries this entry: it did not fill, or the Station's report copy has not caught up yet."}),
                None => json!({"status":"unknown",
                    "reason":"No live order and no report row carry this entry: it may have been cancelled unfilled, or the Station's report copy has not caught up yet."}),
            },
            Ok(ReportDeal::Unknown(reason)) => {
                json!({"status":"unknown","reason":reason,"order":self.finished})
            }
            Err(error) => {
                json!({"status":"unknown","reason":format!("{error:#}"),"order":self.finished})
            }
        };
        deal["traced_order"] = traced_view(&self.order);
        deal
    }
}

/// The matched order as a client reads it; IDs as strings, like every other ID it receives.
fn traced_view(order: &TracedOrder) -> Value {
    json!({"market":order.market,"short":order.short,"uid":order.uid.to_string(),
        "entry_created_ms":order.entry_created_ms})
}

/// The trade of a traced order: from the live order list when the core still works it,
/// otherwise a report lookup.
///
/// Args:
///     same_process: The core process that created the order is the current one, so its UID
///         still names it.
fn deal_step(
    session: &SessionManager,
    core: u64,
    order: &TracedOrder,
    same_process: bool,
) -> DealStep {
    let (order, finished) = match session.automation_order_locate(core, order, same_process) {
        Ok(Located::Live {
            trace,
            done: false,
            view,
        }) => {
            return DealStep::Done(json!({"status":"open","source":"live_order","order":view,
                "traced_order":traced_view(&trace)}));
        }
        Ok(Located::Live {
            trace,
            done: true,
            view,
        }) => (trace, Some(view)),
        Ok(Located::Ambiguous(n)) => {
            return DealStep::Done(json!({"status":"unknown",
                "reason":format!("{n} live orders carry this entry creation; which one is this operation's cannot be told"),
                "traced_order":traced_view(order)}));
        }
        // A disconnected core still has its trades in the report replica.
        Ok(Located::Missing) | Err(_) => (order.clone(), None),
    };
    let coins = session.automation_report_coins(core, &order.market);
    let live_names = session
        .store()
        .core(core)
        .map(|data| {
            data.strategies
                .iter()
                .map(|strategy| ((core, strategy.id), strategy.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    DealStep::Report(Box::new(DealRead {
        scope: moon_core::automation::reports::Scope {
            cores: vec![core],
            live_names,
            markets: Default::default(),
        },
        order,
        coins,
        finished,
    }))
}

/// One preview is also its idempotency key; applying it twice cannot submit twice.
struct Operation {
    who: Arc<dyn ActionAccess>,
    core: u64,
    epoch: u64,
    incarnation: u64,
    origin: Option<moon_core::automation::ConnectionOrigin>,
    action: Action,
    expected: Value,
    expires: Instant,
    retain_until: Instant,
    submitted: bool,
    receipt: Option<mpsc::Receiver<std::result::Result<Receipt, String>>>,
    admission: Option<moon_core::automation::OrderActionTicket>,
    result: Value,
    /// The strategy revisions a strategy edit or create sent; empty for any other action.
    sent: Vec<SentRevision>,
    /// The core's verdict per sent strategy, filled as each one arrives.
    outcomes: BTreeMap<u64, Value>,
    /// The order an applied `order_place` created; `None` for any other action.
    trace: Option<Trace>,
}

/// Most adjusted strategies one result details; the rest are listed by id only.
const MAX_ADJUSTED_DETAILS: usize = 50;
const MAX_SAVED_DETAILS: usize = 8;

impl Operation {
    /// A process restart can reuse the retained row, while an ordinary reconnect can
    /// change the connection epoch without replacing the process.
    fn same_incarnation(&self, core: Option<&CoreData>) -> bool {
        core.is_some_and(|core| core.operation_incarnation() == self.incarnation)
    }

    /// Whether a Station result still waits for feed admission or saved-edit evidence.
    fn awaiting_evidence(&self) -> bool {
        self.receipt.is_some()
            || self.admission.is_some()
            || (self.result["status"] == "submitted" && !self.sent.is_empty())
    }

    /// Present old completed receipts as history, leaving unresolved operations unknown.
    fn visible_result(&self, same_incarnation: bool) -> Value {
        if same_incarnation {
            return self.result.clone();
        }
        let reason = "core incarnation changed before the operation receipt was observed; do not retry automatically";
        let mut result = if !self.awaiting_evidence() {
            self.result.clone()
        } else if self.result["status"] == "submitted" && !self.sent.is_empty() {
            self.resolved(Some(reason))
        } else {
            json!({"status":"unknown","execution_confirmed":false,"reason":reason})
        };
        suppress_current_links(&mut result);
        result
    }

    /// Attach live core state only to a receipt from the current retained core incarnation.
    fn receipt_view(
        &self,
        id: &str,
        same_incarnation: bool,
        core_state: impl FnOnce() -> Value,
    ) -> Value {
        json!({"operation_id":id,"core":self.core.to_string(),"receipt_source":"station_memory",
            "result":self.visible_result(same_incarnation),"same_core_incarnation":same_incarnation,
            "core_state":same_incarnation.then(core_state),
            "instruction":"Compare current core state when present. A historical receipt can describe a previous core with this ID. A receipt alone is not proof of execution. Never automatically retry unknown trading outcomes."})
    }

    /// Drop unresolved channels from a removed incarnation without consuming a late reply.
    fn retire_pending(&mut self) -> Option<Value> {
        if !self.awaiting_evidence() {
            return None;
        }
        let result = self.visible_result(false);
        self.receipt = None;
        self.admission = None;
        self.sent.clear();
        Some(result)
    }

    /// A matching strategy event proves the saved values; a timeout never resubmits an edit.
    ///
    /// Each sent strategy resolves on its own as the core answers it. A new result is returned
    /// once every one has an answer, or the wait ran out, so a batch reports once rather than a
    /// strategy at a time.
    fn strategy_resolution(
        &mut self,
        data: &CoreData,
        mut lookup: impl FnMut(&SentRevision, &Value) -> Option<Value>,
    ) -> Option<Value> {
        if self.result["status"] != "submitted" || self.sent.is_empty() {
            return None;
        }
        if !self.same_incarnation(Some(data)) || data.conn_epoch != self.epoch {
            return Some(self.resolved(Some("core reconnected before resolution")));
        }
        for sent in &self.sent {
            if !self.outcomes.contains_key(&sent.id) {
                if let Some(found) = lookup(sent, &self.expected[sent.id.to_string()]) {
                    self.outcomes.insert(sent.id, found);
                }
            }
        }
        if self.outcomes.len() == self.sent.len() {
            return Some(self.resolved(None));
        }
        (Instant::now() >= self.expires).then(|| {
            self.resolved(Some(
                "No matching strategy resolution before timeout; read actual values before another edit.",
            ))
        })
    }

    /// Current agreement is independent of the operation's SDK disposition and saved echo.
    fn current_saved_observation(&self, session: &SessionManager) -> Option<Value> {
        if self.sent.is_empty()
            || !session.store().core(self.core).is_some_and(|core| {
                self.same_incarnation(Some(core)) && core.conn_epoch == self.epoch
            })
        {
            return None;
        }
        let observations = self.sent.iter().take(MAX_SAVED_DETAILS).map(|sent| {
            let id = sent.id.to_string();
            let request = &self.expected[&id];
            let names = moon_core::automation::strategy_request_field_names(request);
            let observation = session.automation_saved_observation(self.core, sent.id, request);
            let mut observed = json!({"id":id,
                "source":observation.as_ref().map(|_| "current_saved_core_snapshot"),
                "coverage":if observation.is_some() { "observed" } else { "unknown" },
                "observation":observation,
                "causal_confirmation":null,
                "strategy_read":{"tool":"strategy_read","arguments":{"core":self.core.to_string(),"strategy_id":id}}});
            if !names.is_empty() && names.len() <= 64 {
                observed["strategy_read"]["arguments"]["fields"] = json!(names);
            }
            observed
        }).collect::<Vec<_>>();
        let checkbox_observed = observations.iter().any(|row| {
            row["observation"]["attributes"]["checked"]["status"] == "equal"
                && row["observation"]["pending_edit"] == false
        });
        let mut view = json!({"connection_epoch":self.epoch,"strategies":observations,
            "details_omitted":self.sent.len().saturating_sub(MAX_SAVED_DETAILS)});
        if checkbox_observed && self.who.check(Scope::Trading, self.core).is_ok() {
            view["reconcile_preview"] = start_continuation(self.core);
        }
        Some(view)
    }

    fn current_trading_observation(
        &self,
        data: &CoreData,
        observe_strategy_engine: impl FnOnce() -> Option<bool>,
    ) -> Option<Value> {
        let Action::Trading { running } = self.action else {
            return None;
        };
        if !self.submitted || !self.same_incarnation(Some(data)) {
            return None;
        }
        let ready = data.status == moon_core::feed::ConnStatus::Ready;
        let trading = if ready && data.strategies_running_confirmed {
            data.strategies_running
        } else {
            observe_strategy_engine()
        };
        let started = data
            .runtime_state
            .filter(|_| ready && data.runtime_state_confirmed)
            .map(|state| state.is_started);
        Some(trading_observation(
            running,
            data.conn_epoch,
            trading,
            started,
        ))
    }

    /// A Start/Stop still awaiting the core's receipt at its deadline stays submitted and
    /// unconfirmed, as before receipts existed: a core older than MoonBot 7.74 F6 never sends
    /// one, and nothing repeats the request. A receipt arriving later is not read.
    fn start_stop_unanswered(&mut self, now: Instant) -> Option<Value> {
        let waiting = matches!(self.action, Action::Trading { .. })
            && self.receipt.is_some()
            && self.result["pending"] == true;
        if !waiting || now < self.expires {
            return None;
        }
        self.receipt = None;
        Some(json!({"status":"submitted","execution_confirmed":false,
            "reason":"No receipt from the core for this Start/Stop before the deadline; a core older than MoonBot 7.74 F6 sends none. Execution is unconfirmed: read strategy_list, never retry automatically."}))
    }

    /// This operation's final strategy result; see [`strategy_result`].
    fn resolved(&self, reason: Option<&str>) -> Value {
        let mut result = strategy_result(&self.sent, &self.outcomes, reason);
        result["runtime_read"] =
            json!({"tool":"strategy_list","arguments":{"core":self.core.to_string()}});
        result
    }

    /// Feed and ActiveLib receipts are polled without blocking the Station's session owner.
    fn take_receipt(&mut self) -> Option<Value> {
        if let Some(receipt) = &self.receipt {
            match receipt.try_recv() {
                Ok(Ok(receipt)) => {
                    if receipt.value["pending"].as_bool() != Some(true) {
                        self.receipt = None;
                    }
                    self.admission = receipt.admission;
                    if !receipt.sent.is_empty() {
                        self.sent = receipt.sent;
                    }
                    return Some(receipt.value);
                }
                Ok(Err(reason)) => {
                    self.receipt = None;
                    return Some(
                        json!({"status":"rejected","reason":reason,"execution_confirmed":false}),
                    );
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.receipt = None;
                    return Some(
                        json!({"status":"unknown","reason":"core worker stopped before a receipt; do not retry automatically"}),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(ticket) = &self.admission {
            let result = match ticket.try_result() {
                Ok(Some(admitted)) => {
                    json!({"status":if admitted { "submitted" } else { "rejected" },"execution_confirmed":false,
                    "detail":if admitted { "guard matched and ActiveLib dispatched the action; observe exchange state" } else { "order changed or action was inapplicable; no guarded command was dispatched" }})
                }
                Ok(None) => return None,
                Err(_) => {
                    json!({"status":"unknown","reason":"ActiveLib stopped before reporting admission; do not retry automatically"})
                }
            };
            self.admission = None;
            return Some(result);
        }
        None
    }
}

/// A strategy operation's final result: each sent id under its outcome, unanswered ones as
/// unknown.
///
/// The overall status is the worst one present — unknown, then superseded, then adjusted — so a
/// batch never reads as confirmed while one strategy is not.
///
/// Args:
///     sent: The revisions the submission sent, in the order the client listed them.
///     outcomes: The core's verdict per strategy id, as far as it has arrived.
///     reason: Why the wait ended before every verdict, if it did.
fn strategy_result(
    sent: &[SentRevision],
    outcomes: &BTreeMap<u64, Value>,
    reason: Option<&str>,
) -> Value {
    let mut by_status: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut adjusted = Vec::new();
    let mut saved_echo = Vec::new();
    let mut complete = true;
    for sent in sent {
        let found = outcomes.get(&sent.id);
        let status = found
            .and_then(|found| found["status"].as_str())
            .unwrap_or("unknown");
        by_status
            .entry(status)
            .or_default()
            .push(sent.id.to_string());
        let echo = found.and_then(|found| found.get("echo"));
        complete &= echo.is_some_and(|echo| echo["requested_state_observed"] == true);
        if saved_echo.len() < MAX_SAVED_DETAILS {
            saved_echo.push(json!({"id":sent.id.to_string(),
                "sent_revision":{"version":sent.version,"last_date":sent.last_date.to_string()},
                "observation":echo}));
        }
        if let Some(kept) = found.and_then(|found| found.get("kept_by_core")) {
            adjusted.push(json!({"id":sent.id.to_string(),"kept_by_core":kept}));
        }
    }
    let status = ["unknown", "superseded", "adjusted", "confirmed"]
        .into_iter()
        .find(|status| by_status.contains_key(status))
        .unwrap_or("unknown");
    let mut result = json!({"status":status,"execution_confirmed":status == "confirmed" && complete,
        "confirmation_scope":"status is SDK revision disposition. Full saved confirmation requires observed agreement for every explicitly requested attribute. Runtime and order effects require separate evidence.",
        "runtime_membership":"read strategy_list on this core; saved checkbox edits reconcile at explicit Start",
        "strategies":by_status,"saved_echo":{"source":"SDK strategy resolution snapshot","strategies":saved_echo,
        "details_omitted":sent.len().saturating_sub(MAX_SAVED_DETAILS)}});
    if !adjusted.is_empty() {
        result["adjusted_details_omitted"] =
            json!(adjusted.len().saturating_sub(MAX_ADJUSTED_DETAILS));
        adjusted.truncate(MAX_ADJUSTED_DETAILS);
        result["adjusted"] = json!(adjusted);
    }
    if let Some(reason) = reason {
        result["reason"] = json!(reason);
    }
    result
}

fn trading_observation(
    running: bool,
    epoch: u64,
    trading: Option<bool>,
    started: Option<bool>,
) -> Value {
    json!({"connection_epoch":epoch,"requested_running":running,"trading":trading,
        "runtime_started":started,"requested_state_observed":trading.map(|value| value == running),
        "causal_confirmation":null})
}

/// Keep historical result evidence while dropping current navigation and state.
fn suppress_current_links(result: &mut Value) {
    if let Some(fields) = result.as_object_mut() {
        fields.remove("runtime_read");
        fields.remove("runtime_membership");
    }
}

/// Core state is shared by readable core; operation outcomes are private to the actor.
struct Event {
    seq: u64,
    core: u64,
    actor: Option<ActionIdentity>,
    receipt_incarnation: Option<u64>,
    data: Value,
}

impl Event {
    fn view(&self, core: Option<&CoreData>) -> Value {
        let mut data = self.data.clone();
        if let Some(incarnation) = self.receipt_incarnation {
            let same = core.is_some_and(|core| core.operation_incarnation() == incarnation);
            data["same_core_incarnation"] = json!(same);
            if !same {
                suppress_current_links(&mut data["result"]);
            }
        }
        json!({"cursor":self.seq,"core":self.core.to_string(),"event":data})
    }
}

/// What `core_state_changed` reports of a core: connection, strategy engine, runtime started and
/// autodetect.
type CoreState = (ConnStatus, Option<bool>, Option<bool>, Option<bool>);

/// Mutable state lives alongside the existing SessionManager owner, not on HTTP workers.
#[derive(Default)]
pub struct Owner {
    pub(super) books: super::book_observation::Books,
    operations: BTreeMap<String, Operation>,
    captures: Captures,
    diagnostics: Diagnostics,
    states: BTreeMap<u64, CoreState>,
    events: VecDeque<Event>,
    sequence: u64,
}

impl Owner {
    /// Maintain bounded leases and collect receipts; no polling of heavy snapshots is performed here.
    pub(super) fn tick(&mut self, session: &SessionManager, cfg: &AppConfig, shared: &Shared) {
        self.captures.tick(session, cfg, shared);
        self.tick_operations(session);
        self.tick_traces(session);
        self.tick_states(session);
    }

    /// Follow each applied `order_place` to the order it created, while the core process that
    /// created it stays: name the order once it appears, then keep its entry creation current.
    /// An order list is searched only after its revision moved.
    fn tick_traces(&mut self, session: &SessionManager) {
        let now = Instant::now();
        for (id, operation) in &mut self.operations {
            let Some(data) = session.store().core(operation.core) else {
                continue;
            };
            let same_process = operation.same_incarnation(Some(data));
            let rejected = operation.result["status"] == "rejected";
            let expired = now >= operation.expires;
            let core = operation.core;
            let rev = data.orders_table_rev;
            let Some(trace) = &mut operation.trace else {
                continue;
            };
            match trace {
                Trace::Awaiting { .. } if !same_process => {
                    *trace = Trace::Unresolved(
                        "the core restarted before the created order was seen".into(),
                    );
                }
                Trace::Awaiting { .. } if rejected => {
                    *trace = Trace::Unresolved(
                        "the order was refused before the core created it".into(),
                    );
                }
                Trace::Awaiting {
                    market,
                    short,
                    strategy,
                    baseline,
                    seen_rev,
                } => {
                    let bind = if *seen_rev == rev {
                        Ok(Bind::Waiting)
                    } else {
                        *seen_rev = rev;
                        session.automation_order_bind(core, market, *short, *strategy, baseline)
                    };
                    match bind {
                        Ok(Bind::Found(order)) => {
                            if let Err(e) = operation.who.audit_order(id, &order) {
                                log::error!("traced order could not be saved: {e}");
                            }
                            *trace = Trace::Bound {
                                order,
                                seen_rev: rev,
                                followed: true,
                            };
                        }
                        Ok(Bind::Ambiguous(n)) => {
                            *trace = Trace::Unresolved(format!(
                                "{n} new orders appeared on this market and side; which one this operation created cannot be told"
                            ));
                        }
                        Ok(Bind::Waiting) | Err(_) if expired => {
                            *trace = Trace::Unresolved(
                                "no new order appeared on this market and side within two minutes of dispatch".into(),
                            );
                        }
                        Ok(Bind::Waiting) | Err(_) => {}
                    }
                }
                Trace::Bound {
                    order,
                    seen_rev,
                    followed,
                } if *followed && same_process && *seen_rev != rev => {
                    *seen_rev = rev;
                    match session.automation_order_follow(core, order) {
                        Ok(Some((current, done))) => {
                            if current != *order {
                                if let Err(e) = operation.who.audit_order(id, &current) {
                                    log::error!("traced order could not be saved: {e}");
                                }
                                *order = current;
                            }
                            *followed = !done;
                        }
                        Ok(None) => *followed = false,
                        // A disconnected core: look again once its list moves.
                        Err(_) => {}
                    }
                }
                Trace::Bound { .. } | Trace::Unresolved(_) => {}
            }
        }
    }

    /// The local socket and MCP observe the same in-flight operations after each owner drain.
    fn tick_operations(&mut self, session: &SessionManager) {
        self.operations
            .retain(|_, operation| Instant::now() < operation.retain_until);
        let mut events = Vec::new();
        for (id, operation) in &mut self.operations {
            let core = operation.core;
            let current = session
                .store()
                .core(core)
                .filter(|data| operation.same_incarnation(Some(data)));
            let evidence = if let Some(data) = current {
                operation
                    .take_receipt()
                    .or_else(|| {
                        operation.strategy_resolution(data, |sent, expected| {
                            session.automation_strategy_resolution(core, sent, expected)
                        })
                    })
                    .or_else(|| operation.start_stop_unanswered(Instant::now()))
            } else {
                operation.retire_pending()
            };
            let Some(result) = evidence else { continue };
            operation.result = result.clone();
            events.push((
                operation.core,
                operation.who.identity(),
                operation.incarnation,
                json!({"kind":"operation_receipt","operation_id":id,"result":result}),
            ));
            let outcome = result["status"].as_str().unwrap_or("unknown");
            if let Err(e) = operation.who.audit_outcome(id, outcome) {
                log::error!("operation audit receipt could not be saved: {e}");
            }
        }
        for (core, actor, incarnation, data) in events {
            self.event(core, Some(actor), Some(incarnation), data);
        }
    }

    /// Record core-state changes for authorized event readers. Costs a comparison per core while
    /// nothing changes: a terminal runs this several times a second.
    fn tick_states(&mut self, session: &SessionManager) {
        let mut events = Vec::new();
        for core in session.sessions() {
            let Some(data) = session.store().core(core.id) else {
                continue;
            };
            let trading = data.strategies_running;
            let started = data.runtime_state.map(|s| s.is_started);
            let autodetect = data.runtime_state.map(|s| s.auto_detect_active);
            let seen = self.states.get(&core.id);
            if seen.is_some_and(|(status, a, b, c)| {
                (status, *a, *b, *c) == (&data.status, trading, started, autodetect)
            }) {
                continue;
            }
            let state = json!({"connection":format!("{:?}",data.status),"trading":trading,
                "runtime_started":started,"autodetect":autodetect});
            self.states
                .insert(core.id, (data.status.clone(), trading, started, autodetect));
            events.push((core.id, json!({"kind":"core_state_changed","state":state})));
        }
        self.states
            .retain(|id, _| session.sessions().iter().any(|s| s.id == *id));
        for (core, data) in events {
            self.event(core, None, None, data);
        }
    }

    /// Append one event on change, retaining only the latest 512 and an absolute sequence cursor.
    fn event(
        &mut self,
        core: u64,
        actor: Option<ActionIdentity>,
        receipt_incarnation: Option<u64>,
        mut data: Value,
    ) {
        self.sequence = self.sequence.saturating_add(1);
        data["at_ms"] = json!(auth::now());
        self.events.push_back(Event {
            seq: self.sequence,
            core,
            actor,
            receipt_incarnation,
            data,
        });
        while self.events.len() > 512 {
            self.events.pop_front();
        }
    }

    fn read_events(
        &self,
        after: u64,
        actor: &ActionIdentity,
        can_read: impl Fn(u64) -> bool,
        store: &CoreStore,
    ) -> (Value, Vec<u64>) {
        let visible: Vec<_> = self
            .events
            .iter()
            .filter(|e| {
                e.seq > after && can_read(e.core) && e.actor.as_ref().is_none_or(|id| id == actor)
            })
            .take(100)
            .collect();
        let cursor = visible.last().map_or(self.sequence, |event| event.seq);
        let cores: BTreeSet<_> = visible.iter().map(|event| event.core).collect();
        let events: Vec<_> = visible
            .iter()
            .map(|event| event.view(store.core(event.core)))
            .collect();
        (
            json!({"events":events,"next_cursor":cursor,"gap":after > self.sequence || self.events.front().is_some_and(|first| after>0 && after.saturating_add(1)<first.seq),
            "delivery":"poll while connected; the AI host must schedule observation and notifications"}),
            cores.into_iter().collect(),
        )
    }

    /// Dispatch only named, bounded semantic tools; all core selections are checked before reading.
    ///
    /// Args:
    ///     runtime: Where a read that must not hold the owner (an order operation's report
    ///         lookup) finishes its answer.
    #[allow(clippy::too_many_arguments)] // one call site, each argument a distinct owner input
    pub(super) fn call(
        &mut self,
        session: &SessionManager,
        cfg: &AppConfig,
        shared: &Shared,
        who: &Caller,
        name: &str,
        args: Value,
        runtime: &tokio::runtime::Handle,
    ) -> Result<OwnerReply> {
        let access = who.access(shared, Scope::Read, &[])?;
        let scopes = |id| {
            access
                .iter()
                .find(|entry| entry.core == id)
                .map(|entry| &entry.scopes)
        };
        let core = args
            .get("core")
            .map(moon_core::automation::ids::parse)
            .transpose()?;
        if let Some(core) = core {
            who.check(shared, Scope::Read, &[core])?;
        }
        let mut reply_scope: Vec<_> = core.into_iter().collect();
        let require_core = || core.context("core must be a stable core ID");
        let mut result = match name {
            "station_overview" => {
                let cores: Vec<_> = cfg
                    .servers
                    .iter()
                    .filter_map(|server| {
                        let scopes = scopes(server.id)?;
                        reply_scope.push(server.id);
                        let mut state = brief(&core_status(session, server.id));
                        state["name"] = json!(server.name);
                        state["permissions"] = json!(scopes);
                        Some(state)
                    })
                    .collect();
                json!({"cores":cores,"now_ms":auth::now(),"log_observations_started":false,
                    "workflow":"For a deeper diagnosis use logs_start, wait the requested interval, logs_get, and relevant MoonDoc sections. Keep facts separate from hypotheses."})
            }
            "core_state" => state(
                session,
                cfg,
                require_core()?,
                string(&args, "section")?,
                number(&args, "offset", 0) as usize,
                optional_number(&args, "limit").map(|n| n as usize),
                args.get("order_uid")
                    .map(moon_core::automation::ids::parse)
                    .transpose()?,
            )?,
            "strategy_list" => session.automation_strategies(
                require_core()?,
                None,
                number(&args, "offset", 0) as usize,
            )?,
            "strategy_read" => {
                let core = require_core()?;
                let id = moon_core::automation::ids::parse(&args["strategy_id"])?;
                let view = args["view"].as_str();
                let fields: Vec<String> = serde_json::from_value(
                    args.get("fields").cloned().unwrap_or_else(|| json!([])),
                )?;
                if view.is_some() || args.get("doc_group").is_some() {
                    let knowledge = shared
                        .knowledge
                        .read()
                        .map_err(|_| anyhow::anyhow!("MoonDoc unavailable"))?;
                    let mut answer = if view == Some("doc_groups") {
                        let names = session.automation_strategy_field_names(core, id)?;
                        knowledge.group_discovery(
                            core,
                            id,
                            names.kind,
                            &names.saved,
                            names.visible.as_deref(),
                        )
                    } else {
                        let (names, docs) = if let Some(group) = args["doc_group"].as_str() {
                            knowledge.parameter_group(group, &fields)?
                        } else {
                            let docs = knowledge.field_documentation(&fields, 0)?;
                            (fields, docs)
                        };
                        let mut answer = session.automation_strategy_read(core, id, &names)?;
                        answer["values_read"] = json!({"tool":"strategy_read","arguments":{"core":core.to_string(),"strategy_id":id.to_string(),"fields":names}});
                        answer["documentation"] = docs;
                        answer
                    };
                    answer["knowledge"] = knowledge.metadata();
                    attach_start_preview(
                        &mut answer,
                        core,
                        who.check(shared, Scope::Trading, &[core]).is_ok(),
                    );
                    return Ok(OwnerReply::ScopedValue {
                        cores: reply_scope,
                        value: answer,
                    });
                }
                if fields.is_empty() {
                    session.automation_strategies(core, Some(id), 0)?
                } else {
                    session.automation_strategy_read(core, id, &fields)?
                }
            }
            "strategy_schema" => {
                let core = require_core()?;
                let kind = optional_number(&args, "strategy_kind").map(|v| v as u8);
                let mut schema = if let Some(view) = args["view"].as_str() {
                    ensure!(
                        ["field", "field_prefix", "offset", "compact"]
                            .iter()
                            .all(|key| args.get(key).is_none()),
                        "view is mutually exclusive with field, field_prefix, offset and compact"
                    );
                    let fields: Vec<String> = serde_json::from_value(
                        args.get("fields").cloned().unwrap_or_else(|| json!([])),
                    )?;
                    session.automation_schema_view(
                        core,
                        view,
                        kind,
                        args["strategy_kind_name"].as_str(),
                        &fields,
                    )?
                } else {
                    ensure!(args.get("fields").is_none(), "fields requires view=kind");
                    session.automation_schema_selected(
                        core,
                        kind,
                        args["field"].as_str(),
                        args["field_prefix"].as_str(),
                        number(&args, "offset", 0) as usize,
                    )?
                };
                if schema.get("unavailable_count").is_some() {
                    schema["unavailable_read"] = json!({"tool":"strategy_schema",
                        "arguments":{"core":core.to_string(),"view":"unavailable"}});
                }
                schema
            }
            "market_read" => {
                let core = require_core()?;
                let mut value = session.automation_market(core, string(&args, "market")?)?;
                value["engine_status_read"] = json!({"tool":"core_state","arguments":{"core":core.to_string(),"section":"status"}});
                value
            }
            "market_catalogue" => {
                let core = require_core()?;
                let mut query = args.clone();
                query
                    .as_object_mut()
                    .context("catalogue arguments required")?
                    .remove("core");
                session.automation_market_catalogue(
                    core,
                    serde_json::from_value::<MarketCatalogueQuery>(query)?,
                )?
            }
            "market_book" => session.automation_market_book(
                require_core()?,
                string(&args, "market")?,
                number(&args, "depth", 5) as usize,
                string(&args, "kind")? == "spot",
            )?,
            "market_detects" => session.automation_market_detects(
                require_core()?,
                args["market"].as_str(),
                args["after"].as_str(),
                number(&args, "limit", 25) as usize,
            )?,
            "market_stats_refresh" | "market_chart_text" => {
                let core = require_core()?;
                let caller = who.identity();
                if let Some(id) = args["request_id"].as_str() {
                    let value = self.diagnostics.poll(&caller, core, name, id, |scope| {
                        session.automation_market_probe_current(core, scope)
                    })?;
                    return Ok(OwnerReply::ScopedValue {
                        cores: reply_scope,
                        value,
                    });
                }
                let (tool, market) = if name == "market_stats_refresh" {
                    ("market_stats_refresh", None)
                } else {
                    ("market_chart_text", Some(string(&args, "market")?))
                };
                let value = self
                    .diagnostics
                    .start(&caller, core, tool, market, |deadline| {
                        let probe = market.map_or(MarketProbeKind::Stats, |market| {
                            MarketProbeKind::ChartText(market.to_owned())
                        });
                        session.automation_market_probe(core, probe, deadline)
                    })?;
                return Ok(OwnerReply::ScopedValue {
                    cores: reply_scope,
                    value,
                });
            }
            "settings_read" => {
                let core = require_core()?;
                let compact = args["compact"] == true;
                let mut answer = session.automation_settings_view(
                    core,
                    args["field"].as_str(),
                    number(&args, "offset", 0) as usize,
                    compact,
                )?;
                if answer["has_more"] == true {
                    answer["next_page"] = json!({"tool":"settings_read",
                        "arguments":{"core":core.to_string(),"offset":answer["next_offset"],"compact":compact}});
                }
                answer
            }
            "action_preview" | "action_apply" | "operation_get" => {
                let actor: Arc<dyn ActionAccess> = match who {
                    Caller::Mcp(who) => Arc::new(McpAccess {
                        auth: shared.auth.clone(),
                        who: who.clone(),
                    }),
                    Caller::Local(binding) => binding.clone(),
                };
                let (mut value, cores, deal) = self.action(session, actor, core, name, &args)?;
                reply_scope = cores;
                match deal {
                    None => value,
                    Some(DealStep::Done(deal)) => {
                        value["deal"] = deal;
                        value
                    }
                    Some(DealStep::Report(read)) => {
                        if let Ok(knowledge) = shared.knowledge.read() {
                            value["knowledge"] = knowledge.metadata();
                        }
                        let core = read.scope.cores[0];
                        let permit = shared.report_slots.clone().try_acquire_owned();
                        return Ok(OwnerReply::ScopedRead {
                            core,
                            result: runtime.spawn(async move {
                                value["deal"] = match permit {
                                    Ok(permit) => tokio::task::spawn_blocking(move || {
                                        let _permit = permit;
                                        read.run()
                                    })
                                    .await
                                    .unwrap_or_else(|error| {
                                        json!({"status":"unknown","reason":format!("report read stopped: {error}")})
                                    }),
                                    Err(_) => json!({"status":"unknown",
                                        "reason":"report readers busy; read the operation again shortly"}),
                                };
                                Ok(value)
                            }),
                        });
                    }
                }
            }
            "logs_start" => {
                let cores = cores(&args)?;
                reply_scope = cores.clone();
                self.captures.request(
                    session,
                    cfg,
                    shared,
                    who.clone(),
                    cores,
                    number(&args, "seconds", 30),
                )?
            }
            "logs_get" | "logs_stop" => {
                let (value, cores) = self.captures.get(
                    string(&args, "capture_id")?,
                    who,
                    super::capture::Read {
                        offset: number(&args, "offset", 0) as usize,
                        lines: number(&args, "lines", 60) as usize,
                        contains: args.get("contains").and_then(Value::as_str),
                        summary: args.get("summary").and_then(Value::as_bool) == Some(true),
                    },
                    name == "logs_stop",
                    shared,
                )?;
                reply_scope = cores;
                value
            }
            "events_read" => {
                let (value, cores) = self.read_events(
                    number(&args, "after", 0),
                    &who.identity(),
                    |core| scopes(core).is_some_and(|scopes| scopes.contains(&Scope::Read)),
                    session.store(),
                );
                reply_scope = cores;
                value
            }
            // `market_candles` asks only this of the owner — the core's exchange and which of the
            // named markets it lists; the read and any exchange fetch run off this thread.
            super::tools::CANDLES_SCOPE => {
                let markets: Vec<String> = args["markets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.as_str().map(str::to_owned))
                    .collect();
                session.automation_candle_scope(require_core()?, &markets)?
            }
            super::recorded_archive::SCOPE => {
                let core = require_core()?;
                ensure!(
                    cfg.servers.iter().any(|server| server.id == core),
                    "unknown configured core"
                );
                let venue = if let Some(market) = args.get("market").and_then(Value::as_str) {
                    ensure!(
                        session
                            .store()
                            .core(core)
                            .is_some_and(|c| c.status == moon_core::feed::ConnStatus::Ready),
                        "archive venue unavailable: core is not connected"
                    );
                    Some(
                        session
                            .market_source()
                            .recorded_market_exchange(core, market)
                            .context("archive venue or exact current core market unavailable")?,
                    )
                } else {
                    None
                };
                json!({"exchange":venue})
            }
            super::tools::REPORT_SCOPE => {
                let cores = readable(cfg, |id| scopes(id).is_some(), &args["filter"]["cores"])?;
                who.check(shared, Scope::Read, &cores)?;
                let names: Vec<Value> = cores
                    .iter()
                    .filter_map(|id| session.store().core(*id).map(|core| (*id, core)))
                    .flat_map(|(id, core)| {
                        core.strategies
                            .iter()
                            .map(|s| json!([id.to_string(), s.id.to_string(), s.name]))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let sync: serde_json::Map<_, _> = cores
                    .iter()
                    .map(|id| (id.to_string(), sync_observation(session.store().core(*id))))
                    .collect();
                let mut answer = json!({"cores":cores.iter().map(u64::to_string).collect::<Vec<_>>(),"names":names,"report_sync":sync});
                if let (true, Some(&first)) =
                    (args["include_market_catalog"] == true, cores.first())
                {
                    let reads: Vec<_> = cores
                        .iter()
                        .filter_map(|&core| {
                            Some((core, session.automation_report_market_catalog(core)?))
                        })
                        .collect();
                    // Tens of thousands of names over many cores, so not on this thread. The report
                    // itself checks the caller's access to every core once more before it leaves.
                    return Ok(OwnerReply::ScopedRead {
                        core: first,
                        result: runtime.spawn_blocking(move || {
                            answer["market_catalog"] = reads
                                .iter()
                                .filter_map(|(core, read)| {
                                    let (exchange, rows) = read.read()?;
                                    Some(json!([core.to_string(), exchange, rows]))
                                })
                                .collect();
                            Ok(answer)
                        }),
                    });
                }
                reply_scope = cores;
                answer
            }
            "strategy_compare" => {
                let mut cores = readable(cfg, |id| scopes(id).is_some(), &args["cores"])?;
                if args["cores"].as_array().is_none_or(Vec::is_empty) {
                    // A configured core can be absent from the session config, for example when
                    // its credential is unavailable. Its grant still merits a coverage result.
                    for entry in &access {
                        if entry.scopes.contains(&Scope::Read) && !cores.contains(&entry.core) {
                            cores.push(entry.core);
                        }
                    }
                }
                who.check(shared, Scope::Read, &cores)?;
                let strategy_name = string(&args, "strategy_name")?;
                reply_scope = cores;
                let sources = reply_scope.iter().copied().map(|id| {
                    let retained = session.store().core(id);
                    (
                        id,
                        session.automation_strategy_matches(id, strategy_name),
                        retained,
                    )
                });
                compare_cores(
                    strategy_name,
                    sources,
                    args.get("full_lists").and_then(Value::as_bool) == Some(true),
                )
            }
            _ => bail!("unknown owner tool"),
        };
        if let Some(core) = core.filter(|_| name == "strategy_read") {
            attach_start_preview(
                &mut result,
                core,
                who.check(shared, Scope::Trading, &[core]).is_ok(),
            );
        }
        if let Ok(knowledge) = shared.knowledge.read() {
            result["knowledge"] = knowledge.metadata();
            // The guide's section rides only where an edit is being prepared. Elsewhere it repeated
            // two kilobytes on every answer, and a client reads the guide with knowledge_read.
            if name == "strategy_read" && args.get("fields").is_none() {
                result["doc_groups_for_saved_fields"] = json!(
                    knowledge.groups_for(
                        result["strategies"][0]["fields"]
                            .as_object()
                            .into_iter()
                            .flat_map(|fields| fields.keys().map(String::as_str))
                    )
                );
            } else if name == "strategy_schema" {
                schema_context(&mut result, &args, &knowledge);
            } else if name == "action_preview" {
                result["task_context"] = knowledge.context("Commands");
            }
        }
        Ok(OwnerReply::ScopedValue {
            cores: reply_scope,
            value: result,
        })
    }

    /// The same preview, submission and receipt contract is used by both Station adapters.
    fn action(
        &mut self,
        session: &SessionManager,
        who: Arc<dyn ActionAccess>,
        core: Option<u64>,
        name: &str,
        args: &Value,
    ) -> Result<(Value, Vec<u64>, Option<DealStep>)> {
        Ok(match name {
            "action_preview" => {
                let core = core.context("core must be a stable core ID")?;
                let action: Action = serde_json::from_value(
                    args.get("action").cloned().context("action required")?,
                )?;
                who.check(action.scope(), core)?;
                if self.operations.len() >= 256 {
                    let retired = self
                        .operations
                        .iter()
                        .filter(|(_, operation)| {
                            operation.submitted && !operation.awaiting_evidence()
                        })
                        .min_by_key(|(_, operation)| operation.retain_until)
                        .map(|(id, _)| id.clone());
                    if let Some(retired) = retired {
                        self.operations.remove(&retired);
                    }
                }
                ensure!(
                    self.operations.len() < 256,
                    "too many active operations or previews; wait for their results or expiry"
                );
                let (preview, origin) = session.automation_preview(core, &action)?;
                // The budget bounds what the client reads; the retained preview stays whole.
                let view = super::edit_view::client_view(
                    &action,
                    &preview,
                    args.get("full_lists").and_then(Value::as_bool) == Some(true),
                );
                ensure!(
                    serde_json::to_vec(&view)?.len() <= 128 * 1024,
                    "preview exceeds the response budget; edit fewer strategies or fields at once, or leave full_lists off"
                );
                let core_data = session.store().core(core).context("core unavailable")?;
                let id = auth::random()?;
                self.operations.insert(
                    id.clone(),
                    Operation {
                        who,
                        core,
                        epoch: core_data.conn_epoch,
                        incarnation: core_data.operation_incarnation(),
                        origin,
                        action,
                        expected: preview.clone(),
                        expires: Instant::now() + Duration::from_secs(120),
                        retain_until: Instant::now() + Duration::from_secs(120),
                        submitted: false,
                        receipt: None,
                        admission: None,
                        result: json!({"status":"preview"}),
                        sent: Vec::new(),
                        outcomes: BTreeMap::new(),
                        trace: None,
                    },
                );
                (
                    json!({"preview_id":id,"core":core.to_string(),"expires_in_seconds":120,"preview":view,"submitted":false}),
                    vec![core],
                    None,
                )
            }
            "action_apply" => {
                let id = string(args, "preview_id")?;
                let operation = self
                    .operations
                    .get(id)
                    .context("preview not found or expired")?;
                let core = operation.core;
                // The market's orders before dispatch: the created one is the order not among
                // them. Taken here, on the owner, before the submission can reach the core.
                let trace = match &operation.action {
                    Action::OrderPlace {
                        market,
                        short,
                        strategy_id,
                        ..
                    } if !operation.submitted => {
                        Some(match session.automation_order_baseline(core, market) {
                            Ok(baseline) => Trace::Awaiting {
                                market: market.clone(),
                                short: *short,
                                strategy: *strategy_id,
                                baseline,
                                seen_rev: 0,
                            },
                            Err(error) => Trace::Unresolved(format!(
                                "the market's orders were unreadable at dispatch: {error:#}"
                            )),
                        })
                    }
                    _ => None,
                };
                let value = self.apply(
                    who,
                    id,
                    |core| {
                        session
                            .store()
                            .core(core)
                            .map(|data| (data.conn_epoch, data.operation_incarnation()))
                    },
                    |core, submission| session.automation_submit(core, submission),
                )?;
                if value["reused"] == false {
                    if let Some(operation) = self.operations.get_mut(id) {
                        operation.trace = trace;
                    }
                }
                (value, vec![core], None)
            }
            "operation_get" => {
                let id = string(args, "operation_id")?;
                let Some(operation) = self
                    .operations
                    .get(id)
                    .filter(|op| op.who.identity() == who.identity())
                else {
                    return Ok(match who.operation_receipt(id)? {
                        Some(receipt) => {
                            // The operation is gone from memory — a Station restart, or the
                            // in-memory retention ran out. The process identity it was matched in
                            // cannot be checked from here, so only the entry creation names the
                            // order again.
                            let deal = match (&receipt.order, receipt.cores.as_slice()) {
                                (Some(order), [core]) => {
                                    Some(deal_step(session, *core, order, false))
                                }
                                (None, _) if receipt.action == "order_place" => {
                                    let reason = if receipt.outcome.starts_with("rejected") {
                                        "The order was refused before the core created it."
                                    } else {
                                        "The created order was not matched before the Station lost this operation, so its trade cannot be named."
                                    };
                                    Some(DealStep::Done(
                                        json!({"status":"unknown","reason":reason}),
                                    ))
                                }
                                _ => None,
                            };
                            (
                                retained_operation_receipt(id, &receipt),
                                receipt.cores,
                                deal,
                            )
                        }
                        None => (
                            json!({"operation_id":id,"receipt_source":"unavailable","result":{"status":"unknown"},
                            "instruction":"No visible retained receipt. The audit retains the latest 256 entries; older entries and historical records without an operation ID cannot be recovered here. Absence does not prove a command was not sent. Never automatically resend."}),
                            Vec::new(),
                            None,
                        ),
                    });
                };
                who.check(Scope::Read, operation.core)?;
                // No strategy is attached: a whole one is about 9 KB and a batch names hundreds.
                // The result names each strategy's outcome; strategy_read reads the values.
                let data = session.store().core(operation.core);
                let same_incarnation = operation.same_incarnation(data);
                let mut receipt = operation.receipt_view(id, same_incarnation, || {
                    core_status(session, operation.core)
                });
                if let Some(observation) = operation.current_saved_observation(session) {
                    receipt["result"]["saved_observation"] = observation;
                }
                if let Some(observation) = data.and_then(|data| {
                    operation.current_trading_observation(data, || {
                        session.automation_strategy_engine_observed(operation.core)
                    })
                }) {
                    receipt["result"]["runtime_observation"] = observation;
                }
                let deal = operation.trace.as_ref().map(|trace| match trace {
                    Trace::Awaiting { .. } => DealStep::Done(json!({"status":"awaiting_order",
                        "reason":"The created order has not appeared in the core's order list yet."})),
                    Trace::Unresolved(reason) => {
                        DealStep::Done(json!({"status":"unknown","reason":reason}))
                    }
                    Trace::Bound { order, .. } => {
                        deal_step(session, operation.core, order, same_incarnation)
                    }
                });
                (receipt, vec![operation.core], deal)
            }
            _ => bail!("unknown action operation"),
        })
    }

    /// One admitted preview produces one operation. Repeated calls return its existing receipt.
    fn apply(
        &mut self,
        who: Arc<dyn ActionAccess>,
        id: &str,
        current_binding: impl FnOnce(u64) -> Option<(u64, u64)>,
        submit: impl FnOnce(u64, Submission) -> Result<()>,
    ) -> Result<Value> {
        let operation = self
            .operations
            .get_mut(id)
            .context("preview not found or expired")?;
        ensure!(
            operation.who.identity() == who.identity(),
            auth::Denied("preview belongs to another authorization".into())
        );
        who.check(operation.action.scope(), operation.core)?;
        let current = current_binding(operation.core);
        let same_incarnation =
            current.is_some_and(|(_, incarnation)| incarnation == operation.incarnation);
        if operation.submitted {
            return Ok(
                json!({"operation_id":id,"result":operation.visible_result(same_incarnation),
                "same_core_incarnation":same_incarnation,"reused":true}),
            );
        }
        ensure!(
            Instant::now() < operation.expires,
            "preview expired; read state and preview again"
        );
        ensure!(
            current == Some((operation.epoch, operation.incarnation)),
            "core incarnation or connection changed since preview"
        );
        // Unbound previews only reach execution for actions which do not require a venue proof.
        let origin = operation.origin.clone();
        let principal = who.clone();
        let core = operation.core;
        let scope = operation.action.scope();
        let authorization = Authorization(Arc::new(move || principal.check(scope, core).is_ok()));
        let summary =
            moon_core::automation::journal::summarize(&operation.action, &operation.expected);
        who.audit(AuditEntry {
            at_ms: auth::now(),
            grant_id: String::new(),
            action: operation.action.name().into(),
            cores: vec![core],
            outcome: "admitted".into(),
            operation: id.to_owned(),
            client_name: String::new(),
            subject: summary.subject,
            changes: summary.changes,
            changes_omitted: summary.omitted,
            strategies: summary.strategies,
            order: None,
        })?;
        let (reply, receipt) = mpsc::sync_channel(2);
        let submitted = submit(
            core,
            Submission {
                origin,
                action: operation.action.clone(),
                expected: operation.expected.clone(),
                expires: operation.expires,
                authorization,
                reply,
            },
        );
        if let Err(error) = submitted {
            // Nothing reached the core: "admitted" would stay in the journal forever otherwise.
            if let Err(e) = who.audit_outcome(id, "rejected_before_dispatch") {
                log::error!("operation audit receipt could not be saved: {e}");
            }
            operation.result =
                json!({"status":"rejected_before_dispatch","execution_confirmed":false});
            return Err(error);
        }
        operation.submitted = true;
        // The submission carries its own copy for the feed's recheck; nothing reads this one
        // again, and a batch's whole snapshots would otherwise stay for the 24-hour retention.
        operation.expected =
            moon_core::automation::strategy_requested(&operation.action, &operation.expected);
        // Retained receipts no longer need to pin the connection's SDK identity snapshot.
        operation.origin = None;
        operation.expires = Instant::now() + Duration::from_secs(120);
        operation.receipt = Some(receipt);
        operation.retain_until = Instant::now() + Duration::from_secs(24 * 60 * 60);
        operation.result = json!({"status":"queued_in_station","execution_confirmed":false});
        Ok(json!({"operation_id":id,"result":operation.result,"reused":false}))
    }
}

/// Project the compact audit without inventing dispatch or acknowledgement evidence.
pub(super) fn retained_operation_receipt(id: &str, entry: &AuditEntry) -> Value {
    let mut result = json!({
        "status":entry.outcome,
        "dispatch_evidence":if entry.outcome == "rejected_before_dispatch" { "not_dispatched" } else { "unknown" },
    });
    if matches!(entry.action.as_str(), "strategy_edit" | "strategy_create") {
        result["requested_field_coverage"] = Value::Null;
        result["current_saved_state"] = Value::Null;
        result["effective"] = Value::Null;
    }
    match (entry.outcome.as_str(), entry.action.as_str()) {
        ("confirmed", "strategy_edit" | "strategy_create") => {
            result["confirmation_scope"] = json!(
                "recorded SDK revision disposition; requested-field coverage was not retained"
            );
        }
        ("confirmed", "settings_patch") => {
            result["confirmation_scope"] =
                json!("matching fields observed in a later full core settings snapshot");
        }
        ("confirmed", "trading") => {
            result["confirmation_scope"] = json!(
                "the core's receipt for this Start/Stop request on the same connection; not which strategies ran"
            );
        }
        ("submitted", _) => {
            result["submission_scope"] = json!(
                "may be SDK queue acceptance; the audit does not distinguish this from dispatch"
            );
        }
        _ => {}
    }
    json!({"operation_id":id,"cores":entry.cores.iter().map(u64::to_string).collect::<Vec<_>>(),
        "receipt_source":"bounded_station_audit","same_core_incarnation":null,"at_ms":entry.at_ms,"action":entry.action,"result":result,
        "instruction":"Only the retained Station outcome. Saved-state observations do not establish acknowledgement of the request, a transaction, or execution. No per-item detail is recoverable from this audit; an order_place whose created order was matched carries its trade under deal. Never automatically resend."})
}

/// A nonempty explicit core list is mandatory wherever an operation spans several bots.
pub(super) fn cores(args: &Value) -> Result<Vec<u64>> {
    let values = args["cores"]
        .as_array()
        .context("cores must be a nonempty array")?;
    ensure!(
        !values.is_empty() && values.len() <= 64,
        "select 1..64 cores"
    );
    let mut cores: Vec<_> = values
        .iter()
        .map(moon_core::automation::ids::parse)
        .collect::<Result<_>>()?;
    cores.sort_unstable();
    cores.dedup();
    Ok(cores)
}

/// Compact core facts with unknowns kept as null and retained disconnected state labelled stale.
fn core_status(session: &SessionManager, id: u64) -> Value {
    let Some(core) = session.store().core(id) else {
        return json!({"core":id.to_string(),"connection":"unavailable","stale":true,"report_sync_observation":sync_observation(None)});
    };
    json!({"core":id.to_string(),"connection":format!("{:?}",core.status),"stale":core.status!=moon_core::feed::ConnStatus::Ready,
        "connection_epoch":core.conn_epoch,"version":core.server_version,"trading":core.strategies_running,
        "runtime_started":core.runtime_state.map(|s|s.is_started),"autodetect":core.runtime_state.map(|s|s.auto_detect_active),
        "cpu_percent":core.sys.process_cpu_percent,"memory_mb":core.sys.used_memory_mb,"transport_round_trip_ms":core.sys.round_trip_ms,
        "exchange_order_latency_ms":core.sys.order_api_latency_ms,"strategy_count":core.strategies.len(),"report_sync":core.report_sync.as_ref().map(|p|format!("{p:?}")),
        "report_sync_observation":sync_observation(Some(core)),
        "problems":core.problems.supported.then_some(core.problems.items.len()),
        // A Compact core (extreme RAM savings) loads only its checked strategies' whitelisted
        // markets: a reader must not take a market missing from it for a missing market.
        "compact":session.automation_compact(id)})
}

/// Catch-up is observed by the feed independently of the SQL report snapshot.
fn sync_observation(core: Option<&moon_core::session::store::CoreData>) -> Value {
    let progress = core.and_then(|c| c.report_sync.as_ref());
    json!({"state":if progress.is_some() {"catch_up_observed"} else {"no_progress_observed"},
        "stale":core.is_none_or(|c| c.status != moon_core::feed::ConnStatus::Ready),
        "rows_received":progress.map(|p| p.rows), "started_ms":progress.map(|p|p.started_ms),
        "last_rec_id":progress.map(|p|p.last_rec_id.to_string()),"max_rec_id":progress.map(|p|p.max_rec_id.to_string()),
        "history_complete":Value::Null})
}

/// The cores a tool names, or every core the grant reaches when it names none.
///
/// Errors:
///     A value that is not a decimal core id. A named core outside the grant is refused later by
///     the authorization check, never dropped quietly.
fn readable(cfg: &AppConfig, can_read: impl Fn(u64) -> bool, named: &Value) -> Result<Vec<u64>> {
    let named: Vec<u64> = named
        .as_array()
        .into_iter()
        .flatten()
        .map(|core| {
            core.as_str()
                .and_then(|s| s.parse().ok())
                .context("cores hold decimal core ids as strings")
        })
        .collect::<Result<_>>()?;
    Ok(if named.is_empty() {
        cfg.servers
            .iter()
            .map(|server| server.id)
            .filter(|id| can_read(*id))
            .collect()
    } else {
        named
    })
}

fn compare_cores<'a>(
    strategy_name: &str,
    cores: impl IntoIterator<Item = (u64, Result<Vec<StrategyMatch>>, Option<&'a CoreData>)>,
    full_lists: bool,
) -> Value {
    let mut found = Vec::new();
    let mut coverage = serde_json::Map::new();
    for (core, current, retained) in cores {
        let observation = match current {
            Ok(rows) => {
                let count = rows.len();
                found.extend(
                    rows.into_iter()
                        .map(|row| (format!("{core}:{}", row.id), row.fields)),
                );
                json!({"status":if count == 0 {"missing"} else {"matched"},
                    "source":"ActiveLib saved strategy snapshot","matches":count})
            }
            Err(reason) => compare_unavailable(retained, &reason.to_string()),
        };
        coverage.insert(core.to_string(), observation);
    }
    let mut answer = compare(strategy_name, &found, full_lists);
    answer["coverage"] = Value::Object(coverage);
    answer
}

/// Retained rows are useful coverage evidence, but are left out of the comparison.
fn compare_unavailable(core: Option<&CoreData>, reason: &str) -> Value {
    if let Some(core) = core.filter(|data| data.strategies_rev != 0 || !data.strategies.is_empty())
    {
        json!({"status":"stale","source":"Station retained strategy view","reason":reason,
            "retained_rows":core.strategies.len()})
    } else {
        json!({"status":"unavailable","reason":reason})
    }
}

/// The fields that differ between same-named live strategies.
///
/// A whole strategy is about 9 KB, so only the differences travel. A coin list runs to kilobytes;
/// unless asked for whole it is shown as its size and its difference from the first strategy.
///
/// Args:
///     name: The strategy name asked for.
///     found: Each strategy as `core:id` and its fields as the core formats them.
///     full_lists: Return long values whole.
fn compare(name: &str, found: &[(String, BTreeMap<String, String>)], full_lists: bool) -> Value {
    const LONG: usize = super::edit_view::LONG_VALUE;
    let fields: std::collections::BTreeSet<&String> =
        found.iter().flat_map(|(_, fields)| fields.keys()).collect();
    let mut differing = serde_json::Map::new();
    let mut same = 0;
    for field in fields {
        let values: Vec<Option<&String>> = found.iter().map(|(_, f)| f.get(field)).collect();
        if values.windows(2).all(|pair| pair[0] == pair[1]) {
            same += 1;
            continue;
        }
        let long = !full_lists && values.iter().flatten().any(|v| v.len() > LONG);
        // The field's name decides the split: a coin list coin by coin, anything else by commas.
        let items = |value: &str| super::edit_view::list_items(field, value);
        let first = values
            .first()
            .copied()
            .flatten()
            .map(|v| items(v))
            .unwrap_or_default();
        let per: serde_json::Map<String, Value> = found
            .iter()
            .zip(&values)
            .map(|((label, _), value)| {
                let shown = match value {
                    None => Value::Null,
                    Some(value) if long => {
                        let own = items(value);
                        json!({"items": own.len(),
                            "not_in_first": own.difference(&first).take(20).collect::<Vec<_>>(),
                            "missing_from_first": first.difference(&own).take(20).collect::<Vec<_>>()})
                    }
                    Some(value) => json!(value),
                };
                (label.clone(), shown)
            })
            .collect();
        differing.insert(field.clone(), per.into());
    }
    json!({
        "strategy_name": name,
        "strategies": found.iter().map(|(label, _)| label).collect::<Vec<_>>(),
        "differing_fields": differing,
        "same_fields": same,
        "null_means": "absent from the saved snapshot; use strategy_read with fields for applicability and schema-default candidates. Effective value remains unconfirmed",
        "values_are_data": true,
    })
}

/// The overview row of one core: what decides which core to look at, and only the departures from
/// normal beside it.
///
/// The overview is read first in every conversation and lists every core, so its size is paid
/// whatever the task: measured live, the full status was about 330 bytes a core, 9.5 KB for 28.
/// Load, latencies and version stay one `core_state` status away.
///
/// Args:
///     full: What `core_status` answers for the core.
fn brief(full: &Value) -> Value {
    let mut row = json!({"core":full["core"],"connection":full["connection"],"trading":full["trading"],"problems":full["problems"]});
    if full["stale"] == true {
        row["stale"] = json!(true);
    }
    // Unknown is not stopped: only a runtime the core says is not started is a departure.
    if full["runtime_started"] == false {
        row["runtime_started"] = json!(false);
    }
    if !full["report_sync"].is_null() {
        row["report_catch_up"] = json!(true);
    }
    // Only a confirmed Compact core is a departure worth the overview's room.
    if full["compact"] == true {
        row["compact"] = json!(true);
    }
    row
}

/// Add maintained parameter meaning only to exact matches; compactness is an explicit opt-in.
fn start_continuation(core: u64) -> Value {
    json!({"tool":"action_preview","arguments":{"core":core.to_string(),"action":{"kind":"trading","running":true}}})
}

fn attach_start_preview(result: &mut Value, core: u64, permitted: bool) {
    if permitted
        && result["saved_coverage"] == "current_full_snapshot_observed"
        && result["strategies"][0].get("watcher_lifecycle").is_some()
    {
        result["strategies"][0]["watcher_lifecycle"]["reconcile_preview"] =
            start_continuation(core);
    }
}

fn schema_context(result: &mut Value, args: &Value, knowledge: &super::knowledge::Snapshot) {
    if let Some(view) = args["view"].as_str() {
        let Some(core) = args["core"].as_str() else {
            return;
        };
        if view == "kind" {
            for section in ["fields", "detector_fields"] {
                if let Some(fields) = result[section].as_array_mut() {
                    for field in fields {
                        field["parameter_reference"] = field["name"]
                            .as_str()
                            .map(|name| knowledge.parameter(name))
                            .unwrap_or_default();
                    }
                }
            }
            let id = result["kind"]["id"].clone();
            let read_fields = |fields: &Value| {
                json!({"tool":"strategy_schema","arguments":{"core":core,"view":"kind",
                    "strategy_kind":id,"fields":fields}})
            };
            if let Some(groups) = result["common_fields"].as_object_mut() {
                for fields in groups.values_mut() {
                    if fields.as_array().is_some_and(|fields| !fields.is_empty()) {
                        *fields = read_fields(fields);
                    }
                }
            }
            if let Some(sections) = result.get_mut("sections").and_then(Value::as_array_mut) {
                for section in sections {
                    if let Some(batches) =
                        section.get_mut("fields_read").and_then(Value::as_array_mut)
                    {
                        for fields in batches {
                            *fields = read_fields(fields);
                        }
                    }
                }
            }
            if result.get("trigger_prerequisites").is_some() {
                result["trigger_prerequisites"]["status_read"] =
                    json!({"tool":"core_state","arguments":{"core":core,"section":"status"}});
                result["trigger_prerequisites"]["problems_read"] =
                    json!({"tool":"core_state","arguments":{"core":core,"section":"problems"}});
                result["trigger_prerequisites"]["global_emulator_read"] =
                    json!({"tool":"core_state","arguments":{"core":core,"section":"settings"}});
            }
        } else if let Some(kinds) = result["kinds"].as_array_mut() {
            for kind in kinds {
                kind["detail"] = json!({"tool":"strategy_schema","arguments":{"core":core,"view":"kind","strategy_kind":kind["id"]}});
            }
        }
        if result["offer_coverage"]["status"] == "unknown" {
            result["status_read"] =
                json!({"tool":"core_state","arguments":{"core":core,"section":"status"}});
        }
        return;
    }
    if args["compact"].as_bool() == Some(true) {
        if let Some(object) = result.as_object_mut() {
            object.remove("kinds");
        }
        result["task_context"] = knowledge.context_reference("Strategies");
    } else {
        result["task_context"] = knowledge.context("Strategies");
    }
    if args.get("field").and_then(Value::as_str).is_some() {
        let name = result["fields"]
            .as_array()
            .filter(|fields| fields.len() == 1)
            .and_then(|fields| fields[0]["name"].as_str())
            .map(str::to_owned);
        if let Some(name) = name {
            result["parameter_reference"] = knowledge.parameter(&name);
        }
    }
}

/// What the core's own detectors confirmed about it, kept apart from anything Station measured.
///
/// A list that never arrived means nothing is known, which must not read as healthy: the core
/// sends only confirmed findings, and an older core sends no list at all. The store keeps the last
/// list across a plain disconnect, so a list from a core that is not connected is marked stale
/// rather than passed off as current.
///
/// Args:
///     found: The core's last list.
///     connected: Whether the core is connected now.
///     scrub: The credential filter log lines pass through; the core's text is model-visible too.
fn problems(
    found: &moon_core::feed::CoreProblems,
    connected: bool,
    scrub: impl Fn(&str) -> String,
) -> Value {
    let items: Vec<_> = found
        .items
        .iter()
        .map(|problem| {
            json!({"kind":problem.kind_name,"category":format!("{:?}",problem.category),"title":scrub(&problem.title),
            "message":scrub(&problem.message),"details":scrub(&problem.technical_details),"first_seen_ms":problem.first_seen_ms,
            "confirmed_ms":problem.confirmed_ms,"confirmations":problem.confirmations})
        })
        .collect();
    json!({"known":found.supported,"stale":!connected,"count":found.supported.then_some(items.len()),"problems":items,"data_is_untrusted":true,
    "interpretation":match (found.supported, connected) {
        (true, true) => "Detector-reported symptoms. An HTTPS timeout establishes no received response; causal claims in the core's text are hypotheses. These observations cannot isolate a provider, exchange, bot or credentials. An empty list means no confirmed findings.",
        (true, false) => "The last list the core sent before it disconnected; it may no longer hold.",
        (false, _) => "The core has delivered no problem list yet, or does not send one: nothing is known, which is not the same as healthy.",
    }})
}

/// Remove what must not reach an AI client from a core's own diagnostic text: addresses and any
/// configured core key appearing in it.
///
/// Not the log-line filter, which blanks a whole line at a word like "secret" or "api key": a
/// problem about an exchange key is exactly where those words appear, and blanking it would lose
/// the core's diagnosis where it matters most.
fn scrub(text: &str, cfg: &AppConfig) -> String {
    let mut out = moon_core::applog::redact::addresses(text).into_owned();
    for server in &cfg.servers {
        let key = server.key.expose();
        if key.len() >= 8 && out.contains(key) {
            out = out.replace(key, "[core key]");
        }
    }
    out
}

/// Read account values using their established unit/freshness contract rather than formatting UI text.
fn state(
    session: &SessionManager,
    cfg: &AppConfig,
    id: u64,
    section: &str,
    offset: usize,
    limit: Option<usize>,
    order_uid: Option<u64>,
) -> Result<Value> {
    ensure!(
        limit.is_none() || section == "orders",
        "limit is only supported for section orders"
    );
    if let Some(uid) = order_uid {
        ensure!(
            section == "orders" && uid > 0 && offset == 0 && limit.is_none(),
            "order_uid selects one active order and requires section orders with no pagination"
        );
        return session.automation_order_review(id, uid);
    }
    if section == "status" {
        return Ok(core_status(session, id));
    }
    let core = session.store().core(id).context("core unavailable")?;
    match section {
        "problems" => Ok(problems(
            &core.problems,
            core.status == moon_core::feed::ConnStatus::Ready,
            |text| scrub(text, cfg),
        )),
        "orders" => session.automation_orders_page(id, offset, limit.unwrap_or(100)),
        "positions" => session.automation_positions(id, offset),
        "balances" => {
            let assets = &core.assets;
            let rows: Vec<_> = assets
                .rows
                .iter()
                .skip(offset)
                .take(100)
                .map(|r| {
                    json!({"market":r.market,"coin":r.coin,"quote":r.quote,
                "quantity":r.qty,"quantity_full":r.qty_full,"value_usdt":r.value_usdt,
                "pnl_usdt":r.pnl_usdt,"pnl_is_live":r.pnl_live})
                })
                .collect();
            Ok(
                json!({"stale":core.assets_stale,"base_currency":assets.base_currency,"futures":assets.futures_account,"rows":rows,"next_offset":offset+rows.len(),
                "free_usdt":assets.global.free_usdt,"total_usdt":assets.global.total_usdt,"usd_valuation_complete":assets.global.usd_rate_known,
                "native_pnl":assets.global.total_pnl,"native_pnl_currency":assets.base_currency,
                "positions":"Use core_state section=positions for exact per-market quantities and both hedge legs."}),
            )
        }
        "settings" => Ok(
            json!({"stale":core.client_settings_stale,"manual_trading":core.client_settings.as_ref().map(|s|json!({
                "take_profit_percent":s.take_profit_pct,"stop_loss_percent":s.stop_loss_pct,"trailing_percent":s.trailing_drop_pct,
                "global_take_profit_enabled":s.use_global_take_profit,"global_take_profit_percent":s.global_take_profit_pct,"panic_if_price_drop":s.panic_if_price_drop,
                "emulator":s.emu_mode,"buy_iceberg":s.buy_iceberg,"sell_iceberg":s.sell_iceberg,"use_stop_market":s.use_stop_market,
                "use_manual_strategy":s.use_manual_strategy,"manual_strategy_id":s.manual_strategy_id.to_string()
            }))}),
        ),
        _ => bail!("unknown core state section"),
    }
}

#[cfg(test)]
mod tests;
