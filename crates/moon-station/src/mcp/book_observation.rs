//! Bounded, caller-owned waits for the existing feed's selected-market book apply events.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moon_core::automation::markets::{BookLease, BookNotice};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, watch};

#[cfg(target_os = "linux")]
use super::bridge::ActionAccess;
use super::bridge::ActionIdentity;
use super::{
    Caller, OwnerReply, Shared, auth,
    tools::{number, string},
};

pub(super) const TOOL: &str = "market_book_observe";
const MAX_LEASES: usize = 16;
const MAX_PER_CALLER: usize = 4;
const MAX_RETAINED: usize = 64;
const RETAIN_ENDED: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Books(BTreeMap<String, Observation>);

struct Observation {
    caller: Caller,
    identity: ActionIdentity,
    core: u64,
    selection: Selection,
    deadline: Deadline,
    feed: Option<BookLease>,
    rx: watch::Receiver<BookNotice>,
    tx: watch::Sender<BookNotice>,
    wait_slot: Arc<Semaphore>,
}

#[derive(Clone)]
struct Selection {
    market: String,
    kind: String,
    depth: usize,
}

#[derive(Clone, Copy)]
struct Deadline {
    expires: Instant,
    at_ms: i64,
}

impl Deadline {
    fn new(duration: Duration) -> Self {
        Self {
            expires: Instant::now() + duration,
            at_ms: auth::now().saturating_add(duration.as_millis() as i64),
        }
    }
}

impl Books {
    pub(super) fn tick(&mut self, session: &SessionManager, shared: &Shared) {
        let now = Instant::now();
        self.0.retain(|_, entry| {
            if entry
                .caller
                .check(shared, Scope::Read, &[entry.core])
                .is_err()
            {
                entry.end("revoked", false);
                return false;
            }
            if let Some(feed) = &entry.feed {
                let feed_ended = matches!(*entry.rx.borrow(), BookNotice::Ended { .. });
                if feed_ended {
                    entry.feed.take();
                } else if !session.automation_book_current(entry.core, feed) {
                    entry.end("connection_changed", true);
                } else if now >= entry.deadline.expires {
                    entry.end("expired", false);
                }
            }
            now < entry.deadline.expires + RETAIN_ENDED
        });
    }

    pub(super) fn call(
        &mut self,
        session: &SessionManager,
        shared: &Arc<Shared>,
        caller: &Caller,
        args: &Value,
        runtime: &tokio::runtime::Handle,
    ) -> Result<OwnerReply> {
        let core = moon_core::automation::ids::parse(&args["core"])?;
        caller.check(shared, Scope::Read, &[core])?;
        let identity = match caller {
            Caller::Mcp(who) => ActionIdentity::Mcp(who.grant_id.clone()),
            #[cfg(target_os = "linux")]
            Caller::Local(binding) => binding.identity(),
        };
        if let Some(id) = args["observation_id"].as_str() {
            ensure!(
                ["market", "kind", "depth", "seconds"]
                    .iter()
                    .all(|key| args.get(key).is_none()),
                "continue with observation_id without start arguments"
            );
            let Some(entry) = self
                .0
                .get_mut(id)
                .filter(|entry| entry.core == core && entry.identity == identity)
            else {
                return Ok(OwnerReply::for_core(
                    core,
                    json!({"core":core.to_string(),"status":"observation_unavailable"}),
                ));
            };
            if args["cancel"] == true {
                ensure!(
                    args.get("after").is_none() && args.get("wait_ms").is_none(),
                    "cancel cannot be combined with a wait"
                );
                if entry.feed.is_some() {
                    entry.end("cancelled", false);
                }
                return Ok(OwnerReply::for_core(core, entry.view(id)));
            }
            let Some(after) = args["after"].as_str() else {
                ensure!(
                    args.get("wait_ms").is_none(),
                    "wait_ms requires the returned after cursor"
                );
                return Ok(OwnerReply::for_core(core, entry.view(id)));
            };
            let after = after.parse::<u64>().context("invalid observation cursor")?;
            let initial = entry.rx.borrow().clone();
            if let BookNotice::Ended { .. } = initial {
                return Ok(OwnerReply::for_core(core, entry.view(id)));
            }
            let cursor = match initial {
                BookNotice::Sample { cursor, .. } => cursor,
                _ => 0,
            };
            ensure!(after <= cursor, "cursor is ahead of this observation");
            if after < cursor {
                return Ok(OwnerReply::for_core(
                    core,
                    entry.result(id, initial, Some(after), false),
                ));
            }
            let permit = entry
                .wait_slot
                .clone()
                .try_acquire_owned()
                .context("this observation already has a pending wait")?;
            let duration = Duration::from_millis(number(args, "wait_ms", 4000)).min(
                entry
                    .deadline
                    .expires
                    .saturating_duration_since(Instant::now()),
            );
            let mut rx = entry.rx.clone();
            let deadline = entry.deadline;
            let selection = entry.selection.clone();
            let id = id.to_owned();
            return Ok(OwnerReply::ScopedRead {
                core,
                result: runtime.spawn(async move {
                    let _permit = permit;
                    let notice = tokio::time::timeout(
                        duration,
                        rx.wait_for(|notice| match notice {
                            BookNotice::Sample { cursor, .. } => *cursor > after,
                            BookNotice::Ended { .. } => true,
                            _ => false,
                        }),
                    )
                    .await
                    .map(|result| result.map(|notice| notice.clone()));
                    let (notice, timed_out) = match notice {
                        Ok(Ok(notice)) => (notice, false),
                        Ok(Err(_)) => (
                            BookNotice::Ended {
                                status: "connection_changed",
                                gap: true,
                            },
                            false,
                        ),
                        Err(_) => (rx.borrow().clone(), true),
                    };
                    Ok(selection.view(core, &id, deadline, notice, Some(after), timed_out))
                }),
            });
        }
        ensure!(
            ["after", "wait_ms", "cancel"]
                .iter()
                .all(|key| args.get(key).is_none()),
            "wait and cancellation require observation_id"
        );
        ensure!(
            self.0.values().filter(|entry| entry.feed.is_some()).count() < MAX_LEASES,
            "selected-market observations busy"
        );
        ensure!(
            self.0
                .values()
                .filter(|entry| entry.feed.is_some() && entry.identity == identity)
                .count()
                < MAX_PER_CALLER,
            "too many active book observations for this caller"
        );
        if self.0.len() >= MAX_RETAINED {
            let old = self
                .0
                .iter()
                .filter(|(_, entry)| entry.feed.is_none())
                .min_by_key(|(_, entry)| entry.deadline.expires)
                .map(|(id, _)| id.clone());
            if let Some(old) = old {
                self.0.remove(&old);
            }
        }
        let id = auth::random()?;
        let selection = Selection {
            market: string(args, "market")?.to_owned(),
            kind: string(args, "kind")?.to_owned(),
            depth: number(args, "depth", 5) as usize,
        };
        let deadline = Deadline::new(Duration::from_secs(number(args, "seconds", 20)));
        let (tx, rx) = watch::channel(BookNotice::Queued);
        let feed_updates = tx.clone();
        let feed = session.automation_observe_book(
            core,
            &selection.market,
            selection.kind == "spot",
            selection.depth,
            deadline.expires,
            Arc::new(move |notice| {
                feed_updates.send_if_modified(|current| {
                    if matches!(current, BookNotice::Ended { .. }) {
                        return false;
                    }
                    *current = notice.clone();
                    true
                });
            }),
        )?;
        let entry = Observation {
            caller: caller.clone(),
            identity,
            core,
            selection,
            deadline,
            feed: Some(feed),
            rx,
            tx,
            wait_slot: Arc::new(Semaphore::new(1)),
        };
        let reply = entry.view(&id);
        self.0.insert(id, entry);
        Ok(OwnerReply::for_core(core, reply))
    }
}

impl Observation {
    fn end(&mut self, status: &'static str, gap: bool) {
        self.tx.send_replace(BookNotice::Ended { status, gap });
        self.feed.take();
    }

    fn view(&self, id: &str) -> Value {
        self.result(id, self.rx.borrow().clone(), None, false)
    }

    fn result(&self, id: &str, notice: BookNotice, after: Option<u64>, timed_out: bool) -> Value {
        self.selection
            .view(self.core, id, self.deadline, notice, after, timed_out)
    }
}

impl Selection {
    fn view(
        &self,
        core: u64,
        id: &str,
        deadline: Deadline,
        notice: BookNotice,
        after: Option<u64>,
        timed_out: bool,
    ) -> Value {
        let now = Instant::now();
        let remaining_ms = deadline.expires.saturating_duration_since(now).as_millis() as u64;
        let read_at = auth::now();
        let mut answer = json!({"core":core.to_string(),"market":self.market,"kind":self.kind,
            "observation_id":id,"expires_in_ms":remaining_ms,"deadline_at_ms":deadline.at_ms,
            "read_at_ms":read_at,"book":null,"observed_gap":false,"wire_continuity":null,"wire_gap":null});
        let (status, gap) = match &notice {
            BookNotice::Ended { status, gap } => (*status, *gap),
            _ if now >= deadline.expires => ("expired", false),
            _ => ("", false),
        };
        if !status.is_empty() {
            answer["status"] = json!(status);
            answer["observed_gap"] = json!(gap);
            answer["retained_read"] = json!({"tool":"market_book","arguments":{"core":core.to_string(),"market":self.market,"kind":self.kind,"depth":self.depth}});
            return answer;
        }
        let mut cursor = 0;
        let mut status = match notice {
            BookNotice::Queued => "queued_in_station",
            BookNotice::AwaitingSample => "awaiting_book_apply",
            BookNotice::Sample {
                cursor: next,
                value,
            } => {
                cursor = next;
                if !timed_out || after.is_none_or(|after| next > after) {
                    if let Some(fields) = value.as_object() {
                        for (key, value) in fields {
                            answer[key] = value.clone();
                        }
                    }
                    if let Some(observed) = answer["observed_at_ms"].as_i64() {
                        answer["sample_age_ms"] = json!(read_at.saturating_sub(observed).max(0));
                    }
                }
                if let Some(after) = after.filter(|after| next > after.saturating_add(1)) {
                    answer["skipped_observations"] = json!(next - after - 1);
                    answer["observed_gap"] = json!(true);
                }
                "book_apply_observed"
            }
            BookNotice::Ended { .. } => unreachable!("handled above"),
        };
        if timed_out && after == Some(cursor) {
            status = "wait_timeout";
        }
        answer["status"] = json!(status);
        answer["cursor"] = json!(cursor.to_string());
        answer["next"] = json!({"tool":TOOL,"arguments":{"core":core.to_string(),"observation_id":id,"after":cursor.to_string()}});
        answer["cancel"] = json!({"tool":TOOL,"arguments":{"core":core.to_string(),"observation_id":id,"cancel":true}});
        answer
    }
}

#[cfg(test)]
mod tests;
