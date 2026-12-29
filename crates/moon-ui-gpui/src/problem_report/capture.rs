//! A click owns one serial worker. Only the native pixel acquisition has a deadline.

use image::RgbImage;
use std::{
    sync::{Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

use super::{covers::FrameNumbers, frame};
#[cfg(windows)]
use crate::panels::chart::shot::win::own::capture_own_window;

#[cfg(target_os = "macos")]
pub use crate::panels::chart::shot::client_request;

const BUDGET: Duration = Duration::from_millis(250);

/// Accept only a nonblank picture whose stamp is covered by the caller's frame union.
fn verify(mut image: RgbImage, scale: f32, covered: &impl Fn(u32) -> bool) -> Option<RgbImage> {
    let number = frame::read_and_erase(&mut image, scale)?;
    if !covered(number) || image.pixels().all(|p| p == image.get_pixel(0, 0)) {
        return None;
    }
    Some(image)
}

/// The worker leases the reader once for the click, including retries and subsequent windows.
pub struct Job {
    _reader: MutexGuard<'static, ()>,
    pressed: Instant,
}

/// Read a lazy sequence of window requests on one worker. Return each result to the UI
/// immediately, so that window's guard can be consumed before obtaining the next request.
pub fn pictures<T>(
    pressed: Instant,
    requests: impl IntoIterator<Item = T>,
    mut read: impl FnMut(&mut Job, &T) -> Option<RgbImage>,
    mut finish: impl FnMut(T, Option<RgbImage>),
) -> Result<(), super::covers::Refusal> {
    let mut job = Job::start(pressed).ok_or(super::covers::Refusal::Busy)?;
    for request in requests {
        let image = read(&mut job, &request);
        finish(request, image);
    }
    Ok(())
}

/// The lock protects no persistent data, so a failed worker leaves nothing to repair.
fn lease(reader: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match reader.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(err)) => Some(err.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

impl Job {
    /// Acquire on the worker, never on the UI thread that dispatches native print messages.
    pub(super) fn start(pressed: Instant) -> Option<Self> {
        static ACTIVE: Mutex<()> = Mutex::new(());
        Some(Self {
            _reader: lease(&ACTIVE)?,
            pressed,
        })
    }

    /// Print the current physical client and verify its stamp after repacking the padded rows.
    #[cfg(windows)]
    pub fn picture(
        &mut self,
        handle: isize,
        scale: f32,
        frames: &FrameNumbers,
    ) -> Option<RgbImage> {
        capture(
            scale,
            self.pressed,
            frames,
            || {
                let read = capture_own_window(HWND(handle as *mut _)).ok();
                #[cfg(test)]
                if std::env::var_os("MOON_REPORT_FOUR_DIR").is_some() {
                    let obtained = read.as_ref().map(|(at, _)| at.duration_since(self.pressed));
                    eprintln!("native acquisition after press: {obtained:?}");
                }
                read
            },
            |dib| RgbImage::from_raw(dib.width, dib.height, dib.to_rgb_top_down()),
        )
    }

    /// The callback first acknowledges the native still, then passes owned raw client bytes.
    #[cfg(target_os = "macos")]
    pub fn picture(
        &mut self,
        request: impl Fn(StillSender),
        scale: f32,
        frames: &FrameNumbers,
    ) -> Option<RgbImage> {
        capture(
            scale,
            self.pressed,
            frames,
            || {
                let (sender, receiver) = std::sync::mpsc::channel();
                request(sender);
                receiver
                    .recv_timeout(BUDGET.checked_sub(self.pressed.elapsed())?)
                    .ok()?
                    .ok()
            },
            |pixels| pixels.recv().ok()?.ok()?.rgb(),
        )
    }
}

/// Wait within the original budget for a painted stamp, then pace stale presentations until the deadline.
fn capture<T>(
    scale: f32,
    pressed: Instant,
    frames: &FrameNumbers,
    read: impl FnMut() -> Option<(Instant, T)>,
    convert: impl Fn(T) -> Option<RgbImage>,
) -> Option<RgbImage> {
    capture_with_pause(scale, pressed, frames, read, convert, std::thread::sleep)
}

/// Poll only the UI verdict before paint. Native reads can block the very draw we need.
fn capture_with_pause<T>(
    scale: f32,
    pressed: Instant,
    frames: &FrameNumbers,
    mut read: impl FnMut() -> Option<(Instant, T)>,
    convert: impl Fn(T) -> Option<RgbImage>,
    mut pause: impl FnMut(Duration),
) -> Option<RgbImage> {
    while frames.is_empty() {
        if frames.refusal().is_some() || pressed.elapsed() >= BUDGET {
            return None;
        }
        pause(Duration::from_millis(1));
    }
    loop {
        if frames.refusal().is_some() || pressed.elapsed() >= BUDGET {
            return None;
        }
        let (obtained, raw) = read()?;
        if frames.refusal().is_some() || obtained.checked_duration_since(pressed)? >= BUDGET {
            return None;
        }
        if let Some(result) = verify(convert(raw)?, scale, &|n| frames.contains(n)) {
            return Some(result);
        }
        pause(Duration::from_millis(3).min(BUDGET.checked_sub(pressed.elapsed())?));
    }
}

/// Signal the timestamp before copying the native bitmap into owned storage.
#[cfg(target_os = "macos")]
pub type StillSender = std::sync::mpsc::Sender<
    anyhow::Result<(
        Instant,
        std::sync::mpsc::Receiver<anyhow::Result<RawClient>>,
    )>,
>;

/// Owned, tightly packed 32-bit client rows, with channel indices resolved by AppKit.
#[cfg(any(target_os = "macos", test))]
pub struct RawClient {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rows: Vec<u8>,
    pub(crate) rgb_indices: [usize; 3],
}

#[cfg(any(target_os = "macos", test))]
impl RawClient {
    /// Drop alpha after the deadline and reject a partial native buffer.
    fn rgb(self) -> Option<RgbImage> {
        let pixels = (self.width as usize).checked_mul(self.height as usize)?;
        if self.rows.len() != pixels.checked_mul(4)? {
            return None;
        }
        let [red, green, blue] = self.rgb_indices;
        let mut bytes = vec![0; pixels * 3];
        for i in 0..pixels {
            bytes[i * 3] = self.rows[i * 4 + red];
            bytes[i * 3 + 1] = self.rows[i * 4 + green];
            bytes[i * 3 + 2] = self.rows[i * 4 + blue];
        }
        RgbImage::from_raw(self.width, self.height, bytes)
    }
}

#[cfg(test)]
mod tests;
