//! A single NSPasteboard write of the complete set of saved report URLs.

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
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

/// Check ownership without reading another application's pasteboard data.
pub fn still_ours(number: isize) -> bool {
    NSPasteboard::generalPasteboard().changeCount() == number
}

/// Compare against this board immediately before clearing it under the report writer lock.
pub fn clear_if_ours(number: isize) {
    let board = NSPasteboard::generalPasteboard();
    if board.changeCount() == number {
        let _ = board.clearContents();
    }
}
