use super::*;
use std::fs;

/// A file created after the first lookup still resolves to its canonical lease key.
#[test]
fn file_created_after_canonicalize_uses_the_existing_path() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let mut created = false;
    let key = physical_path_with(&path, |absolute| {
        let result = absolute.canonicalize();
        if !created {
            assert_eq!(result.as_ref().unwrap_err().kind(), io::ErrorKind::NotFound);
            fs::File::create_new(absolute).unwrap();
            created = true;
        }
        result
    });
    assert!(created);
    assert_eq!(key.unwrap(), physical_path(&path).unwrap());
}

/// A broken alias cannot reserve a different key from the database its target may later name.
#[cfg(any(unix, windows))]
#[test]
fn physical_path_refuses_a_dangling_symlink() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("missing.sqlite");
    let link = root.path().join("alias.sqlite");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
        if error.raw_os_error() == Some(1314) || error.kind() == io::ErrorKind::PermissionDenied {
            eprintln!("Windows symlink creation unavailable: {error}");
            return;
        }
        panic!("create symlink: {error}");
    }

    assert_eq!(
        physical_path(&link).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let mut created = false;
    let key = physical_path_with(&link, |absolute| {
        let result = absolute.canonicalize();
        if !created {
            assert_eq!(result.as_ref().unwrap_err().kind(), io::ErrorKind::NotFound);
            fs::File::create_new(&target).unwrap();
            created = true;
        }
        result
    });
    assert!(created);
    assert_eq!(key.unwrap(), physical_path(&target).unwrap());
}
