//! CF_HDROP file lists and the corresponding clipboard ownership receipt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt as _, OsStringExt as _},
    path::Path,
    time::Duration,
};

use windows::Win32::{
    Foundation::HWND,
    System::{
        DataExchange::{
            EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
            RegisterClipboardFormatW,
        },
        Ole::{CF_HDROP, DROPEFFECT_COPY},
        Threading::GetCurrentThreadId,
    },
    UI::{
        Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES, DragQueryFileW, HDROP},
        WindowsAndMessaging::GetWindowThreadProcessId,
    },
};

use super::{CopyError, validate};
use crate::panels::chart::shot::native_clipboard::{ClipboardGuard, hand_over, stage};

/// Serialize the packed DROPFILES header and a double-NUL-terminated UTF-16 list.
fn drop_files(paths: &[&Path]) -> Result<Vec<u8>, CopyError> {
    validate(paths)?;
    let offset = size_of::<DROPFILES>() as u32;
    let mut bytes = vec![0; offset as usize];
    bytes[..4].copy_from_slice(&offset.to_le_bytes());
    bytes[std::mem::offset_of!(DROPFILES, fWide)..].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        bytes.extend(
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .flat_map(u16::to_le_bytes),
        );
    }
    bytes.extend([0, 0]);
    Ok(bytes)
}

/// Compare Windows path spellings without following links or contacting a clipboard-supplied share.
pub(super) fn same_component(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
    use std::path::{Component, Prefix};
    match (a, b) {
        (Component::Prefix(a), Component::Prefix(b)) => match (a.kind(), b.kind()) {
            (
                Prefix::Disk(x) | Prefix::VerbatimDisk(x),
                Prefix::Disk(y) | Prefix::VerbatimDisk(y),
            ) => x.eq_ignore_ascii_case(&y),
            (
                Prefix::UNC(s, x) | Prefix::VerbatimUNC(s, x),
                Prefix::UNC(t, y) | Prefix::VerbatimUNC(t, y),
            ) => s.eq_ignore_ascii_case(t) && x.eq_ignore_ascii_case(y),
            _ => false,
        },
        (Component::Normal(a), Component::Normal(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// Read the complete list while the clipboard is open. An unreadable entry vetoes the clear.
fn report_files(reports: &Path) -> bool {
    // SAFETY: the caller holds the clipboard open for the lifetime of the borrowed drop handle.
    unsafe {
        let Ok(data) = GetClipboardData(CF_HDROP.0.into()) else {
            return false;
        };
        let drop = HDROP(data.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        if count == 0 {
            return false;
        }
        (0..count).all(|index| {
            let len = DragQueryFileW(drop, index, None);
            // Bound the allocation by the Windows extended path limit.
            if !(1..=32_767).contains(&len) {
                return false;
            }
            let mut file = vec![0u16; len as usize + 1];
            DragQueryFileW(drop, index, Some(&mut file)) == len
                && super::in_reports(
                    Path::new(&OsString::from_wide(&file[..len as usize])),
                    reports,
                )
        })
    }
}

/// Finish on a changed or foreign list. Retry a busy clipboard only for the original sequence.
pub fn clear_if_ours(number: u32, reports: Option<&Path>) -> bool {
    if !still_ours(number) {
        return true;
    }
    if unsafe { OpenClipboard(None) }.is_err() {
        return false;
    }
    let _guard = ClipboardGuard;
    if !still_ours(number) || reports.is_some_and(|root| !report_files(root)) {
        return true;
    }
    // SAFETY: the guard excludes other writers from the recheck through the clear.
    // Rendering CF_HDROP on demand can advance the sequence without replacing the list.
    unsafe { EmptyClipboard() }.is_ok()
}

/// Retry only acquisition. Once open, close exactly once and keep the receipt only on full success.
fn publish<G>(
    valid: &AtomicBool,
    mut open: impl FnMut() -> Option<G>,
    mut pause: impl FnMut(Duration),
    empty: impl FnOnce() -> bool,
    (effect, files): (impl FnOnce() -> bool, impl FnOnce() -> bool),
    sequence: impl Fn() -> u32,
    close: impl FnOnce(G) -> bool,
) -> Result<u32, CopyError> {
    let current = || valid.load(Ordering::Acquire);
    let mut retries = 4;
    let guard = loop {
        if !current() {
            return Err(CopyError::Failed);
        }
        if let Some(guard) = open() {
            break guard;
        }
        if retries == 0 {
            return Err(CopyError::Busy);
        }
        retries -= 1;
        pause(Duration::from_millis(50));
    };
    // Publish the hint first so a failed second hand-off never exposes a pasteable file list.
    let complete = current() && empty() && current() && effect() && current() && files();
    let number = sequence();
    if !close(guard) || !complete || number == 0 || sequence() != number {
        return Err(CopyError::Failed);
    }
    Ok(number)
}

/// Stage both formats before opening the clipboard on a worker thread with our own live HWND.
pub fn copy(handle: isize, paths: &[&Path], valid: &AtomicBool) -> Result<u32, CopyError> {
    let owner = HWND(handle as *mut _);
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
    if pid != std::process::id() || thread == unsafe { GetCurrentThreadId() } {
        return Err(CopyError::Failed);
    }
    let bytes = drop_files(paths)?;
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format == 0 {
        return Err(CopyError::Failed);
    }
    let files = stage(&[&bytes]).map_err(|_| CopyError::Failed)?;
    let effect = stage(&[&DROPEFFECT_COPY.0.to_le_bytes()]).map_err(|_| CopyError::Failed)?;
    publish(
        valid,
        || {
            unsafe { OpenClipboard(Some(owner)) }
                .ok()
                .map(|()| ClipboardGuard)
        },
        std::thread::sleep,
        || unsafe { EmptyClipboard() }.is_ok(),
        (
            || hand_over(effect, format).is_ok(),
            || hand_over(files, CF_HDROP.0.into()).is_ok(),
        ),
        sequence,
        |guard| guard.close().is_ok(),
    )
}

/// Snapshot the sequence at the press so a delayed cleanup cannot erase a newer publication.
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Compare the receipt without opening or reading the clipboard.
pub fn still_ours(number: u32) -> bool {
    number != 0 && number == sequence()
}

#[cfg(test)]
mod tests;
