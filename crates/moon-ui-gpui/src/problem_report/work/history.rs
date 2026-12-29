//! The app owns private spellings across editor closes, incident swaps and worker retries.
use super::{KnownValues, known};
use crate::Backend;
use gpui::{App, Entity, Global};
use moon_core::{config::ChartTabKind, problem_report::clean::MaskHistory};
use moon_remote::setup::FirstAccess;
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, Mutex, mpsc},
};

#[cfg(test)]
mod tests;

/// Unmerged settings and the parsed keys that must be encoded off the UI thread.
type Capture = (KnownValues, Vec<FirstAccess>);

/// Keep only configured spellings. Public catalogue additions must never weaken an old mask.
struct History {
    pending: mpsc::Receiver<Capture>,
    names: KnownValues,
    keys: Vec<FirstAccess>,
    revision: u64,
}

/// Only explicit report requests and settings commits take snapshots. The UI never waits
/// for a catalogue sort, including when a second report starts during the first one.
struct Session {
    last: RefCell<known::Vocabulary>,
    rows: RefCell<Vec<String>>,
    send: mpsc::Sender<Capture>,
    shared: Arc<Mutex<History>>,
    masks: MaskHistory,
    #[cfg(test)]
    collections: Cell<usize>,
}
impl Global for Session {}

/// A report cannot consume the change notification of an older, suspended draft.
pub(super) struct Reader {
    shared: Arc<Mutex<History>>,
    seen: Cell<u64>,
    pub masks: MaskHistory,
}

/// Both a draft and its session can encounter the same spelling many times.
fn extend<T: Ord>(target: &mut Vec<T>, values: Vec<T>) -> bool {
    let before = target.len();
    target.extend(values);
    target.sort_unstable();
    target.dedup();
    target.len() != before
}

/// Preserve the press's ordinary words and merge only private values from later observations.
/// Only the already deduplicated session uses the length change as a revision signal.
pub(super) fn include(target: &mut KnownValues, values: KnownValues) -> bool {
    let mut cores = values.historical_cores;
    cores.extend(values.cores);
    extend(&mut target.historical_cores, cores)
        | extend(&mut target.strategies, values.strategies)
        | extend(&mut target.groups, values.groups)
        | extend(&mut target.own_presets, values.own_presets)
        | extend(&mut target.workspaces, values.workspaces)
        | extend(&mut target.panel_labels, values.panel_labels)
        | extend(&mut target.servers, values.servers)
        | extend(&mut target.logins, values.logins)
        | extend(&mut target.hosts, values.hosts)
        | extend(&mut target.secrets, values.secrets)
}

impl History {
    /// Keep parsed keys until the worker can encode them without blocking a draw.
    fn remember(&mut self, values: KnownValues, keys: Vec<FirstAccess>) {
        let mut changed = include(&mut self.names, values);
        for login in keys {
            if let FirstAccess::Key { key, .. } = &login
                && !self
                    .keys
                    .iter()
                    .any(|old| matches!(old, FirstAccess::Key { key: other, .. } if other == key))
            {
                self.keys.push(login);
                changed = true;
            }
        }
        if changed {
            self.revision += 1;
        }
    }

    /// Either worker can collect the queue, but both must see all prior settings commits.
    fn drain(&mut self) {
        while let Ok((values, keys)) = self.pending.try_recv() {
            self.remember(values, keys);
        }
    }
}

impl Session {
    /// Row names live outside the settings and feed revision counters.
    fn capture(&self, b: &Backend) -> bool {
        #[cfg(test)]
        self.collections.set(self.collections.get() + 1);
        let next = self.last.borrow_mut().refresh(b);
        let rows: Vec<_> = ChartTabKind::ALL
            .into_iter()
            .flat_map(|kind| &b.layout.auto_figures_for(kind).rows)
            .filter(|row| !row.name.is_empty())
            .map(|row| row.name.clone())
            .collect();
        if next.is_none() && *self.rows.borrow() == rows {
            return false;
        }
        let (mut values, keys) = next.unwrap_or_default();
        self.rows.replace(rows.clone());
        values.panel_labels.extend(rows);
        self.send.send((values, keys)).is_ok()
    }
}

/// Start once on the first draft. Keep its values even if it is closed before collection.
pub(super) fn attach(backend: &Entity<Backend>, cx: &mut App) -> Reader {
    if !cx.has_global::<Session>() {
        let b = backend.read(cx);
        let (send, pending) = mpsc::channel();
        let history = History {
            pending,
            names: KnownValues::default(),
            keys: vec![],
            revision: 1,
        };
        let session = Session {
            last: RefCell::new(known::vocabulary(b)),
            rows: RefCell::default(),
            send,
            shared: Arc::new(Mutex::new(history)),
            masks: MaskHistory::default(),
            #[cfg(test)]
            collections: Cell::new(0),
        };
        let _ = session.send.send(known::collect(b));
        cx.set_global(session);
    }
    let session = cx.global::<Session>();
    session.capture(backend.read(cx));
    Reader {
        shared: session.shared.clone(),
        seen: Cell::new(0),
        masks: session.masks.clone(),
    }
}

/// The report worker drains this snapshot immediately after the foreground callback.
pub(super) fn capture(b: &Backend, cx: &App) {
    cx.global::<Session>().capture(b);
}

/// A settings commit can happen between reports. Fold it off-thread even with no editor.
pub(crate) fn remember_settings(b: &Backend, cx: &App) {
    if let Some(session) = cx.try_global::<Session>()
        && session.capture(b)
    {
        let shared = session.shared.clone();
        cx.background_executor()
            .spawn(async move {
                if let Ok(mut history) = shared.lock() {
                    history.drain();
                }
            })
            .detach();
    }
}

impl Reader {
    /// Merge, deduplicate, clone and encode keys only on a worker. Fail closed on a poisoned lock.
    pub(super) fn current(&self) -> Option<Option<KnownValues>> {
        let mut history = self.shared.lock().ok()?;
        history.drain();
        if self.seen.get() == history.revision {
            return Some(None);
        }
        self.seen.set(history.revision);
        let mut values = history.names.clone();
        let keys = history.keys.clone();
        drop(history);
        known::include_keys(&mut values, keys)?;
        Some(Some(values))
    }
}
