//! Run the session against an isolated profile, actual windows and the serial persistence worker.

use gpui::AnyWindowHandle;
use moon_core::config::{
    WorkspaceMode, paths,
    presets::{LoadResult, ids::BlockKind, sections::blocks::BlocksSection},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

use super::super::NameIssue;
use super::*;
use crate::{
    shell::presets::tests::{copies, terminal::Terminal},
    test_support::fixtures,
};

mod bars;
mod buttons;
mod charts;
mod columns;
mod live_rows;
mod look;
mod own;
mod own_base;
mod own_live;
mod peers;
mod transfer;
mod walk;
mod windows;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const SIZE: [f32; 2] = [1600., 900.];
const MARKET: &str = "XALPHAUSDT";

/// Each process has its own public profile paths. No test borrows a user's installed catalogue.
fn run(test: &str, check: fn(&mut Terminal)) {
    run_with_groups(test, false, check);
}

/// The synthetic roster gives every ten cores one group. An AUTO peer needs a configured owner.
fn run_with_groups(test: &str, paired: bool, check: fn(&mut Terminal)) {
    run_with_roster(test, if paired { 11 } else { 3 }, check);
}

/// A third group lets a MANUAL window remain open while the other two share an AUTO edit.
fn run_with_roster(test: &str, cores: usize, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _en = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(cores, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                if cores >= 11 {
                    let store = b.session.store_mut();
                    store.ensure(11);
                    store
                        .core_mut(11)
                        .expect("peer core")
                        .apply(moon_core::feed::FeedMsg::Status(
                            moon_core::feed::ConnStatus::Ready,
                        ));
                    copies::seed_markets(b, 11);
                }
                for group in [GROUP, PEER] {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::Classic);
                    b.presets.group_mut(group);
                }
                b.presets_writable = true;
                b.persist_allowed = true;
                b.auto_dock_automatic_persistence_allowed = true;
            });
            let mut t = Terminal::open(cx, backend, GROUP, SIZE, Some((1, MARKET.into())));
            check(&mut t);
            drain(&mut t);
        });
    });
}

/// The entry gate needs to dismiss the root menu. Leave Root unleased as a real click does.
fn act<R>(
    t: &mut Terminal,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
) -> R {
    let result = AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, w, c| t.shell.update(c, |s, c| f(s, w, c)))
        .unwrap();
    t.settle();
    result
}

/// The first draw precedes the pane's bounds callback. Its full-size cards must not jump.
#[test]
fn library_first_frame_has_pictures() {
    run(
        concat!(module_path!(), "::library_first_frame_has_pictures"),
        |t| {
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            v.update(|w, c| {
                t.shell
                    .update(c, |s, c| open(s, Entry::New { empty: true }, w, c));
                w.refresh();
                let _ = w.draw(c);
            });
            crate::shell::editor::tests::FIRST_ART
                .with(|first| assert_eq!(first.get(), Some(&52.)));
            let first = v.debug_bounds("editor-card-ChartTabs").unwrap();
            assert!(first.size.height >= gpui::px(52. + 16.), "{first:?}");
            t.settle();
            assert_eq!(
                v.debug_bounds("editor-card-ChartTabs").unwrap().size.height,
                first.size.height
            );
            act(t, cancel);
        },
    );
}

/// Wait for the worker and then deliver the UI acknowledgement, including its final journal write.
fn drain(t: &mut Terminal) {
    t.backend
        .update(&mut t.cx, |b, _| b.finish_pending_persistence());
    t.settle();
    t.backend
        .update(&mut t.cx, |b, _| b.finish_pending_persistence());
}

/// Use the production journal and catalogue readers at every simulated restart.
fn load(t: &mut Terminal) -> PresetState {
    drain(t);
    let LoadResult::Loaded(mut state) = PresetState::load() else {
        panic!("journal missing")
    };
    state.load_users(&paths::user_presets_dir());
    *state
}

/// Every profile file except the journal, which Cancel must restore separately.
type Profile = BTreeMap<PathBuf, Vec<u8>>;

/// A draft save can leave its temporary file visible for several complete scans.
/// Wait for the serial writer even when the last gesture has already painted.
fn profile(t: &mut Terminal) -> Profile {
    drain(t);
    stable_profile(read_profile)
}

/// A rename invalidates the whole pass. Only accept two consecutive complete snapshots.
fn stable_profile(mut scan: impl FnMut() -> io::Result<Profile>) -> Profile {
    const LIMIT: usize = 8;
    let mut previous = None;
    for _ in 0..LIMIT {
        match scan() {
            Ok(files) if previous.as_ref() == Some(&files) => return files,
            Ok(files) => previous = Some(files),
            Err(error) if error.kind() == io::ErrorKind::NotFound => previous = None,
            Err(error) => panic!("cannot read private profile: {error}"),
        }
    }
    panic!("private profile did not stabilize after {LIMIT} scans");
}

/// Read each file in full, including any temporary file left behind by a failed save.
fn read_profile() -> io::Result<Profile> {
    let mut files = BTreeMap::new();
    let root = paths::cfg_dir();
    if !root.try_exists()? {
        return Ok(files);
    }
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.metadata()?.is_dir() {
                dirs.push(path);
            } else if path != paths::presets_state_path() {
                let bytes = fs::read(&path)?;
                files.insert(path, bytes);
            }
        }
    }
    Ok(files)
}

/// Name every added, removed or modified file without printing its bytes.
#[track_caller]
fn assert_profile(t: &mut Terminal, before: &Profile) {
    let after = profile(t);
    let changes = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect::<BTreeSet<_>>();
    assert!(changes.is_empty(), "profile changed: {changes:?}");
}

/// Matching scans across a failed read must not hide a later rewrite or deletion.
#[test]
fn profile_restarts_after_a_rename() {
    let old = Profile::from([("first".into(), vec![1]), ("second".into(), vec![2])]);
    let new = Profile::from([("first".into(), vec![3])]);
    let mut scans = [
        Ok(old.clone()),
        Err(io::ErrorKind::NotFound.into()),
        Ok(old),
        Ok(new.clone()),
        Ok(new.clone()),
    ]
    .into_iter();
    assert!(stable_profile(|| scans.next().expect("two equal scans")) == new);
    assert!(scans.next().is_none());
}

/// Pending writes count as live edits too, even if a timer has yet to flush them.
fn live(t: &mut Terminal) -> Value {
    t.with_shell(|s, _, c| {
        let b = s.backend.read(c);
        let mut state = b.presets.clone();
        state.drafts = Default::default();
        json!({
            "size": b.write_aligned_order_sizes(GROUP),
            "exit": b.write_aligned_group_exit(GROUP),
            "core": b.active_trade_core(GROUP),
            "main": b.main_chart_target(GROUP),
            "window": format!("{:?}",b.window_target(GROUP)),
            "order_revision": b.order_size_rev,
            "tabs": b.chart_specs,
            "layout": b.layout,
            "state": state,
            "dock": s.preset_pixels(c).0,
        })
    })
}

/// Keep all scene operations on the same entry point as the editing controls.
fn edit(t: &mut Terminal, op: EditOp) {
    act(t, |s, _, c| {
        let editor = s.editing.clone().expect("editor open");
        editor.update(c, |e, c| e.apply(op, c).expect("accepted"));
    });
}

/// Simulate the name field, including its separate acknowledgement in the journal.
fn type_name(t: &mut Terminal, name: &str) {
    act(t, |s, _, c| {
        let editor = s.editing.clone().expect("editor");
        editor.update(c, |e, c| {
            e.name = name.to_string();
            remember(e, c);
        });
    });
}

/// A report may outlive a cancellation, a restored name and a separately published copy.
#[test]
fn open_report_remembers_restored_renamed_and_copied_presets() {
    run(
        concat!(
            module_path!(),
            "::open_report_remembers_restored_renamed_and_copied_presets"
        ),
        |t| {
            t.choose(&PresetId::builtin("scalping"));
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Orders));
            type_name(t, "DRAFT_A");
            let draft = load(t)
                .drafts
                .iter()
                .next()
                .expect("provisional draft")
                .clone();
            act(t, cancel);
            assert!(load(t).drafts.is_empty());
            let names =
                t.cx.update(|cx| crate::problem_report::work::tests::watch_presets(&t.backend, cx));
            assert!(!names().iter().any(|name| name == "DRAFT_A"));
            act(t, |s, w, c| assert!(restore(s, &draft, w, c)));
            assert!(names().iter().any(|name| name == "DRAFT_A"));
            type_name(t, "DRAFT_B");
            type_name(t, "DRAFT_C");
            act(t, cancel);
            let retained = names();
            for expected in ["DRAFT_A", "DRAFT_B", "DRAFT_C"] {
                assert!(retained.iter().any(|name| name == expected), "{expected}");
            }
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, w, c| save_as(s, "COPY_A".into(), w, c));
            assert!(
                load(t)
                    .users
                    .iter()
                    .any(|p| p.name == PresetName::Text("COPY_A".into()))
            );
            assert!(names().iter().any(|name| name == "COPY_A"));
        },
    );
}

/// Settings keeps changing the live dock. Reconcile borrowed panels after each operation
/// without changing even the undo history of the scene mounted over it.
#[test]
fn settings_dock_requests_rebind_borrowed_views_without_editing_the_draft() {
    use crate::shell::editor::tests::SYNCS;
    run(
        concat!(
            module_path!(),
            "::settings_dock_requests_rebind_borrowed_views_without_editing_the_draft"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            let ed = act(t, |s, _, _| s.editing.as_ref().unwrap().clone());
            let before = ed.read_with(&t.cx, |e, _| json!(e.record));
            let books = |t: &mut Terminal| {
                act(t, |s, _, c| {
                    s.preset_pixels(c)
                        .0
                        .panel_names()
                        .contains(&"ExchangeBooks".into())
                })
            };
            assert!(!books(t));
            for add in [true, false, true] {
                let previous = SYNCS.get();
                t.backend.update(&mut t.cx, |b, c| {
                    if add {
                        b.request_open_dock_panel(GROUP, "ExchangeBooks", c);
                    } else {
                        b.request_dock_layout_reset(c);
                    }
                });
                t.settle();
                assert_eq!(books(t), add);
                assert!(
                    SYNCS.get() > previous,
                    "scene still borrows old views after add={add}"
                );
                assert_eq!(ed.read_with(&t.cx, |e, _| json!(e.record)), before);
            }
            act(t, cancel);
            assert!(books(t));
        },
    );
}

/// A damaged newer file may be restored later. It cannot monopolize the Resume action now.
#[test]
fn resume_skips_unreadable_files_and_offers_them_again_after_repair() {
    run(
        concat!(
            module_path!(),
            "::resume_skips_unreadable_files_and_offers_them_again_after_repair"
        ),
        |t| {
            let id = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            let first = act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .read(c)
                    .record
                    .draft
                    .preset()
                    .id
                    .clone()
            });
            act(t, close);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            act(t, close);
            drain(t);
            let file =
                moon_core::config::presets::user::file(&paths::user_presets_dir(), &id).unwrap();
            let bytes = fs::read(&file).unwrap();
            fs::write(&file, b"{").unwrap();
            let loaded = load(t);
            assert_eq!(loaded.drafts.iter().count(), 2);
            t.backend.update(&mut t.cx, |b, _| b.presets = loaded);
            act(t, |s, w, c| {
                assert_eq!(
                    interrupted(s, s.backend.read(c)).unwrap().preset().id,
                    first
                );
                open(s, Entry::Resume, w, c);
                assert_eq!(
                    s.editing.as_ref().unwrap().read(c).record.draft.preset().id,
                    first
                );
                cancel(s, w, c);
                assert!(interrupted(s, s.backend.read(c)).is_none());
            });
            fs::write(&file, bytes).unwrap();
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.load_users(&paths::user_presets_dir());
            });
            act(t, |s, w, c| {
                open(s, Entry::Resume, w, c);
                let restored = &s.editing.as_ref().unwrap().read(c).record.draft;
                assert_eq!(restored.preset().id, id);
                assert!(restored.can_undo());
            });
            act(t, cancel);
        },
    );
}

/// Inspecting an untouched preset must not replace the only way to undo a previous cancellation.
#[test]
fn quiet_cancel_preserves_the_previous_offer() {
    run(
        concat!(
            module_path!(),
            "::quiet_cancel_preserves_the_previous_offer"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, cancel);
            assert!(act(t, |s, _, _| s.picker.notices.message.is_none()
                && s.picker.notices.undo.is_none()));
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            let provisional = act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .read(c)
                    .record
                    .draft
                    .preset()
                    .id
                    .clone()
            });
            act(t, cancel);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, cancel);
            act(t, |s, w, c| {
                s.undo_picker(w, c);
                let restored = &s.editing.as_ref().unwrap().read(c).record.draft;
                assert_eq!(restored.preset().id, provisional);
                assert!(restored.can_undo());
            });
            act(t, cancel);
        },
    );
}

/// Distinguish dropped scene state from a saved tab or a hidden change to trade controls.
#[test]
fn cancel_is_byte_exact_and_restores_the_entire_undo_branch() {
    run(
        concat!(
            module_path!(),
            "::cancel_is_byte_exact_and_restores_the_entire_undo_branch"
        ),
        |t| {
            let id = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            let before = profile(t);
            assert!(!before.is_empty());
            t.backend.read_with(&t.cx, |b, _| assert!(b.presets.save()));
            let journal = fs::read(paths::presets_state_path()).expect("original journal");
            let initial = live(t);
            for sell in [false, true] {
                act(t, |s, w, c| {
                    s.open_preset_edit(0, sell, w, c);
                    let input = if sell { &s.sell_input } else { &s.size_input };
                    input.update(c, |field, c| field.set_value("234.56", w, c));
                    open(s, Entry::Current, w, c);
                });
                assert_eq!(live(t), initial);
                assert!(load(t).drafts.get(&id, PresetMode::Manual).is_some());
                for op in [
                    EditOp::Add(BlockKind::Log),
                    EditOp::Duplicate("Orders".into()),
                    EditOp::Remove("Log".into()),
                ] {
                    edit(t, op);
                    let persisted = load(t);
                    assert_eq!(persisted.active(GROUP, PresetMode::Manual), id);
                    assert!(
                        persisted
                            .drafts
                            .get(&id, PresetMode::Manual)
                            .expect("kept")
                            .record
                            .draft
                            .can_undo()
                    );
                    assert_profile(t, &before);
                    assert_eq!(live(t), initial);
                }
                let draft = load(t)
                    .drafts
                    .take(&id, PresetMode::Manual)
                    .expect("history");
                act(t, cancel);
                assert!(load(t).drafts.is_empty());
                assert!(
                    fs::read(paths::presets_state_path()).expect("cancelled") == journal,
                    "presets.json changed after Cancel"
                );
                assert_eq!(live(t), initial);
                assert_profile(t, &before);
                act(t, |s, w, c| assert!(restore(s, &draft, w, c)));
                t.with_shell(|s, _, c| {
                    let e = s.editing.as_ref().unwrap().read(c);
                    assert!(e.record.draft.can_undo());
                    assert_eq!(e.record.draft.view(), draft.record.draft.view());
                });
                act(t, cancel);
                assert_profile(t, &before);
                assert!(
                    fs::read(paths::presets_state_path()).expect("cancelled again") == journal,
                    "presets.json changed after the second Cancel"
                );
            }
        },
    );
}

/// A new identity has no file until Done. Losing the owner cannot publish its temporary dock.
#[test]
fn new_empty_and_current_resume_at_the_last_gesture_after_shutdown() {
    run(
        concat!(
            module_path!(),
            "::new_empty_and_current_resume_at_the_last_gesture_after_shutdown"
        ),
        |t| {
            let source = PresetId::builtin("scalping");
            t.choose(&source);
            for entry in [
                Entry::New { empty: true },
                Entry::New { empty: false },
                Entry::Current,
            ] {
                let initial = live(t);
                act(t, |s, w, c| open(s, entry, w, c));
                let (id, original) = t.with_shell(|s, _, c| {
                    let e = s.editing.as_ref().expect("open").read(c);
                    assert_eq!(
                        name_editable(e, s.backend.read(c)),
                        matches!(entry, Entry::New { .. })
                    );
                    assert_eq!(
                        e.record.draft.view().dock.panel_names().is_empty(),
                        matches!(entry, Entry::New { empty: true })
                    );
                    (
                        e.record.draft.preset().id.clone(),
                        e.record.draft.view().clone(),
                    )
                });
                edit(t, EditOp::Add(BlockKind::Figures));
                let persisted = load(t);
                assert_eq!(persisted.active(GROUP, PresetMode::Manual), source);
                assert!(persisted.users.is_empty());
                assert!(persisted.drafts.open.is_empty());
                let saved = persisted
                    .drafts
                    .get(&id, PresetMode::Manual)
                    .expect("interrupted")
                    .clone();
                assert!(valid_draft(&persisted, &saved));
                assert_eq!(live(t), initial);
                // Drop this window's registration and restart from disk, never from the editor entity.
                act(t, |s, w, c| {
                    s.editing = None;
                    s.backend.update(c, |b, c| {
                        gate::closed(b, w.window_handle().window_id(), c);
                        b.presets = persisted;
                        c.notify();
                    });
                });
                act(t, |s, w, c| {
                    assert!(interrupted(s, s.backend.read(c)).is_some());
                    open(
                        s,
                        if matches!(entry, Entry::Current) {
                            Entry::Current
                        } else {
                            Entry::Resume
                        },
                        w,
                        c,
                    );
                });
                t.with_shell(|s, _, c| {
                    let mut draft = s
                        .editing
                        .as_ref()
                        .expect("resumed")
                        .read(c)
                        .record
                        .draft
                        .clone();
                    assert_eq!(draft.view(), saved.record.draft.view());
                    assert!(draft.undo());
                    assert_eq!(draft.view(), &original);
                });
                act(t, cancel);
                assert!(load(t).drafts.is_empty());
            }
        },
    );
}

/// A provisional preset keeps its own identity when a collision is confirmed on the second press.
#[test]
fn done_from_empty_checks_its_name_without_publishing_a_partial_copy() {
    run(
        concat!(
            module_path!(),
            "::done_from_empty_checks_its_name_without_publishing_a_partial_copy"
        ),
        |t| {
            let prior = PresetId::builtin("scalping");
            t.choose(&prior);
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Orders));
            type_name(t, "Scalping");
            act(t, save);
            let id = t.with_shell(|s,_,c| {
            let e = s.editing.as_ref().expect("confirm").read(c);
            assert!(matches!(e.issue.as_ref(),Some(Issue::Name(NameIssue::Taken{free})) if free=="Scalping 2"));
            assert_eq!(e.name,"Scalping 2");
            e.record.draft.preset().id.clone()
        });
            let before = load(t);
            assert!(before.users.is_empty());
            assert_eq!(before.active(GROUP, PresetMode::Manual), prior);
            t.with_shell(save);
            let state = load(t);
            assert_eq!(state.active(GROUP, PresetMode::Manual), id);
            assert!(state.drafts.is_empty());
            assert_eq!(state.users.len(), 1);
            assert_eq!(state.users[0].name, PresetName::Text("Scalping 2".into()));
            t.with_shell(|s, _, c| assert_eq!(s.preset_pixels(c).0.panel_names(), ["Orders"]));
            t.choose(&prior);
            t.with_shell(|s, _, c| {
                assert!(
                    s.preset_pixels(c)
                        .0
                        .panel_names()
                        .contains(&"ChartTabs".to_owned())
                )
            });
        },
    );
}

/// If activation fails after the definition has reached disk, preserve the new copy but
/// rewrite the still-active selection through the same deferred journal path as a real reply.
#[test]
fn refused_copy_adoption_requeues_the_live_selection() {
    run(
        concat!(
            module_path!(),
            "::refused_copy_adoption_requeues_the_live_selection"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let (source, copy) = t.with_shell(|s, w, c| {
                let (source, copy, guard) = s.backend.update(c, |b, _| {
                    let source = b.presets.active(GROUP, mode);
                    let copy = moon_core::config::presets::user::snapshot(
                        "One",
                        mode,
                        moon_core::config::presets::Sections::new(),
                    )
                    .unwrap();
                    let id = b
                        .presets
                        .add_user(&paths::user_presets_dir(), copy, &[], false)
                        .unwrap();
                    let mut disk = b.presets.clone();
                    disk.group_mut(GROUP).active_manual = id.clone();
                    assert!(disk.save());
                    b.presets_dirty = false;
                    (source, id, b.preset_guards.hold(Some(GROUP.into())))
                });
                assert!(s.adopt_copy(mode, &copy, w, c).is_err());
                assert!(s.backend.read(c).presets_dirty);
                flush(&s.backend, c);
                drop(guard);
                (source, copy)
            });
            let saved = load(t);
            assert_eq!(saved.active(GROUP, mode), source);
            assert!(saved.users.iter().any(|p| p.id == copy));
        },
    );
}

/// A rejected copy and a failed copy keep the source's typed name. Done after closing the
/// copy field must rewrite the source, without making the earlier proposed copy.
#[test]
fn recovery_done_never_retries_a_failed_save_as_or_remembers_its_name() {
    run(
        concat!(
            module_path!(),
            "::recovery_done_never_retries_a_failed_save_as_or_remembers_its_name"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            type_name(t, "Original");
            act(t, |s, w, c| save_as(s, "Pairs".into(), w, c));
            t.with_shell(|s,_,c| {
            let e=s.editing.as_ref().unwrap().read(c);
            assert!(matches!(e.issue.as_ref(),Some(Issue::Name(NameIssue::Taken{free})) if free=="Pairs 2"));
            assert_eq!(e.name,"Original");
        });
            assert_eq!(load(t).drafts.get(&id, mode).unwrap().name, "Original");
            fs::create_dir(paths::preset_commit_path()).expect("busy");
            t.with_shell(|s, w, c| save_as(s, "Pairs 2".into(), w, c));
            drain(t);
            fs::remove_dir(paths::preset_commit_path()).expect("retry available");
            let reopened = load(t);
            assert_eq!(
                reopened.drafts.get(&id, mode).expect("interrupted").name,
                "Original"
            );
            t.with_shell(|s, w, c| {
                assert_ne!(s.picker.retry.as_ref().expect("failed copy").id, id);
                assert_eq!(s.editing.as_ref().unwrap().read(c).name, "Original");
                save(s, w, c);
            });
            let saved = load(t);
            assert_eq!(saved.active(GROUP, mode), id);
            assert_eq!(saved.users.len(), 1);
            assert_eq!(saved.users[0].name, PresetName::Text("Original".into()));
            assert!(
                saved.users[0].sections["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
            assert!(saved.drafts.is_empty());
        },
    );
}

/// Refusal keeps the scene editable, pending submission is private, and Retry reuses the same UUID.
#[test]
fn names_and_write_failure_leave_one_retryable_save_as() {
    run(
        concat!(
            module_path!(),
            "::names_and_write_failure_leave_one_retryable_save_as"
        ),
        |t| {
            let source = PresetId::builtin("scalping");
            t.choose(&source);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            let initial = live(t);
            act(t, |s, w, c| save_as(s, " ".into(), w, c));
            t.with_shell(|s, _, c| {
                let e = s.editing.as_ref().unwrap().read(c);
                assert!(matches!(e.issue, Some(Issue::Name(NameIssue::Invalid))));
                assert_eq!(free_name(e, s.backend.read(c)), "Scalping 2");
            });
            act(t, |s, w, c| save_as(s, "Scalping".into(), w, c));
            t.with_shell(|s,_,c| {
            let e = s.editing.as_ref().unwrap().read(c);
            assert!(matches!(e.issue.as_ref(),Some(Issue::Name(NameIssue::Taken{free})) if free=="Scalping 2"));
        });
            drain(t);
            fs::create_dir(paths::preset_commit_path()).expect("unwritable stage");
            t.with_shell(|s, w, c| {
                save_as(s, "Scalping 2".into(), w, c);
                assert!(s.editing.as_ref().unwrap().read(c).saving);
                assert!(s.backend.read(c).presets.users.is_empty());
                cancel(s, w, c);
                assert!(s.editing.is_some());
            });
            drain(t);
            assert_eq!(live(t), initial);
            let destination = t.with_shell(|s, _, c| {
                let e = s.editing.as_ref().expect("retry").read(c);
                assert!(matches!(e.issue, Some(Issue::Write)) && !e.saving);
                s.picker.retry.as_ref().expect("frozen plan").id.clone()
            });
            fs::remove_dir(paths::preset_commit_path()).expect("repair");
            t.with_shell(|s, w, c| save_as(s, "Scalping 2".into(), w, c));
            let state = load(t);
            assert_eq!(state.users.len(), 1);
            assert_eq!(state.active(GROUP, PresetMode::Manual), destination);
            assert_eq!(state.users[0].name, PresetName::Text("Scalping 2".into()));
            assert!(state.drafts.is_empty());
            t.with_shell(|s, w, c| {
                assert!(s.editing.is_none());
                assert!(!gate::is_edited(s.backend.read(c), w.window_handle()));
                assert!(
                    s.preset_pixels(c)
                        .0
                        .panel_names()
                        .iter()
                        .any(|n| n.starts_with("Log"))
                );
            });
            t.choose(&source);
            t.with_shell(|s, _, c| {
                let fields = s.backend.read(c).presets.resolved(GROUP, &source, |i| {
                    crate::shell::presets::factory(PresetMode::Manual, i)
                });
                assert_ne!(
                    fields.get("manual_dock"),
                    state.users[0].sections.get("manual_dock")
                );
            });
        },
    );
}

/// Undoing a reset must show the remembered override again, even though it was present on entry.
#[test]
fn reset_compares_to_the_definition_after_reopening_an_edited_preset() {
    run(
        concat!(
            module_path!(),
            "::reset_compares_to_the_definition_after_reopening_an_edited_preset"
        ),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Figures));
            t.with_shell(save);
            drain(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let changed = |t: &mut Terminal| {
                t.with_shell(|s, _, c| {
                    can_reset(s.editing.as_ref().unwrap().read(c), s.backend.read(c))
                })
            };
            assert!(changed(t));
            act(t, reset);
            assert!(!changed(t));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, Editor::undo)
            });
            assert!(changed(t));
            act(t, cancel);
        },
    );
}

/// Each blur ends a rename. Reset joins its name and layout restoration into one step.
#[test]
fn typed_names_and_reset_replay_in_order_after_restart() {
    run(
        concat!(
            module_path!(),
            "::typed_names_and_reset_replay_in_order_after_restart"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            // A headless window starts inactive. GPUI emits empty focus paths until activation.
            v.update(|window, _| window.activate_window());
            t.settle();
            v.update(|window, _| assert!(window.is_window_active()));
            for word in ["First", "Second"] {
                let pt = v.debug_bounds("editor-name").unwrap().center();
                v.simulate_mouse_move(pt, None, gpui::Modifiers::none());
                v.simulate_click(pt, gpui::Modifiers::none());
                t.settle();
                v.update(|window, _| assert!(window.is_text_input_active()));
                v.simulate_keystrokes("ctrl-a");
                for letter in word.chars() {
                    v.simulate_input(&letter.to_string());
                }
                v.update(|window, _| window.blur());
                t.settle();
                v.update(|window, _| assert!(!window.is_text_input_active()));
                assert_eq!(
                    act(t, |s, _, c| s
                        .editing
                        .as_ref()
                        .unwrap()
                        .read(c)
                        .name
                        .clone()),
                    word
                );
            }
            act(t, reset);
            let persisted = load(t);
            act(t, close);
            t.backend.update(&mut t.cx, |b, _| b.presets = persisted);
            act(t, |s, w, c| open(s, Entry::Resume, w, c));
            let ed = act(t, |s, _, _| s.editing.as_ref().unwrap().clone());
            for word in ["Second", "First", "Pairs"] {
                ed.update(&mut t.cx, Editor::undo);
                t.settle();
                assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), word);
            }
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            ed.update(&mut t.cx, Editor::redo);
            edit(t, EditOp::Add(BlockKind::Log));
            act(t, reset);
            ed.update(&mut t.cx, Editor::undo);
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.name, "First");
                assert!(
                    e.record
                        .draft
                        .view()
                        .dock
                        .panel_names()
                        .contains(&"Log".into())
                );
            });
            ed.update(&mut t.cx, Editor::redo);
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.name, "Pairs");
                assert_eq!(e.record.draft.view().dock.panel_names(), ["Orders"]);
            });
            act(t, cancel);
        },
    );
}

/// A ready definition has no writable path. Its remembered layout must outlive a second selection.
#[test]
fn reset_is_undoable_and_ready_changes_stay_in_memory() {
    run(
        concat!(
            module_path!(),
            "::reset_is_undoable_and_ready_changes_stay_in_memory"
        ),
        |t| {
            let id = PresetId::builtin("arbitrage");
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Figures));
            t.with_shell(|s, _, c| {
                let e = s.editing.as_ref().unwrap().read(c);
                assert!(can_reset(e, s.backend.read(c)));
            });
            act(t, reset);
            t.with_shell(|s, _, c| {
                let editor = s.editing.as_ref().unwrap().clone();
                editor.update(c, |e, c| {
                    assert!(e.record.draft.undo());
                    assert!(
                        e.record
                            .draft
                            .view()
                            .dock
                            .panel_names()
                            .iter()
                            .any(|n| n.starts_with("Alerts"))
                    );
                    remember(e, c);
                });
            });
            t.with_shell(save);
            let state = load(t);
            assert!(state.users.is_empty() && state.drafts.is_empty());
            let saved = &state.groups[GROUP].memory[&id]["manual_dock"];
            assert!(saved.to_string().contains("Alerts"));
            t.choose(&PresetId::builtin("scalping"));
            t.choose(&id);
            t.with_shell(|s, _, c| {
                assert!(
                    s.preset_pixels(c)
                        .0
                        .panel_names()
                        .iter()
                        .any(|n| n.starts_with("Alerts"))
                )
            });
        },
    );
}
