//! Exercise the real editor, serial writer, live dock and picker undo over an isolated profile.

use super::{
    BlockKind, EditOp, Entry, GROUP, PresetMode, act, cancel, drain, edit, load, open, paths, run,
    save, type_name,
};
use crate::shell::presets::tests::terminal::Terminal;
use moon_core::config::presets::{
    actions::{ButtonAction, WindowAction},
    library::{Button, Library, LibraryId, OwnBlock},
};

mod appearance;
mod storage;

/// A launcher is safe to resolve even when there is no chart.
fn button(label: &str) -> OwnBlock {
    OwnBlock::Button(Button {
        action: Some(ButtonAction::Window(WindowAction::Analytics)),
        label: Some(label.into()),
        ..Default::default()
    })
}

/// Use editor gestures to create a named preset containing an independent or linked button.
fn create(t: &mut Terminal, name: &str, from: Option<LibraryId>) -> LibraryId {
    act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
    edit(
        t,
        from.map_or(EditOp::Add(BlockKind::Button), |id| {
            EditOp::Link(BlockKind::Button, id)
        }),
    );
    type_name(t, name);
    let id = t.with_shell(|s, _, c| {
        let entity = s.editing.as_ref().unwrap();
        entity.update(c, |e, cx| {
            let id = e.record.draft.view().blocks.entries["Button"]
                .library_id()
                .unwrap();
            if from.is_none() {
                e.change_own(id, button("Before"), cx);
            }
            id
        })
    });
    let _ = load(t);
    if from.is_none() {
        assert!(!paths::blocks_path().exists());
    }
    t.with_shell(save);
    let state = load(t);
    assert!(state.drafts.is_empty());
    t.with_shell(|s, _, c| {
        assert!(s.editing.is_none());
        assert_eq!(s.preset_pixels(c).0.panel_names(), ["Button"]);
    });
    assert_eq!(
        Library::load(&paths::blocks_path()).get(id),
        Some(&button("Before"))
    );
    id
}

/// Two different preset identities can edit a single entry. Saving the second draft last
/// must retain its layout, and the notice must restore the first writer's published caption.
fn competing_drafts(t: &mut Terminal, simultaneous: bool) {
    use super::{PEER, SIZE, close, peers::peer};
    let key = create(t, "First", None);
    let first = t
        .backend
        .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
    create(t, "Second", Some(key));
    let second = t
        .backend
        .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
    if simultaneous {
        t.open_peer(PEER, SIZE);
        peer(t, |s, w, c| {
            assert!(s.switch_preset(PresetMode::Manual, &first, w, c))
        });
    }
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    act(t, |s, _, c| {
        s.editing
            .as_ref()
            .unwrap()
            .update(c, |e, cx| e.change_own(key, button("Last"), cx))
    });
    edit(t, EditOp::Add(BlockKind::Log));
    if !simultaneous {
        act(t, close);
        t.choose(&first);
    }
    let publish =
        |s: &mut super::Shell, w: &mut super::Window, c: &mut super::Context<super::Shell>| {
            open(s, Entry::Current, w, c);
            s.editing
                .as_ref()
                .unwrap()
                .update(c, |e, cx| e.change_own(key, button("First writer"), cx));
            save(s, w, c);
        };
    if simultaneous {
        peer(t, publish);
    } else {
        act(t, publish);
    }
    drain(t);
    assert_eq!(
        Library::load(&paths::blocks_path()).get(key),
        Some(&button("First writer"))
    );
    if !simultaneous {
        t.choose(&second);
        act(t, |s, w, c| open(s, Entry::Current, w, c));
    }
    act(t, |s, _, c| {
        let draft = &s.editing.as_ref().unwrap().read(c).record.draft;
        assert!(draft.block_state("Log").is_some());
        assert_eq!(
            draft.own(&s.backend.read(c).presets.library, key),
            Some(&button("Last"))
        );
    });
    edit(t, EditOp::Add(BlockKind::Tile));
    act(t, save);
    drain(t);
    assert_eq!(
        Library::load(&paths::blocks_path()).get(key),
        Some(&button("Last"))
    );
    act(t, |s, w, c| {
        assert!(s.editing.is_none());
        assert!(
            s.preset_pixels(c)
                .0
                .panel_names()
                .contains(&"Log".to_owned())
        );
        s.undo_picker(w, c);
    });
    drain(t);
    assert_eq!(
        Library::load(&paths::blocks_path()).get(key),
        Some(&button("First writer"))
    );
}

/// Reopening a kept draft follows a separate refresh path from a visible editor.
#[test]
fn kept_draft_and_second_preset_can_both_publish_the_same_button() {
    run(
        concat!(
            module_path!(),
            "::kept_draft_and_second_preset_can_both_publish_the_same_button"
        ),
        |t| competing_drafts(t, false),
    );
}

/// A library publication reaches the second open editor without closing either window.
#[test]
fn open_windows_rebase_shared_edits_and_last_done_can_be_undone() {
    super::run_with_groups(
        concat!(
            module_path!(),
            "::open_windows_rebase_shared_edits_and_last_done_can_be_undone"
        ),
        true,
        |t| competing_drafts(t, true),
    );
}

/// A lost file is writable. Existing links remain visibly unavailable, even after creating
/// and saving unrelated entries into the replacement file.
#[test]
fn boot_keeps_unavailable_placements_and_allows_replacing_a_lost_file() {
    run(
        concat!(
            module_path!(),
            "::boot_keeps_unavailable_placements_and_allows_replacing_a_lost_file"
        ),
        |t| {
            let key = create(t, "Linked", None);
            let first = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            drain(t);
            let path = paths::blocks_path();
            let mut file: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            file["entries"][0]["block"]["kind"] = serde_json::json!("future");
            std::fs::write(&path, file.to_string()).unwrap();
            for missing in [false, true] {
                if missing {
                    std::fs::rename(&path, path.with_extension("hidden")).unwrap();
                }
                t.backend.update(&mut t.cx, |b, cx| {
                    let mut loaded = crate::startup::boot::load_presets(
                        &[GROUP.to_owned()],
                        &mut b.layout,
                        &b.dock_states,
                        None,
                        &Default::default(),
                        &b.chart_specs,
                        &b.detached,
                        true,
                    )
                    .state;
                    assert!(!loaded.library.read_only());
                    assert!(loaded.library.get(key).is_none());
                    assert!(!loaded.refresh_removed_blocks());
                    let active = loaded.active(GROUP, PresetMode::Manual);
                    let resolved = loaded.resolved(GROUP, &active, |_| Default::default());
                    let blocks: super::BlocksSection =
                        serde_json::from_value(resolved["blocks"].clone()).unwrap();
                    assert_eq!(blocks.entries["Button"].library_id(), Some(key));
                    assert!(loaded.save());
                    b.presets = loaded;
                    cx.notify();
                });
                t.settle();
                let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
                assert!(v.debug_bounds("own-unavailable").is_some());
                assert!(v.debug_bounds("own-button-face").is_none());
            }
            assert!(!path.exists());
            let replacement = create(t, "Replacement", None);
            assert_ne!(replacement, key);
            let recovered = Library::load(&path);
            assert!(recovered.get(key).is_none());
            assert_eq!(recovered.get(replacement), Some(&button("Before")));
            t.choose(&first);
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            assert!(v.debug_bounds("own-unavailable").is_some());
        },
    );
}

/// Cancel must leave both files alone. Done must affect both presets and offer one durable undo.
#[test]
fn shared_button_changes_are_private_until_done_and_reversible_afterwards() {
    run(
        concat!(
            module_path!(),
            "::shared_button_changes_are_private_until_done_and_reversible_afterwards"
        ),
        |t| {
            let key = create(t, "First", None);
            let first = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            assert_eq!(create(t, "Second", Some(key)), key);
            let edit_caption = |t: &mut Terminal| {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                act(t, |s, _, c| {
                    let entity = s.editing.as_ref().unwrap();
                    entity.update(c, |e, cx| e.change_own(key, button("After"), cx));
                    let editor = entity.read(c);
                    let state = &s.backend.read(c).presets;
                    assert_eq!(state.library_uses(key, Some(&editor.record.draft)), 2);
                    assert_eq!(state.library.get(key), Some(&button("Before")));
                    assert!(!super::can_reset(editor, s.backend.read(c)));
                });
                let restarted = load(t);
                let draft = &restarted.drafts.iter().next().unwrap().record.draft;
                assert_eq!(
                    draft.own(&Library::load(&paths::blocks_path()), key),
                    Some(&button("After"))
                );
            };
            edit_caption(t);
            act(t, cancel);
            drain(t);
            assert_eq!(
                Library::load(&paths::blocks_path()).get(key),
                Some(&button("Before"))
            );
            act(t, |s, w, c| s.undo_picker(w, c));
            act(t, save);
            drain(t);
            assert_eq!(
                Library::load(&paths::blocks_path()).get(key),
                Some(&button("After"))
            );
            t.with_shell(|s, _, c| {
                assert_eq!(
                    s.backend.read(c).presets.library.get(key),
                    Some(&button("After"))
                );
                assert!(
                    s.picker
                        .notices
                        .message
                        .as_ref()
                        .is_some_and(|text| text.contains('2'))
                );
            });
            act(t, |s, w, c| s.undo_picker(w, c));
            drain(t);
            assert_eq!(
                Library::load(&paths::blocks_path()).get(key),
                Some(&button("Before"))
            );
            t.choose(&first);
            t.with_shell(|s, _, c| {
                assert_eq!(
                    s.backend
                        .read(c)
                        .block(GROUP, "Button")
                        .and_then(|b| b.library_id()),
                    Some(key)
                )
            });
        },
    );
}

/// A mixed deletion and edit is one transaction even though only one entry is shared.
#[test]
fn one_notice_reverts_shared_deletion_private_edit_and_addition() {
    run(
        concat!(
            module_path!(),
            "::one_notice_reverts_shared_deletion_private_edit_and_addition"
        ),
        |t| {
            let shared = create(t, "First", None);
            create(t, "Second", Some(shared));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Duplicate("Button".into()));
            act(t, save);
            drain(t);
            let before = Library::load(&paths::blocks_path());
            let private = before.entries().find(|row| row.id != shared).unwrap().id;
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Tile));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    e.delete_own(shared, cx);
                    e.change_own(private, button("Private"), cx);
                })
            });
            act(t, save);
            drain(t);
            let published = Library::load(&paths::blocks_path());
            assert_eq!(published.entries().count(), 2);
            assert_eq!(published.get(private), Some(&button("Private")));
            assert!(published.get(shared).is_none());
            act(t, |s, w, c| {
                let body = s.picker.notices.message.as_ref().unwrap();
                assert!(
                    body.contains("changed 1")
                        && body.contains("deleted 1")
                        && body.contains("added 1"),
                    "{body}"
                );
                s.undo_picker(w, c);
            });
            drain(t);
            let restored = Library::load(&paths::blocks_path());
            assert!(restored.entries().eq(before.entries()));
            act(t, |s, _, c| {
                let panels = s.preset_pixels(c).0.panel_names();
                assert_eq!(panels.len(), 2);
                assert!(panels.iter().all(|n| n.starts_with("Button")), "{panels:?}");
            });
        },
    );
}

/// A later placement of a new card in another preset retires the whole undo notice.
#[test]
fn shared_undo_cannot_delete_an_addition_that_another_preset_has_placed() {
    run(
        concat!(
            module_path!(),
            "::shared_undo_cannot_delete_an_addition_that_another_preset_has_placed"
        ),
        |t| {
            let key = create(t, "First", None);
            create(t, "Second", Some(key));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Tile));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    e.change_own(key, button("Published"), cx);
                })
            });
            act(t, save);
            drain(t);
            let published = Library::load(&paths::blocks_path());
            let added = published.entries().find(|row| row.id != key).unwrap().id;
            act(t, |s, _, c| {
                let Some(crate::shell::notices::Undo::Library(undo)) = &s.picker.notices.undo
                else {
                    panic!("shared edit should have an undo");
                };
                let undo = undo.clone();
                assert!(undo.current(&s.backend.read(c).presets));
                s.backend.update(c, |b, _| {
                    let mut other = moon_core::config::presets::user::snapshot(
                        "Third",
                        PresetMode::Manual,
                        Default::default(),
                    )
                    .unwrap();
                    let mut draft = moon_core::config::presets::Draft::open(
                        other.clone(),
                        &[],
                        12,
                        Default::default(),
                        Default::default(),
                    )
                    .unwrap();
                    draft
                        .apply_in(
                            &b.presets.library,
                            EditOp::Link(BlockKind::Tile, added),
                            moon_core::config::presets::Area {
                                size: super::SIZE,
                                gap: 8.,
                            },
                            |_| None,
                        )
                        .unwrap();
                    draft.sections().merge_into(&mut other.sections).unwrap();
                    b.presets
                        .add_user(&paths::user_presets_dir(), other, &[], false)
                        .unwrap();
                });
                assert!(!undo.current(&s.backend.read(c).presets));
                assert!(!undo.submit(s, c));
            });
            drain(t);
            assert_eq!(Library::load(&paths::blocks_path()), published);
        },
    );
}

/// A deleted entry must vanish from both layouts, even after switching and loading from disk.
#[test]
fn global_deletion_and_notice_undo_restore_the_same_placements() {
    run(
        concat!(
            module_path!(),
            "::global_deletion_and_notice_undo_restore_the_same_placements"
        ),
        |t| {
            let key = create(t, "First", None);
            let first = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            create(t, "Second", Some(key));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    e.delete_own(key, cx);
                    assert!(e.record.draft.view().dock.panel_names().is_empty());
                    e.undo(cx);
                    assert_eq!(e.record.draft.view().dock.panel_names(), ["Button"]);
                    e.redo(cx);
                });
            });
            act(t, save);
            let mut state = load(t);
            state.library = Library::load(&paths::blocks_path()).into();
            assert!(state.library.get(key).is_none());
            for p in &state.users {
                let resolved = state.resolved(GROUP, &p.id, |_| Default::default());
                assert!(!serde_json::to_string(&resolved).unwrap().contains("Button"));
            }
            t.with_shell(|s, _, c| {
                assert!(
                    !s.preset_pixels(c)
                        .0
                        .panel_names()
                        .contains(&"Button".into())
                )
            });
            act(t, |s, w, c| s.undo_picker(w, c));
            drain(t);
            assert_eq!(
                Library::load(&paths::blocks_path()).get(key),
                Some(&button("Before"))
            );
            t.with_shell(|s, _, c| assert_eq!(s.preset_pixels(c).0.panel_names(), ["Button"]));
            t.choose(&first);
            t.with_shell(|s, _, c| assert_eq!(s.preset_pixels(c).0.panel_names(), ["Button"]));
        },
    );
}
