use super::*;

/// A fresh data root for one test, removed first so a crashed earlier run does not leak in.
fn data_root(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("moon-station-linux-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp data root");
    dir
}

/// The helper reads the revision from the request's bytes: a request that wrote anything else
/// (or nothing) would be refused as naming no revision, and the press would do nothing.
#[test]
fn the_request_names_the_revision_shown() {
    let root = data_root("request");
    request_file(&root, 42).expect("filed");
    assert_eq!(
        std::fs::read_to_string(root.join(REQUEST)).expect("request"),
        "42"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A second press while the first request waits must not replace it: the helper would then act
/// on the later revision while the chat was told about the earlier one.
#[test]
fn a_waiting_request_is_not_replaced() {
    let root = data_root("waiting");
    request_file(&root, 7).expect("filed");
    assert_eq!(request_file(&root, 8), Err(UpdateRefusal::AlreadyRunning));
    assert_eq!(
        std::fs::read_to_string(root.join(REQUEST)).expect("request"),
        "7"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The bot reads the helper's published copy: the same lines the terminal reads over SSH.
#[test]
fn the_published_state_is_read() {
    let root = data_root("state");
    assert_eq!(state(&root), None);
    std::fs::write(
        root.join(STATE),
        "linux.owner=station\nlinux.revision=3\nlinux.count=5\nlinux.critical=1\n",
    )
    .expect("state");
    let read = state(&root).expect("published");
    assert_eq!((read.revision, read.count, read.critical), (3, Some(5), 1));
    let _ = std::fs::remove_dir_all(&root);
}
