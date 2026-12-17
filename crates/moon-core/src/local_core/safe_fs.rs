//! Files and folders the administrator's half touches, opened as themselves and never through a
//! link another user could have laid.
//!
//! Any user may make a folder in `ProgramData`, and a folder of the user's own temporary one is the
//! user's to swap. A junction or a symbolic link there would turn the half's create, owner, access,
//! write or delete onto a place of the link's choosing, with an administrator's rights. So every
//! folder on the way is opened without following a reparse point at its own name
//! (`FILE_FLAG_OPEN_REPARSE_POINT`), refused when it is one, and compared with the path Windows
//! gives the very object opened: a link in any folder above it shows as another path. A folder of
//! the terminal's that the half did not make itself must belong to the administrators or the
//! system, or it is refused rather than taken over.
//!
//! Nothing is ever made in the user's folder: its owner can turn it into a mount point at any
//! moment, with the one right no share mode governs (FILE_WRITE_ATTRIBUTES), and a file made
//! through that would be made wherever it points. What is read, written or deleted there is a file
//! the user's half made before this one started, opened as itself, checked to be the one file of
//! that name in that folder and no second name of another (a hard link), and used through that
//! handle. The folder itself stays open without delete sharing, so it cannot be renamed under it.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    LocalFree,
};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, GetLongPathNameW, OPEN_EXISTING, READ_CONTROL,
    SetFileInformationByHandle,
};
use windows_sys::Win32::UI::Shell::{CSIDL_COMMON_APPDATA, SHGetFolderPathW};

use super::super::Error;

/// The owners a folder of the terminal's may have: Administrators, and the system.
const OWNERS: [&str; 2] = ["S-1-5-32-544", "S-1-5-18"];

/// `ProgramData`, as Windows names it, not as an environment that its caller may have set says.
pub(super) fn program_data() -> Result<PathBuf, Error> {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer holds MAX_PATH characters, as the call demands.
    let result = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_COMMON_APPDATA as i32,
            std::ptr::null_mut(),
            0,
            buffer.as_mut_ptr(),
        )
    };
    if result != 0 {
        return Err(Error::Local(format!("no ProgramData folder: {result:#x}")));
    }
    let length = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..length],
    )))
}

/// Make the folder `path` with the owner and access of the SDDL text `sddl` in one step, or, when it
/// is there already, accept it only as a folder of the administrators' that is no link and is
/// reached through none. Nothing that is there is changed. The folder above it must have passed
/// [`check_dir`] first: a new folder is made through whatever its parent is.
pub(super) fn secure_dir(path: &Path, sddl: &str) -> Result<(), Error> {
    let descriptor = super::Descriptor::parse(sddl)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let name = wide(path);
    // SAFETY: the name is NUL-terminated; the descriptor lives through the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(e.into());
        }
    }
    // Made now or there before: through no link either way.
    check_dir(path)
}

/// Accept the folder `path` only when it is no link, is reached through none, and belongs to the
/// administrators or the system.
pub(super) fn check_dir(path: &Path) -> Result<(), Error> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let handle = open(path, FILE_READ_ATTRIBUTES | READ_CONTROL, share)?;
    is_itself(&handle, path, true)?;
    let owner = owner(&handle)?;
    if !OWNERS.contains(&owner.as_str()) {
        return Err(Error::Local(format!(
            "{} was made by another account of this computer ({owner}), not by an administrator; \
             an administrator has to delete it before a core can be installed",
            path.display()
        )));
    }
    Ok(())
}

/// Why the administrator's half would not use the shared folder.
#[derive(Debug)]
pub(super) enum SharedRefusal {
    /// It is a link, or is reached through one.
    Link,
    /// It is not there.
    Missing,
    /// It is a file, not a folder.
    NotFolder,
    /// The system would not open it.
    Denied,
    /// Another program holds it open for writing.
    Busy,
    /// What it is could not be told: the system did not say where it is.
    Unknown,
}

/// The folder the two halves share, held open so that it cannot be renamed while the
/// administrator's half reads and writes in it.
pub(super) struct SharedDir {
    path: PathBuf,
    _held: OwnedHandle,
}

impl SharedDir {
    /// Open the shared folder `path`: a folder of its own, no link, reached through none.
    ///
    /// Held without delete sharing, so that it cannot be renamed while the half works in it.
    pub(super) fn open(path: &Path) -> Result<Self, SharedRefusal> {
        let access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let held = open(path, access, share).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => SharedRefusal::Missing,
            io::ErrorKind::PermissionDenied => SharedRefusal::Denied,
            // ERROR_SHARING_VIOLATION: a holder with write access.
            _ if e.raw_os_error() == Some(32) => SharedRefusal::Busy,
            _ => SharedRefusal::Unknown,
        })?;
        match itself(&held, path, true) {
            Ok(None) => Ok(Self {
                path: path.to_path_buf(),
                _held: held,
            }),
            Ok(Some(Misfit::Kind)) => Err(SharedRefusal::NotFolder),
            Ok(Some(_)) => Err(SharedRefusal::Link),
            Err(_) => Err(SharedRefusal::Unknown),
        }
    }

    /// The bytes of file `name` in it; `None` when there is none.
    pub(super) fn read(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        self.read_then(name, false)
    }

    /// The bytes of file `name` in it, which is deleted after; `None` when there is none.
    pub(super) fn take(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        self.read_then(name, true)
    }

    /// Write `bytes` over the file `name` the user's half left in it. Nothing is made: a file that
    /// is not there, or is not that one, is refused untouched.
    pub(super) fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Error> {
        use std::io::Write;
        let path = self.path.join(name);
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let mut file = std::fs::File::from(open(&path, GENERIC_WRITE, share)?);
        is_itself(&file, &path, false)?;
        file.set_len(0)?;
        if let Err(e) = file.write_all(bytes) {
            // Half an answer would read as a broken one: none at all is told by the exit code.
            let _ = file.set_len(0);
            return Err(e.into());
        }
        Ok(())
    }

    /// Read file `name`, and delete it after when `delete_after`.
    fn read_then(&self, name: &str, delete_after: bool) -> Result<Option<Vec<u8>>, Error> {
        use std::io::Read;
        let path = self.path.join(name);
        let access = GENERIC_READ | if delete_after { DELETE } else { 0 };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let handle = match open(&path, access, share) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            opened => opened?,
        };
        let mut file = std::fs::File::from(handle);
        is_itself(&file, &path, false)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if delete_after {
            delete(&file)?;
        }
        Ok(Some(bytes))
    }
}

/// Open `path` as itself, never through a link at its own name, letting others open it for `share`.
fn open(path: &Path, access: u32, share: u32) -> io::Result<OwnedHandle> {
    let name = wide(path);
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
    // SAFETY: the name is NUL-terminated; no other pointer.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            share,
            std::ptr::null(),
            // Never made: what is there is opened, or nothing is.
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Refuse `handle` when it is a link, is not a folder (`folder`) or a file as asked, or is another
/// object than `path` names: a link in a folder above it.
fn is_itself(handle: &impl AsRawHandle, path: &Path, folder: bool) -> Result<(), Error> {
    let why = match itself(handle, path, folder)? {
        None => return Ok(()),
        Some(Misfit::Link) => "is a link: delete it and try again",
        Some(Misfit::Kind) => "is not what the terminal made there",
        Some(Misfit::Through) => "is reached through a link",
        Some(Misfit::HardLink) => "has another name elsewhere (a hard link)",
    };
    Err(Error::Local(format!("{} {why}", path.display())))
}

/// How an object is not the one a path names.
enum Misfit {
    /// It is a link.
    Link,
    /// It is a file with another name too, as a hard link makes: a write would reach that one.
    HardLink,
    /// A folder where a file was asked, or a file where a folder was.
    Kind,
    /// It is reached through a link in a folder above it.
    Through,
}

/// How `handle` is not the folder (`folder`) or file `path` names: a link, the other kind, reached
/// through a link, or a file with more than one name; `None` when it is.
fn itself(handle: &impl AsRawHandle, path: &Path, folder: bool) -> io::Result<Option<Misfit>> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open; `info` is writable.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(Some(Misfit::Link));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder {
        return Ok(Some(Misfit::Kind));
    }
    // A second name of a file elsewhere answers to this path, as a hard link does.
    if !folder && info.nNumberOfLinks != 1 {
        return Ok(Some(Misfit::HardLink));
    }
    if !same(&final_path(handle)?, &long_path(path)?) {
        return Ok(Some(Misfit::Through));
    }
    Ok(None)
}

/// The path Windows gives the object `handle` is.
fn final_path(handle: &impl AsRawHandle) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the buffer holds the length given.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                handle.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            let text = String::from_utf16_lossy(&buffer[..length]);
            return Ok(PathBuf::from(text.trim_start_matches(r"\\?\")));
        }
        buffer.resize(length + 1, 0);
    }
}

/// `path` with every short name of an existing folder in it at its long one, as the final path has
/// them; a name that does not exist yet stays as it is.
fn long_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name()) else {
        return Ok(absolute);
    };
    let short = wide(parent);
    let mut buffer = vec![0u16; 1024];
    // SAFETY: both strings are NUL-terminated; the buffer holds the length given.
    let length =
        unsafe { GetLongPathNameW(short.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
            as usize;
    if length == 0 || length >= buffer.len() {
        return Ok(absolute);
    }
    let parent = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
    Ok(parent.join(name))
}

/// Whether `a` and `b` name one object: Windows compares names without case.
fn same(a: &Path, b: &Path) -> bool {
    let name = |path: &Path| {
        let text = path.to_string_lossy();
        let text = text.trim_start_matches(r"\\?\").trim_end_matches('\\');
        text.to_lowercase()
    };
    name(a) == name(b)
}

/// The SID of the owner of `handle`, as text.
fn owner(handle: &impl AsRawHandle) -> Result<String, Error> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the handle is open for READ_CONTROL; the system allocates the descriptor, freed
    // below, and `owner` points into it.
    let code = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    let text = super::sid_text(owner);
    // SAFETY: allocated by the call with LocalAlloc.
    unsafe { LocalFree(descriptor.cast()) };
    text
}

/// Delete the file `handle` is, through the handle.
fn delete(handle: &impl AsRawHandle) -> Result<(), Error> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is open for DELETE; `info` is the structure the class names.
    let done = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

/// `text` as Windows takes it: UTF-16 with a NUL at the end.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
#[path = "safe_fs/tests.rs"]
mod tests;
