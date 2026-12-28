//! Tests for the config-store guards.

use super::{may_skip_servers_write, refuse_blind_overwrite};
use crate::config::crypto::AccessState;

/// Both unlock and export can print the entire chain after decrypting a malformed file.
#[test]
fn decrypted_server_errors_never_quote_credentials() {
    for text in [
        "name = 'PRIVATE' key = 'PRIVATE_KEY'",
        "[PRIVATE]\n[PRIVATE]",
        "[[servers]]\nuid = 'PRIVATE_KEY'\nname = 'PRIVATE'",
    ] {
        let error = super::parse_servers(text.as_bytes())
            .err()
            .expect("bad servers");
        let chain = format!("{:#}", error.context("servers.enc"));
        assert!(
            chain.contains("line ") && chain.contains("column "),
            "{chain}"
        );
        assert!(!chain.contains("PRIVATE"), "{chain}");
    }
}

/// The four states of "may this save replace servers.enc", stated as a table so a future edit to
/// the condition has to disagree with the table rather than with a sentence.
///
/// The dangerous cell is the third: a file exists and this process never opened it. That is
/// `MOON_CONFIG_PLAINTEXT` with a real installation present, and letting it through replaces the
/// user's cores and their password slot with synthetic test material.
#[test]
fn only_an_unopened_existing_file_blocks_a_write() {
    // No file yet: a first launch must be able to create one.
    assert!(refuse_blind_overwrite(false, false).is_ok());
    // No file, config opened: nothing to lose either way.
    assert!(refuse_blind_overwrite(false, true).is_ok());
    // A file exists and was never opened: refuse.
    assert!(refuse_blind_overwrite(true, false).is_err());
    // A file exists and we hold its key material: the normal save.
    assert!(refuse_blind_overwrite(true, true).is_ok());
}

/// The refusal has to explain itself in the settings footer, where it is the only thing the user
/// will see. "Failed to save" with no reason reads as a bug and invites a retry loop.
#[test]
fn the_refusal_says_why() {
    let message = refuse_blind_overwrite(true, false).unwrap_err().to_string();
    assert!(message.contains("не был прочитан"), "got: {message}");
}

/// An unchanged servers.enc is skipped only while every key slot is already on disk: a pending
/// slot (new machine, password change) must be written even when the cores did not change.
#[test]
fn pending_key_slots_force_the_servers_write() {
    let saved = AccessState {
        opened: true,
        machine_slots: 1,
        password_set: false,
        needs_rewrite: false,
    };
    assert!(may_skip_servers_write(saved));
    assert!(!may_skip_servers_write(AccessState {
        needs_rewrite: true,
        ..saved
    }));
}

#[test]
fn only_failures_after_the_server_write_commit_the_access_change() {
    use super::{PartialSave, SettingsFile, paths, write_pair};
    use crate::config::{backup, tests::in_test_profile};
    in_test_profile(|| {
        let settings = SettingsFile {
            version: 18,
            ..Default::default()
        };
        let servers = paths::servers_path();
        let meta = paths::settings_path();
        std::fs::write(&servers, b"old").unwrap();
        let failed = write_pair(|| anyhow::bail!("access denied"), &settings).unwrap_err();
        assert!(failed.downcast_ref::<PartialSave>().is_none());
        assert_eq!(std::fs::read(&servers).unwrap(), b"old");

        std::fs::create_dir(&meta).unwrap();
        let partial = write_pair(|| Ok(std::fs::write(&servers, b"new")?), &settings).unwrap_err();
        assert_eq!(partial.downcast_ref(), Some(&PartialSave::ServersOnly));
        assert_eq!(std::fs::read(&servers).unwrap(), b"new");
        assert!(backup::pair_write_pending());
        assert!(backup::backup_due_at(0).is_err());

        std::fs::remove_dir(&meta).unwrap();
        let marker = paths::config_pair_pending_path();
        let pending = write_pair(
            || {
                std::fs::remove_file(&marker)?;
                std::fs::create_dir(&marker)?;
                Ok(())
            },
            &settings,
        )
        .unwrap_err();
        assert_eq!(pending.downcast_ref(), Some(&PartialSave::MarkerPending));
        assert_eq!(super::read_settings().0.version, 18);
        assert!(backup::pair_write_pending());
        std::fs::remove_dir(marker).unwrap();
        write_pair(|| Ok(()), &settings).unwrap();
        assert!(!backup::pair_write_pending());
    });
}
