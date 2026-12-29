//! The app owns private spellings across editor closes, incident swaps and worker retries.
use super::{KnownValues, known};
use crate::Backend;
use gpui::{App, Entity, Global};
use moon_core::{config::ChartTabKind, problem_report::clean::RemovedCores};
use moon_remote::setup::FirstAccess;
use std::cell::RefCell;

/// Keep only configured spellings. Public catalogue additions must never weaken an old mask.
struct History {
    last: known::Vocabulary,
    names: KnownValues,
    keys: Vec<FirstAccess>,
    revision: u64,
    removed: RemovedCores,
}

/// Backend notifications and explicit press checks run on the same foreground thread.
struct Session(RefCell<History>);
impl Global for Session {}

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
    extend(&mut target.cores, values.cores)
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

    /// Row names live in the layout, outside the settings and feed revision counters.
    fn observe(&mut self, b: &Backend) {
        if let Some((values, keys)) = self.last.refresh(b) {
            self.remember(values, keys);
        }
        for kind in ChartTabKind::ALL {
            for row in &b.layout.auto_figures_for(kind).rows {
                if !row.name.is_empty()
                    && let Err(i) = self.names.panel_labels.binary_search(&row.name)
                {
                    self.names.panel_labels.insert(i, row.name.clone());
                    self.revision += 1;
                }
            }
        }
    }
}

/// Start once on the first draft. Observe even between drafts or while the editor is idle.
pub(super) fn attach(backend: &Entity<Backend>, cx: &mut App) -> RemovedCores {
    if !cx.has_global::<Session>() {
        let b = backend.read(cx);
        let mut history = History {
            last: known::vocabulary(b),
            names: KnownValues::default(),
            keys: vec![],
            revision: 1,
            removed: RemovedCores::default(),
        };
        let (values, keys) = known::collect(b);
        history.remember(values, keys);
        cx.set_global(Session(RefCell::new(history)));
        cx.observe(backend, |backend, cx| {
            cx.global::<Session>()
                .0
                .borrow_mut()
                .observe(backend.read(cx));
        })
        .detach();
    }
    let mut history = cx.global::<Session>().0.borrow_mut();
    history.observe(backend.read(cx));
    history.removed.clone()
}

/// Each worker tracks its own revision so a check in one cannot consume another's changes.
pub(super) fn current(
    b: &Backend,
    seen: &mut u64,
    cx: &App,
) -> Option<(KnownValues, Vec<FirstAccess>)> {
    let mut history = cx.global::<Session>().0.borrow_mut();
    history.observe(b);
    if *seen == history.revision {
        return None;
    }
    *seen = history.revision;
    Some((history.names.clone(), history.keys.clone()))
}
