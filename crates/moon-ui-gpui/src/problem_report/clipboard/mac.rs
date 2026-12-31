//! A single NSPasteboard write of the complete set of saved report URLs.

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSURL};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{CopyError, validate};

/// Prepare every URL before clearing the general pasteboard and refuse any change of ownership.
pub fn copy(paths: &[&Path], valid: &AtomicBool) -> Result<isize, CopyError> {
    validate(paths)?;
    let objects = paths
        .iter()
        .map(|path| {
            NSURL::from_file_path(path)
                .map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained)
                .ok_or(CopyError::Failed)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let objects = NSArray::from_retained_slice(&objects);
    let current = || valid.load(Ordering::Acquire);
    if !current() {
        return Err(CopyError::Failed);
    }
    let board = NSPasteboard::generalPasteboard();
    if !current() {
        return Err(CopyError::Failed);
    }
    let number = board.clearContents();
    if !current() || !board.writeObjects(&objects) || board.changeCount() != number {
        return Err(CopyError::Failed);
    }
    Ok(number)
}

/// Snapshot the board before a new writer can replace the files seen at the press.
pub fn sequence() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Check ownership without reading another application's pasteboard data.
pub fn still_ours(number: isize) -> bool {
    sequence() == number
}

/// Inspect each item separately so a mixed paste cannot appear to be a file-only list.
fn report_files(board: &NSPasteboard, reports: &Path) -> bool {
    let Some(items) = board.pasteboardItems() else {
        return false;
    };
    // SAFETY: AppKit provides this immutable pasteboard type for the process lifetime.
    let file_url = unsafe { NSPasteboardTypeFileURL };
    !items.is_empty()
        && items.iter().all(|item| {
            item.stringForType(file_url)
                .and_then(|value| NSURL::URLWithString(&value))
                .filter(|url| {
                    url.isFileURL()
                        && url.host().is_none_or(|host| {
                            host.is_empty() || host.to_string().eq_ignore_ascii_case("localhost")
                        })
                })
                .and_then(|url| url.to_file_path())
                .is_some_and(|path| super::in_reports(&path, reports))
        })
}

/// Recheck the board after reading the items and immediately before clearing it.
pub fn clear_if_ours(number: isize, reports: Option<&Path>) -> bool {
    let board = NSPasteboard::generalPasteboard();
    if board.changeCount() == number
        && reports.is_none_or(|root| report_files(&board, root))
        && board.changeCount() == number
    {
        return board.clearContents() != number;
    }
    true
}
