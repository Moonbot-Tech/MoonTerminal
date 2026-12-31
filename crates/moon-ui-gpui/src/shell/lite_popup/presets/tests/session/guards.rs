//! A stale action must recheck the same guards as the live picker. Tour stays available.

use super::*;
use crate::{
    shell::{
        editor::session,
        lite_popup::presets::{PresetRefusal, Problem, mine},
    },
    tour,
};
use gpui::{Modifiers, VisualTestContext, px, size};
use moon_core::config::presets::{PresetId, PresetName};

/// The shell dismisses its root menu on entry. Dispatch outside any lease on Root.
fn dispatch(t: &mut Terminal, action: Action) {
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    v.update(|w, c| t.shell.update(c, |s, cx| s.preset_action(action, w, cx)));
    t.settle();
}

/// An actual personal baseline keeps its localized label. Text typed into Save As
/// is literal even if it happens to be the very dictionary key of that baseline.
#[test]
fn the_personal_baseline_has_no_rename_or_delete_and_a_copy_keeps_its_typed_name() {
    run(
        concat!(
            module_path!(),
            "::the_personal_baseline_has_no_rename_or_delete_and_a_copy_keeps_its_typed_name"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let personal = mine(mode);
            let typed = "presets.name.mine";
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            t.backend.update(&mut t.cx, |b, _| {
                assert_eq!(b.presets.active(GROUP, mode), personal);
                b.presets
                    .baselines
                    .entry(GROUP.into())
                    .or_default()
                    .entry(personal.clone())
                    .or_default();
            });
            assert!(v.debug_bounds("preset-edit").is_some());
            assert!(v.debug_bounds("preset-delete").is_none());
            dispatch(t, Action::Edit);
            t.with_shell(|s, _, cx| {
                let editor = s.editing.as_ref().unwrap().read(cx);
                assert_eq!(editor.record.draft.preset().id, personal);
                assert!(!session::name_editable(editor, s.backend.read(cx)));
            });
            v.update(|w, app| t.shell.update(app, |s, cx| session::cancel(s, w, cx)));
            t.settle();
            t.act(|s, w, cx| s.set_preset_picker_open(true, w, cx));
            dispatch(t, Action::SaveAs);
            t.with_shell(|s, w, cx| {
                s.picker
                    .editor
                    .clone()
                    .unwrap()
                    .update(cx, |input, cx| input.set_value(typed, w, cx));
            });
            dispatch(t, Action::Save);
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            t.settle();
            let copy = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
            assert_ne!(copy, personal);
            t.act(|s, w, cx| s.set_preset_picker_open(true, w, cx));
            for code in ["en", "ru", "zh"] {
                rust_i18n::set_locale(code);
                v.update(|w, cx| {
                    w.refresh();
                    let _ = w.draw(cx);
                });
                assert!(v.debug_bounds("preset-delete").is_some());
                t.with_shell(|s, _, cx| {
                    let b = s.backend.read(cx);
                    let (_, rows) = s.picker.cached.as_ref().expect("rendered rows");
                    let original = rows
                        .iter()
                        .find(|row| row.id == personal)
                        .expect("baseline");
                    assert!(!original.own);
                    assert_eq!(original.name, rust_i18n::t!("presets.name.mine"));
                    let row = rows.iter().find(|row| row.id == copy).expect("new preset");
                    assert!(row.own && row.active);
                    assert_eq!(row.name, typed);
                    assert_eq!(active_name(b, GROUP), typed);
                    assert_eq!(
                        b.presets.users.iter().find(|p| p.id == copy).unwrap().name,
                        PresetName::Text(typed.into())
                    );
                });
            }
            dispatch(t, Action::Edit);
            t.with_shell(|s, _, cx| {
                let editor = s.editing.as_ref().unwrap().read(cx);
                assert!(session::name_editable(editor, s.backend.read(cx)));
            });
            v.update(|w, app| t.shell.update(app, |s, cx| session::cancel(s, w, cx)));
        },
    );
}

const PEER: &str = "UNIT_02";

/// Transient group and mode changes can happen between the painted row and its callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guard {
    ReadOnly,
    EditingOrder,
    PeerOrder,
    MissingGroup,
    ModeSwitch,
}

impl Guard {
    /// An order guard is shared across Auto windows, while a changed mode belongs to one click.
    fn refusal(self) -> PresetRefusal {
        match self {
            Self::ReadOnly => PresetRefusal::ReadOnly,
            Self::EditingOrder | Self::PeerOrder => PresetRefusal::OrderEdit,
            Self::MissingGroup => PresetRefusal::MissingGroup,
            Self::ModeSwitch => PresetRefusal::ModeChanged,
        }
    }

    /// Keep the group table stable outside the callback, as it would be on a new valid frame.
    fn attempt(self, t: &mut Terminal, action: Action) {
        let importing = matches!(action, Action::Import) && self != Self::ReadOnly;
        let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
        v.update(|w, app| t.shell.update(app, |s, cx| {
            let hidden = s.backend.update(cx, |b, _| {
                if self == Self::ModeSwitch {
                    b.layout.workspace_mode_by_group.insert(GROUP.into(), WorkspaceMode::Classic);
                }
                (self == Self::MissingGroup).then(|| b.presets.groups.remove(GROUP).unwrap())
            });
            s.preset_action(action, w, cx);
            s.backend.update(cx, |b, _| {
                if let Some(group) = hidden {
                    b.presets.groups.insert(GROUP.into(), group);
                }
                if self == Self::ModeSwitch {
                    b.layout.workspace_mode_by_group.insert(GROUP.into(), WorkspaceMode::AutoTrading);
                }
            });
            assert!(s.preset_picker_open && s.picker.editor.is_none() && s.editing.is_none());
            assert!(tour::hold_in(w.window_handle(), cx).is_none());
            if importing {
                assert!(s.picker.error.is_none());
            } else {
                assert!(matches!(s.picker.error, Some(Problem::Unavailable(reason)) if reason == self.refusal()));
            }
        }));
        assert!(!t.cx.did_prompt_for_new_path());
        assert_eq!(t.cx.did_prompt_for_paths(), importing);
        if importing {
            t.cx.simulate_path_prompt_response(|_| None);
        }
        t.settle();
    }
}

/// A real preset editor in a peer has narrower ownership than an order guard.
/// Editing or deleting its definition must activate the writer without opening a second one.
fn peer_editor(t: &mut Terminal, id: &PresetId) {
    t.choose(id);
    let (writer, window) = t.peer.clone().unwrap();
    let mut other = VisualTestContext::from_window(window.into(), &t.cx);
    other.update(|w, app| {
        writer.update(app, |s, cx| {
            session::open(s, session::Entry::Current, w, cx)
        })
    });
    t.settle();
    let initial = writer.read_with(&t.cx, |s, cx| {
        let editor = s.editing.as_ref().unwrap();
        assert_eq!(&editor.read(cx).record.draft.preset().id, id);
        editor.entity_id()
    });
    for action in [Action::Edit, Action::Delete(id.clone())] {
        t.act(|s, w, cx| s.set_preset_picker_open(true, w, cx));
        dispatch(t, action);
        t.with_shell(|s, w, cx| {
            assert!(!s.preset_picker_open && s.editing.is_none());
            assert!(tour::hold_in(w.window_handle(), cx).is_none());
            assert!(s.backend.read(cx).presets.users.iter().any(|p| &p.id == id));
            assert_eq!(
                writer.read(cx).editing.as_ref().unwrap().entity_id(),
                initial
            );
        });
    }
    other.update(|w, app| writer.update(app, |s, cx| session::cancel(s, w, cx)));
    t.settle();
}

/// Independently test live commands, file prompts, retry and the one unguarded action.
#[test]
fn every_picker_action_rechecks_local_and_shared_refusals() {
    run_with_cores(
        concat!(
            module_path!(),
            "::every_picker_action_rechecks_local_and_shared_refusals"
        ),
        11,
        |t| {
            t.act(|s, w, c| s.set_preset_picker_open(false, w, c));
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.group_mut(PEER);
                b.layout
                    .workspace_mode_by_group
                    .insert(PEER.into(), WorkspaceMode::Classic);
            });
            t.open_peer(PEER, [1094., 606.]);
            t.backend.update(&mut t.cx, |b, cx| {
                for group in [GROUP, PEER] {
                    assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, cx));
                }
            });
            t.settle();
            let mode = PresetMode::Auto;
            let destination = user::snapshot("Destination", mode, Sections::new()).unwrap();
            t.act(|s, _, cx| s.register_import(destination, Vec::new(), cx));
            let target = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.users[0].id.clone());
            let current = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
            assert_ne!(current, target);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(1500.), px(1000.)));
            for guard in [
                Guard::ReadOnly,
                Guard::EditingOrder,
                Guard::PeerOrder,
                Guard::MissingGroup,
                Guard::ModeSwitch,
            ] {
                let order = t.backend.update(&mut t.cx, |b, _| {
                    b.presets_writable = guard != Guard::ReadOnly;
                    match guard {
                        Guard::EditingOrder => Some(b.preset_guards.hold(Some(GROUP.into()))),
                        Guard::PeerOrder => Some(b.preset_guards.hold(Some(PEER.into()))),
                        _ => None,
                    }
                });
                t.act(|s, w, cx| s.set_preset_picker_open(true, w, cx));
                let original = t
                    .backend
                    .read_with(&t.cx, |b, _| b.presets.reset_generation);
                for (name, action) in [
                    ("select", Action::Select(target.clone())),
                    ("reset", Action::Reset(current.clone())),
                    ("delete", Action::Delete(target.clone())),
                    ("save as", Action::SaveAs),
                    ("export", Action::Export),
                    ("import", Action::Import),
                    ("edit", Action::Edit),
                ] {
                    println!("{guard:?} {name}");
                    guard.attempt(t, action);
                    t.backend.read_with(&t.cx, |b, _| {
                        assert_eq!(b.presets.active(GROUP, mode), current);
                        assert_eq!(b.presets.reset_generation, original);
                        assert_eq!(b.presets.users.len(), 1);
                        assert_eq!(b.presets.users[0].id, target);
                        assert!(b.presets.drafts.is_empty());
                    });
                }
                // Even while ordinary actions are blocked, the real Tour button is operable.
                let tour = v.debug_bounds("lite-tour").expect("tour trigger");
                v.simulate_click(tour.center(), Modifiers::none());
                t.settle();
                assert!(v.update(|w, cx| tour::hold_in(w.window_handle(), cx).is_some()));
                v.update(tour::close);
                drop(order);
                t.backend
                    .update(&mut t.cx, |b, _| b.presets_writable = true);
                t.act(|s, w, cx| s.set_preset_picker_open(true, w, cx));
                dispatch(t, Action::SaveAs);
                t.with_shell(|s, _, _| {
                    assert!(s.picker.editor.is_some() && s.picker.error.is_none())
                });
                dispatch(t, Action::Cancel);
                t.act(|s, w, cx| s.set_preset_picker_open(false, w, cx));
            }
            peer_editor(t, &target);
        },
    );
}
