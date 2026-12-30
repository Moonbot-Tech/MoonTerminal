//! Interrupt every file replacement, then start with the actual public readers.

use super::*;
use crate::test_support::fixtures;
use moon_core::config::{
    ChartBucket,
    presets::{LoadResult, PresetMode, Sections, user},
};

mod library;
mod own_stage;
mod rollback;
mod windows;

/// Simulate the last gesture sharing a turn with Done, before the queued draft has reached disk.
fn with_last_edit(commit: &mut Commit) -> PresetId {
    use moon_core::config::presets::{
        Area, Draft, EditOp, drafts::KeptDraft, edit::DraftRecord, ids::BlockKind,
    };
    use std::sync::Arc;
    let base = Arc::make_mut(&mut commit.base);
    let p = base.users[0].clone();
    let mut draft =
        Draft::open(p.clone(), &[], 37, Default::default(), Default::default()).expect("open");
    draft
        .apply(
            EditOp::Add(BlockKind::Log),
            Area {
                size: [1200., 700.],
                gap: 8.,
            },
        )
        .expect("last gesture");
    base.drafts.put(KeptDraft::new(
        Some(commit.group.clone()),
        None,
        "Two".into(),
        DraftRecord {
            definition_hash: definition_hash(&p),
            import_widened: false,
            draft,
        },
    ));
    commit.completed = Some(p.id.clone());
    p.id
}

/// Capture byte-exact public destinations, including a previously absent file.
fn snapshot(targets: &[PathBuf]) -> Vec<Option<Vec<u8>>> {
    targets.iter().map(|p| fs::read(p).ok()).collect()
}

/// Build a selection rewrite with both chart destinations and a previous definition.
fn example() -> (Commit, Vec<PathBuf>) {
    let dir = paths::user_presets_dir();
    let mut before = PresetState::default();
    let p = user::snapshot("One", PresetMode::Manual, Sections::new()).expect("source");
    let id = before
        .add_user(&dir, p.clone(), &[], false)
        .expect("definition");
    before.group_mut("UNIT_01").active_manual = id.clone();
    assert!(before.save());
    let base = std::sync::Arc::new(before.clone());
    let mut next = p.clone();
    next.name = moon_core::config::presets::PresetName::Text("Two".into());
    next.sections
        .insert("chart_tabs".into(), serde_json::json!(["main", "add"]));
    before.users = vec![next.clone()];
    before.group_mut("UNIT_01").pending_manual_apply = true;
    let mut spec = ChartTabSpec::new("UNIT_01".into(), 100003, ChartBucket::Shared);
    spec.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
    let mut copy = spec.clone();
    copy.host = "ChartTabs~copy".into();
    copy.tab = "set".into();
    copy.num = 100007;
    let commit = Commit {
        base,
        group: "UNIT_01".into(),
        mode: PresetMode::Manual,
        manual_peers: Default::default(),
        journal: before,
        definition: Some(next),
        expected: Some(definition_hash(&p)),
        charts: Some(vec![spec, copy]),
        desktop: None,
        first_copy: 1,
        completed: None,
    };
    (
        commit,
        vec![
            user::file(&dir, &id).expect("path"),
            paths::presets_state_path(),
            paths::charts_path(),
            paths::chart_hosts_path(),
        ],
    )
}

/// Simulate power loss before each write, including marker removal. Recovery must be idempotent.
#[test]
fn interruption_at_every_write_restores_exactly_one_complete_profile() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::interruption_at_every_write_restores_exactly_one_complete_profile"
        ),
        || {
            let (mut commit, paths) = example();
            let id = with_last_edit(&mut commit);
            let stage = commit.prepare().expect("stage");
            let before = snapshot(&paths);
            assert_eq!(before[1], Some(commit.base.journal_bytes().unwrap()));
            let mut writes = Vec::new();
            stage
                .install(&stage.files().expect("destinations"), |op| {
                    writes.push(op);
                    Ok(())
                })
                .expect("complete");
            assert_eq!(
                writes,
                [
                    Step::Stage,
                    Step::Definition,
                    Step::Journal,
                    Step::Charts,
                    Step::Hosts,
                    Step::Remove
                ]
            );
            let after = snapshot(&paths);
            assert!(after.iter().zip(&before).all(|(a, b)| a != b));
            for (index, &boundary) in writes.iter().enumerate() {
                for after_write in [false, true] {
                    let stop = writes.get(index + usize::from(after_write)).copied();
                    for (p, bytes) in paths.iter().zip(&before) {
                        if let Some(bytes) = bytes {
                            fs::write(p, bytes).expect("reset fixture");
                        } else if p.exists() {
                            fs::remove_file(p).expect("reset absent file");
                        }
                    }
                    let result = stage.install(&stage.files().expect("destinations"), |op| {
                        anyhow::ensure!(Some(op) != stop, "interrupted");
                        Ok(())
                    });
                    assert_eq!(result.is_err(), stop.is_some());
                    recover().expect("replay");
                    recover().expect("replay twice");
                    let done = boundary == Step::Remove || (boundary == Step::Hosts && after_write);
                    let expected = if done { &after } else { &before };
                    assert_eq!(
                        snapshot(&paths),
                        *expected,
                        "{boundary:?} after={after_write}"
                    );
                    assert!(!paths::preset_commit_path().exists());
                    let LoadResult::Loaded(mut journal) = PresetState::load() else {
                        panic!("journal");
                    };
                    journal.load_users(&paths::user_presets_dir());
                    assert_eq!(journal.users.len(), 1);
                    assert_eq!(journal.groups["UNIT_01"].pending_manual_apply, done);
                    let draft = journal.drafts.get(&id, PresetMode::Manual);
                    if done {
                        assert!(draft.is_none());
                        let specs = chart_persist::load_all();
                        assert_eq!(specs.len(), 2);
                        assert_eq!(specs[1].host, "ChartTabs~copy");
                        assert_eq!(specs[1].custom_coins, Some(vec![(1, "XALPHAUSDT".into())]));
                    } else {
                        let draft = draft.expect("unfinished edit");
                        assert_eq!(draft.name, "Two");
                        assert!(draft.record.draft.can_undo());
                        assert!(
                            draft
                                .record
                                .draft
                                .view()
                                .dock
                                .panel_names()
                                .contains(&"Log".to_owned())
                        );
                    }
                }
            }
        },
    );
}

/// A later build's journal invalidates an abandoned commit, even if its definition still matches.
#[test]
fn stale_stage_cannot_replace_a_foreign_journal_or_definition() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::stale_stage_cannot_replace_a_foreign_journal_or_definition"
        ),
        || {
            let (commit, files) = example();
            let stage = commit.prepare().expect("stage");
            assert!(
                stage
                    .install(&stage.files().expect("destinations"), |op| {
                        anyhow::ensure!(op != Step::Definition, "interrupted");
                        Ok(())
                    })
                    .is_err()
            );
            fs::write(
                paths::presets_state_path(),
                br#"{"format":1,"highlight_picker":true}"#,
            )
            .expect("other build");
            let later = snapshot(&files);
            recover().expect("drop stale marker");
            assert_eq!(snapshot(&files), later);
            assert!(!paths::preset_commit_path().exists());
            fs::write(&files[0], b"changed").expect("external replacement");
            assert!(commit.write().is_err());
            assert_eq!(fs::read(&files[0]).expect("untouched"), b"changed");
        },
    );
}

/// A recoverable I/O error keeps the original files available to Cancel until the exact retry succeeds.
#[test]
fn acknowledged_failure_rolls_back_and_retry_is_idempotent() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::acknowledged_failure_rolls_back_and_retry_is_idempotent"
        ),
        || {
            let (commit, files) = example();
            let stage = commit.prepare().expect("stage");
            let before = snapshot(&files);
            for stop in [
                Step::Stage,
                Step::Definition,
                Step::Journal,
                Step::Charts,
                Step::Hosts,
            ] {
                assert!(
                    stage
                        .attempt(
                            |op| {
                                anyhow::ensure!(op != stop, "fault");
                                Ok(())
                            },
                            |_| Ok(())
                        )
                        .is_err()
                );
                assert_eq!(snapshot(&files), before, "{stop:?}");
                assert!(!paths::preset_commit_path().exists());
            }
            commit.write().expect("retry");
            let after = snapshot(&files);
            assert_ne!(before, after);
            recover().expect("clean shutdown");
            assert_eq!(snapshot(&files), after);
        },
    );
}

/// A second edit can reach the serial worker after acknowledgement, before the next dock flush.
#[test]
fn intervening_draft_preserves_recovery_until_the_live_snapshot() {
    use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
    use std::sync::Arc;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::intervening_draft_preserves_recovery_until_the_live_snapshot"
        ),
        || {
            let (commit, _) = example();
            let mut applied = commit.journal.clone();
            applied.group_mut("UNIT_01").pending_manual_apply = false;
            let mut worker = PersistenceCoordinator::start();
            let _reply = worker.commit(Arc::new(commit)).expect("queued");
            worker.finish_pending();
            worker.published();
            assert!(worker.queue_draft(applied.clone()));
            worker.finish_pending();
            let LoadResult::Loaded(mid) = PresetState::load() else {
                panic!("midpoint")
            };
            assert!(mid.groups["UNIT_01"].pending_manual_apply);
            assert!(
                worker.dispatch(
                    PersistenceSnapshot::empty()
                        .with_classic(Default::default(), Vec::new())
                        .with_presets(applied)
                        .after_switch(true)
                )
            );
            assert_eq!(
                worker.finish_pending().expect("ack").failed(),
                Default::default()
            );
            let LoadResult::Loaded(done) = PresetState::load() else {
                panic!("final")
            };
            assert!(!done.groups["UNIT_01"].pending_manual_apply);
            worker.shutdown(PersistenceSnapshot::empty());
        },
    );
}

/// Quit may run after the disk writes but before GPUI delivers their acknowledgement.
#[test]
fn shutdown_keeps_a_later_draft_and_open_tab_beside_the_staged_choice() {
    use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
    use moon_core::config::presets::{Draft, drafts::KeptDraft, edit::DraftRecord};
    use std::sync::Arc;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::shutdown_keeps_a_later_draft_and_open_tab_beside_the_staged_choice"
        ),
        || {
            let (mut commit, _) = example();
            let LoadResult::Loaded(mut current) = PresetState::load() else {
                panic!("journal")
            };
            current.load_users(&paths::user_presets_dir());
            let id = current.users[0].id.clone();
            let mut later = Vec::new();
            for group in ["UNIT_01", "UNIT_02"] {
                let p = if group == "UNIT_01" {
                    current.users[0].clone()
                } else {
                    user::snapshot("Later", PresetMode::Manual, Sections::new()).expect("later")
                };
                let record = DraftRecord {
                    definition_hash: definition_hash(&p),
                    import_widened: false,
                    draft: Draft::open(p.clone(), &[], 1, Default::default(), Default::default())
                        .expect("draft"),
                };
                let previous =
                    (group == "UNIT_02").then(|| current.active(group, PresetMode::Manual));
                current.drafts.put(KeptDraft::new(
                    Some(group.into()),
                    previous,
                    group.into(),
                    record,
                ));
                later.push(p.id);
            }
            commit.completed = Some(id.clone());
            current
                .group_mut("UNIT_01")
                .live_manual
                .pending_add
                .insert("ChartTabs".into());
            current
                .group_mut("UNIT_01")
                .live_auto
                .blocks
                .shown
                .push("Orders".into());
            current.group_mut("UNIT_02");
            current.pending_first_apply.insert("UNIT_02".into());
            let mut charts = vec![commit.charts.as_ref().unwrap()[0].clone()];
            charts[0].scale = Some(1.5);
            charts.push(ChartTabSpec::new("UNIT_02".into(), 8, ChartBucket::Shared));
            let mut writer = PersistenceCoordinator::start();
            let _pending = writer.commit(Arc::new(commit)).expect("queued");
            let _ack = writer.shutdown(
                PersistenceSnapshot::empty()
                    .with_presets(*current)
                    .with_charts(charts),
            );
            let LoadResult::Loaded(mut state) = PresetState::load() else {
                panic!("reopen")
            };
            state.load_users(&paths::user_presets_dir());
            assert_eq!(
                state.users[0].name,
                moon_core::config::presets::PresetName::Text("Two".into())
            );
            assert!(state.groups["UNIT_01"].pending_manual_apply);
            assert!(
                state.groups["UNIT_01"]
                    .live_manual
                    .pending_add
                    .contains("ChartTabs")
            );
            assert_eq!(state.groups["UNIT_01"].live_auto.blocks.shown, ["Orders"]);
            assert!(state.pending_first_apply.contains("UNIT_02"));
            assert!(state.drafts.get(&id, PresetMode::Manual).is_none());
            assert!(state.drafts.get(&later[1], PresetMode::Manual).is_some());
            let tabs = chart_persist::load_all();
            assert_eq!(tabs.len(), 3);
            assert!(tabs.iter().any(|s| s.num == 8 && s.group == "UNIT_02"));
            assert!(tabs.iter().any(|s| s.num == 100003 && s.scale == Some(1.5)));
            assert_eq!(tabs.iter().filter(|s| s.num == 100007).count(), 1);
        },
    );
}

/// A complete install with a busy marker is a success. Retry of an unrelated save must be
/// possible in the same process, without undoing the already acknowledged selection.
#[test]
fn recovery_marker_cleanup_is_not_a_failed_save() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::recovery_marker_cleanup_is_not_a_failed_save"
        ),
        || {
            let (mut commit, files) = example();
            let before = snapshot(&files);
            let stage = commit.prepare().expect("stage");
            stage
                .attempt(
                    |op| {
                        anyhow::ensure!(op != Step::Remove, "marker busy");
                        Ok(())
                    },
                    |_| Ok(()),
                )
                .expect("all destinations are installed");
            let installed = snapshot(&files);
            assert!(installed.iter().zip(&before).all(|(a, b)| a != b));
            assert!(paths::preset_commit_path().is_file());
            assert_eq!(
                fs::read(paths::preset_commit_path()).unwrap(),
                br#"{"done":true}"#
            );
            assert!(!unresolved());
            assert_eq!(chart_persist::load_all().len(), 2);
            commit.definition = None;
            commit.charts = None;
            commit.journal.highlight_picker = true;
            commit.write().expect("settle first");
            assert!(!paths::preset_commit_path().exists());
            recover().expect("idempotent");
            let LoadResult::Loaded(state) = PresetState::load() else {
                panic!("journal missing")
            };
            assert!(state.highlight_picker && state.groups["UNIT_01"].pending_manual_apply);
            for i in [0, 2, 3] {
                assert_eq!(snapshot(&files)[i], installed[i]);
            }
        },
    );
}

/// After a crash another build may change only one target. No member of the stale transaction
/// may be installed over the resulting profile, even when both journal hashes still match.
#[test]
fn recovery_foreign_chart_host_or_definition_supersedes_the_whole_transaction() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::recovery_foreign_chart_host_or_definition_supersedes_the_whole_transaction"
        ),
        || {
            let (commit, files) = example();
            let before = snapshot(&files);
            let stage = commit.prepare().expect("stage");
            for i in [2, 3, 0] {
                assert!(
                    stage
                        .install(&stage.files().expect("payloads"), |op| {
                            anyhow::ensure!(op != Step::Charts, "interrupted");
                            Ok(())
                        })
                        .is_err()
                );
                fs::write(&files[i], b"{\"foreign\":true}").expect("independent update");
                let mut expected = before.clone();
                expected[i] = Some(b"{\"foreign\":true}".to_vec());
                recover().expect("resolve stale marker");
                assert_eq!(snapshot(&files), expected, "foreign destination {i}");
                assert!(!paths::preset_commit_path().exists());
                match &before[i] {
                    Some(bytes) => fs::write(&files[i], bytes).unwrap(),
                    None => fs::remove_file(&files[i]).unwrap(),
                }
            }
        },
    );
}

/// A later mode flip, Undo and a just-created group all belong to the live profile at publication.
#[test]
fn recovery_publication_preserves_late_live_memory_and_pending_groups() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::recovery_publication_preserves_late_live_memory_and_pending_groups"
        ),
        || {
            let (commit, _) = example();
            let LoadResult::Loaded(mut current) = PresetState::load() else {
                panic!("journal missing")
            };
            current.load_users(&paths::user_presets_dir());
            let target = current.active("UNIT_01", PresetMode::Manual);
            let auto = moon_core::config::presets::mode_default(PresetMode::Auto);
            current.active_auto = auto.clone();
            current.group_mut("UNIT_02");
            current.pending_first_apply.insert("UNIT_02".into());
            current.live_auto.pending_add.insert("ChartTabs".into());
            let owner = current.group_mut("UNIT_01");
            owner.live_manual.pending_add.insert("ChartTabs".into());
            owner.live_auto.blocks.shown.push("Orders".into());
            let remembered = Sections::from([("chart_tabs".into(), serde_json::json!(["main"]))]);
            owner.memory.insert(auto.clone(), remembered.clone());
            current.reset("UNIT_02", &target, |_| Sections::new());
            current.auto_memory.insert(auto.clone(), remembered);
            let (merged, _) = commit.reconcile(&current, None, None);
            assert_eq!(merged.active_auto, auto);
            assert_eq!(merged.pending_first_apply, current.pending_first_apply);
            assert_eq!(merged.undo, current.undo);
            assert_eq!(merged.reset_generation, current.reset_generation);
            assert_eq!(merged.live_auto, current.live_auto);
            assert_eq!(merged.auto_memory, current.auto_memory);
            let saved = &merged.groups["UNIT_01"];
            assert_eq!(saved.live_auto, current.groups["UNIT_01"].live_auto);
            assert_eq!(saved.live_manual, current.groups["UNIT_01"].live_manual);
            assert_eq!(saved.memory, current.groups["UNIT_01"].memory);
            assert!(saved.pending_manual_apply);
            assert_eq!(
                merged.users[0].name,
                moon_core::config::presets::PresetName::Text("Two".into())
            );
        },
    );
}

/// An unrelated file fails once between the selection and its live layout. Acknowledging the
/// protected journal as final would reapply that selection over the next successful manual drag.
#[test]
fn recovery_neighbour_failure_retries_the_pending_journal_before_quit() {
    use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::recovery_neighbour_failure_retries_the_pending_journal_before_quit"
        ),
        || {
            let (commit, _) = example();
            let mut applied = commit.journal.clone();
            applied.group_mut("UNIT_01").pending_manual_apply = false;
            let mut worker = PersistenceCoordinator::start();
            let _reply = worker.commit(std::sync::Arc::new(commit)).expect("queued");
            worker.finish_pending();
            worker.published();
            fs::create_dir(paths::layout_path()).expect("busy layout");
            let snapshot = || {
                PersistenceSnapshot::empty()
                    .with_layout(Default::default())
                    .with_presets(applied.clone())
                    .after_switch(true)
            };
            assert!(worker.dispatch(snapshot()));
            let failed = worker.finish_pending().expect("ack").failed();
            assert!(failed.layout);
            let LoadResult::Loaded(mid) = PresetState::load() else {
                panic!("journal missing")
            };
            assert!(mid.groups["UNIT_01"].pending_manual_apply);
            fs::remove_dir(paths::layout_path()).expect("unblocked");
            let retry = if failed.presets {
                snapshot()
            } else {
                PersistenceSnapshot::empty().with_layout(Default::default())
            };
            assert!(worker.dispatch(retry));
            assert_eq!(
                worker.finish_pending().expect("retry").failed(),
                Default::default()
            );
            let mut drag = moon_core::config::WindowLayout::default();
            drag.auto_workspace_rail_width = Some(310.);
            assert_eq!(
                worker
                    .shutdown(PersistenceSnapshot::empty().with_layout(drag))
                    .failed(),
                Default::default()
            );
            let LoadResult::Loaded(reopened) = PresetState::load() else {
                panic!("journal missing")
            };
            assert_eq!(
                moon_core::config::WindowLayout::load(moon_core::config::profile_age())
                    .auto_workspace_rail_width,
                Some(310.)
            );
            assert!(
                !reopened.groups["UNIT_01"].pending_manual_apply,
                "startup would overwrite a later drag"
            );
            assert!(failed.presets);
        },
    );
}
