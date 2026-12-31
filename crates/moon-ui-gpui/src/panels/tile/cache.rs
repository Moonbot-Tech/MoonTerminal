//! All windows in an application borrow the same read while at least one tile needs it.

use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext, Context, Entity, Global, Task, WeakEntity};
use moon_core::db::{FailKind, ReadCancellation, ReadFail, ReadResult, with_read_cancellation};

use super::report::{self, Generations, ReportKey, Selection, Series};
use crate::analytics::BusyRetryBudget;
use crate::load_state::LoadState;
use crate::panels::report::GENERATION_QUERY_INTERVAL;

/// A quiet replica can recover without a new writer generation.
const SLOW_RETRY: Duration = Duration::from_secs(30);
/// Suspend time can be part of the measured read duration.
const MAX_PAUSE: Duration = Duration::from_secs(120);
/// Bound the history of scrolled cards and closed tabs, including year-long day series.
const IDLE_CAPACITY: usize = 32;

/// The queue keeps FIFO order among equal periods. No retained handle keeps a tile mounted.
struct Pending {
    queued_at: Instant,
    priority: (bool, u64),
    entry: WeakEntity<ReportRead>,
}

/// A remounted tile can paint immediately without bypassing the original pause.
/// A parked result owns no task, subscription, database handle or calendar demand.
struct Saved {
    selection: Selection,
    result: Publication,
    next_start: Option<Instant>,
}

/// One application-wide queue admits a single tile read. Only weak handles wait here:
/// removing a card must cancel both a scheduled and an already running read.
#[derive(Default)]
struct Reads {
    entries: Vec<WeakEntity<ReportRead>>,
    pending: VecDeque<Pending>,
    idle: VecDeque<Saved>,
    running: bool,
}

impl Global for Reads {}

/// The test executor supplies a counted read without opening the configured replica.
type Query = Arc<dyn Fn(&Selection) -> ReadResult<Series> + Send + Sync>;

impl Reads {
    /// Keep arrival order so a long-period refresh cannot starve behind newer short reads.
    fn enqueue(&mut self, state: &ReportRead, entry: WeakEntity<ReportRead>, queued_at: Instant) {
        let priority = (state.result.data.data().is_some(), state.selection.span());
        self.pending.push_back(Pending {
            queued_at,
            priority,
            entry,
        });
    }

    /// Check the oldest request at admission, even when no new request arrived during
    /// the last query. Until the cap, prefer first paints, shorter periods, then FIFO.
    fn next_read(&mut self, now: Instant) -> Option<WeakEntity<ReportRead>> {
        let oldest = self.pending.front()?;
        let index = if now.saturating_duration_since(oldest.queued_at) >= MAX_PAUSE {
            0
        } else {
            self.pending
                .iter()
                .enumerate()
                .min_by_key(|(_, job)| job.priority)?
                .0
        };
        self.pending.remove(index).map(|job| job.entry)
    }

    /// Consume the previous result only for the same cores, period, day and valuation policy.
    fn take(&mut self, selection: &Selection) -> Option<Saved> {
        let index = self
            .idle
            .iter()
            .position(|old| &old.selection == selection)?;
        self.idle.remove(index)
    }

    /// Only the first enqueued request starts a drain. Delayed retries hold no queue position.
    fn start(cx: &mut App) {
        let queue = cx.default_global::<Self>();
        if queue.running {
            return;
        }
        queue.running = true;
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            loop {
                let Some(entry) = cx.update(|cx| {
                    let queue = cx.default_global::<Self>();
                    let entry = queue.next_read(executor.now());
                    queue.running = entry.is_some();
                    entry
                }) else {
                    break;
                };
                // Sample demand on admission, after other windows' work and the rate limit.
                let Some((started, selection, read, worker)) = cx.update(|cx| {
                    let entry = entry.upgrade()?;
                    entry.update(cx, |state, cx| {
                        let Some(daily) = state.visible_demand(cx) else {
                            state.admission = Admission::Hidden;
                            state.waiting_since = None;
                            return None;
                        };
                        let mut selection = state.selection.clone();
                        selection.daily = daily;
                        Some((
                            state.wanted.clone(),
                            selection,
                            state.read.clone(),
                            state.cancellation.clone(),
                        ))
                    })
                }) else {
                    continue;
                };
                let began = executor.now();
                let daily = selection.daily;
                let result = cx
                    .background_spawn(
                        async move { with_read_cancellation(worker, || read(&selection)) },
                    )
                    .await;
                let elapsed = executor.now().saturating_duration_since(began);
                cx.update(|cx| {
                    let _ = entry.update(cx, |state, cx| {
                        state.finish(started, daily, elapsed, result, cx)
                    });
                });
            }
        })
        .detach();
    }
}

/// A retained value is accompanied by the reason its last refresh did not succeed.
#[derive(Default)]
pub(crate) struct Publication {
    pub data: LoadState<Series>,
    pub refresh_error: Option<ReadFail>,
}

/// Each mounted face owns its demand. A visible number does not need a minimized peer's line.
pub(super) struct Demand {
    host: Option<(AnyWindowHandle, WeakEntity<crate::Backend>)>,
    pub(super) daily: bool,
}

/// A hidden request can resume on the same generation without polling the database.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Idle,
    Queued,
    Hidden,
}

/// Subscribe to this entity for completion. Each selection holds at most one queue position.
pub(crate) struct ReportRead {
    selection: Selection,
    wanted: Generations,
    newest: Instant,
    result: Publication,
    retry: BusyRetryBudget,
    cancellation: ReadCancellation,
    next_start: Option<Instant>,
    waiting_since: Option<Instant>,
    timer: Option<Task<()>>,
    admission: Admission,
    viewers: Vec<Weak<Demand>>,
    read: Query,
}

impl Drop for ReportRead {
    /// Dropping a GPUI task alone cannot interrupt SQLite after the reader acquired a permit.
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

impl ReportRead {
    /// Keep a completed figure after the last visible subscriber goes away. An error
    /// without a usable amount does not displace a useful result from the history.
    fn retire(&mut self, cx: &mut App) {
        if self.result.data.data().is_none() {
            return;
        }
        let reads = cx.default_global::<Reads>();
        if reads.idle.len() == IDLE_CAPACITY {
            reads.idle.pop_front();
        }
        reads.idle.push_back(Saved {
            selection: self.selection.clone(),
            result: std::mem::take(&mut self.result),
            next_start: self.next_start,
        });
    }

    /// Request a whole period once, even when the tiles show different metrics.
    pub(crate) fn request(key: &ReportKey, cx: &mut App) -> Entity<Self> {
        Self::request_with(key, cx, report::read)
    }

    /// The test executor can supply a counted read without opening the configured replica.
    fn request_with(
        key: &ReportKey,
        cx: &mut App,
        read: impl Fn(&Selection) -> ReadResult<Series> + Send + Sync + 'static,
    ) -> Entity<Self> {
        if let Some(entry) = cx.try_global::<Reads>().and_then(|index| {
            index
                .entries
                .iter()
                .filter_map(WeakEntity::upgrade)
                .find(|entry| entry.read(cx).selection == key.selection)
        }) {
            entry.update(cx, |state, cx| {
                if key.observed_at < state.newest
                    || key.generations.reports < state.wanted.reports
                    || key.generations.valuation < state.wanted.valuation
                {
                    return;
                }
                state.newest = key.observed_at;
                if state.wanted == key.generations && state.admission != Admission::Hidden {
                    return;
                }
                state.wanted.clone_from(&key.generations);
                state.retry = BusyRetryBudget::default();
                if state.admission != Admission::Queued {
                    state.read = Arc::new(read);
                    state.schedule(Duration::ZERO, cx);
                    // Other subscribers may also need to track the new generation.
                    cx.notify();
                }
            });
            return entry;
        }

        let saved = cx.default_global::<Reads>().take(&key.selection);
        let entry = cx.new(|cx| {
            cx.on_release(Self::retire).detach();
            let (result, next_start) = saved
                .map(|old| (old.result, old.next_start))
                .unwrap_or_default();
            let mut state = Self {
                selection: key.selection.clone(),
                wanted: key.generations.clone(),
                newest: key.observed_at,
                result,
                retry: BusyRetryBudget::default(),
                cancellation: ReadCancellation::new(),
                next_start,
                waiting_since: None,
                timer: None,
                admission: Admission::Idle,
                viewers: Vec::new(),
                read: Arc::new(read),
            };
            state.schedule(Duration::ZERO, cx);
            state
        });
        let index = cx.default_global::<Reads>();
        index.entries.retain(|entry| entry.upgrade().is_some());
        index.entries.push(entry.downgrade());
        entry
    }

    /// Ask for missing days when a line joins a settled number-only read.
    pub(super) fn watch(
        &mut self,
        host: Option<(AnyWindowHandle, WeakEntity<crate::Backend>)>,
        daily: bool,
        cx: &mut Context<Self>,
    ) -> Rc<Demand> {
        self.viewers.retain(|viewer| viewer.strong_count() != 0);
        let demand = Rc::new(Demand { host, daily });
        self.viewers.push(Rc::downgrade(&demand));
        if daily && !self.refreshing() && self.result.data.data().is_some_and(|s| s.days.is_empty())
        {
            self.schedule(Duration::ZERO, cx);
            cx.notify();
        }
        demand
    }

    /// A timer can wake after the host stops receiving frames. Check at admission too.
    /// A direct request without a mounted viewer only needs the period total.
    fn visible_demand(&self, cx: &mut App) -> Option<bool> {
        let mut viewers = self.viewers.iter().filter_map(Weak::upgrade).peekable();
        if viewers.peek().is_none() {
            return Some(false);
        }
        let mut demand = None;
        for viewer in viewers {
            if viewer.host.as_ref().is_none_or(|(host, backend)| {
                host.update(cx, |_, w, c| {
                    backend
                        .upgrade()
                        .is_some_and(|b| !super::hidden(w, b.read(c), c))
                })
                .unwrap_or(false)
            }) {
                if viewer.daily {
                    return Some(true);
                }
                demand = Some(false);
            }
        }
        demand
    }

    /// Coalesce writer changes at the earliest allowed start. The next interval is
    /// measured from completion, so a long scan can never turn into a continuous one.
    fn schedule(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        let now = executor.now();
        self.waiting_since.get_or_insert(now);
        let wait = self
            .next_start
            .map_or(delay, |at| delay.max(at.saturating_duration_since(now)));
        if wait.is_zero() {
            self.enqueue(cx);
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            executor.timer(wait).await;
            cx.update(|cx| {
                let _ = this.update(cx, Self::enqueue);
            });
        }));
    }

    /// Admit zero-delay requests together before the drain runs on the foreground executor.
    fn enqueue(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.admission = Admission::Queued;
        let entry = cx.weak_entity();
        let now = cx.background_executor().now();
        cx.default_global::<Reads>().enqueue(self, entry, now);
        Reads::start(cx);
    }

    /// Publish the previous good value with its error until the newest demand succeeds.
    /// Contention has a short retry budget followed by periodic recovery on a quiet database.
    fn finish(
        &mut self,
        started: Generations,
        daily: bool,
        elapsed: Duration,
        result: ReadResult<Series>,
        cx: &mut Context<Self>,
    ) {
        self.admission = Admission::Idle;
        self.waiting_since = None;
        let pause = elapsed
            .saturating_mul(10)
            .clamp(GENERATION_QUERY_INTERVAL, MAX_PAUSE);
        self.next_start = Some(cx.background_executor().now() + pause);
        let missing_line = !daily && result.is_ok() && self.visible_demand(cx) == Some(true);
        let retry = if self.wanted != started || missing_line || self.retry.claim_for(&result) {
            Some(Duration::ZERO)
        } else if result.as_ref().is_err_and(|e| {
            matches!(e, ReadFail::NotReady)
                || matches!(e.kind(), Some(FailKind::Busy | FailKind::Exhausted))
        }) {
            Some(SLOW_RETRY)
        } else {
            None
        };
        self.result.refresh_error = result.as_ref().err().cloned();
        self.result.data.begin();
        self.result.data.apply_or_keep(result, true);
        if let Some(delay) = retry {
            self.schedule(delay, cx);
        }
        cx.notify();
    }

    /// A late line subscriber joins a pending read instead of creating a second queue entry.
    pub(crate) fn refreshing(&self) -> bool {
        self.admission == Admission::Queued || self.timer.is_some()
    }

    /// Keep the detail line stable during an ordinary refresh. The shared tile clock
    /// checks this even when no additional writer event reaches the pending request.
    pub(super) fn delayed(&self, now: Instant) -> bool {
        self.waiting_since
            .is_some_and(|start| now.saturating_duration_since(start) > GENERATION_QUERY_INTERVAL)
    }

    /// Never present the previous selection's money while a new request is pending.
    pub(crate) fn result(&self, current: &ReportKey) -> Option<&Publication> {
        if self.selection != current.selection {
            return None;
        }
        Some(&self.result)
    }
}

#[cfg(test)]
mod tests;
