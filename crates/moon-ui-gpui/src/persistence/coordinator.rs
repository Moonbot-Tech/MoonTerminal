//! Serial background persistence for immutable snapshots of live workspace state.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use moon_core::config::presets::{PresetId, PresetState};
use moon_core::config::{
    ConfigSnapshot, CoreUpdateHistory, DetectViewFile, TabBadgeSettings, WindowLayout,
};
use moon_core::figures::FigureSnapshot;

use crate::persistence::auto_dock_persist::StoredAutoDock;
use crate::persistence::chart_persist::ChartTabSpec;
use crate::persistence::dock_persist::DockMap;
use crate::persistence::preset_commit::{Commit, Desktop};
use crate::window::detached::DetachedSpec;

#[cfg(test)]
mod tests;

pub(crate) mod firetest;

/// Immutable values written by one serial persistence request.
#[derive(Clone)]
pub(crate) struct PersistenceSnapshot {
    /// Complete `layout.toml` authority when layout state was dirty.
    layout: Option<WindowLayout>,
    /// Complete paired Classic dock and detached-window authority when either side was dirty.
    classic: Option<(DockMap, Vec<DetachedSpec>)>,
    /// Complete shared Auto topology when its persistence authority was dirty.
    auto: Option<StoredAutoDock>,
    /// Complete detection display authority when a popup control changed.
    detects: Option<DetectViewFile>,
    /// Complete preset snapshot, including frozen personal baselines.
    presets: Option<PresetState>,
    /// A failed selection write can delay its docks only until the next live flush.
    after_switch: bool,
    /// Also true for the last switch out, whose journal no longer has a claim.
    desktop: bool,
    /// Chart specifications captured before any later tab edits.
    charts: Option<Vec<ChartTabSpec>>,
    /// Local drawings, including unknown types retained from newer builds.
    figures: Option<FigureSnapshot>,
    /// Tab display preferences and read watermarks.
    badges: Option<TabBadgeSettings>,
    /// A snapshot of the session-owned core update history.
    updates: Option<CoreUpdateHistory>,
    /// Validated config, normalized on the application thread before capture.
    config: Option<ConfigSnapshot>,
}

impl PersistenceSnapshot {
    /// Build an empty request that performs no file writes.
    ///
    /// Returns:
    ///     A snapshot with no persistence class selected.
    pub(crate) fn empty() -> Self {
        Self {
            layout: None,
            classic: None,
            auto: None,
            detects: None,
            presets: None,
            after_switch: false,
            desktop: false,
            charts: None,
            figures: None,
            badges: None,
            updates: None,
            config: None,
        }
    }

    /// Attach the latest complete layout authority.
    ///
    /// Args:
    ///     layout: Immutable layout value captured on the application thread.
    ///
    /// Returns:
    ///     This snapshot with layout persistence selected.
    pub(crate) fn with_layout(mut self, layout: WindowLayout) -> Self {
        self.layout = Some(layout);
        self
    }

    /// Attach the latest complete paired Classic authority.
    ///
    /// Args:
    ///     docks: Complete Classic dock topology and panel payload map.
    ///     detached: Complete Classic detached-panel ownership list.
    ///
    /// Returns:
    ///     This snapshot with joint Classic persistence selected.
    pub(crate) fn with_classic(mut self, docks: DockMap, detached: Vec<DetachedSpec>) -> Self {
        self.classic = Some((docks, detached));
        self
    }

    /// Attach the latest complete shared Auto dock topology.
    ///
    /// Args:
    ///     topology: Normalized topology-only authority accepted by Backend.
    ///
    /// Returns:
    ///     This snapshot with Auto topology persistence selected.
    pub(crate) fn with_auto(mut self, topology: StoredAutoDock) -> Self {
        self.auto = Some(topology);
        self
    }

    /// Preserve the original Auto file byte-for-byte unless a write is owed at shutdown.
    pub(crate) fn with_quit_auto(
        self,
        topology: Option<&StoredAutoDock>,
        writable: bool,
        dirty: bool,
        pending: bool,
    ) -> Self {
        if let Some(topology) = topology.filter(|_| writable && (dirty || pending)) {
            self.with_auto(topology.clone())
        } else {
            self
        }
    }

    /// Attach the complete detection display authority for the serial settings writer.
    pub(crate) fn with_detects(mut self, detects: DetectViewFile) -> Self {
        self.detects = Some(detects);
        self
    }

    /// Queue the selection together with the live stores changed by its application.
    pub(crate) fn with_presets(mut self, presets: PresetState) -> Self {
        self.presets = Some(presets);
        self
    }

    /// Link the pending native pair to its journal, including a retry after the last exit.
    pub(crate) fn with_desktop(mut self, dirty: bool) -> Self {
        self.desktop = dirty;
        self
    }

    /// A shutdown can overtake the acknowledgement of a switch. Its complete graph still
    /// belongs together even if the UI has already cleared the dirty bit.
    fn stages_desktop(&self) -> bool {
        self.desktop
            || (self.classic.is_some()
                && self.charts.is_some()
                && self.presets.as_ref().is_some_and(Desktop::managed))
    }

    /// Mark only the snapshot carrying a newly published selection, never its retry.
    pub(crate) fn after_switch(mut self, switched: bool) -> Self {
        self.after_switch = switched;
        self
    }

    /// Capture chart specifications without JSON serialization on the UI thread.
    pub(crate) fn with_charts(mut self, charts: Vec<ChartTabSpec>) -> Self {
        self.charts = Some(charts);
        self
    }

    /// Attach the current local drawing snapshot.
    pub(crate) fn with_figures(mut self, figures: FigureSnapshot) -> Self {
        self.figures = Some(figures);
        self
    }

    /// Attach current tab preferences and read watermarks.
    pub(crate) fn with_badges(mut self, badges: TabBadgeSettings) -> Self {
        self.badges = Some(badges);
        self
    }

    /// Attach the bounded update history without adding a second mutable authority.
    pub(crate) fn with_updates(mut self, updates: CoreUpdateHistory) -> Self {
        self.updates = Some(updates);
        self
    }

    /// Attach config only after UID normalization reached the live authority.
    pub(crate) fn with_config(mut self, config: ConfigSnapshot) -> Self {
        self.config = Some(config);
        self
    }

    /// Return whether this request contains no selected persistence class.
    ///
    /// Returns:
    ///     `true` when dispatching the snapshot would perform no work.
    pub(crate) fn is_empty(&self) -> bool {
        self.layout.is_none()
            && self.classic.is_none()
            && self.auto.is_none()
            && self.detects.is_none()
            && self.presets.is_none()
            && self.charts.is_none()
            && self.figures.is_none()
            && self.badges.is_none()
            && self.updates.is_none()
            && self.config.is_none()
    }

    /// Describe the persistence classes selected by this snapshot.
    ///
    /// Returns:
    ///     Class mask copied into the eventual acknowledgement.
    fn classes(&self) -> PersistenceClasses {
        PersistenceClasses {
            desktop: self.stages_desktop(),
            layout: self.layout.is_some(),
            classic: self.classic.is_some(),
            auto: self.auto.is_some(),
            detects: self.detects.is_some(),
            presets: self.presets.is_some(),
            charts: self.charts.is_some(),
            figures: self.figures.is_some(),
            badges: self.badges.is_some(),
            updates: self.updates.is_some(),
            config: self.config.is_some(),
        }
    }

    /// Retain only classes selected by a failed acknowledgement.
    ///
    /// Args:
    ///     classes: Failed class mask returned by the worker.
    ///
    /// Returns:
    ///     Snapshot containing exactly the authorities that still need a quit-only retry.
    fn retain_classes(mut self, classes: PersistenceClasses) -> Self {
        self.desktop = classes.desktop;
        if !classes.layout {
            self.layout = None;
        }
        if !classes.classic {
            self.classic = None;
        }
        if !classes.auto {
            self.auto = None;
        }
        if !classes.presets {
            self.presets = None;
        }
        if !classes.detects {
            self.detects = None;
        }
        if !classes.charts {
            self.charts = None;
        }
        if !classes.figures {
            self.figures = None;
        }
        if !classes.badges {
            self.badges = None;
        }
        if !classes.updates {
            self.updates = None;
        }
        if !classes.config {
            self.config = None;
        }
        self
    }
}

/// Persistence classes carried by a request or acknowledgement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PersistenceClasses {
    pub(crate) desktop: bool,
    /// Whether `layout.toml` belongs to the request.
    pub(crate) layout: bool,
    /// Whether the paired Classic state belongs to the request.
    pub(crate) classic: bool,
    /// Whether the shared Auto topology belongs to the request.
    pub(crate) auto: bool,
    /// Whether detection display preferences belong to the request.
    pub(crate) detects: bool,
    /// Whether a preset snapshot belongs to the request.
    pub(crate) presets: bool,
    /// Whether chart specifications belong to the request.
    pub(crate) charts: bool,
    /// Whether local drawings belong to the request.
    pub(crate) figures: bool,
    /// Whether tab preferences and watermarks belong to the request.
    pub(crate) badges: bool,
    /// Whether core update history belongs to the request.
    pub(crate) updates: bool,
    /// Whether automatic configuration persistence belongs to the request.
    pub(crate) config: bool,
}

/// Result of one serial persistence request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PersistenceAck {
    /// Classes selected by the immutable request.
    pub(crate) classes: PersistenceClasses,
    /// Whether every selected class finished successfully.
    pub(crate) succeeded: PersistenceClasses,
    /// The retry must bring along dirty charts even inside their longer autosave interval.
    pub(crate) retry_install: bool,
}

impl PersistenceAck {
    /// Return the failed subset of the request for dirty-state restoration.
    ///
    /// Returns:
    ///     Selected classes whose background writer reported failure.
    pub(crate) fn failed(self) -> PersistenceClasses {
        PersistenceClasses {
            desktop: self.classes.desktop && !self.succeeded.desktop,
            layout: self.classes.layout && !self.succeeded.layout,
            classic: self.classes.classic && !self.succeeded.classic,
            auto: self.classes.auto && !self.succeeded.auto,
            presets: self.classes.presets && !self.succeeded.presets,
            detects: self.classes.detects && !self.succeeded.detects,
            charts: self.classes.charts && !self.succeeded.charts,
            figures: self.classes.figures && !self.succeeded.figures,
            badges: self.classes.badges && !self.succeeded.badges,
            updates: self.classes.updates && !self.succeeded.updates,
            config: self.classes.config && !self.succeeded.config,
        }
    }
}

/// Blocking persistence implementation owned exclusively by the worker thread.
trait PersistenceSink: Send + 'static {
    /// Never acknowledge just one member of a desktop.
    fn save_desktop(
        &mut self,
        state: &PresetState,
        desktop: &Desktop,
        charts: &[ChartTabSpec],
    ) -> bool;

    /// Persist one complete layout snapshot.
    ///
    /// Args:
    ///     layout: Immutable layout authority captured by the application thread.
    ///
    /// Returns:
    ///     `true` only when the durable write succeeds.
    fn save_layout(&mut self, layout: &WindowLayout) -> bool;

    /// Persist one complete paired Classic snapshot.
    ///
    /// Args:
    ///     docks: Complete Classic dock topology and panel payload map.
    ///     detached: Complete Classic detached-panel ownership list.
    ///
    /// Returns:
    ///     `true` only when the journaled two-file commit succeeds.
    fn save_classic(&mut self, docks: &DockMap, detached: &[DetachedSpec]) -> bool;

    /// Persist one complete shared Auto topology.
    ///
    /// Args:
    ///     topology: Normalized topology-only authority captured by the application thread.
    ///
    /// Returns:
    ///     `true` only when the atomic write succeeds.
    fn save_auto(&mut self, topology: &StoredAutoDock) -> bool;

    /// Persist selection and memory atomically on the worker.
    fn save_presets(&mut self, presets: &PresetState) -> bool;

    /// Persist complete detection display preferences; false retains the authority for retry.
    fn save_detects(&mut self, detects: &DetectViewFile) -> bool;

    /// Persist the complete captured chart specification list.
    fn save_charts(&mut self, charts: &[ChartTabSpec]) -> bool;

    /// Persist local drawings without borrowing the live UI store.
    fn save_figures(&mut self, figures: &FigureSnapshot) -> bool;

    /// Persist tab preferences and read watermarks.
    fn save_badges(&mut self, badges: &TabBadgeSettings) -> bool;

    /// Persist a captured session update-history ring.
    fn save_updates(&mut self, updates: &CoreUpdateHistory) -> bool;

    /// Persist the complete normalized config using its existing multi-file contract.
    fn save_config(&mut self, config: &ConfigSnapshot) -> bool;
}

/// Production sink that performs the existing atomic file writes.
struct FilePersistenceSink;

impl PersistenceSink for FilePersistenceSink {
    /// The five file classes share one recovery marker on this worker.
    fn save_desktop(
        &mut self,
        state: &PresetState,
        desktop: &Desktop,
        charts: &[ChartTabSpec],
    ) -> bool {
        if let Err(error) = super::preset_commit::save_desktop(state, desktop, charts) {
            log::warn!("could not save preset desktop: {error:#}");
            return false;
        }
        true
    }

    /// Write the preset store through its atomic writer.
    fn save_presets(&mut self, presets: &PresetState) -> bool {
        super::preset_commit::ready_for_write() && presets.save()
    }

    /// Persist `layout.toml` through the canonical layout writer.
    ///
    /// Args:
    ///     layout: Immutable layout authority captured by the application thread.
    ///
    /// Returns:
    ///     `true` only when the atomic layout write succeeds.
    fn save_layout(&mut self, layout: &WindowLayout) -> bool {
        super::preset_commit::ready_for_write() && layout.save()
    }

    /// Persist Classic dock and detached ownership through their joint journal.
    ///
    /// Args:
    ///     docks: Complete Classic dock topology and panel payload map.
    ///     detached: Complete Classic detached-panel ownership list.
    ///
    /// Returns:
    ///     `true` only when the joint commit succeeds.
    fn save_classic(&mut self, docks: &DockMap, detached: &[DetachedSpec]) -> bool {
        super::window_state_persist::save_all(docks, detached)
    }

    /// Persist `auto_dock.json` through its canonical atomic writer.
    fn save_auto(&mut self, topology: &StoredAutoDock) -> bool {
        super::preset_commit::ready_for_write() && super::auto_dock_persist::save(topology)
    }

    /// Use the canonical atomic writer on the existing serial persistence thread.
    fn save_detects(&mut self, detects: &DetectViewFile) -> bool {
        super::preset_commit::ready_for_write() && detects.save()
    }

    /// Serialize and atomically write chart specifications on this worker.
    fn save_charts(&mut self, charts: &[ChartTabSpec]) -> bool {
        if moon_core::config::is_sealed(&moon_core::config::paths::charts_path())
            && moon_core::config::is_sealed(&moon_core::config::paths::chart_hosts_path())
        {
            return true;
        }
        super::preset_commit::ready_for_write() && super::chart_persist::save_writable(charts)
    }

    /// Serialize and atomically write captured local drawings on this worker.
    fn save_figures(&mut self, figures: &FigureSnapshot) -> bool {
        figures.save()
    }

    /// Keep badge write failures visible to the live retry loop.
    fn save_badges(&mut self, badges: &TabBadgeSettings) -> bool {
        badges.save()
    }

    /// Keep update-history failures pending without blocking later classes.
    fn save_updates(&mut self, updates: &CoreUpdateHistory) -> bool {
        if let Err(error) = updates.save() {
            log::warn!("core update history save failed: {error}");
            false
        } else {
            true
        }
    }

    /// Preserve config failure reporting so the latest live authority is retried.
    fn save_config(&mut self, config: &ConfigSnapshot) -> bool {
        if let Err(error) = config.save() {
            log::warn!("config autosave failed: {error}");
            false
        } else {
            true
        }
    }
}

/// The committed journal can precede the corresponding live dock writes by several frames.
/// Preserve its recovery instructions through intervening draft saves and rapid successive edits.
#[derive(Default)]
struct PendingInstalls {
    manual: std::collections::BTreeMap<String, PresetId>,
    auto: Option<PresetId>,
}

impl PendingInstalls {
    /// Only selections still awaiting installation have to survive a restart.
    fn capture(&mut self, journal: &PresetState) {
        self.auto = journal
            .pending_auto_apply
            .then(|| journal.active_auto.clone());
        self.manual = journal
            .groups
            .iter()
            .filter(|(_, g)| g.pending_manual_apply)
            .map(|(name, g)| (name.clone(), g.active_manual.clone()))
            .collect();
    }

    /// Never replay an older choice over an explicit subsequent switch.
    fn protect(&self, journal: &mut PresetState) {
        journal.pending_auto_apply |= self.auto.as_ref() == Some(&journal.active_auto);
        for (group, id) in &self.manual {
            if let Some(g) = journal.groups.get_mut(group) {
                g.pending_manual_apply |= g.active_manual == *id;
            }
        }
    }

    /// A selection already on disk may drop its recovery bit only after its live files succeed.
    fn persist(
        &mut self,
        sink: &mut dyn PersistenceSink,
        mut snapshot: PersistenceSnapshot,
    ) -> PersistenceAck {
        if snapshot.stages_desktop() {
            return self.persist_desktop(sink, snapshot);
        }
        let installed = snapshot.presets.as_ref().is_some_and(|journal| {
            (self.auto.as_ref() == Some(&journal.active_auto) && !journal.pending_auto_apply)
                || self.manual.iter().any(|(group, id)| {
                    journal
                        .groups
                        .get(group)
                        .is_some_and(|g| g.active_manual == *id && !g.pending_manual_apply)
                })
        });
        if installed && let Some(mut state) = snapshot.presets.take() {
            let mut ack = persist_snapshot(sink, &snapshot);
            let failed = ack.failed();
            let retry =
                failed.classic || failed.auto || failed.charts || failed.layout || failed.detects;
            if retry {
                self.protect(&mut state);
            }
            ack.classes.presets = true;
            let written = sink.save_presets(&state);
            // This journal still requests installation. The retry must clear that bit before
            // the next manual movement can safely survive a restart.
            ack.succeeded.presets = written && !retry;
            ack.retry_install = !ack.succeeded.presets;
            if written {
                self.capture(&state);
            }
            return ack;
        }
        let ack = persist_snapshot(sink, &snapshot);
        if ack.succeeded.presets
            && let Some(state) = &snapshot.presets
        {
            self.capture(state);
        }
        ack
    }

    /// The selection, its windows and its controls form one transaction. Other stores such
    /// as drawings are independent, including during a final retry on quit.
    fn persist_desktop(
        &mut self,
        sink: &mut dyn PersistenceSink,
        mut snapshot: PersistenceSnapshot,
    ) -> PersistenceAck {
        let classes = snapshot.classes();
        let parts = (
            snapshot.presets.take(),
            snapshot.classic.take(),
            snapshot.charts.take(),
        );
        let auto = snapshot.auto.take();
        let layout = snapshot.layout.take().map(Box::new);
        let detects = snapshot.detects.take();
        snapshot.desktop = false;
        let mut ack = persist_snapshot(sink, &snapshot);
        ack.classes = classes;
        ack.retry_install = true;
        let (Some(journal), Some((docks, detached)), Some(charts)) = parts else {
            log::warn!("incomplete preset desktop snapshot");
            return ack;
        };
        if sink.save_desktop(
            &journal,
            &Desktop {
                docks,
                detached,
                auto,
                layout,
                detects,
            },
            &charts,
        ) {
            self.capture(&journal);
            ack.succeeded.desktop = true;
            ack.succeeded.presets = true;
            ack.retry_install = false;
            ack.succeeded.layout = classes.layout;
            ack.succeeded.detects = classes.detects;
            ack.succeeded.classic = true;
            ack.succeeded.charts = true;
            ack.succeeded.auto = classes.auto;
        }
        ack
    }
}

/// Commands consumed in order by the single persistence worker.
enum WorkerCommand {
    /// Recovery may install before the worker sees its first ordinary snapshot.
    Resume(PendingInstalls),
    /// Drafts use the same serial lane as ordinary snapshots without the debounce interval.
    Draft(DraftSlot, Arc<AtomicBool>),
    /// Deliberate saves acknowledge the editor independently of the debounced snapshot.
    Commit(Arc<Commit>, CommitNotice, Sender<bool>),
    /// A sibling that moved during a commit keeps its own latest Classic layout.
    ReleaseFollowers(Vec<String>),
    /// Retry rollback once for all catalogue actions refused while the writer is busy.
    SettlePreset(Arc<AtomicBool>),
    /// A synchronous migration may not race an earlier draft write.
    Drain(Sender<()>),
    /// Ordinary debounced work whose acknowledgement is polled by the live loop.
    Persist(PersistenceSnapshot),
    /// Final full snapshot followed by worker termination and a synchronous acknowledgement.
    Shutdown(
        PersistenceSnapshot,
        Sender<(PersistenceAck, PendingInstalls)>,
    ),
}

/// Until the worker takes the draft a newer turn can replace it without growing the queue.
type DraftSlot = Arc<Mutex<Option<Box<PersistenceSnapshot>>>>;

/// Wake the editor directly from the writer. Closing either side cannot strand a waiting task.
#[derive(Default)]
struct Delivery {
    saved: Option<bool>,
    waiter: Option<std::task::Waker>,
}

/// The single sender also reports failure on worker shutdown or a failed enqueue.
struct CommitNotice(Arc<Mutex<Delivery>>);

impl CommitNotice {
    /// Store the result under the same lock used to register the waiting task.
    fn finish(&self, saved: bool) {
        let mut delivery = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        delivery.saved.get_or_insert(saved);
        let waiter = delivery.waiter.take();
        drop(delivery);
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}

impl Drop for CommitNotice {
    /// The receiver must also finish if a worker fails before publishing its result.
    fn drop(&mut self) {
        self.finish(false);
    }
}

/// Minimum spacing between two live snapshot dispatches: a drag or resize dirties the layout every
/// tick, and each dispatch clones every authority.
pub(crate) const DOCK_DISPATCH_INTERVAL: Duration = Duration::from_millis(500);

/// Frequent chart edits retain the existing one-second autosave limit.
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(1);

/// Whether a snapshot may be dispatched at `now`, given when the previous one was accepted.
pub(crate) fn dock_dispatch_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= DOCK_DISPATCH_INTERVAL)
}

/// One serial standard-thread worker with at most one debounced request in flight.
pub(crate) struct PersistenceCoordinator {
    draft: Option<DraftSlot>,
    draft_failed: Arc<AtomicBool>,
    settling_preset: Arc<AtomicBool>,
    /// A quit before the UI receives the result must not write the pre-commit selection.
    committing: Option<(Arc<Commit>, Receiver<bool>)>,
    pub(crate) draft_scheduled: bool,
    commands: Option<Sender<WorkerCommand>>,
    acknowledgements: Receiver<PersistenceAck>,
    worker: Option<JoinHandle<()>>,
    in_flight: Option<PersistenceClasses>,
    /// When the last debounced snapshot was accepted, for [`DOCK_DISPATCH_INTERVAL`].
    last_dispatch: Option<Instant>,
    /// Last autosave attempt, independent of layout traffic; invalid snapshots are also rate-limited.
    last_autosave: Option<Instant>,
    /// Independent sink used only if the worker cannot perform the final quit snapshot.
    fallback: Box<dyn PersistenceSink>,
}

impl PersistenceCoordinator {
    /// Start the production persistence worker.
    ///
    /// Returns:
    ///     Coordinator used exclusively by the GPUI application thread.
    pub(crate) fn start() -> Self {
        Self::with_sinks(Box::new(FilePersistenceSink), Box::new(FilePersistenceSink))
    }

    /// Seed the serial lane with the durable choices before opening any group windows.
    pub(crate) fn resume_installs(&self, journal: &PresetState) {
        let mut pending = PendingInstalls::default();
        pending.capture(journal);
        if (pending.auto.is_some() || !pending.manual.is_empty())
            && let Some(commands) = &self.commands
        {
            let _ = commands.send(WorkerCommand::Resume(pending));
        }
    }

    /// Start one named worker around an injected blocking sink.
    ///
    /// Args:
    ///     sink: File or test implementation that performs serial writes.
    ///
    /// Returns:
    ///     Coordinator whose dispatch side never executes sink I/O.
    fn with_sinks(mut sink: Box<dyn PersistenceSink>, fallback: Box<dyn PersistenceSink>) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (ack_tx, ack_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("moon-persistence".to_string())
            .spawn(move || {
                let mut pending = PendingInstalls::default();
                while let Ok(command) = command_rx.recv() {
                    match command {
                        WorkerCommand::Resume(recovered) => pending = recovered,
                        WorkerCommand::Draft(slot, failed) => {
                            let next = slot
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            if let Some(mut snapshot) = next {
                                if let Some(journal) = snapshot.presets.as_mut() {
                                    pending.protect(journal);
                                }
                                let written =
                                    pending.persist(&mut *sink, *snapshot).succeeded.presets;
                                failed.store(!written, Ordering::Release);
                            }
                        }
                        WorkerCommand::Commit(mut commit, reply, shutdown) => {
                            if pending.auto.is_some() || !pending.manual.is_empty() {
                                let frozen = Arc::make_mut(&mut commit);
                                pending.protect(&mut frozen.journal);
                                pending.protect(Arc::make_mut(&mut frozen.base));
                            }
                            let result = commit.write();
                            if let Err(error) = &result {
                                log::warn!("could not commit preset: {error:#}");
                            } else {
                                pending.capture(&commit.journal);
                            }
                            let _ = shutdown.send(result.is_ok());
                            reply.finish(result.is_ok());
                        }
                        WorkerCommand::ReleaseFollowers(groups) => {
                            for group in groups {
                                pending.manual.remove(&group);
                            }
                        }
                        WorkerCommand::SettlePreset(pending) => {
                            super::preset_commit::ready_for_write();
                            pending.store(false, Ordering::Release);
                        }
                        WorkerCommand::Drain(done) => {
                            let _ = done.send(());
                        }
                        WorkerCommand::Persist(snapshot) => {
                            let acknowledgement = pending.persist(&mut *sink, snapshot);
                            if ack_tx.send(acknowledgement).is_err() {
                                break;
                            }
                        }
                        WorkerCommand::Shutdown(snapshot, final_ack_tx) => {
                            let acknowledgement = pending.persist(&mut *sink, snapshot);
                            let _ = final_ack_tx.send((acknowledgement, pending));
                            break;
                        }
                    }
                }
            });
        if let Err(error) = &worker {
            log::warn!("could not start persistence worker: {error}");
        }
        let worker = worker.ok();
        Self {
            draft: None,
            draft_failed: Arc::default(),
            settling_preset: Arc::default(),
            committing: None,
            draft_scheduled: false,
            commands: worker.as_ref().map(|_| command_tx),
            acknowledgements: ack_rx,
            worker,
            in_flight: None,
            last_dispatch: None,
            last_autosave: None,
            fallback,
        }
    }

    /// A pending save owns the journal and chart destinations until publication.
    pub(crate) fn committing(&self) -> bool {
        self.committing.is_some()
    }

    /// The writer can reassign an occupied number without changing the editable draft.
    /// Reserve that new address until its chart list reaches the live profile.
    pub(crate) fn pending_copy_numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.committing.iter().flat_map(|(commit, _)| {
            commit
                .charts
                .iter()
                .flatten()
                .skip(commit.first_copy)
                .map(|spec| spec.num)
        })
    }

    /// Refuse delete, undo and import until the writer settles the marker. Only a fresh
    /// user action can retry the operation against the recovered catalogue.
    pub(crate) fn catalogue_ready(&self) -> bool {
        if self.committing() || self.settling_preset.load(Ordering::Acquire) {
            return false;
        }
        if !super::preset_commit::unresolved() {
            return true;
        }
        if let Some(commands) = &self.commands {
            self.settling_preset.store(true, Ordering::Release);
            if commands
                .send(WorkerCommand::SettlePreset(self.settling_preset.clone()))
                .is_err()
            {
                self.settling_preset.store(false, Ordering::Release);
            }
        }
        false
    }

    /// Queue the most recent immutable edit behind all preceding profile writes.
    #[cfg(test)]
    pub(crate) fn queue_draft(&mut self, snapshot: PresetState) -> bool {
        self.queue_snapshot(PersistenceSnapshot::empty().with_presets(snapshot))
    }

    /// Never coalesce a newer draft across a desktop switch without the matching live files.
    pub(crate) fn queue_live_draft(&mut self, b: &crate::Backend) -> bool {
        let mut snapshot = PersistenceSnapshot::empty().with_presets(b.presets.clone());
        if b.preset_windows.files_dirty || self.has_pending_desktop() {
            let desktop = Desktop::capture(b);
            snapshot.layout = desktop.layout.map(|layout| *layout);
            snapshot.detects = desktop.detects;
            snapshot = snapshot
                .with_classic(desktop.docks, desktop.detached)
                .with_charts(b.chart_specs.clone())
                .with_desktop(true);
            snapshot = snapshot.with_quit_auto(
                b.auto_dock_topology.as_ref(),
                b.auto_dock_automatic_persistence_allowed,
                b.auto_dock_dirty,
                self.has_pending_auto(),
            );
        }
        self.queue_snapshot(snapshot)
    }

    /// Coalesce only immutable images which have not yet started to write.
    fn queue_snapshot(&mut self, snapshot: PersistenceSnapshot) -> bool {
        if self.committing() {
            return false;
        }
        if let Some(slot) = &self.draft {
            let mut value = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if value.is_some() {
                *value = Some(Box::new(snapshot));
                return true;
            }
        }
        let slot = Arc::new(Mutex::new(Some(Box::new(snapshot))));
        let sent = self.commands.as_ref().is_some_and(|commands| {
            commands
                .send(WorkerCommand::Draft(
                    slot.clone(),
                    self.draft_failed.clone(),
                ))
                .is_ok()
        });
        self.draft = sent.then_some(slot);
        sent
    }

    /// Retry the latest full authority after an unavailable draft write.
    pub(crate) fn take_draft_failure(&self) -> bool {
        self.draft_failed.swap(false, Ordering::AcqRel)
    }

    /// The UI awaits this dedicated result without holding an entity or blocking an input frame.
    pub(crate) fn commit(
        &mut self,
        commit: Arc<Commit>,
    ) -> Option<impl Future<Output = bool> + use<>> {
        if self.committing() {
            return None;
        }
        let result = Arc::new(Mutex::new(Delivery::default()));
        let reply = CommitNotice(result.clone());
        let (shutdown, status) = mpsc::channel();
        self.commands
            .as_ref()?
            .send(WorkerCommand::Commit(commit.clone(), reply, shutdown))
            .ok()?;
        self.committing = Some((commit, status));
        self.draft = None;
        Some(std::future::poll_fn(move |cx| {
            let mut delivery = result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(saved) = delivery.saved {
                std::task::Poll::Ready(saved)
            } else {
                delivery.waiter = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        }))
    }

    /// Release before the next queued draft can rearm an install declined at publication.
    pub(crate) fn release_followers(&self, groups: Vec<String>) {
        if !groups.is_empty()
            && let Some(commands) = &self.commands
        {
            let _ = commands.send(WorkerCommand::ReleaseFollowers(groups));
        }
    }

    /// Settings drains the writer before rebuilding the windows. The queued copies may
    /// still be awaiting publication by either the UI continuation or the quit snapshot.
    pub(crate) fn prune_pending_copies(
        &mut self,
        prune: impl FnOnce(&mut Vec<ChartTabSpec>) -> bool,
    ) -> bool {
        let Some((commit, _)) = &mut self.committing else {
            return false;
        };
        let Some(charts) = &commit.charts else {
            return false;
        };
        let mut copies = charts.iter().skip(commit.first_copy).cloned().collect();
        if !prune(&mut copies) {
            return false;
        }
        let pending = Arc::make_mut(commit);
        pending.charts = Some(copies);
        pending.first_copy = 0;
        true
    }

    /// Take the publication image after any intervening Settings cleanup.
    pub(crate) fn published(&mut self) -> Option<Arc<Commit>> {
        self.committing.take().map(|(commit, _)| commit)
    }

    /// Queue one debounced snapshot without waiting for file I/O.
    ///
    /// A second request is rejected until the live loop consumes the first acknowledgement. The
    /// caller therefore keeps later mutations dirty and submits one newer coalesced snapshot.
    ///
    /// Args:
    ///     snapshot: Immutable selected authorities captured on the application thread.
    ///
    /// Returns:
    ///     `true` only when a non-empty request was accepted by an idle worker channel.
    pub(crate) fn dispatch(&mut self, snapshot: PersistenceSnapshot) -> bool {
        if snapshot.is_empty() || self.in_flight.is_some() || self.committing() {
            return false;
        }
        let classes = snapshot.classes();
        let Some(commands) = &self.commands else {
            return false;
        };
        if commands.send(WorkerCommand::Persist(snapshot)).is_err() {
            return false;
        }
        self.in_flight = Some(classes);
        if classes.presets {
            self.draft = None;
        }
        self.last_dispatch = Some(Instant::now());
        true
    }

    /// Whether the dispatch window since the last accepted snapshot has elapsed at `now`.
    pub(crate) fn dispatch_due(&self, now: Instant) -> bool {
        dock_dispatch_due(self.last_dispatch, now)
    }

    /// Admit a coalesced autosave without repeatedly cloning dirty models while the gate is closed.
    pub(crate) fn admit_autosave(&mut self, now: Instant) -> bool {
        if self
            .last_autosave
            .is_some_and(|last| now.saturating_duration_since(last) < AUTOSAVE_INTERVAL)
        {
            return false;
        }
        self.last_autosave = Some(now);
        true
    }

    /// Poll the one outstanding debounced acknowledgement without blocking GPUI.
    ///
    /// Returns:
    ///     Completed acknowledgement, or `None` while the worker is busy or idle.
    pub(crate) fn poll(&mut self) -> Option<PersistenceAck> {
        let classes = self.in_flight?;
        match self.acknowledgements.try_recv() {
            Ok(acknowledgement) => {
                self.in_flight = None;
                Some(acknowledgement)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                Some(PersistenceAck {
                    classes,
                    succeeded: PersistenceClasses::default(),
                    retry_install: classes.presets,
                })
            }
        }
    }

    /// Return whether a debounced snapshot is still awaiting acknowledgement.
    ///
    /// Returns:
    ///     `true` while the worker owns a previously dispatched live request.
    pub(crate) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Retry an unacknowledged topology without rewriting untouched files on every quit.
    pub(crate) fn has_pending_auto(&self) -> bool {
        self.in_flight.is_some_and(|classes| classes.auto)
    }

    /// A draft or quit that overtakes an unacknowledged desktop needs the whole snapshot.
    pub(crate) fn has_pending_desktop(&self) -> bool {
        self.in_flight.is_some_and(|c| c.desktop)
            || self
                .committing
                .as_ref()
                .is_some_and(|(c, _)| c.desktop.is_some())
    }

    /// Include in-flight presets on quit in case the worker fails before acknowledging them.
    pub(crate) fn has_pending_presets(&self) -> bool {
        self.committing()
            || self.draft.is_some()
            || self.in_flight.is_some_and(|classes| classes.presets)
    }

    /// Quit must include the latest config when an older config write has not been acknowledged.
    pub(crate) fn has_pending_config(&self) -> bool {
        self.in_flight.is_some_and(|classes| classes.config)
    }

    /// Finish earlier autosaves before a deliberate synchronous config/key change.
    /// The live tick uses `poll`; only explicit save operations may wait for disk here.
    pub(crate) fn finish_pending(&mut self) -> Option<PersistenceAck> {
        if (self.draft.take().is_some() || self.committing())
            && let Some(commands) = &self.commands
        {
            let (done, drain) = mpsc::channel();
            if commands.send(WorkerCommand::Drain(done)).is_ok() {
                let _ = drain.recv();
            }
        }
        let classes = self.in_flight.take()?;
        Some(self.acknowledgements.recv().unwrap_or(PersistenceAck {
            classes,
            succeeded: PersistenceClasses::default(),
            retry_install: classes.presets,
        }))
    }

    /// Queue the latest full snapshot behind prior work, then join at the final durability boundary.
    ///
    /// Args:
    ///     snapshot: Latest complete persistence authorities captured during quit.
    ///
    /// Returns:
    ///     Result of the final snapshot, independent of any superseded in-flight acknowledgement.
    pub(crate) fn shutdown(&mut self, snapshot: PersistenceSnapshot) -> PersistenceAck {
        let mut snapshot = snapshot.after_switch(false);
        if let Some((commit, status)) = self.committing.take()
            && status.recv().is_ok_and(|saved| saved)
        {
            // The callback cannot run during synchronous shutdown. Preserve the staged choice
            // and any work that arrived in another group after it was frozen.
            if let Some(current) = &mut snapshot.presets {
                let (merged, independent) = commit.reconcile(
                    current,
                    snapshot.classic.as_ref().map(|(docks, _)| docks),
                    snapshot.layout.as_ref(),
                );
                *current = merged;
                self.release_followers(independent);
            }
            if let Some(charts) = &mut snapshot.charts {
                commit.append_copies(charts);
            }
        }
        let classes = snapshot.classes();
        let fallback_snapshot = snapshot.clone();
        let (final_ack_tx, final_ack_rx) = mpsc::channel();
        let sent = self.commands.take().is_some_and(|commands| {
            commands
                .send(WorkerCommand::Shutdown(snapshot, final_ack_tx))
                .is_ok()
        });
        let (mut acknowledgement, mut pending) = sent
            .then(|| final_ack_rx.recv().ok())
            .flatten()
            .unwrap_or_else(|| {
                (
                    PersistenceAck {
                        classes,
                        succeeded: PersistenceClasses::default(),
                        retry_install: classes.presets,
                    },
                    PendingInstalls::default(),
                )
            });
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let failed = acknowledgement.failed();
        if failed != PersistenceClasses::default() {
            log::warn!("persistence worker missed final snapshot; retrying failed classes on quit");
            // This last retry must preserve installation flags too if a neighbour stays busy.
            acknowledgement = pending.persist(
                &mut *self.fallback,
                fallback_snapshot.retain_classes(failed),
            );
        }
        self.in_flight = None;
        acknowledgement
    }
}

impl Drop for PersistenceCoordinator {
    /// Stop and join the worker if application shutdown did not already do so.
    fn drop(&mut self) {
        if self.worker.is_none() {
            return;
        }
        let _ = self.shutdown(PersistenceSnapshot::empty());
    }
}

/// Run one immutable request entirely on the persistence worker.
///
/// Args:
///     sink: Blocking writer owned by the current worker thread.
///     snapshot: Selected immutable authorities for this request.
///
/// Returns:
///     Per-class acknowledgement used to restore failed dirty flags.
fn persist_snapshot(
    sink: &mut dyn PersistenceSink,
    snapshot: &PersistenceSnapshot,
) -> PersistenceAck {
    let classes = snapshot.classes();
    let presets = snapshot
        .presets
        .as_ref()
        .is_some_and(|state| sink.save_presets(state));
    let defer_docks = snapshot.after_switch && classes.presets && !presets;
    if classes.presets && !presets {
        log::warn!(
            "preset write failed, saving independent views (defer docks for this switch: {defer_docks})"
        );
    }
    let layout = snapshot
        .layout
        .as_ref()
        .is_some_and(|layout| sink.save_layout(layout));
    let classic = !defer_docks
        && snapshot
            .classic
            .as_ref()
            .is_some_and(|(docks, detached)| sink.save_classic(docks, detached));
    let auto = !defer_docks
        && snapshot
            .auto
            .as_ref()
            .is_some_and(|topology| sink.save_auto(topology));
    let detects = snapshot
        .detects
        .as_ref()
        .is_some_and(|detects| sink.save_detects(detects));
    let charts = snapshot
        .charts
        .as_ref()
        .is_some_and(|charts| sink.save_charts(charts));
    let figures = snapshot
        .figures
        .as_ref()
        .is_some_and(|figures| sink.save_figures(figures));
    let badges = snapshot
        .badges
        .as_ref()
        .is_some_and(|badges| sink.save_badges(badges));
    let updates = snapshot
        .updates
        .as_ref()
        .is_some_and(|updates| sink.save_updates(updates));
    let config = snapshot
        .config
        .as_ref()
        .is_some_and(|config| sink.save_config(config));
    PersistenceAck {
        classes,
        retry_install: false,
        succeeded: PersistenceClasses {
            desktop: false,
            layout,
            classic,
            auto,
            detects,
            presets,
            charts,
            figures,
            badges,
            updates,
            config,
        },
    }
}
