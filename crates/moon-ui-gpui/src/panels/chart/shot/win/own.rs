//! Window-only report capture. Never sample the screen, even for an unobscured window.

use anyhow::ensure;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        GdiFlush, HDC, SelectObject,
    },
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        GetClientRect, GetWindowThreadProcessId, IsIconic, PW_RENDERFULLCONTENT,
    },
};

use super::{Bitmap, DibImage, MemoryDc, read_dib, restore_selection};

// The windows crate groups this user32 entry point under the optional XPS printing feature.
#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> windows::core::BOOL;
}
const PW_CLIENTONLY: u32 = 1;

/// Refuse a stale handle, a minimized window or a call from the thread PrintWindow waits for.
fn client(hwnd: HWND) -> anyhow::Result<RECT> {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    ensure!(
        pid == std::process::id() && thread != unsafe { GetCurrentThreadId() },
        "invalid capture target or thread"
    );
    ensure!(!unsafe { IsIconic(hwnd) }.as_bool(), "window is minimized");
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect)? };
    ensure!(rect.right > 0 && rect.bottom > 0, "empty client area");
    Ok(rect)
}

/// Print just our physical client pixels into a private DIB on a background thread.
pub(crate) fn capture_own_window(hwnd: HWND) -> anyhow::Result<(std::time::Instant, DibImage)> {
    let rect = client(hwnd)?;
    let memory = MemoryDc(unsafe { CreateCompatibleDC(None) });
    ensure!(!memory.0.is_invalid(), "no memory DC");
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: rect.right,
            biHeight: rect.bottom,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = Bitmap(unsafe {
        CreateDIBSection(Some(memory.0), &info, DIB_RGB_COLORS, &mut bits, None, 0)?
    });
    // An empty print must never turn untouched memory into report pixels.
    ensure!(!bits.is_null(), "no DIB storage");
    // SAFETY: the new unselected 32-bit DIB owns one aligned DWORD per pixel.
    unsafe {
        bits.cast::<u32>()
            .write_bytes(0, rect.right as usize * rect.bottom as usize)
    };
    let old = unsafe { SelectObject(memory.0, bitmap.0.into()) };
    ensure!(!old.is_invalid(), "cannot select capture bitmap");
    let printed = unsafe { PrintWindow(hwnd, memory.0, PW_RENDERFULLCONTENT | PW_CLIENTONLY) };
    let obtained = std::time::Instant::now();
    restore_selection(memory.0, old);
    printed.ok()?;
    unsafe { GdiFlush().ok()? };
    ensure!(client(hwnd)? == rect, "window changed during capture");
    #[cfg(test)]
    if std::env::var_os("MOON_REPORT_SIZE").is_none() {
        // A per-pixel diagnostic pass would dominate the large-client timing probe.
        // SAFETY: the deselected 32-bit DIB has exactly width * height DWORDs until bitmap drops.
        let pixels = unsafe {
            std::slice::from_raw_parts(
                bits.cast::<u32>(),
                rect.right as usize * rect.bottom as usize,
            )
        };
        eprintln!(
            "alpha nonzero: {}/{}",
            pixels.iter().filter(|v| **v >> 24 != 0).count(),
            pixels.len()
        );
    }
    let dib = read_dib(memory.0, bitmap.0, rect.right as u32, rect.bottom as u32)?;
    Ok((obtained, dib))
}
