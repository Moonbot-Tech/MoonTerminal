//! Searches that take longer than a call may: started, looked at and stopped by a handle.
//!
//! A search is a thread of its own and one of a kind goes at a time, for each takes every
//! processor it can. What it found is kept in memory for the caller that began it alone.

pub(super) mod fields;

use std::collections::VecDeque;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::station_api::mcp::Scope;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{ActionIdentity, Caller, Shared, auth};

pub(super) const READ: &str = "search_read";
pub(super) const STOP: &str = "search_stop";

/// Searches kept to be read; those under way are never let go of.
const KEPT: usize = 4;

/// How often a search under way looks whether its caller may still read.
const GRANT_LOOK: Duration = Duration::from_secs(1);

/// How soon a search under way is worth reading again.
const POLL_AFTER_MS: u32 = 1_500;

/// What has become of a search.
enum Stage {
    Searching,
    Over(Value),
    Failed(String),
}

/// One search.
struct Search {
    id: String,
    /// The tool that began it.
    tool: &'static str,
    who: ActionIdentity,
    /// The cores a reader needs.
    cores: Vec<u64>,
    handle: SearchHandle,
    stage: Mutex<Stage>,
}

impl Search {
    fn stage(&self) -> MutexGuard<'_, Stage> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How far it is, or what it came to.
    fn told(&self) -> Value {
        let head = json!({"search":self.id,"tool":self.tool});
        let mut answer = match &*self.stage() {
            Stage::Searching => {
                let handle = &self.handle;
                let state = if handle.is_cancelled() {
                    "stopping"
                } else {
                    "searching"
                };
                let stage = handle.stage();
                json!({
                    "state":state,
                    "stage":stage.map(|(_, done, total)| json!({"done":done,"total":total})),
                    "restarts_done":handle.completed(),
                    "points_scored":handle.scored(),
                    "poll_after_ms":POLL_AFTER_MS,
                    "next_poll":{"tool":READ,"arguments":{"search":self.id}},
                })
            }
            Stage::Over(found) => found.clone(),
            Stage::Failed(why) => json!({"state":"failed","error":why}),
        };
        for (key, value) in head.as_object().into_iter().flatten() {
            answer[key] = value.clone();
        }
        answer
    }
}

/// The host's searches.
pub(super) struct Searches {
    kept: Mutex<VecDeque<Arc<Search>>>,
    /// Held by a search over trades. One over tapes holds the backtests' calculator instead.
    over_trades: Arc<Semaphore>,
}

impl Default for Searches {
    fn default() -> Self {
        Self {
            kept: Mutex::default(),
            over_trades: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Searches {
    /// The leave to search over trades; refused while another does.
    pub(super) fn over_trades(&self) -> Result<OwnedSemaphorePermit> {
        self.over_trades.clone().try_acquire_owned().map_err(|_| {
            anyhow::anyhow!(
                "another search over trades is under way on this host; stop it with search_stop if it is yours, or retry later"
            )
        })
    }

    /// The caller's own search by its handle; another's is not told apart from none.
    fn find(&self, who: &Caller, id: &str) -> Result<Arc<Search>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        (kept.iter())
            .find(|search| search.id == id && search.who == who.identity())
            .cloned()
            .context("no such search; the last few are kept until the host restarts")
    }
}

/// Whether this module answers a tool.
pub(super) fn answers(name: &str) -> bool {
    [READ, STOP].contains(&name)
}

/// Begin a search on a thread of its own and answer its handle.
///
/// Args:
///     cores: The cores a reader needs.
///     leave: Held for as long as it searches.
///     search: The work. It is given up once the caller's access to those cores is withdrawn, or the
///         service is gone: nobody else could stop it, and the next one waits for it.
pub(super) fn start(
    shared: &Arc<Shared>,
    who: &Caller,
    tool: &'static str,
    cores: Vec<u64>,
    leave: OwnedSemaphorePermit,
    search: impl FnOnce(&SearchHandle) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    let begun = Arc::new(Search {
        id: auth::random()?.chars().take(16).collect(),
        tool,
        who: who.identity(),
        cores,
        handle: SearchHandle::new(),
        stage: Mutex::new(Stage::Searching),
    });
    let work = begun.clone();
    let (watched, who, work_cores) = (Arc::downgrade(shared), who.clone(), begun.cores.clone());
    std::thread::Builder::new()
        .name("ai-search".into())
        .spawn(move || {
            let _leave = leave;
            // Whatever ends the thread without an answer must not read as a search still going.
            let ended = Ended(&work);
            let started = std::time::Instant::now();
            let found = std::thread::scope(|scope| {
                // Dropped with the search, a panic included: the watch ends with it.
                let (_over, ended) = std::sync::mpsc::channel::<()>();
                let handle = &work.handle;
                scope.spawn(move || {
                    while ended.recv_timeout(GRANT_LOOK) == Err(RecvTimeoutError::Timeout) {
                        let shared = watched.upgrade();
                        let allowed = shared.is_some_and(|shared| {
                            who.still(&shared, Scope::Read, &work_cores).is_ok()
                        });
                        if !allowed {
                            return handle.cancel();
                        }
                    }
                });
                search(handle)
            });
            log::info!(
                "AI search {} ({}): {} after {} ms",
                work.id,
                work.tool,
                if found.is_ok() { "over" } else { "failed" },
                started.elapsed().as_millis()
            );
            *ended.0.stage() = match found {
                Ok(found) => Stage::Over(found),
                Err(cause) => Stage::Failed(format!("{cause:#}")),
            };
        })?;
    let mut kept = (shared.searches.kept)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let told = begun.told();
    kept.push_back(begun);
    // One still going stays, or nobody could read it nor stop it.
    while kept.len() > KEPT {
        let over = (kept.iter()).position(|one| !matches!(*one.stage(), Stage::Searching));
        let Some(over) = over else {
            break;
        };
        kept.remove(over);
    }
    Ok(told)
}

/// Marks a search failed when its thread ends without having said what it came to.
struct Ended<'a>(&'a Search);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        let mut stage = self.0.stage();
        if matches!(*stage, Stage::Searching) {
            *stage = Stage::Failed("the search broke off; the host's log says why".into());
        }
    }
}

/// Answer `search_read` and `search_stop`.
pub(super) fn call(shared: &Shared, who: &Caller, name: &str, args: &Value) -> Result<Value> {
    let id = args["search"].as_str().context("search must be a string")?;
    let search = shared.searches.find(who, id)?;
    who.check(shared, Scope::Read, &search.cores)?;
    if name == STOP {
        if search.handle.is_cancelled() {
            // Asked again, it is not to finish the answer either.
            search.handle.cancel();
        } else {
            search.handle.finish();
        }
    }
    Ok(search.told())
}

/// The tools' descriptions and argument schemas.
pub(super) fn schemas() -> [(&'static str, &'static str, Value, &'static [&'static str]); 2] {
    let search = json!({"type":"string","pattern":"^[A-Za-z0-9_-]{16}$"});
    [
        (
            READ,
            "Read a search begun by filter_candidates, entry_exit_search or backtest_search, or an estimate, an import or a cut of the Backtest page's sets: how far it is, or its answer. Call it again after poll_after_ms while state is searching or stopping. The last few searches are kept until the host restarts.",
            json!({"search":search}),
            &["search"],
        ),
        (
            STOP,
            "Stop a search under way. It finishes the best answer it has reached; read that with search_read. A search over trades has none while it still reads them, an estimate or a cut never has, and an import keeps what is stored. Do not repeat the call to hurry a search: a second one gives up what is not finished.",
            json!({"search":search}),
            &["search"],
        ),
    ]
}

#[cfg(test)]
mod tests;
