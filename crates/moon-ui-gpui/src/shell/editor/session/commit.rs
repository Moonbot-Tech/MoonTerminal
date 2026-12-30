//! Serialize through the existing profile writer and hand off to the ordinary preset adapters.

use gpui::{Context, Window};
use moon_core::config::presets::{
    Preset, PresetError, PresetId, PresetMode, PresetName, Refusal,
    user::{self, NameCheck},
};

use super::super::NameIssue;
use super::{Editor, Issue, Plan, Shell, close, name_editable, plan::Effect, remember, reserved};
use crate::problem_report::work::remember_settings;
use crate::shell::presets::{factory, other_auto_groups};

/// Keep only the identity assigned to this attempt. Set addresses belong to the draft itself.
pub(in crate::shell) struct Retry {
    source: PresetId,
    pub(super) id: PresetId,
    name: String,
}

impl Retry {
    /// Keep a failed copy distinct from a later plain Done, even when the editor is unchanged.
    fn from_plan(plan: &Plan) -> Option<Self> {
        Some(Self {
            source: plan.commit.completed.clone()?,
            id: plan.id.clone(),
            name: plan
                .commit
                .definition
                .as_ref()
                .map(|p| super::label(&p.name))
                .unwrap_or_default(),
        })
    }
}

/// Surface a failure on the existing editor. The scene and its history keep their identity.
fn refuse(editor: &mut Editor, issue: Issue, cx: &mut Context<Editor>) {
    editor.saving = false;
    editor.issue = Some(issue);
    cx.notify();
}

/// Both the strip and its Retry control check live permissions before touching the writer.
pub(super) fn start(
    shell: &mut Shell,
    as_name: Option<String>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let Some(editor) = shell.editing.clone() else {
        return;
    };
    let current = editor.read(cx);
    if current.saving {
        return;
    }
    let mode = current.mode;
    if let Some(reason) = shell.preset_refusal(mode, cx) {
        editor.update(cx, |e, c| {
            refuse(e, Issue::Blocked(reason.explanation().into()), c)
        });
        return;
    }
    let b = shell.backend.read(cx);
    if !b.persist_allowed || b.persistence.borrow().committing() {
        editor.update(cx, |e, c| refuse(e, Issue::Write, c));
        return;
    }
    let id = &current.record.draft.preset().id;
    if b.presets.drafts.get_in(id, mode, &shell.group).is_none() {
        editor.update(cx, |e, c| refuse(e, Issue::Write, c));
        return;
    }
    let as_copy = as_name.is_some();
    let mut name = as_name.unwrap_or_else(|| current.name.clone());
    if as_copy || name_editable(current, b) {
        match b.presets.check_name(
            &name,
            mode,
            &reserved(&b.presets, mode),
            (!as_copy).then_some(id),
        ) {
            Ok(NameCheck::Available(valid)) => name = valid,
            Ok(NameCheck::Taken { free }) => {
                editor.update(cx, |e, c| {
                    if !as_copy {
                        e.record.draft.rename(&free, true);
                        e.name.clone_from(&free);
                        remember(e, c);
                    }
                    refuse(e, Issue::Name(NameIssue::Taken { free }), c);
                });
                return;
            }
            Err(_) => {
                editor.update(cx, |e, c| refuse(e, Issue::Name(NameIssue::Invalid), c));
                return;
            }
        }
    }
    if !super::super::scale::before_save(shell, &editor, &name, as_copy, window, cx) {
        return;
    }
    let copy = if as_copy {
        let id = &editor.read(cx).record.draft.preset().id;
        let retry = shell
            .picker
            .retry
            .as_ref()
            .filter(|r| r.source == *id && r.id != *id && r.name == name);
        let candidate = match retry {
            Some(r) => Ok(Preset {
                id: r.id.clone(),
                name: PresetName::Text(name.clone()),
                description: PresetName::default(),
                mode,
                sections: Default::default(),
            }),
            None => user::snapshot(&name, mode, Default::default()),
        };
        match candidate {
            Ok(copy) => Some(copy),
            Err(_) => {
                editor.update(cx, |e, c| refuse(e, Issue::Write, c));
                return;
            }
        }
    } else {
        None
    };
    let Some((item, changes)) = editor.update(cx, |e, c| {
        // A peer may have published between the last notification and this click.
        if e.record
            .draft
            .refresh_library(&e.backend.read(c).presets.library)
            .is_err()
        {
            refuse(e, Issue::Refused(Refusal::Invalid), c);
            return None;
        }
        let save = match e.record.draft.save(e.area) {
            Ok(save) => save,
            Err(reason) => {
                refuse(e, Issue::Refused(reason), c);
                return None;
            }
        };
        // Finish a divider gesture in the journal even if staging fails on this attempt.
        remember(e, c);
        let id = &e.record.draft.preset().id;
        let item = e
            .backend
            .read(c)
            .presets
            .drafts
            .get_in(id, e.mode, &e.group)?
            .clone();
        Some((item, save.changes))
    }) else {
        return;
    };
    match Plan::editor(shell, item, changes, name, copy, window, cx) {
        Ok(plan) => submit(shell, plan, window, cx),
        Err(error) => {
            log::warn!("could not prepare preset edit: {error:#}");
            let issue = match error.downcast_ref::<PresetError>() {
                Some(PresetError::Library(reason)) => Issue::Refused(Refusal::Library(*reason)),
                _ => Issue::Write,
            };
            editor.update(cx, |e, c| refuse(e, issue, c));
        }
    }
}

/// A Save As from the catalogue shares the same transactional boundary.
pub(in crate::shell) fn save_copy(
    shell: &mut Shell,
    preset: Preset,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    match Plan::picker(shell, preset, window, cx) {
        Ok(plan) => submit(shell, plan, window, cx),
        Err(error) => {
            log::warn!("could not prepare preset copy: {error:#}");
            shell.editor_problem(None, cx);
        }
    }
}

/// Publish the backend's reconciled copy list even if Settings retired the saving window.
fn submit(shell: &mut Shell, mut plan: Plan, window: &mut Window, cx: &mut Context<Shell>) {
    let backend = shell.backend.clone();
    let Some(reply) = backend
        .read(cx)
        .persistence
        .borrow_mut()
        .commit(plan.commit.clone())
    else {
        if let Some(editor) = &shell.editing {
            editor.update(cx, |e, c| refuse(e, Issue::Write, c));
        } else {
            shell.editor_problem(None, cx);
        }
        return;
    };
    if let Some(editor) = &shell.editing {
        editor.update(cx, |e, c| {
            e.saving = true;
            e.issue = None;
            c.notify();
        });
    }
    let handle = window.window_handle();
    cx.notify();
    cx.spawn(async move |owner, cx| {
        let success = reply.await;
        cx.update(|app| {
            let Some(current) = backend.read(app).persistence.borrow_mut().published() else {
                // Synchronous shutdown has already merged this commit into its final snapshot.
                return;
            };
            plan.commit = current;
            // Save and Save As publish on acknowledgement, even if the source window closed.
            if success {
                remember_settings(backend.read(app), app);
            }
            let delivered = handle
                .update(app, |_, window, app| {
                    owner
                        .update(app, |s, c| {
                            if !success {
                                if let Some(editor) = &s.editing {
                                    s.picker.retry = Retry::from_plan(&plan);
                                    editor.update(c, |e, c| refuse(e, Issue::Write, c));
                                } else {
                                    s.editor_problem(None, c);
                                }
                                return;
                            }
                            apply(s, &mut plan, window, c);
                            super::catalogue::offer(s, &plan.commit, c);
                        })
                        .is_ok()
                })
                .unwrap_or(false);
            if !delivered && success {
                backend.update(app, |b, c| {
                    b.presets = plan.publish(b, c);
                    crate::panels::instance::own::slots::republish(b, c);
                    if matches!(plan.effect, Effect::Apply | Effect::Navigate) {
                        plan.take_install().postpone(b);
                    }
                    b.presets_dirty = true;
                    c.notify();
                });
            }
            if success {
                remember_settings(backend.read(app), app);
            }
            if backend.read(app).presets_dirty {
                super::flush(&backend, app);
            }
        });
    })
    .detach();
}

/// Ordinary switching owns report filters, chart handover, detached slots and sibling wakeups.
fn apply(shell: &mut Shell, plan: &mut Plan, window: &mut Window, cx: &mut Context<Shell>) {
    let mode = plan.commit.mode;
    let mut peers = plan.take_install();
    let id = &plan.id;
    let mut state = shell.backend.update(cx, |b, c| {
        let state = plan.publish(b, c);
        if plan.place_owner {
            b.preset_windows
                .place_main
                .insert(window.window_handle().window_id(), (mode, id.clone()));
            if plan.effect == Effect::Close {
                crate::shell::presets::windows::schedule(b, c);
            }
        }
        b.presets.users.clone_from(&state.users);
        b.presets.library.clone_from(&state.library);
        b.presets.refresh_removed_blocks();
        b.presets.user_formats.clone_from(&state.user_formats);
        b.presets.drafts.clone_from(&state.drafts);
        b.presets.invalidate_rows();
        c.notify();
        state
    });
    if plan.effect == Effect::Close {
        shell
            .backend
            .update(cx, crate::panels::instance::own::slots::republish);
        close(shell, window, cx);
        return;
    }
    // A guard raised during the write may delay installation. Record late peer choices
    // before that decision so the eventual installation reads the same destination.
    let group = &plan.commit.group;
    let others = if mode == PresetMode::Auto && plan.effect == Effect::Apply {
        other_auto_groups(&state, group, |g| shell.backend.read(cx).workspace_mode(g))
    } else {
        Vec::new()
    };
    if matches!(plan.effect, Effect::Apply | Effect::Navigate) {
        let mut active = others.clone();
        active.push(group.clone());
        peers.refresh_peer_sections(
            &mut state,
            &active,
            &mut shell.unmeasured_lease(mode, window, cx),
            false,
        );
    }
    let mut destination = state.resolved(group, id, |i| factory(mode, i));
    if plan.effect == Effect::Navigate {
        destination.retain(|key, _| matches!(key.as_str(), "blocks" | "manual_dock"));
    }
    peers.refresh_legacy_tabs(&mut state, &others, &destination, shell, cx);
    if let Some(reason) = shell.preset_refusal(mode, cx) {
        // A guard arrived after staging. Reconciliation applies the already durable choice.
        shell.backend.update(cx, |b, c| {
            b.presets = state;
            crate::panels::instance::own::slots::republish(b, c);
            if matches!(plan.effect, Effect::Apply | Effect::Navigate) {
                peers.postpone(b);
            }
            b.presets_dirty = true;
            c.notify();
        });
        close(shell, window, cx);
        shell.editor_problem(Some(reason), cx);
        return;
    }
    if plan.effect == Effect::Adopt {
        shell.picker.close_editor();
        if let Err(reason) = shell.adopt_copy(mode, id, window, cx) {
            shell.editor_problem(Some(reason), cx);
        }
        return;
    }
    if mode == PresetMode::Auto {
        state.pending_auto_apply = false;
    } else {
        state.group_mut(group).pending_manual_apply = false;
    }
    let mut ctx = shell.lease(mode, window, cx);
    if plan.effect == Effect::Navigate {
        ctx.apply_sections(mode, id, &destination, true);
    } else {
        ctx.apply(mode, id, &destination, true);
    }
    ctx.apply_auto_groups(&mut state, id, others);
    ctx.publish(state);
    if plan.commit.base.library != plan.commit.journal.library {
        shell
            .backend
            .update(cx, crate::panels::instance::own::slots::republish);
    }
    if plan.effect == Effect::Navigate && mode == PresetMode::Auto {
        // The shared AUTO topology is intentionally untouched. Activate local strips only.
        let shown = shell
            .backend
            .read(cx)
            .presets
            .groups
            .get(group)
            .map(|g| g.live_auto.blocks.shown.clone())
            .unwrap_or_default();
        if !shown.is_empty() {
            shell.dock.update(cx, |dock, app| {
                for name in shown {
                    dock.activate_panel_by_name(&name, window, app);
                }
            });
        }
    }
    close(shell, window, cx);
}
