//! CF_HDROP file lists and the corresponding clipboard ownership receipt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::{os::windows::ffi::OsStrExt as _, path::Path, time::Duration};

use windows::Win32::{
    Foundation::HWND,
    System::{
        DataExchange::{
            EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
        },
        Ole::{CF_HDROP, DROPEFFECT_COPY},
        Threading::GetCurrentThreadId,
    },
    UI::{
        Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES},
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

/// Back off only while the intended publication is still current.
fn acquire<G>(
    current: impl Fn() -> bool,
    mut open: impl FnMut() -> Option<G>,
    mut pause: impl FnMut(Duration),
) -> Result<G, CopyError> {
    for attempt in 0..=4 {
        if !current() {
            return Err(CopyError::Failed);
        }
        if let Some(guard) = open() {
            return Ok(guard);
        }
        if attempt < 4 {
            pause(Duration::from_millis(50));
        }
    }
    Err(CopyError::Busy)
}

/// Check again under the clipboard lock so a foreign copy during acquisition survives.
pub fn clear_if_ours(number: u32) {
    let Ok(_guard) = acquire(
        || still_ours(number),
        || unsafe { OpenClipboard(None) }.ok().map(|()| ClipboardGuard),
        std::thread::sleep,
    ) else {
        return;
    };
    if still_ours(number) {
        // SAFETY: the guard holds the open clipboard until this function returns.
        let _ = unsafe { EmptyClipboard() };
    }
}

/// Retry only acquisition. Once open, close exactly once and keep the receipt only on full success.
fn publish<G>(
    valid: &AtomicBool,
    open: impl FnMut() -> Option<G>,
    pause: impl FnMut(Duration),
    empty: impl FnOnce() -> bool,
    (effect, files): (impl FnOnce() -> bool, impl FnOnce() -> bool),
    sequence: impl Fn() -> u32,
    close: impl FnOnce(G) -> bool,
) -> Result<u32, CopyError> {
    let current = || valid.load(Ordering::Acquire);
    let guard = acquire(current, open, pause)?;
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
        || unsafe { GetClipboardSequenceNumber() },
        |guard| guard.close().is_ok(),
    )
}

/// Compare the receipt without opening or reading the clipboard.
pub fn still_ours(number: u32) -> bool {
    number != 0 && number == unsafe { GetClipboardSequenceNumber() }
}

#[cfg(test)]
mod tests;
