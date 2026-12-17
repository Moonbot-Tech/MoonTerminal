use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;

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
    std::fs::write(scratch.path().join("answer.json"), b"").unwrap();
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
    // Nothing is made: a file the user's half did not leave is refused.
    assert!(shared.write("other.json", b"made").is_err());
    assert!(!scratch.path().join("other.json").exists());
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
    std::fs::write(real.join("shared").join("answer.json"), b"").unwrap();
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

// `DeviceIoControl`, declared here alone: the crate has no feature for it, and only this test
// needs it.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        device: *mut core::ffi::c_void,
        code: u32,
        input: *const core::ffi::c_void,
        input_size: u32,
        output: *mut core::ffi::c_void,
        output_size: u32,
        returned: *mut u32,
        overlapped: *mut core::ffi::c_void,
    ) -> i32;
}

/// Turn the empty folder `folder` into a mount point to `target`, as its owner may, through a
/// handle open for FILE_WRITE_ATTRIBUTES alone: share modes do not govern that right.
fn mount(folder: &Path, target: &Path) {
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let utf16 = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let print = utf16(&target.display().to_string());
    let substitute = utf16(&format!(r"\??\{}\", target.display()));
    let mut names = substitute.clone();
    names.push(0);
    names.extend(&print);
    names.push(0);
    let header = [
        0u16,
        (substitute.len() * 2) as u16,
        ((substitute.len() + 1) * 2) as u16,
        (print.len() * 2) as u16,
    ];
    let mut buffer: Vec<u8> = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
    buffer.extend(((8 + names.len() * 2) as u16).to_le_bytes());
    buffer.extend(0u16.to_le_bytes());
    for value in header.iter().chain(names.iter()) {
        buffer.extend(value.to_le_bytes());
    }
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let handle = open(folder, FILE_WRITE_ATTRIBUTES, share).unwrap();
    let mut returned = 0;
    // SAFETY: the handle is open; the buffer is a whole REPARSE_DATA_BUFFER of the size given.
    let done = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
}

/// The owner of the shared folder empties it while the administrator's half holds it, makes it a
/// mount point through FILE_WRITE_ATTRIBUTES, and waits for the answer. Nothing may be made where
/// the mount point leads, not even for a moment: the folder there keeps its time of change.
#[test]
fn a_shared_folder_made_a_mount_point_gets_nothing_made_through_it() {
    let scratch = tempfile::tempdir().unwrap();
    let shared_path = scratch.path().join("shared");
    let target = scratch.path().join("target");
    std::fs::create_dir(&shared_path).unwrap();
    std::fs::create_dir(&target).unwrap();
    // As the parent leaves it before the half starts.
    std::fs::write(shared_path.join("request.json"), b"asked").unwrap();
    std::fs::write(shared_path.join("answer.json"), b"").unwrap();
    let shared = SharedDir::open(&shared_path).unwrap();
    shared.take("request.json").unwrap();
    std::fs::remove_file(shared_path.join("answer.json")).unwrap();
    // A time long past, so that any change of the folder shows.
    let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&target)
            .unwrap();
        folder.set_modified(past).unwrap();
    }
    mount(&shared_path, &target);
    assert!(shared.write("answer.json", b"answered").is_err());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    let changed = std::fs::metadata(&target).unwrap().modified().unwrap();
    assert_eq!(
        changed, past,
        "something was made, then taken away, where the link leads"
    );
}

/// An answer file that is a second name of a file elsewhere, as a hard link is, would let the half
/// write into that file.
#[test]
fn an_answer_that_is_a_hard_link_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let elsewhere = scratch.path().join("elsewhere.txt");
    std::fs::write(&elsewhere, b"kept").unwrap();
    let shared_path = scratch.path().join("shared");
    std::fs::create_dir(&shared_path).unwrap();
    std::fs::hard_link(&elsewhere, shared_path.join("answer.json")).unwrap();
    let shared = SharedDir::open(&shared_path).unwrap();
    let written = shared.write("answer.json", b"answered");
    assert!(
        matches!(&written, Err(Error::Local(text)) if text.contains("hard link")),
        "{written:?}"
    );
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"kept");
}

/// The owner plants the files in the place the mount point leads to: there is then a file to
/// open, and only the check of what it is stands between it and the half. Neither the planted
/// request is deleted nor the planted answer written.
#[test]
fn files_planted_behind_a_mount_point_are_left_alone() {
    let scratch = tempfile::tempdir().unwrap();
    let shared_path = scratch.path().join("shared");
    let target = scratch.path().join("target");
    std::fs::create_dir(&shared_path).unwrap();
    std::fs::create_dir(&target).unwrap();
    std::fs::write(shared_path.join("request.json"), b"asked").unwrap();
    std::fs::write(shared_path.join("answer.json"), b"").unwrap();
    let shared = SharedDir::open(&shared_path).unwrap();
    std::fs::remove_file(shared_path.join("request.json")).unwrap();
    std::fs::remove_file(shared_path.join("answer.json")).unwrap();
    std::fs::write(target.join("request.json"), b"planted").unwrap();
    std::fs::write(target.join("answer.json"), b"kept").unwrap();
    mount(&shared_path, &target);
    let taken = shared.take("request.json");
    assert!(
        matches!(&taken, Err(Error::Local(text)) if text.contains("through a link")),
        "{taken:?}"
    );
    assert_eq!(
        std::fs::read(target.join("request.json")).unwrap(),
        b"planted"
    );
    let written = shared.write("answer.json", b"answered");
    assert!(
        matches!(&written, Err(Error::Local(text)) if text.contains("through a link")),
        "{written:?}"
    );
    assert_eq!(std::fs::read(target.join("answer.json")).unwrap(), b"kept");
}
