//! Test retention and rollback under a fresh directory per case.

use super::*;

/// A numbered folder can disappear after enumeration and be replaced by unrelated data.
#[test]
fn vanished_child_does_not_stop_reservation_or_describe_a_report() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let child = dir.path().join("1");
    fs::create_dir(&child)?;
    let stale = fs::read_dir(dir.path())?.next().unwrap()?;
    fs::remove_dir(&child)?;
    assert!(report_folder(stale).is_none());
    fs::create_dir(&child)?;
    fs::write(child.join("keep.txt"), "foreign")?;
    let saved = save_in(dir.path(), 1000, "body", &[], None, write_file_atomic).unwrap();
    assert_eq!(saved.number, 2);
    assert_eq!(fs::read_to_string(saved.text)?, "body");
    assert_eq!(fs::read_to_string(child.join("keep.txt"))?, "foreign");
    Ok(())
}

/// A transient sharing error must not roll back a completed save, or retry forever.
#[test]
fn marker_removal_retries_only_briefly() -> io::Result<()> {
    let mut attempts = 0;
    retry(
        || {
            attempts += 1;
            if attempts < 3 {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        },
        |_| {},
    )?;
    assert_eq!(attempts, 3);
    let mut attempts = 0;
    let result = retry(
        || {
            attempts += 1;
            Err(io::ErrorKind::WouldBlock.into())
        },
        |_| {},
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(attempts, 4);
    Ok(())
}

/// A minute identifies the attachment, never the directory. Allocation must be race-safe.
#[test]
fn same_minute_saves_do_not_overwrite() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let put = |body: &str| {
        save_in(
            dir.path(),
            1_704_153_600_000,
            body,
            &[b"png"],
            None,
            write_file_atomic,
        )
        .unwrap()
    };
    let (a, b) = std::thread::scope(|s| {
        let first = s.spawn(|| put("first"));
        let second = put("second");
        (first.join().unwrap(), second)
    });
    assert_ne!(a.number, b.number);
    assert_eq!(a.text.file_name().unwrap(), "MoonTerminal-02-01-0000.txt");
    assert_eq!(fs::read_to_string(a.text)?, "first");
    assert_eq!(fs::read_to_string(b.text)?, "second");
    assert_eq!(fs::read(&a.pictures[0])?, b"png");
    Ok(())
}

/// Numeric order must survive the transition to two digits and leave unrelated files alone.
#[test]
fn sixth_save_then_clipboard_retention() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("archive"))?;
    fs::write(root.join("0"), "keep")?;
    for _ in 0..6 {
        save_in(root, 1000, "text", &[], None, write_file_atomic).unwrap();
    }
    assert!(!root.join("1").exists());
    for _ in 0..5 {
        save_in(root, 1000, "text", &[], Some(2), write_file_atomic).unwrap();
    }
    let numbers: Vec<_> = folders(root)?.into_iter().map(|p| p.0).collect();
    assert_eq!(numbers, [11, 10, 9, 8, 2]);
    assert!(root.join("archive").is_dir());
    assert_eq!(fs::read_to_string(root.join("0"))?, "keep");
    Ok(())
}

/// A failed image write must roll back only the reservation, including its completed text.
#[test]
fn writer_failure_leaves_previous_report() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let previous = save_in(dir.path(), 1000, "previous", &[], None, write_file_atomic).unwrap();
    let result = save_in(
        dir.path(),
        1000,
        "new",
        &[b"png"],
        None,
        |path, bytes, label| {
            if bytes == b"png" {
                Err(
                    anyhow::Error::from(io::Error::from(io::ErrorKind::QuotaExceeded))
                        .context("writing image"),
                )
            } else {
                write_file_atomic(path, bytes, label)
            }
        },
    );
    assert_eq!(result.unwrap_err(), SaveError::Full);
    assert_eq!(fs::read_to_string(previous.text)?, "previous");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    assert_eq!(
        save_in(
            dir.path(),
            1000,
            &"x".repeat(3_000_001),
            &[],
            None,
            write_file_atomic
        )
        .unwrap_err(),
        SaveError::Other
    );
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

/// Foreign decimal folders and lookalikes must never become retention victims.
#[test]
fn abandoned_saves_do_not_evict_reports_or_touch_foreign_folders() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    for number in ["001", "30", "31", "32"] {
        fs::create_dir(root.join(number))?;
    }
    fs::write(root.join("001/MoonTerminal-02-01-0000.txt"), "keep")?;
    fs::write(root.join("30/MoonTerminal-other.txt"), "keep")?;
    fs::write(root.join("31/notes.txt"), "keep")?;
    fs::write(root.join("32").join(UNFINISHED), "")?;
    fs::write(root.join("32/MoonTerminal-02-01-0000.txt"), "incomplete")?;
    for _ in 0..5 {
        save_in(root, 1000, "body", &[], None, write_file_atomic).unwrap();
    }
    let pending = root.join("99");
    fs::create_dir(&pending)?;
    fs::write(pending.join(UNFINISHED), "")?;
    prune_in(root, None, None)?;
    assert!(!pending.exists() && !root.join("32").exists());
    assert_eq!(folders(root)?.len(), 5);
    for name in [
        "001/MoonTerminal-02-01-0000.txt",
        "30/MoonTerminal-other.txt",
        "31/notes.txt",
    ] {
        assert_eq!(fs::read_to_string(root.join(name))?, "keep");
    }
    Ok(())
}

/// User notes, impossible report dates and unrelated PNGs survive both cleanup paths.
#[test]
fn retire_only_matching_generated_siblings() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let foreign = [
        "notes.txt",
        "MoonTerminal-31-02-1111.txt",
        "MoonTerminal-01-01-2400.txt",
        "MoonTerminal-01-01-0000-01.png",
        "MoonTerminal-01-01-0000.txt.tmp.me",
        "MoonTerminal-02-01-0000-1.png",
        "source.png",
    ];
    let put = |folder: &Path| -> io::Result<()> {
        for name in foreign {
            fs::write(folder.join(name), "keep")?;
        }
        fs::create_dir(folder.join("originals"))?;
        fs::write(folder.join("originals/a.png"), "keep")?;
        fs::write(folder.join("MoonTerminal-01-01-0000-2.png.tmp.125"), "temp")?;
        fs::write(folder.join("MoonTerminal-01-01-0000.txt.tmp.7"), "temp")
    };
    let saved = save_in(root, 1000, "body", &[b"png"], None, write_file_atomic).unwrap();
    put(saved.text.parent().unwrap())?;
    for _ in 0..5 {
        let saved = save_in(root, 1000, "body", &[], None, write_file_atomic).unwrap();
        assert_eq!(saved.prune_error, None);
    }
    let failure = save_in(root, 1000, "new", &[b"png"], None, |path, data, label| {
        if data == b"png" {
            put(path.parent().unwrap())?;
            return Err(io::Error::other("image failed").into());
        }
        write_file_atomic(path, data, label)
    });
    assert_eq!(failure.unwrap_err(), SaveError::Other);
    for folder in [root.join("1"), root.join("7")] {
        for name in foreign {
            assert_eq!(fs::read_to_string(folder.join(name))?, "keep");
        }
        assert_eq!(fs::read_to_string(folder.join("originals/a.png"))?, "keep");
        assert_eq!(fs::read_dir(folder)?.count(), foreign.len() + 1);
    }
    Ok(())
}

/// A locked sibling must not promote a rollback or prevent removal of other pictures.
#[test]
fn interrupted_retirement_keeps_retry_evidence() -> io::Result<()> {
    let text = "MoonTerminal-01-01-0000.txt";
    let picture = "MoonTerminal-01-01-0000-1.png";
    let second = "MoonTerminal-01-01-0000-2.png";
    let temp = "MoonTerminal-01-01-0000.txt.tmp.7";
    for locked in [picture, text, UNFINISHED] {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("1");
        fs::create_dir(&folder)?;
        for name in [UNFINISHED, text, picture, second, temp] {
            fs::write(folder.join(name), "")?;
        }
        let error = retire_with(&folder, Some("MoonTerminal-01-01-0000"), |path| {
            if path == folder.join(locked) {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                fs::remove_file(path)
            }
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(folder.join(UNFINISHED).exists());
        assert_eq!(folder.join(text).exists(), locked != UNFINISHED);
        assert_eq!(folder.join(picture).exists(), locked == picture);
        assert!(!folder.join(second).exists() && !folder.join(temp).exists());
        assert_eq!(folders(dir.path())?, [(1, folder.clone(), true)]);
        prune_in(dir.path(), None, None)?;
        assert!(!folder.exists());
    }
    Ok(())
}

/// A scanner holding the empty directory must not make successful file removal look failed.
#[cfg(windows)]
#[test]
fn directory_sharing_violation_after_cleanup_is_harmless() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("1");
    fs::create_dir(&folder)?;
    fs::write(folder.join(UNFINISHED), "")?;
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&folder)?;
    retire(&folder, None)?;
    assert_eq!(fs::read_dir(&folder)?.count(), 0);
    Ok(())
}

/// Orphans left by an interrupted deletion are safe only in a wholly generated folder.
#[test]
fn unmarked_leftovers_require_one_generated_family() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    for number in 1..=4 {
        let folder = dir.path().join(number.to_string());
        fs::create_dir(&folder)?;
        fs::write(folder.join("MoonTerminal-01-01-0000-1.png"), "")?;
        match number {
            1 => continue,
            2 => fs::write(folder.join("MoonTerminal-01-01-0000-2.png.tmp.7"), "")?,
            3 => fs::write(folder.join("MoonTerminal-02-01-0000-1.png"), "")?,
            _ => fs::write(folder.join("notes.txt"), "")?,
        }
    }
    prune_in(dir.path(), None, None)?;
    for number in 1..=4 {
        let path = dir
            .path()
            .join(number.to_string())
            .join("MoonTerminal-01-01-0000-1.png");
        assert_eq!(path.exists(), number > 2);
    }
    Ok(())
}

/// Unclassified children keep their numbers and late discoveries cannot evict this save.
#[test]
fn invisible_reports_and_late_numbers() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("10"))?;
    let saved = save_in(root, 1000, "body", &[], None, |path, data, label| {
        for n in 12..=17 {
            let folder = root.join(n.to_string());
            fs::create_dir(&folder)?;
            fs::write(folder.join("MoonTerminal-01-01-0000.txt"), "older")?;
        }
        write_file_atomic(path, data, label)
    })
    .unwrap();
    assert_eq!(saved.number, 11);
    assert_eq!(fs::read_to_string(saved.text)?, "body");
    assert_eq!(folders(root)?.len(), 5);
    Ok(())
}

/// A sharing violation inside the atomic rename gets the marker's bounded retries.
#[test]
fn retry_atomic_publication() -> io::Result<()> {
    let mut attempts = 0;
    publish_file(
        || {
            attempts += 1;
            if attempts < 4 {
                return Err(
                    anyhow::Error::from(io::Error::from(io::ErrorKind::PermissionDenied))
                        .context("rename"),
                );
            }
            Ok(())
        },
        |_| {},
    )?;
    assert_eq!(attempts, 4);
    Ok(())
}
