//! Window-local preset editing. Only an acknowledged save crosses into the live workspace.

mod capture;
mod catalogue;
mod commit;
mod plan;

#[cfg(test)]
mod tests;

use gpui::{App, AppContext as _, Context, Entity, Window};
use moon_core::config::presets::{
    EditOp, MINE_AUTO, MINE_MANUAL, PresetId, PresetMode, PresetName, PresetState, Refusal,
    drafts::{Drafts, KeptDraft},
    sections::look::LookSection,
};
use rust_i18n::t;
use std::sync::Arc;

use super::{Editor, EditorEvent, Issue, gate};
use crate::{Backend, presets::builtin, problem_report::work::remember_settings, shell::Shell};

pub(in crate::shell) use capture::native_root;
pub(crate) use capture::{personal_auto_owner, valid as valid_draft};
pub(in crate::shell) use catalogue::{SharedUndo, write_catalogue};
pub(in crate::shell) use commit::{Retry, save_copy};
pub(in crate::shell) use plan::PendingInstall;
use plan::Plan;

/// Resume is the persistent notice. Current may also find an unfinished edit of this preset.
#[derive(Clone, Copy)]
pub(crate) enum Entry {
    Current,
    New { empty: bool },
    Resume,
}

/// Translate factory labels only. A text value can itself look like a locale key.
pub(in crate::shell) fn label(name: &PresetName) -> String {
    match name {
        PresetName::Key(key) => t!(key.as_str()).to_string(),
        PresetName::Text(name) => name.clone(),
    }
}

/// Include the personal baseline only in the mode where it exists.
pub(in crate::shell) fn reserved(state: &PresetState, mode: PresetMode) -> Vec<String> {
    let mut names = builtin::BUILTINS
        .iter()
        .filter(|p| p.mode == mode)
        .map(|p| label(&p.name))
        .collect::<Vec<_>>();
    let mine = PresetId::from(match mode {
        PresetMode::Manual => MINE_MANUAL,
        PresetMode::Auto => MINE_AUTO,
    });
    if state
        .baselines
        .values()
        .any(|items| items.contains_key(&mine))
        || (mode == PresetMode::Auto && state.active_auto == mine)
        || state.groups.keys().any(|g| state.active(g, mode) == mine)
    {
        names.push(t!("presets.name.mine").to_string());
    }
    names
}

/// Both a newly issued identity and an existing user definition accept a typed name.
pub(crate) fn name_editable(editor: &Editor, _: &Backend) -> bool {
    matches!(editor.record.draft.preset().name, PresetName::Text(_))
}

/// The badge and Reset compare to the saved definition, including changes made before entry.
pub(crate) fn can_reset(editor: &Editor, backend: &Backend) -> bool {
    let preset = editor.record.draft.preset();
    if editor.name != label(&preset.name) {
        return true;
    }
    let local = &backend.presets;
    let Some(item) = local
        .drafts
        .get_in(&preset.id, editor.mode, &editor.group)
        .filter(|r| r.previous.is_none())
    else {
        return editor.record.draft.is_changed();
    };
    item.cached_reset(local.revision, || {
        let mut sections = editor.record.draft.start().clone();
        if editor
            .record
            .draft
            .sections()
            .merge_into(&mut sections)
            .is_err()
        {
            return false;
        }
        // A missing look after Reset explicitly replaces the remembered choice with common.
        // Keep this override in the comparison only, out of the draft and the saved file.
        let key = LookSection::key(editor.mode);
        if editor.record.draft.start().contains_key(key) && !sections.contains_key(key) {
            sections.insert(key.into(), serde_json::json!(LookSection::default()));
        }
        local.edited_after_capture(
            &editor.group,
            &preset.id,
            |id| crate::shell::presets::factory(editor.mode, id),
            sections,
            |_, _| {},
        )
    })
}

/// Save As never exempts the source from the list of occupied names.
pub(crate) fn free_name(editor: &Editor, backend: &Backend) -> String {
    let state = &backend.presets;
    let names = reserved(state, editor.mode);
    state
        .check_name(&editor.name, editor.mode, &names, None)
        .or_else(|_| state.check_name(&t!("presets.new"), editor.mode, &names, None))
        .map(|name| name.suggested())
        .unwrap_or_else(|_| t!("presets.new").to_string())
}

/// One writer per definition and only one AUTO writer across the process.
fn existing(
    shell: &Shell,
    mode: PresetMode,
    target: Option<&PresetId>,
    cx: &App,
) -> Option<gpui::AnyWindowHandle> {
    let b = shell.backend.read(cx);
    b.presets.drafts.open.iter().find_map(|(group, (id, m))| {
        if *m != mode
            || (mode == PresetMode::Manual
                && (target != Some(id) || !Drafts::same_owner(id, group, &shell.group)))
        {
            return None;
        }
        let window = (*b.group_windows.get(group)?).into();
        gate::is_edited(b, window).then_some(window)
    })
}

/// A selection owned by another editor cannot be deleted from under its scene.
pub(in crate::shell) fn focus_owner(
    shell: &mut Shell,
    mode: PresetMode,
    target: &PresetId,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    if let Some(owner) = existing(shell, mode, Some(target), cx) {
        shell.set_preset_picker_open(false, window, cx);
        let _ = owner.update(cx, |_, w, _| w.activate_window());
    }
}

/// A temporarily unreadable user definition keeps its history without hiding an older candidate.
pub(in crate::shell) fn interrupted<'a>(shell: &Shell, b: &'a Backend) -> Option<&'a KeptDraft> {
    let mode = shell.applied_workspace_mode.into();
    b.presets
        .drafts
        .resumable(&shell.group, mode, b.presets.revision, |item| {
            capture::valid(&b.presets, item)
        })
}

/// Refuse before closing anything. Neither capturing a scene nor resuming one installs a workspace.
pub(crate) fn open(shell: &mut Shell, entry: Entry, window: &mut Window, cx: &mut Context<Shell>) {
    if shell.editing.is_some() {
        return;
    }
    shell
        .backend
        .update(cx, crate::shell::presets::windows::flush_moves);
    let b = shell.backend.read(cx);
    let mode = shell.applied_workspace_mode.into();
    let active = b.presets.active(&shell.group, mode);
    let item = match entry {
        Entry::Current => b.presets.drafts.get_in(&active, mode, &shell.group),
        Entry::Resume => interrupted(shell, b),
        Entry::New { .. } => None,
    };
    let target = item
        .map(|d| &d.preset().id)
        .or_else(|| matches!(entry, Entry::Current).then_some(&active));
    if let Some(owner) = existing(shell, mode, target, cx) {
        shell.set_preset_picker_open(false, window, cx);
        let _ = owner.update(cx, |_, w, _| w.activate_window());
        return;
    }
    if let Some(reason) = shell.preset_refusal(mode, cx) {
        shell.editor_problem(Some(reason), cx);
        return;
    }
    if !b.persist_allowed || b.persistence.borrow().committing() {
        shell.editor_problem(None, cx);
        return;
    }
    let saved = item.filter(|d| capture::valid(&b.presets, d)).cloned();
    let area = capture::area(shell, mode, window, cx);
    let mut item = if let Some(saved) = saved {
        saved
    } else if matches!(entry, Entry::Resume) {
        return;
    } else {
        match capture::start(shell, entry, mode, area, window, cx) {
            Ok(item) => item,
            Err(error) => {
                log::warn!("could not open preset editor: {error:?}");
                shell.editor_problem(None, cx);
                return;
            }
        }
    };
    let draft = &mut Arc::make_mut(&mut item.record).draft;
    if draft
        .refresh_library(&shell.backend.read(cx).presets.library)
        .and_then(|_| draft.update_detached(&shell.preset_detached(cx)))
        .is_err()
    {
        shell.editor_problem(None, cx);
        return;
    }
    Arc::make_mut(&mut item.record).draft.bind_bar_defaults(
        shell
            .backend
            .read(cx)
            .layout
            .lite_for(&shell.group)
            .cloned(),
        crate::backend::bars::lite_default,
    );
    item.group = (mode == PresetMode::Manual).then(|| shell.group.clone());
    crate::shell::presets::windows::remember_sources(
        shell.backend.read(cx),
        &shell.group,
        &mut item,
    );
    if let PresetName::Key(_) = &item.preset().name {
        item.name = label(&item.preset().name);
    } else {
        // A kept draft from before name history stored only the outer label.
        let draft = &mut Arc::make_mut(&mut item.record).draft;
        draft.rename(&item.name, false);
        draft.finish_rename();
    }
    let editor = cx.new(|_| Editor {
        dock: shell.dock.entity_id(),
        backend: shell.backend.clone(),
        group: shell.group.clone(),
        mode,
        window: window.window_handle(),
        record: (*item.record).clone(),
        area,
        selected: None,
        buttons: Default::default(),
        issue: None,
        scale: Default::default(),
        saving: false,
        name: item.name.clone(),
    });
    let hook = super::key_hook(&editor);
    shell.editing = Some(editor);
    gate::begin(&shell.backend, window, cx, Some(hook));
    shell.backend.update(cx, |b, c| {
        remember_settings(b, c);
        b.presets
            .drafts
            .open
            .insert(shell.group.clone(), (item.preset().id.clone(), mode));
        b.presets.drafts.put(item);
        remember_settings(b, c);
        b.presets_dirty = true;
        c.notify();
    });
    flush(&shell.backend, cx);
    cx.notify();
}

/// Queue once after the current turn. Later changes within the turn replace the same record.
fn flush(backend: &Entity<Backend>, cx: &mut App) {
    if std::mem::replace(
        &mut backend.read(cx).persistence.borrow_mut().draft_scheduled,
        true,
    ) {
        return;
    }
    let backend = backend.clone();
    cx.defer(move |app| {
        backend.update(app, |b, _| {
            let mut queue = b.persistence.borrow_mut();
            queue.draft_scheduled = false;
            if b.presets_writable
                && b.persist_allowed
                && b.presets_dirty
                && queue.queue_live_draft(b)
                && !b.preset_windows.files_dirty
                && !b.preset_switch_pending
            {
                b.presets_dirty = false;
            }
        });
    });
}

/// Never recreate a record that another action deleted, or read the editor inside its own update.
pub(crate) fn remember(editor: &Editor, cx: &mut App) {
    if editor.saving {
        return;
    }
    editor.backend.update(cx, |b, c| {
        let id = &editor.record.draft.preset().id;
        // Geometry edits also autosave here. Only a name change needs a report snapshot.
        let renamed = b
            .presets
            .drafts
            .get_in(id, editor.mode, &editor.group)
            .is_some_and(|item| item.name != editor.name);
        if renamed {
            remember_settings(b, c);
        }
        let Some(mut item) = b.presets.drafts.take_in(id, editor.mode, &editor.group) else {
            return;
        };
        if item.record.draft.look() != editor.record.draft.look() {
            c.notify();
        }
        item.record = Arc::new(editor.record.clone());
        item.name.clone_from(&editor.name);
        crate::shell::presets::windows::remember_sources(b, &editor.group, &mut item);
        b.presets.drafts.put(item);
        if renamed {
            remember_settings(b, c);
        }
        b.presets_dirty = true;
    });
    flush(&editor.backend, cx);
}

/// Dismiss only the scene. The live dock and every chart have been running throughout.
fn close(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(editor) = shell.editing.take() else {
        return;
    };
    shell.picker.retry = None;
    shell.backend.update(cx, |b, c| {
        b.presets.drafts.open.remove(&shell.group);
        b.bar_cache.invalidate(&shell.group);
        crate::chrome::lite::publish_change(c);
        c.notify();
    });
    gate::end(&shell.backend, window, cx);
    editor.update(cx, |_, cx| cx.emit(EditorEvent::Closed));
    window.focus(&shell.focus, cx);
    shell.defer_first_preset(window, cx);
    cx.notify();
}

/// Only discarded changes deserve an Undo slot. An untouched visit keeps the previous offer.
pub(crate) fn cancel(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(editor) = shell.editing.as_ref().map(|e| e.read(cx)) else {
        return;
    };
    if editor.saving {
        return;
    }
    let preset = editor.record.draft.preset();
    let changed = editor.record.draft.is_changed()
        || editor.record.draft.library_changed()
        || editor.name != label(&preset.name);
    let id = preset.id.clone();
    let mode = editor.mode;
    let cancelled = shell.backend.update(cx, |b, c| {
        remember_settings(b, c);
        let item = b.presets.drafts.take_in(&id, mode, &shell.group)?;
        remember_settings(b, c);
        b.presets_dirty = true;
        Some(item)
    });
    close(shell, window, cx);
    flush(&shell.backend, cx);
    if let Some(item) = cancelled.filter(|_| changed) {
        shell.offer_cancelled(item, cx);
    }
}

/// Undo Cancel must never revive a draft against a substituted user file.
pub(in crate::shell) fn restore(
    shell: &mut Shell,
    item: &KeptDraft,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> bool {
    let b = shell.backend.read(cx);
    let p = item.preset();
    if !capture::valid(&b.presets, item)
        || b.presets
            .drafts
            .get_in(&p.id, p.mode, &shell.group)
            .is_some()
        || b.presets.drafts.open.iter().any(|(group, (id, mode))| {
            *id == p.id && *mode == p.mode && Drafts::same_owner(id, group, &shell.group)
        })
    {
        return false;
    }
    // Restoring the history and reopening its scene are independent. In particular a
    // mode change must leave a durable notice for the next visit to the original mode.
    let reopen = p.mode == shell.applied_workspace_mode.into()
        && shell.editing.is_none()
        && shell.preset_refusal(p.mode, cx).is_none()
        && existing(shell, p.mode, Some(&p.id), cx).is_none();
    shell.backend.update(cx, |b, c| {
        remember_settings(b, c);
        b.presets.drafts.put(item.clone());
        remember_settings(b, c);
        b.presets_dirty = true;
        c.notify();
    });
    flush(&shell.backend, cx);
    if reopen {
        open(shell, Entry::Resume, window, cx);
    }
    true
}

/// Reset the defined sections and the label together. A refusal leaves both untouched.
pub(crate) fn reset(shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) {
    let Some(entity) = shell.editing.clone() else {
        return;
    };
    entity.update(cx, |editor, c| {
        if editor.saving {
            return;
        }
        let state = &editor.backend.read(c).presets;
        let p = editor.record.draft.preset();
        let mut sections = p.sections.clone();
        if state
            .drafts
            .get_in(&p.id, editor.mode, &editor.group)
            .is_some_and(|r| r.previous.is_none())
        {
            // Unlike other partial settings an absent appearance means follow the application.
            sections.remove(LookSection::key(editor.mode));
            sections.extend(state.defaults(&editor.group, &p.id, |id| {
                crate::shell::presets::factory(editor.mode, id)
            }));
        }
        editor.issue = match editor.apply(EditOp::Replace(sections), c) {
            Ok(_) | Err(Refusal::SamePlace) => None,
            Err(reason) => Some(Issue::Refused(reason)),
        };
        c.notify();
    });
}

/// Retry reuses the previously frozen destination, including the UUID assigned to a new copy.
pub(crate) fn save(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    commit::start(shell, None, window, cx);
}

/// A copy never rewrites the original user's definition or its remembered overrides.
pub(crate) fn save_as(
    shell: &mut Shell,
    name: String,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    commit::start(shell, Some(name), window, cx);
}
