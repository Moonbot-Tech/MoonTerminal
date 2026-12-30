//! Library writes share the commit point, rollback and read-only boot of an edited preset.

use super::*;
use moon_core::config::presets::library::{Button, Library, OwnBlock};
use std::sync::Arc;

/// Exercise both a first library and an edit of an existing definition.
fn example_with_library(existing: bool) -> (Commit, Vec<PathBuf>) {
    let (mut commit, mut targets) = example();
    let mut before = Library::default();
    let mut next;
    let button = |label: &str| {
        OwnBlock::Button(Button {
            label: Some(label.into()),
            ..Default::default()
        })
    };
    if existing {
        let key = before.add(button("Original")).unwrap();
        fs::write(paths::blocks_path(), before.to_json().unwrap()).unwrap();
        next = before.clone();
        next.change(key, button("Revised")).unwrap();
    } else {
        next = before.clone();
        next.add(button("First")).unwrap();
    }
    Arc::make_mut(&mut commit.base).library = Arc::new(before);
    commit.journal.library = Arc::new(next);
    targets.insert(1, paths::blocks_path());
    (commit, targets)
}

/// A peer can move a splitter during a catalogue Undo without changing presets.
/// It keeps that edit but still has to reinstall the restored placement.
#[test]
fn catalogue_undo_reaches_a_manual_peer_that_changed_during_the_write() {
    use moon_core::config::presets::{PresetMode, PresetState};
    let mut before = PresetState::default();
    before.group_mut("UNIT_02");
    let mut journal = before.clone();
    Arc::make_mut(&mut journal.library)
        .add(OwnBlock::Button(Button::default()))
        .unwrap();
    journal.group_mut("UNIT_02").pending_manual_apply = true;
    let mut live = before.clone();
    live.group_mut("UNIT_02").applied_manual = Some(42);
    let commit = Commit {
        base: Arc::new(before),
        group: "UNIT_01".into(),
        mode: PresetMode::Manual,
        manual_peers: Default::default(),
        journal,
        definition: None,
        expected: None,
        charts: None,
        desktop: None,
        first_copy: 0,
        completed: None,
    };
    let (merged, _) = commit.reconcile(&live, None, None);
    assert_eq!(merged.groups["UNIT_02"].applied_manual, Some(42));
    assert!(merged.groups["UNIT_02"].pending_manual_apply);
    live.group_mut("UNIT_02").active_manual = "user.other".into();
    assert!(!commit.reconcile(&live, None, None).0.groups["UNIT_02"].pending_manual_apply);
}

/// A crash creating the first library must restore absence when the journal did not commit.
#[test]
fn first_library_commit_survives_two_restarts() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::first_library_commit_survives_two_restarts"
        ),
        || interrupted(false),
    );
}

/// Replacing a populated file must also recover every old caption and command.
#[test]
fn existing_library_commit_survives_two_restarts() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::existing_library_commit_survives_two_restarts"
        ),
        || interrupted(true),
    );
}

/// A crash after any prefix must leave either the complete old or the complete new profile.
fn interrupted(existing: bool) {
    let (mut commit, paths) = example_with_library(existing);
    with_last_edit(&mut commit);
    let stage = commit.prepare().unwrap();
    let files = stage.files().unwrap();
    let before = snapshot(&paths);
    let mut steps = Vec::new();
    stage
        .install(&files, |step| {
            steps.push(step);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        steps,
        [
            Step::Stage,
            Step::Definition,
            Step::Library,
            Step::Journal,
            Step::Charts,
            Step::Hosts,
            Step::Remove
        ]
    );
    let after = snapshot(&paths);
    assert!(before.iter().zip(&after).all(|(a, b)| a != b));
    for stop in steps {
        for (path, old) in paths.iter().zip(&before) {
            if let Some(bytes) = old {
                fs::write(path, bytes).unwrap();
            } else if path.exists() {
                fs::remove_file(path).unwrap();
            }
        }
        assert!(
            stage
                .install(&files, |step| {
                    anyhow::ensure!(step != stop, "interrupted");
                    Ok(())
                })
                .is_err()
        );
        assert!(startup().is_none());
        assert!(startup().is_none());
        let complete = stop == Step::Remove;
        assert_eq!(
            &snapshot(&paths),
            if complete { &after } else { &before },
            "{stop:?}"
        );
        let restored = Library::load(&paths::blocks_path());
        assert_eq!(
            &restored,
            if complete {
                &*commit.journal.library
            } else {
                &*commit.base.library
            }
        );
    }
}

/// A lost library is not evidence that the owner deleted every linked record.
/// Even the read-only fallback for an unreadable marker must keep those places.
#[test]
fn read_only_boot_keeps_links_when_the_library_is_missing() {
    use moon_core::config::presets::{
        Area, Draft, EditOp, PresetMode, PresetState, Sections, ids::BlockKind,
    };
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::read_only_boot_keeps_links_when_the_library_is_missing"
        ),
        || {
            let preset = user::snapshot("Linked", PresetMode::Manual, Sections::new()).unwrap();
            let mut draft = Draft::open(
                preset.clone(),
                &[],
                12,
                Default::default(),
                Default::default(),
            )
            .unwrap();
            draft
                .apply(
                    EditOp::Add(BlockKind::Button),
                    Area {
                        size: [800., 480.],
                        gap: 8.,
                    },
                )
                .unwrap();
            let mut layout = Sections::new();
            draft.sections().merge_into(&mut layout).unwrap();
            let mut state = PresetState::default();
            state.remember("A", &preset.id, layout.clone());
            assert!(state.save());
            assert!(!paths::blocks_path().exists());
            let recovery = read_only(None);
            let mut retained = layout.clone();
            recovery.presets.library.prune(&mut retained);
            assert_eq!(retained, layout);
            assert!(is_sealed(&paths::blocks_path()));
        },
    );
}

/// A failed rollback cannot expose a new command under the previous workspace.
#[test]
fn read_only_boot_uses_the_library_predecessor() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::read_only_boot_uses_the_library_predecessor"
        ),
        || {
            let (commit, _) = example_with_library(true);
            let stage = commit.prepare().unwrap();
            assert!(
                stage
                    .install(&stage.files().unwrap(), |step| {
                        anyhow::ensure!(step != Step::Journal, "interrupted");
                        Ok(())
                    })
                    .is_err()
            );
            let profile = startup_with(|step| {
                anyhow::ensure!(step != Step::Library, "drive busy");
                Ok(())
            })
            .expect("read-only fallback");
            assert_eq!(profile.presets.library, commit.base.library);
            assert!(is_sealed(&paths::blocks_path()));
            assert!(paths::preset_commit_path().exists());
        },
    );
}

/// A file replaced externally after the editor opened is not an implicit overwrite grant.
#[test]
fn changed_or_newer_library_refuses_the_whole_transaction() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::changed_or_newer_library_refuses_the_whole_transaction"
        ),
        || {
            let (commit, paths) = example_with_library(true);
            for content in [
                r#"{"format":1,"entries":[]}"#,
                r#"{"format":9,"future":[]}"#,
                "broken",
            ] {
                fs::write(paths::blocks_path(), content).unwrap();
                let before = snapshot(&paths);
                assert!(commit.write().is_err());
                assert_eq!(before, snapshot(&paths));
                assert!(!paths::preset_commit_path().exists());
            }
        },
    );
}
