//! A marker with an extra profile destination is understood before the first replacement.

use super::*;

/// A section unknown to this reader must not be overwritten on Done or restored from a marker.
#[test]
fn unknown_section_stops_both_directions_of_a_journal_commit() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::unknown_section_stops_both_directions_of_a_journal_commit"
        ),
        || {
            let (mut commit, files) = example();
            let mut stage = commit.prepare().expect("known predecessor");
            let text =
                r#"{"format":7,"profile_memory":{"mine.manual":{"unavailable_section":{}}}}"#;
            stage.journal.body = text.into();
            stage.journal.after = hash(text.as_bytes());
            assert!(stage.files().is_err());
            let mut stage = commit.prepare().expect("new transaction");
            std::fs::write(paths::presets_state_path(), text).expect("another reader");
            stage.journal.original = Some(text.into());
            stage.journal.before = Some(hash(text.as_bytes()));
            let before = snapshot(&files);
            assert!(stage.files().is_err());
            with_last_edit(&mut commit);
            assert!(commit.write().is_err());
            assert_eq!(snapshot(&files), before);
            assert!(!paths::preset_commit_path().exists());
        },
    );
}

/// A pre-library reader rejects this valid transaction, stranding the user's next start.
#[test]
fn own_file_participates_in_the_same_recovery_decision() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::own_file_participates_in_the_same_recovery_decision"
        ),
        || {
            let (commit, _) = example();
            let mut wire = serde_json::to_value(commit.prepare().unwrap()).unwrap();
            let target = paths::blocks_path();
            let body = r#"{"format":1,"entries":[]}"#;
            let image = Image::capture(&target, body.into()).unwrap();
            wire.as_object_mut()
                .unwrap()
                .insert("library".into(), serde_json::json!(image));
            let stage: Stage =
                serde_json::from_value(wire.clone()).expect("a library image is part of the stage");
            let files = stage.files().expect("destinations");
            let file = files
                .iter()
                .find(|f| f.path == target)
                .expect("profile destination");
            assert_eq!(file.image.body, body);
            // A well-hashed image for a future reader must fail validation before any write.
            let future = Image::capture(&target, r#"{"format":50,"entries":[]}"#.into()).unwrap();
            wire["library"] = serde_json::json!(future);
            let stage: Stage = serde_json::from_value(wire).unwrap();
            assert!(stage.files().is_err());
            assert!(!target.exists());
        },
    );
}
