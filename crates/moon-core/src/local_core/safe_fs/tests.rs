use std::path::Path;

use super::*;

/// Make `link` a junction to `target`, as any user may.
fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// The way the request and the answer travel: read once and gone, written once.
#[test]
fn the_shared_folder_is_read_and_written_as_itself() {
    let scratch = tempfile::tempdir().unwrap();
    std::fs::write(scratch.path().join("request.json"), b"asked").unwrap();
    let shared = SharedDir::open(scratch.path()).unwrap();
    assert_eq!(
        shared.take("request.json").unwrap().as_deref(),
        Some(&b"asked"[..])
    );
    assert!(!scratch.path().join("request.json").exists());
    assert_eq!(shared.read("settings.zip").unwrap(), None);
    shared.write("answer.json", b"answered").unwrap();
    assert_eq!(
        std::fs::read(scratch.path().join("answer.json")).unwrap(),
        b"answered"
    );
    // Written once: an answer already there is no new file.
    assert!(shared.write("answer.json", b"again").is_err());
}

/// A shared folder swapped for a junction would let the administrator's half write and delete
/// wherever it points.
#[test]
fn a_shared_folder_that_is_a_link_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let target = scratch.path().join("elsewhere");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("request.json"), b"asked").unwrap();
    let link = scratch.path().join("shared");
    junction(&link, &target);
    assert!(matches!(SharedDir::open(&link), Err(SharedRefusal::Link)));
    assert!(target.join("request.json").exists());
}

/// A junction above the shared folder is a link on its way too.
#[test]
fn a_shared_folder_reached_through_a_link_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let real = scratch.path().join("real");
    std::fs::create_dir_all(real.join("shared")).unwrap();
    let link = scratch.path().join("link");
    junction(&link, &real);
    assert!(matches!(
        SharedDir::open(&link.join("shared")),
        Err(SharedRefusal::Link)
    ));
    assert!(SharedDir::open(&real.join("shared")).is_ok());
}

/// A folder of the terminal's that is a junction, as another user could leave one in ProgramData,
/// is refused and its target left as it was.
#[test]
fn a_root_that_is_a_link_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let target = scratch.path().join("system");
    std::fs::create_dir(&target).unwrap();
    let link = scratch.path().join("MoonTerminal");
    junction(&link, &target);
    let sddl = "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    let refused = secure_dir(&link, sddl);
    assert!(
        matches!(&refused, Err(Error::Local(text)) if text.contains("link")),
        "{refused:?}"
    );
    assert!(check_dir(&link).is_err());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
}

/// The parent hands over the folder as the system names it, `\\?\` and all, with any link on the
/// user's own way to it already resolved: that form is the folder itself.
#[test]
fn a_shared_folder_named_as_the_system_names_it_is_accepted() {
    let scratch = tempfile::tempdir().unwrap();
    let real = scratch.path().join("real");
    std::fs::create_dir_all(real.join("shared")).unwrap();
    let link = scratch.path().join("link");
    junction(&link, &real);
    let resolved = std::fs::canonicalize(link.join("shared")).unwrap();
    assert!(resolved.to_string_lossy().starts_with(r"\\?\"));
    let shared = SharedDir::open(&resolved).unwrap();
    shared.write("answer.json", b"answered").unwrap();
    assert_eq!(
        std::fs::read(real.join("shared").join("answer.json")).unwrap(),
        b"answered"
    );
}

/// Once the request is read the folder is empty, and its owner could make it a mount point and
/// have the answer made wherever that points. Held without write sharing, it cannot be opened to
/// be turned into one, and the answer is still written.
#[test]
fn the_held_shared_folder_cannot_be_turned_into_a_link() {
    use std::os::windows::fs::OpenOptionsExt;
    let scratch = tempfile::tempdir().unwrap();
    std::fs::write(scratch.path().join("request.json"), b"asked").unwrap();
    let shared = SharedDir::open(scratch.path()).unwrap();
    shared.take("request.json").unwrap();
    // What setting a reparse point needs: the folder opened for writing.
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(scratch.path());
    assert_eq!(
        opened.err().and_then(|e| e.raw_os_error()),
        Some(32),
        "a sharing violation"
    );
    shared.write("answer.json", b"answered").unwrap();
    drop(shared);
    assert_eq!(
        std::fs::read(scratch.path().join("answer.json")).unwrap(),
        b"answered"
    );
}

/// A folder that is not there is told as that, not as a link.
#[test]
fn a_missing_shared_folder_is_told_as_missing() {
    let scratch = tempfile::tempdir().unwrap();
    let refused = SharedDir::open(&scratch.path().join("gone")).err();
    assert!(
        matches!(refused, Some(SharedRefusal::Missing)),
        "{refused:?}"
    );
}

/// A file where the folder should be is told as that, not as a link.
#[test]
fn a_file_for_a_shared_folder_is_told_as_a_file() {
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("shared");
    std::fs::write(&file, b"x").unwrap();
    let refused = SharedDir::open(&file).err();
    assert!(
        matches!(refused, Some(SharedRefusal::NotFolder)),
        "{refused:?}"
    );
}
