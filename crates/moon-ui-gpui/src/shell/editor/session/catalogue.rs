//! Library-only operations publish through the serial preset writer without switching windows.

use super::Shell;
use crate::{
    persistence::preset_commit::Commit, problem_report::work::remember_settings,
    shell::notices::Undo,
};
use gpui::Context;
use moon_core::config::presets::{
    Preset, PresetId, PresetState,
    ids::BlockKind,
    library::{Library, LibraryId},
};
use rust_i18n::t;
use std::sync::Arc;

/// Stage an import or Undo, keeping the old selection and the live workspace in every group.
/// The backend must still publish the receipt if the originating window closes during the write.
pub(in crate::shell) fn write_catalogue(
    shell: &mut Shell,
    journal: PresetState,
    definition: Option<Preset>,
    cx: &mut Context<Shell>,
    received: impl FnOnce(&mut Shell, bool, &mut Context<Shell>) + 'static,
) -> bool {
    let backend = shell.backend.clone();
    let b = backend.read(cx);
    if !b.presets_writable || !b.persist_allowed || !b.persistence.borrow().catalogue_ready() {
        return false;
    }
    let commit = Arc::new(Commit {
        base: Arc::new(b.presets.clone()),
        group: shell.group.clone(),
        mode: definition
            .as_ref()
            .map_or_else(|| shell.applied_workspace_mode.into(), |p| p.mode),
        manual_peers: Default::default(),
        journal,
        definition,
        expected: None,
        charts: None,
        desktop: None,
        first_copy: b.chart_specs.len(),
        completed: None,
    });
    let Some(reply) = b.persistence.borrow_mut().commit(commit) else {
        return false;
    };
    cx.spawn(async move |owner, cx| {
        let saved = reply.await;
        cx.update(|app| {
            let Some(commit) = backend.read(app).persistence.borrow_mut().published() else {
                return;
            };
            if saved {
                backend.update(app, |b, c| {
                    remember_settings(b, c);
                    let (journal, _) =
                        commit.reconcile(&b.presets, Some(&b.dock_states), Some(&b.layout));
                    b.presets = journal;
                    crate::panels::instance::own::slots::republish(b, c);
                    b.presets_dirty = true;
                    remember_settings(b, c);
                    c.notify();
                });
            }
            let _ = owner.update(app, |s, c| received(s, saved, c));
            if backend.read(app).presets_dirty {
                super::flush(&backend, app);
            }
        });
    })
    .detach();
    true
}

/// The notice can restore exactly the shared definitions changed by this successful save.
#[derive(Clone)]
pub(in crate::shell) struct SharedUndo {
    owner: PresetId,
    before: Arc<Library>,
    after: Arc<Library>,
    ids: Vec<LibraryId>,
}

impl SharedUndo {
    /// An independent edit is harmless, but a second change to one of these rows retires Undo.
    pub(in crate::shell) fn current(&self, state: &PresetState) -> bool {
        self.ids.iter().all(|id| {
            state.library.get(*id) == self.after.get(*id)
                && (self.before.get(*id).is_some()
                    || state
                        .library_owners(*id)
                        .into_iter()
                        .all(|owner| owner == &self.owner))
        })
    }

    /// Refuse a stale undo as a whole. Never restore other presets' edits to their own layouts.
    pub(in crate::shell) fn submit(&self, shell: &mut Shell, cx: &mut Context<Shell>) -> bool {
        let mut journal = shell.backend.read(cx).presets.clone();
        if !self.current(&journal) {
            return false;
        }
        let Ok(library) = journal.library.revert(&self.before, &self.after, &self.ids) else {
            return false;
        };
        journal.library = library.into();
        journal.refresh_removed_blocks();
        let restored = self
            .ids
            .iter()
            .copied()
            .filter(|id| self.after.get(*id).is_none())
            .collect::<Vec<_>>();
        journal.refresh_restored_blocks(&restored);
        let retry = self.clone();
        write_catalogue(shell, journal, None, cx, move |s, ok, c| {
            if !ok {
                s.show_notice(
                    t!("presets.write_error").to_string(),
                    Some(Undo::Library(retry)),
                    c,
                );
            }
        })
    }
}

/// A shared edit gets exactly one notification even when the owner changed several cards.
pub(super) fn offer(shell: &mut Shell, commit: &Commit, cx: &mut Context<Shell>) {
    let before = &commit.base;
    let after = &commit.journal;
    if before.library == after.library {
        return;
    }
    let mut ids = Vec::new();
    let mut deleted_count = 0;
    let mut summary = None;
    for entry in before.library.entries() {
        let new = after.library.get(entry.id);
        if new == Some(&entry.block) {
            continue;
        }
        let deleted = new.is_none();
        ids.push(entry.id);
        deleted_count += usize::from(deleted);
        let count = if deleted { before } else { after }.library_uses(entry.id, None);
        if count > 1 {
            summary = Some((entry.block.kind(), deleted, count));
        }
    }
    let Some((kind, deleted, count)) = summary else {
        return;
    };
    // The trigger is a shared change. The undo boundary is the full library transaction.
    let edited = ids.len() - deleted_count;
    let additions = after
        .library
        .entries()
        .filter(|row| before.library.get(row.id).is_none());
    ids.extend(additions.map(|entry| entry.id));
    let added = ids.len() - edited - deleted_count;
    let text = if ids.len() > 1 && (deleted_count > 0 || added > 0) {
        t!(
            "editor.own_summary",
            changed = edited,
            deleted = deleted_count,
            added = added
        )
    } else if ids.len() > 1 {
        t!("editor.own_changed", count = ids.len())
    } else {
        match (kind, deleted) {
            (BlockKind::Button, false) => t!("editor.button_changed", count = count),
            (BlockKind::Button, true) => t!("editor.button_deleted", count = count),
            (_, false) => t!("editor.tile_changed", count = count),
            (_, true) => t!("editor.tile_deleted", count = count),
        }
    };
    shell.show_notice(
        text.to_string(),
        Some(Undo::Library(SharedUndo {
            owner: after.active(&commit.group, commit.mode),
            before: before.library.clone(),
            after: after.library.clone(),
            ids,
        })),
        cx,
    );
}
