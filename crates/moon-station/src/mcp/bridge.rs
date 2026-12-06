//! Station-owner tool state: previews, receipts, diagnostic leases and a bounded event journal.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::{Action, Authorization, Receipt, SentRevision, Submission};
use moon_core::config::AppConfig;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::{AuditEntry, Scope};
use serde_json::{Value, json};

use super::{
    Shared, auth,
    capture::Captures,
    tools::{number, optional_number, string},
};

/// One preview is also its idempotency key; applying it twice cannot submit twice.
struct Operation {
    who: auth::Principal,
    core: u64,
    epoch: u64,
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
}

/// Most adjusted strategies one result details; the rest are listed by id only.
const MAX_ADJUSTED_DETAILS: usize = 50;

impl Operation {
    /// A matching strategy event proves the saved values; a timeout never resubmits an edit.
    ///
    /// Each sent strategy resolves on its own as the core answers it. A new result is returned
    /// once every one has an answer, or the wait ran out, so a batch reports once rather than a
    /// strategy at a time.
    fn strategy_resolution(&mut self, session: &SessionManager) -> Option<Value> {
        if self.result["status"] != "submitted" || self.sent.is_empty() {
            return None;
        }
        let data = session.store().core(self.core)?;
        if data.conn_epoch != self.epoch {
            return Some(self.resolved(Some("core reconnected before resolution")));
        }
        for sent in &self.sent {
            if !self.outcomes.contains_key(&sent.id) {
                if let Some(found) = session.automation_strategy_resolution(self.core, sent) {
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
    for sent in sent {
        let found = outcomes.get(&sent.id);
        let status = found
            .and_then(|found| found["status"].as_str())
            .unwrap_or("unknown");
        by_status
            .entry(status)
            .or_default()
            .push(sent.id.to_string());
        if let Some(kept) = found.and_then(|found| found.get("kept_by_core")) {
            adjusted.push(json!({"id":sent.id.to_string(),"kept_by_core":kept}));
        }
    }
    let status = ["unknown", "superseded", "adjusted", "confirmed"]
        .into_iter()
        .find(|status| by_status.contains_key(status))
        .unwrap_or("unknown");
    let mut result = json!({"status":status,"execution_confirmed":status == "confirmed",
        "confirmation_scope":"saved strategy values","runtime_membership":"read strategy_list on this core; a saved edit does not stop or start a running strategy","strategies":by_status});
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

/// Events are scoped on read; only a grant's own operation events are visible to that grant.
struct Event {
    seq: u64,
    core: u64,
    grant: Option<String>,
    data: Value,
}

/// Mutable state lives alongside the existing SessionManager owner, not on HTTP workers.
#[derive(Default)]
pub(super) struct Owner {
    operations: BTreeMap<String, Operation>,
    captures: Captures,
    states: BTreeMap<u64, Value>,
    events: VecDeque<Event>,
    sequence: u64,
}

impl Owner {
    /// Maintain bounded leases and collect receipts; no polling of heavy snapshots is performed here.
    pub fn tick(&mut self, session: &SessionManager, cfg: &AppConfig, shared: &Shared) {
        self.captures.tick(session, cfg, shared);
        self.operations
            .retain(|_, operation| Instant::now() < operation.retain_until);
        let mut events = Vec::new();
        for (id, operation) in &mut self.operations {
            let Some(result) = operation
                .take_receipt()
                .or_else(|| operation.strategy_resolution(session))
            else {
                continue;
            };
            operation.result = result.clone();
            events.push((
                operation.core,
                Some(operation.who.grant_id.clone()),
                json!({"kind":"operation_receipt","operation_id":id,"result":result}),
            ));
            if let Ok(mut auth) = shared.auth.lock() {
                let outcome = result["status"].as_str().unwrap_or("unknown");
                if let Err(e) = auth.audit_outcome(id, outcome) {
                    log::error!("MCP audit receipt could not be saved: {e}");
                }
            }
        }
        for core in session.sessions() {
            let Some(data) = session.store().core(core.id) else {
                continue;
            };
            let state = json!({"connection":format!("{:?}",data.status),"trading":data.strategies_running,
                "runtime_started":data.runtime_state.map(|s| s.is_started),"autodetect":data.runtime_state.map(|s| s.auto_detect_active)});
            if self.states.get(&core.id) != Some(&state) {
                self.states.insert(core.id, state.clone());
                events.push((
                    core.id,
                    None,
                    json!({"kind":"core_state_changed","state":state}),
                ));
            }
        }
        self.states
            .retain(|id, _| session.sessions().iter().any(|s| s.id == *id));
        for (core, grant, data) in events {
            self.event(core, grant, data);
        }
    }

    /// Append one event on change, retaining only the latest 512 and an absolute sequence cursor.
    fn event(&mut self, core: u64, grant: Option<String>, mut data: Value) {
        self.sequence = self.sequence.saturating_add(1);
        data["at_ms"] = json!(auth::now());
        self.events.push_back(Event {
            seq: self.sequence,
            core,
            grant,
            data,
        });
        while self.events.len() > 512 {
            self.events.pop_front();
        }
    }

    /// Dispatch only named, bounded semantic tools; all core selections are checked before reading.
    pub fn call(
        &mut self,
        session: &SessionManager,
        cfg: &AppConfig,
        shared: &Shared,
        who: &auth::Principal,
        name: &str,
        args: Value,
    ) -> Result<Value> {
        let grant = shared
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .check(who, Scope::Read, &[], auth::now())?;
        let core = args
            .get("core")
            .map(moon_core::automation::ids::parse)
            .transpose()?;
        if let Some(core) = core {
            authorize(shared, who, Scope::Read, &[core])?;
        }
        let require_core = || core.context("core must be a stable core ID");
        let mut result = match name {
            "station_overview" => {
                let cores: Vec<_> = cfg
                    .servers
                    .iter()
                    .filter_map(|server| {
                        let scopes = grant.scopes_on(server.id)?;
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
                    return Ok(answer);
                }
                if fields.is_empty() {
                    session.automation_strategies(core, Some(id), 0)?
                } else {
                    session.automation_strategy_read(core, id, &fields)?
                }
            }
            "strategy_schema" => session.automation_schema_selected(
                require_core()?,
                optional_number(&args, "strategy_kind").map(|v| v as u8),
                args.get("field").and_then(Value::as_str),
                args.get("field_prefix").and_then(Value::as_str),
                number(&args, "offset", 0) as usize,
            )?,
            "market_read" => {
                session.automation_market(require_core()?, string(&args, "market")?)?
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
            "action_preview" => {
                let core = require_core()?;
                let action: Action = serde_json::from_value(
                    args.get("action").cloned().context("action required")?,
                )?;
                authorize(shared, who, action.scope(), &[core])?;
                if self.operations.len() >= 256 {
                    let retired = self
                        .operations
                        .iter()
                        .filter(|(_, operation)| {
                            operation.submitted
                                && operation.receipt.is_none()
                                && operation.admission.is_none()
                                && !(operation.result["status"] == "submitted"
                                    && !operation.sent.is_empty())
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
                let epoch = session
                    .store()
                    .core(core)
                    .context("core unavailable")?
                    .conn_epoch;
                let id = auth::random()?;
                self.operations.insert(
                    id.clone(),
                    Operation {
                        who: who.clone(),
                        core,
                        epoch,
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
                    },
                );
                json!({"preview_id":id,"core":core.to_string(),"expires_in_seconds":120,"preview":view,"submitted":false})
            }
            "action_apply" => self.apply(session, shared, who, string(&args, "preview_id")?)?,
            "operation_get" => {
                let id = string(&args, "operation_id")?;
                let Some(operation) = self
                    .operations
                    .get(id)
                    .filter(|op| op.who.grant_id == who.grant_id)
                else {
                    let auth = shared
                        .auth
                        .lock()
                        .map_err(|_| anyhow::anyhow!("authorization unavailable"))?;
                    let receipt = auth.operation_receipt(who, id, auth::now())?;
                    return Ok(match receipt {
                        Some(receipt) => retained_operation_receipt(id, receipt),
                        None => {
                            json!({"operation_id":id, "receipt_source":"unavailable", "result":{"status":"unknown"},
                            "instruction":"No visible retained receipt. The shared audit retains the latest 256 entries; older entries and historical records without an operation ID cannot be recovered here. Absence does not prove a command was not sent. Never automatically resend."})
                        }
                    });
                };
                authorize(shared, who, Scope::Read, &[operation.core])?;
                // No strategy is attached: a whole one is about 9 KB and a batch names hundreds.
                // The result names each strategy's outcome; strategy_read reads the values.
                json!({"operation_id":id,"core":operation.core.to_string(),"result":operation.result,"receipt_source":"station_memory",
                    "core_state":core_status(session,operation.core),"instruction":"Compare the observed core state with the requested effect. A receipt alone is not proof of execution. Do not automatically retry unknown trading outcomes. To check a strategy's saved values, call strategy_read naming the fields."})
            }
            "logs_start" => {
                let cores = cores(&args)?;
                authorize(shared, who, Scope::Read, &cores)?;
                self.captures
                    .start(session, who.clone(), cores, number(&args, "seconds", 30))?
            }
            "logs_get" | "logs_stop" => self.captures.get(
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
            )?,
            "events_read" => {
                let after = number(&args, "after", 0);
                let events: Vec<_> = self
                    .events
                    .iter()
                    .filter(|e| {
                        e.seq > after
                            && grant.scopes_on(e.core).is_some()
                            && e.grant.as_ref().is_none_or(|id| *id == who.grant_id)
                    })
                    .take(100)
                    .map(|e| json!({"cursor":e.seq,"core":e.core.to_string(),"event":e.data}))
                    .collect();
                let cursor = events
                    .last()
                    .and_then(|e| e["cursor"].as_u64())
                    .unwrap_or(self.sequence);
                json!({"events":events,"next_cursor":cursor,"gap":after > self.sequence || self.events.front().is_some_and(|first| after>0 && after.saturating_add(1)<first.seq),
                    "delivery":"poll while connected; the AI host must schedule observation and notifications"})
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
                let cores = readable(cfg, &grant, &args["filter"]["cores"])?;
                authorize(shared, who, Scope::Read, &cores)?;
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
                if args["include_market_catalog"] == true {
                    answer["market_catalog"] = Value::Array(
                        cores
                            .iter()
                            .filter_map(|core| {
                                let (exchange, rows) =
                                    session.automation_report_market_catalog(*core)?;
                                Some(json!([core.to_string(), exchange, rows]))
                            })
                            .collect(),
                    );
                }
                answer
            }
            "strategy_compare" => {
                let cores = readable(cfg, &grant, &args["cores"])?;
                authorize(shared, who, Scope::Read, &cores)?;
                let found: Vec<(String, BTreeMap<String, String>)> = cores
                    .iter()
                    .filter_map(|id| session.store().core(*id).map(|core| (*id, core)))
                    .flat_map(|(id, core)| {
                        core.strategies
                            .iter()
                            .filter(|s| {
                                s.name.eq_ignore_ascii_case(
                                    string(&args, "strategy_name").unwrap_or_default(),
                                )
                            })
                            .map(|s| (format!("{id}:{}", s.id), s.fields.iter().cloned().collect()))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                compare(
                    string(&args, "strategy_name")?,
                    &found,
                    args.get("full_lists").and_then(Value::as_bool) == Some(true),
                )?
            }
            _ => bail!("unknown owner tool"),
        };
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
        Ok(result)
    }

    /// One admitted preview produces one operation. Repeated calls return its existing receipt.
    fn apply(
        &mut self,
        session: &SessionManager,
        shared: &Shared,
        who: &auth::Principal,
        id: &str,
    ) -> Result<Value> {
        let operation = self
            .operations
            .get_mut(id)
            .context("preview not found or expired")?;
        ensure!(
            operation.who.grant_id == who.grant_id,
            "preview belongs to another authorization"
        );
        authorize(shared, who, operation.action.scope(), &[operation.core])?;
        if operation.submitted {
            return Ok(json!({"operation_id":id,"result":operation.result,"reused":true}));
        }
        ensure!(
            Instant::now() < operation.expires,
            "preview expired; read state and preview again"
        );
        ensure!(
            session
                .store()
                .core(operation.core)
                .is_some_and(|c| c.conn_epoch == operation.epoch),
            "core reconnected since preview"
        );
        // `None` for a preview taken unbound, on a core with no connection proof: the feed admits
        // it only for an action that is not per-venue trading (`Submission::admitted`).
        let origin = operation.origin.clone();
        let auth = shared.auth.clone();
        let principal = who.clone();
        let core = operation.core;
        let scope = operation.action.scope();
        let authorization = Authorization(std::sync::Arc::new(move || {
            auth.lock()
                .ok()
                .is_some_and(|auth| auth.check(&principal, scope, &[core], auth::now()).is_ok())
        }));
        let summary =
            moon_core::automation::journal::summarize(&operation.action, &operation.expected);
        shared
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
            .audit(AuditEntry {
                at_ms: auth::now(),
                grant_id: who.grant_id.clone(),
                action: operation.action.name().into(),
                cores: vec![core],
                outcome: "admitted".into(),
                operation: id.to_owned(),
                client_name: String::new(),
                subject: summary.subject,
                changes: summary.changes,
                changes_omitted: summary.omitted,
                strategies: summary.strategies,
            })?;
        let (reply, receipt) = mpsc::sync_channel(2);
        let submitted = session.automation_submit(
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
            if let Ok(mut auth) = shared.auth.lock() {
                if let Err(e) = auth.audit_outcome(id, "rejected_before_dispatch") {
                    log::error!("MCP audit receipt could not be saved: {e}");
                }
            }
            operation.result =
                json!({"status":"rejected_before_dispatch","execution_confirmed":false});
            return Err(error);
        }
        operation.submitted = true;
        // The submission carries its own copy for the feed's recheck; nothing reads this one
        // again, and a batch's whole snapshots would otherwise stay for the 24-hour retention.
        operation.expected = Value::Null;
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
    match (entry.outcome.as_str(), entry.action.as_str()) {
        ("confirmed", "strategy_edit" | "strategy_create") => {
            result["confirmation_scope"] = json!("saved strategy values observed");
        }
        ("confirmed", "settings_patch") => {
            result["confirmation_scope"] =
                json!("matching fields observed in a later full core settings snapshot");
        }
        ("submitted", _) => {
            result["submission_scope"] = json!(
                "may be SDK queue acceptance; the audit does not distinguish this from dispatch"
            );
        }
        _ => {}
    }
    json!({"operation_id":id,"cores":entry.cores.iter().map(u64::to_string).collect::<Vec<_>>(),
        "receipt_source":"bounded_station_audit","at_ms":entry.at_ms,"action":entry.action,"result":result,
        "instruction":"Only the retained Station outcome. Saved-state observations do not establish acknowledgement of the request, a transaction, or execution. No request-to-server order UID correlation or per-item detail is recoverable from this audit. Never automatically resend."})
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

/// Recheck capability without retaining the mutex over a core operation.
pub(super) fn authorize(
    shared: &Shared,
    who: &auth::Principal,
    scope: Scope,
    cores: &[u64],
) -> Result<()> {
    shared
        .auth
        .lock()
        .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
        .check(who, scope, cores, auth::now())?;
    Ok(())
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
fn readable(
    cfg: &AppConfig,
    grant: &moon_core::station_api::mcp::GrantInfo,
    named: &Value,
) -> Result<Vec<u64>> {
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
            .filter(|id| grant.scopes_on(*id).is_some())
            .collect()
    } else {
        named
    })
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
///
/// Errors:
///     No live strategy of that name on the cores.
fn compare(
    name: &str,
    found: &[(String, BTreeMap<String, String>)],
    full_lists: bool,
) -> Result<Value> {
    ensure!(
        !found.is_empty(),
        "no live strategy named {name} on the authorized cores"
    );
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
    Ok(json!({
        "strategy_name": name,
        "strategies": found.iter().map(|(label, _)| label).collect::<Vec<_>>(),
        "differing_fields": differing,
        "same_fields": same,
        "null_means": "absent from the saved snapshot; use strategy_read with fields for applicability and schema-default candidates. Effective value remains unconfirmed",
        "values_are_data": true,
    }))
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
fn schema_context(result: &mut Value, args: &Value, knowledge: &super::knowledge::Snapshot) {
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
    let core = session.store().core(id).context("core unavailable")?;
    match section {
        "status" => Ok(core_status(session, id)),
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
