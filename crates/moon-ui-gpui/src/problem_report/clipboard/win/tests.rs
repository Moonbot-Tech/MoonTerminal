//! Exercise the native payload and all failure paths without opening the real clipboard.

use super::*;
use std::cell::Cell;

mod isolated;

/// Launching with an extended path must not leave the old paste or absorb a different share.
#[test]
fn report_root_aliases() {
    let inside =
        |file: &str, root: &str| super::super::in_reports(Path::new(file), Path::new(root));
    assert!(inside(
        r"\\?\C:\App\Reports\1\Report.txt",
        r"c:\app\reports"
    ));
    assert!(inside(
        r"\\server\Share\App\1.txt",
        r"\\?\UNC\SERVER\share\app"
    ));
    assert!(!inside(
        r"\\server\Other\App\1.txt",
        r"\\?\UNC\SERVER\share\app"
    ));
    assert!(!inside(r"D:\App\Reports\1.txt", r"C:\App\Reports"));
}

/// A wrong header offset or missing final NUL silently truncates the Telegram paste.
#[test]
fn wide_pair_preserves_spaces_cyrillic_and_both_terminators() {
    let payload = drop_files(&[Path::new(r"C:\М 1.png"), Path::new(r"C:\Я.txt")]).expect("pair");
    assert_eq!(
        payload,
        [
            20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 67, 0, 58, 0, 92, 0, 28,
            4, 32, 0, 49, 0, 46, 0, 112, 0, 110, 0, 103, 0, 0, 0, 67, 0, 58, 0, 92, 0, 47, 4, 46,
            0, 116, 0, 120, 0, 116, 0, 0, 0, 0, 0
        ]
    );
}

/// A report accepts every picture and requires the one text file at the end.
#[test]
fn several_pictures_precede_the_text() {
    let dir = std::env::temp_dir();
    let files = ["a.png", "b.png", "c.png", "d.txt"].map(|name| dir.join(name));
    let refs = files.each_ref().map(|p| p.as_path());
    let bytes = drop_files(&refs).expect("all four files");
    let units: Vec<_> = bytes[size_of::<DROPFILES>()..]
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect();
    let listed: Vec<_> = units
        .split(|c| *c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf16(s).expect("path"))
        .collect();
    assert_eq!(listed, refs.map(|p| p.to_string_lossy().into_owned()));
    assert_eq!(drop_files(&[refs[3], refs[0]]), Err(CopyError::Failed));
}

/// A single text file is valid. An incomplete pair, an injected list or several text files are not.
#[test]
fn malformed_lists_fail_before_staging() {
    let file = Path::new(r"C:\one.txt");
    assert!(
        drop_files(&[file])
            .expect("one file")
            .ends_with(&[116, 0, 0, 0, 0, 0])
    );
    for paths in [
        &[][..],
        &[file, Path::new("two.png")],
        &[file, Path::new("C:\\two\0three")],
        &[file, file, file],
    ] {
        assert_eq!(drop_files(paths), Err(CopyError::Failed));
    }
}

/// A locked clipboard must never reach the destructive stage.
#[test]
fn busy_exhausts_a_bounded_retry_without_emptying() {
    let mut elapsed = Duration::ZERO;
    let result = publish(
        &AtomicBool::new(true),
        || None::<()>,
        |delay| elapsed += delay,
        || panic!("emptied"),
        (|| true, || true),
        || 1,
        |_| true,
    );
    assert_eq!(result, Err(CopyError::Busy));
    assert_eq!(elapsed, Duration::from_millis(200));
}

/// Refusing either format, losing ownership or failing close must not produce a receipt.
#[test]
fn only_a_complete_closed_list_has_a_receipt() {
    for fail in ["empty", "hint", "files", "close", "lost", "none"] {
        let closed = Cell::new(false);
        let mut attempts = 0;
        let result = publish(
            &AtomicBool::new(true),
            || {
                attempts += 1;
                (attempts == 2).then_some(())
            },
            |_| {},
            || fail != "empty",
            (
                || {
                    assert_ne!(fail, "empty");
                    fail != "hint"
                },
                || {
                    assert!(!matches!(fail, "empty" | "hint"));
                    fail != "files"
                },
            ),
            || {
                if closed.get() && fail == "lost" {
                    43
                } else {
                    42
                }
            },
            |()| {
                assert!(!closed.replace(true));
                fail != "close"
            },
        );
        assert!(closed.get());
        assert_eq!(
            result,
            if fail == "none" {
                Ok(42)
            } else {
                Err(CopyError::Failed)
            },
            "{fail}"
        );
    }
}

/// An edit during retry, acquisition or either native format must prevent the file transfer.
#[test]
fn revoked_list_is_never_handed_over() {
    for cancel in ["pause", "open", "empty", "hint"] {
        let valid = AtomicBool::new(true);
        let mut opens = 0;
        let mut closed = false;
        let step = |at| {
            assert!(valid.load(Ordering::Acquire), "reached {at} after {cancel}");
            if cancel == at {
                valid.store(false, Ordering::Release);
            }
            true
        };
        let result = publish(
            &valid,
            || {
                opens += 1;
                (opens > 1).then(|| step("open"))
            },
            |_| {
                step("pause");
            },
            || step("empty"),
            (|| step("hint"), || panic!("published after {cancel}")),
            || 42,
            |_| {
                closed = true;
                true
            },
        );
        assert_eq!(result, Err(CopyError::Failed));
        assert_eq!(closed, cancel != "pause");
        assert_eq!(opens, if cancel == "pause" { 1 } else { 2 });
    }
}
