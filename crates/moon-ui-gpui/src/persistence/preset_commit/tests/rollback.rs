//! A failed save remains a rollback across another I/O failure and a process boundary.

use super::*;
use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
use moon_core::config::presets::PresetName;

/// Fail with the selected member installed. An interrupted write of the primary list can
/// also leave only the host list at its new contents after a partial external restore.
fn failed_save(commit: &Commit, fault: Step) {
    let stage = commit.prepare().expect("stage");
    let mut restorations = Vec::new();
    stage
        .attempt(
            |op| {
                if fault == Step::Hosts && op == Step::Charts {
                    fs::write(
                        paths::chart_hosts_path(),
                        &stage.hosts.as_ref().unwrap().body,
                    )?;
                    anyhow::bail!("primary list unavailable");
                }
                anyhow::ensure!(op != Step::Hosts, "host list unavailable");
                Ok(())
            },
            |op| {
                restorations.push(op);
                anyhow::ensure!(op != fault, "rollback unavailable");
                Ok(())
            },
        )
        .expect_err("no save acknowledgement");
    let first = if fault == Step::Hosts {
        Step::Hosts
    } else {
        Step::Charts
    };
    assert_eq!(
        &restorations[..3],
        &[first, Step::Journal, Step::Definition]
    );
    assert!(paths::preset_commit_path().is_file());
}

/// Interrupt each predecessor and cleanup in turn. Each other predecessor must be restored
/// immediately, and recovery must never install the save already reported as failed.
#[test]
fn rollback_tries_every_file_even_if_one_predecessor_cannot_be_restored() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::rollback_tries_every_file_even_if_one_predecessor_cannot_be_restored"
        ),
        || {
            let (commit, files) = example();
            let mut original = commit.charts.clone().unwrap();
            original[0].custom_coins = Some(vec![(2, "XBETAUSDT".into())]);
            original[1].num = 100004;
            assert!(chart_persist::save_all(&original));
            let before = snapshot(&files);
            for (index, fault) in [
                Step::Definition,
                Step::Journal,
                Step::Charts,
                Step::Hosts,
                Step::Remove,
            ]
            .into_iter()
            .enumerate()
            {
                failed_save(&commit, fault);
                let partial = snapshot(&files);
                for (i, old) in before.iter().enumerate() {
                    assert_eq!(partial[i] != *old, i == index, "{fault:?} file {i}");
                }
                recover().expect("second pass");
                recover().expect("third pass");
                assert!(!unresolved());
                assert_eq!(snapshot(&files), before);
            }
            failed_save(&commit, Step::Definition);
            commit
                .write()
                .expect("explicit retry settles the rollback first");
            assert!(!unresolved());
            assert_ne!(snapshot(&files), before);
        },
    );
}

/// A busy writer must refuse a catalogue edit without waiting, then restore the original
/// definition before a retry, draft or ordinary chart snapshot can advance any hash.
#[test]
fn serial_draft_and_chart_writes_resolve_a_failed_rollback_first() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::serial_draft_and_chart_writes_resolve_a_failed_rollback_first"
        ),
        || {
            let (commit, files) = example();
            let before = snapshot(&files);
            let LoadResult::Loaded(mut current) = PresetState::load() else {
                panic!("journal missing")
            };
            current.highlight_picker = true;
            let mut writer = PersistenceCoordinator::start();
            failed_save(&commit, Step::Definition);
            assert!(!chart_persist::save_all(&[]));
            writer.check_busy_catalogue();
            assert!(writer.catalogue_ready());
            assert!(!unresolved());
            assert_eq!(snapshot(&files)[0], before[0]);
            failed_save(&commit, Step::Definition);
            assert!(writer.queue_draft(*current));
            writer.finish_pending();
            assert!(!writer.take_draft_failure());
            assert!(!unresolved());
            assert_eq!(snapshot(&files)[0], before[0]);
            let LoadResult::Loaded(saved) = PresetState::load() else {
                panic!("journal missing")
            };
            assert!(saved.highlight_picker);
            let second = snapshot(&files);
            failed_save(&commit, Step::Journal);
            let chart = ChartTabSpec::new("UNIT_01".into(), 17, ChartBucket::Shared);
            assert!(writer.dispatch(PersistenceSnapshot::empty().with_charts(vec![chart])));
            assert_eq!(
                writer.finish_pending().expect("snapshot").failed(),
                Default::default()
            );
            writer.shutdown(PersistenceSnapshot::empty());
            assert!(!unresolved());
            assert_eq!(snapshot(&files)[1], second[1]);
            assert_eq!(chart_persist::load_all()[0].num, 17);
        },
    );
}

/// A startup that cannot undo must open the old selection and chart lists read-only.
/// A second independent process reopens the same files without inheriting the first launch's seals.
#[test]
fn rollback_at_startup_preserves_a_read_only_session_until_a_clean_restart() {
    const TEST: &str = concat!(
        module_path!(),
        "::rollback_at_startup_preserves_a_read_only_session_until_a_clean_restart"
    );
    const RESTART: &str = "MOON_TEST_PRESET_RECOVERY_RESTART";
    fixtures::in_own_data_dir(TEST, || {
        if std::env::var_os(RESTART).is_some() {
            assert!(startup().is_none());
            assert!(!unresolved());
            let LoadResult::Loaded(mut saved) = PresetState::load() else {
                panic!("journal missing")
            };
            saved.load_users(&paths::user_presets_dir());
            assert_eq!(saved.users[0].name, PresetName::Text("One".into()));
            assert!(
                saved
                    .drafts
                    .get(&saved.users[0].id, PresetMode::Manual)
                    .unwrap()
                    .record
                    .draft
                    .can_undo()
            );
            assert!(!saved.groups["UNIT_01"].pending_manual_apply);
            assert_eq!(chart_persist::load_all()[1].num, 100004);
            return;
        }
        let (mut commit, files) = example();
        let id = with_last_edit(&mut commit);
        let mut original = commit.charts.clone().unwrap();
        original[0].custom_coins = Some(vec![(2, "XBETAUSDT".into())]);
        original[1].num = 100004;
        assert!(chart_persist::save_all(&original));
        let stage = commit.prepare().expect("stage");
        let before = snapshot(&files);
        stage
            .install(&stage.files().unwrap(), |op| {
                anyhow::ensure!(op != Step::Hosts, "stopped before the last chart file");
                Ok(())
            })
            .expect_err("power loss");
        let mut attempts = Vec::new();
        let read_only = startup_with(|op| {
            attempts.push(op);
            anyhow::bail!("cannot restore")
        })
        .expect("read-only recovery");
        assert_eq!(attempts, [Step::Charts, Step::Journal, Step::Definition]);
        assert_eq!(
            read_only.presets.users[0].name,
            PresetName::Text("One".into())
        );
        assert!(!read_only.presets.groups["UNIT_01"].pending_manual_apply);
        assert_eq!(
            read_only
                .presets
                .drafts
                .get(&id, PresetMode::Manual)
                .unwrap()
                .name,
            "Two"
        );
        let mut sealed = (*read_only.presets).clone();
        assert!(sealed.remove_user(&paths::user_presets_dir(), &id).is_err());
        assert_eq!(read_only.charts[0].custom_coins, original[0].custom_coins);
        assert_eq!(read_only.charts[1].num, 100004);
        assert!(files.iter().all(|path| is_sealed(path)));
        let stranded = snapshot(&files);
        assert_ne!(stranded, before);
        let mut worker = PersistenceCoordinator::start();
        assert!(worker.queue_draft(commit.journal.clone()));
        worker.finish_pending();
        assert!(worker.take_draft_failure());
        worker.shutdown(
            PersistenceSnapshot::empty()
                .with_presets(commit.journal.clone())
                .with_charts(Vec::new()),
        );
        assert!(!chart_persist::save_all(&[]));
        assert_eq!(snapshot(&files), stranded);
        assert!(paths::preset_commit_path().is_file());
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([TEST.split_once("::").unwrap().1, "--exact", "--nocapture"])
            .env(RESTART, "1")
            .output()
            .expect("restart");
        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{} {}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert_eq!(snapshot(&files), before);
        assert!(!unresolved());
    });
}

/// Startup must not perform a second, less informed pruning pass on unreadable user files.
#[test]
fn boot_keeps_unfinished_work_across_one_unreadable_catalogue_pass() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::boot_keeps_unfinished_work_across_one_unreadable_catalogue_pass"
        ),
        || {
            let (mut commit, files) = example();
            let id = with_last_edit(&mut commit);
            assert!(commit.base.save());
            let original = fs::read(&files[0]).unwrap();
            fs::write(&files[0], [0xfe, 0xff]).unwrap();
            let boot = || {
                crate::startup::boot::load_presets(
                    &["UNIT_01".into()],
                    &mut Default::default(),
                    &Default::default(),
                    None,
                    &Default::default(),
                    &[],
                    &[],
                    true,
                )
            };
            let offline = boot();
            assert!(offline.writable && offline.state.users.is_empty());
            assert_eq!(
                offline
                    .state
                    .drafts
                    .get(&id, PresetMode::Manual)
                    .unwrap()
                    .name,
                "Two"
            );
            fs::write(&files[0], original).unwrap();
            let back = boot();
            assert_eq!(back.state.users[0].id, id);
            assert!(
                back.state
                    .drafts
                    .get(&id, PresetMode::Manual)
                    .unwrap()
                    .record
                    .draft
                    .can_undo()
            );
        },
    );
}

/// Quit retries failed classes once. A second failure must not clear the pending selection.
#[test]
fn failed_quit_fallback_still_preserves_the_pending_install() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::failed_quit_fallback_still_preserves_the_pending_install"
        ),
        || {
            let (commit, _) = example();
            let mut applied = commit.journal.clone();
            applied.group_mut("UNIT_01").pending_manual_apply = false;
            let mut writer = PersistenceCoordinator::start();
            let _queued = writer.commit(std::sync::Arc::new(commit)).expect("queued");
            writer.finish_pending();
            writer.published();
            fs::create_dir(paths::layout_path()).unwrap();
            let failed = writer
                .shutdown(
                    PersistenceSnapshot::empty()
                        .with_layout(Default::default())
                        .with_presets(applied),
                )
                .failed();
            assert!(failed.layout && failed.presets);
            let LoadResult::Loaded(saved) = PresetState::load() else {
                panic!("journal missing")
            };
            assert!(saved.groups["UNIT_01"].pending_manual_apply);
        },
    );
}

/// A final rename may have completed even when the acknowledgement is lost. No predecessor
/// can be restored once all public destinations contain the intended bytes.
#[test]
fn the_last_installed_file_decides_even_when_its_acknowledgement_is_lost() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_last_installed_file_decides_even_when_its_acknowledgement_is_lost"
        ),
        || {
            let (commit, files) = example();
            let stage = commit.prepare().unwrap();
            stage
                .attempt(
                    |op| {
                        if op == Step::Hosts {
                            fs::write(
                                paths::chart_hosts_path(),
                                &stage.hosts.as_ref().unwrap().body,
                            )?;
                            anyhow::bail!("lost acknowledgement");
                        }
                        Ok(())
                    },
                    |_| panic!("complete save rolled back"),
                )
                .unwrap();
            let installed = snapshot(&files);
            for (index, target) in stage.files().unwrap().iter().enumerate() {
                assert_eq!(
                    installed[index].as_deref(),
                    Some(target.image.body.as_bytes())
                );
            }
            assert!(!unresolved());
        },
    );
}

/// If only marker removal fails, later catalogue and chart writes must stay independent.
#[test]
fn a_retired_marker_allows_delete_and_chart_writes_without_undoing_the_save() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_retired_marker_allows_delete_and_chart_writes_without_undoing_the_save"
        ),
        || {
            let (commit, _) = example();
            let root = paths::user_presets_dir();
            let mut worker = PersistenceCoordinator::start();
            let mut current = (*commit.base).clone();
            let old = user::snapshot("Earlier", PresetMode::Manual, Sections::new()).unwrap();
            let deleted = current.add_user(&root, old, &[], false).unwrap();
            let stage = commit.prepare().unwrap();
            stage
                .attempt(
                    |step| {
                        anyhow::ensure!(step != Step::Remove, "marker held against deletion");
                        Ok(())
                    },
                    |_| panic!("complete install must survive"),
                )
                .unwrap();
            let marker = paths::preset_commit_path();
            assert_eq!(fs::read(&marker).unwrap(), br#"{"done":true}"#);
            assert!(worker.catalogue_ready());
            current.remove_user(&root, &deleted).expect("delete");
            let later = ChartTabSpec::new("UNIT_01".into(), 17, ChartBucket::Shared);
            assert!(chart_persist::save_all(&[later]));
            assert!(marker.exists());
            worker.shutdown(PersistenceSnapshot::empty());
            assert!(startup().is_none());
            assert!(!marker.exists());
            let LoadResult::Loaded(mut state) = PresetState::load() else {
                panic!("journal missing")
            };
            state.load_users(&root);
            assert_eq!(state.users.len(), 1);
            assert_eq!(state.users[0].name, PresetName::Text("Two".into()));
            assert_eq!(
                state.active("UNIT_01", PresetMode::Manual),
                state.users[0].id
            );
            assert!(!user::file(&root, &deleted).unwrap().exists());
            assert_eq!(chart_persist::load_all()[0].num, 17);
        },
    );
}
