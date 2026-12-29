//! Shared ownership and memory transfer for the native Windows clipboard.

use anyhow::bail;
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::core::Owned;

/// Holds the clipboard open for as long as it is alive.
pub(crate) struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseClipboard() } {
            log::warn!("chart shot: CloseClipboard failed: {error}");
        }
    }
}

impl ClipboardGuard {
    /// For an all-or-nothing publication, propagate the close result to the caller.
    pub(crate) fn close(self) -> windows::core::Result<()> {
        std::mem::forget(self);
        unsafe { CloseClipboard() }
    }
}

/// Concatenate `parts` into a moveable global block the clipboard could take.
///
/// Called with the clipboard CLOSED. The returned `Owned` frees the block on drop, so every failure
/// from here up to the hand-off costs nothing but the allocation.
///
/// Args:
///     parts: Byte slices concatenated into one clipboard-owned global-memory block.
///
/// Returns:
///     A moveable global-memory allocation holding all `parts`, or an allocation error.
pub(crate) fn stage(parts: &[&[u8]]) -> anyhow::Result<Owned<HGLOBAL>> {
    let total: usize = parts.iter().map(|part| part.len()).sum();
    if total == 0 {
        bail!("refusing to publish an empty clipboard buffer");
    }
    unsafe {
        let global = Owned::new(GlobalAlloc(GMEM_MOVEABLE, total)?);
        let base = GlobalLock(*global);
        if base.is_null() {
            bail!("GlobalLock returned null");
        }
        let mut at = base.cast::<u8>();
        for part in parts {
            std::ptr::copy_nonoverlapping(part.as_ptr(), at, part.len());
            at = at.add(part.len());
        }
        GlobalUnlock(*global).ok();
        Ok(global)
    }
}

/// Give a staged block to the clipboard under `format`.
///
/// The clipboard takes OWNERSHIP on success, so the handle must not be freed afterwards — hence the
/// `forget`, which runs only once `SetClipboardData` has actually accepted it. On the failure path
/// the `Owned` still drops and the block is freed, so a refused hand-off leaks nothing.
///
/// Requires the clipboard to be open and owned by this process.
///
/// Args:
///     block: Moveable global-memory data handed to the clipboard on success.
///     format: Standard or registered clipboard format identifier for `block`.
///
/// Returns:
///     `Ok(())` after ownership transfers, or an error while `block` remains owned locally.
pub(crate) fn hand_over(block: Owned<HGLOBAL>, format: u32) -> anyhow::Result<()> {
    unsafe {
        SetClipboardData(format, Some(HANDLE(block.0)))?;
        std::mem::forget(block);
    }
    Ok(())
}
