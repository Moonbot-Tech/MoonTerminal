use super::super::{AppConfig, ServerConfig};

/// Normalizing only the worker's copy would leave live IDs unassigned and reuse them on later saves.
#[test]
fn snapshot_assigns_live_ids_and_owns_the_pre_edit_config() {
    let row: ServerConfig = serde_json::from_value(serde_json::json!({
        "id": 0, "name": "first", "group": "desk",
    }))
    .unwrap();
    let mut live = AppConfig::headless(vec![row]);
    let first = live.persistence_snapshot().unwrap();
    let uid = live.servers[0].uid;
    assert_ne!(uid, 0);
    assert_eq!(first.0.servers[0].uid, uid);
    assert_eq!(first.0.next_uid.get(), live.next_uid.get());
    live.servers[0].name = "renamed".into();
    let mut added = live.servers[0].clone();
    added.uid = 0;
    added.name = "second".into();
    live.servers.push(added);
    let second = live.persistence_snapshot().unwrap();
    assert_eq!(first.0.servers.len(), 1);
    assert_eq!(first.0.servers[0].name, "first");
    assert_eq!(second.0.servers[0].name, "renamed");
    assert_eq!(second.0.servers[0].uid, uid);
    assert!(second.0.servers[1].uid > uid);
    assert_eq!(second.0.servers[1].uid, live.servers[1].uid);
}

/// Capturing an unread fallback must not grant it permission to replace the original later.
#[test]
fn unread_config_cannot_become_a_background_snapshot() {
    use crate::config::{paths, presentation_prefs, tests::in_test_profile};
    in_test_profile(|| {
        let mut live = AppConfig::headless(Vec::new());
        assert_eq!(paths::settings_path_no_create(), paths::settings_path());
        let earlier = live.persistence_snapshot().unwrap();
        let path = paths::settings_path();
        std::fs::create_dir(&path).unwrap();
        presentation_prefs();
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "version = 18").unwrap();
        let mut cfg = AppConfig::load(None, false).unwrap();
        assert!(cfg.persistence_snapshot().is_err());
        assert!(cfg.save_telegram().is_err());
        assert!(earlier.save().is_err());
        assert!(!paths::servers_path().exists());
        assert!(!super::super::backup::pair_write_pending());
    });
}
