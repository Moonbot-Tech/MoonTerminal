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
    assert!(SharedDir::open(&link).is_err());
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
    assert!(SharedDir::open(&link.join("shared")).is_err());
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
