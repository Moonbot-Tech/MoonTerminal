//! A click owns one serial worker. Only the native pixel acquisition has a deadline.

use image::RgbImage;
use std::{
    sync::{Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

use super::{covers::FrameNumbers, frame, model::NoPicture};
#[cfg(windows)]
use crate::panels::chart::shot::win::own::capture_own_window;

#[cfg(target_os = "macos")]
pub use crate::panels::chart::shot::client_request;

pub(super) const BUDGET: Duration = Duration::from_millis(250);

/// Accept only a nonblank picture whose stamp is covered by the caller's frame union.
fn verify(mut image: RgbImage, scale: f32, covered: &impl Fn(u32) -> bool) -> Option<RgbImage> {
    let number = frame::read_and_erase(&mut image, scale)?;
    if !covered(number) || image.pixels().all(|p| p == image.get_pixel(0, 0)) {
        return None;
    }
    Some(image)
}

/// Split only the wait for paint and retries. A native acquisition already in
/// flight is still judged against the shared deadline of the original press.
#[derive(Clone, Copy)]
struct Turn {
    pressed: Instant,
    retry_until: Instant,
}

impl Turn {
    /// An already requested still can arrive after this client's retry turn.
    fn reply_left(self, now: Instant) -> Duration {
        (self.pressed + BUDGET).saturating_duration_since(now)
    }

    /// An early success leaves its unused time to the remaining clients.
    fn share(pressed: Instant, now: Instant, remaining: usize) -> Self {
        let end = pressed + BUDGET;
        let count = u32::try_from(remaining).unwrap_or(u32::MAX).max(1);
        let retry_until = now.min(end) + end.saturating_duration_since(now) / count;
        Self {
            pressed,
            retry_until,
        }
    }
}

/// The worker leases the reader once for the click, including retries and subsequent windows.
pub struct Job {
    _reader: MutexGuard<'static, ()>,
    turn: Turn,
}

/// Read a lazy sequence of window requests on one worker. Return each result to the UI
/// immediately, so that window's guard can be consumed before obtaining the next request.
pub fn pictures<T, R>(
    pressed: Instant,
    mut requests: impl ExactSizeIterator<Item = T>,
    mut read: impl FnMut(&mut Job, &T) -> R,
    mut finish: impl FnMut(T, R),
) -> Result<(), super::covers::Refusal> {
    let mut job = Job::start(pressed).ok_or(super::covers::Refusal::Busy)?;
    while let Some(request) = requests.next() {
        job.turn = Turn::share(pressed, Instant::now(), requests.len() + 1);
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
            turn: Turn::share(pressed, pressed, 1),
        })
    }

    /// Give the newly painted client one composition before the first print.
    #[cfg(windows)]
    pub(crate) fn picture(
        &mut self,
        handle: isize,
        scale: f32,
        frames: &FrameNumbers,
    ) -> Result<RawShot, NoPicture> {
        let mut first = true;
        capture(
            self.turn,
            frames,
            || {
                if std::mem::take(&mut first) {
                    // SAFETY: the compositor fence takes no pointers or application locks.
                    let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
                }
                capture_own_window(HWND(handle as *mut _)).map_err(|_| NoPicture::NotReadable)
            },
            |dib| {
                #[cfg(test)]
                super::work::tests::four::observe(&dib);
                RawShot::new(dib, scale, frames)
            },
        )
    }

    /// Judge the still by its timestamp and bound the subsequent AppKit copy separately.
    #[cfg(target_os = "macos")]
    pub(crate) fn picture(
        &mut self,
        request: impl Fn(StillSender),
        scale: f32,
        frames: &FrameNumbers,
    ) -> Result<RawShot, NoPicture> {
        capture(
            self.turn,
            frames,
            || {
                let (sender, receiver) = std::sync::mpsc::channel();
                request(sender);
                let (at, pixels) = receiver
                    .recv_timeout(self.turn.reply_left(Instant::now()))
                    .map_err(|_| NoPicture::OutOfTime)?
                    .map_err(|_| NoPicture::NotReadable)?;
                if at < self.turn.pressed || self.turn.reply_left(at).is_zero() {
                    return Err(NoPicture::OutOfTime);
                }
                Ok((at, copied_pixels(pixels, Duration::from_secs(2))?))
            },
            |pixels| RawShot::new(pixels, scale, frames),
        )
    }
}

#[cfg(windows)]
type Surface = crate::panels::chart::shot::win::DibImage;
#[cfg(target_os = "macos")]
type Surface = RawClient;

/// Native bytes whose mark belonged to this window while its guard was armed.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct RawShot {
    pixels: Surface,
    scale: f32,
    number: u32,
    /// The accepted stamp, not the most recently scheduled repaint, supplies the palette.
    pub(super) theme: moon_core::config::UiThemeMode,
}

#[cfg(any(windows, target_os = "macos"))]
impl RawShot {
    /// Check just the stamp here. The union is consumed immediately after this read.
    fn new(pixels: Surface, scale: f32, frames: &FrameNumbers) -> Option<Self> {
        let number = frame::read(scale, |x, y| pixels.pixel(x, y))?;
        Some(Self {
            pixels,
            scale,
            number,
            theme: frames.theme(number)?,
        })
    }

    /// Recheck the converted bytes, erase the mark and reject blank content after all reads.
    pub(crate) fn finish(self) -> Option<RgbImage> {
        #[cfg(windows)]
        let image = RgbImage::from_raw(
            self.pixels.width,
            self.pixels.height,
            self.pixels.to_rgb_top_down(),
        )?;
        #[cfg(target_os = "macos")]
        let image = self.pixels.rgb()?;
        verify(image, self.scale, &|n| n == self.number)
    }
}

/// Wait within the original budget for a painted stamp, then pace stale presentations.
fn capture<T, R>(
    turn: Turn,
    frames: &FrameNumbers,
    read: impl FnMut() -> Result<(Instant, T), NoPicture>,
    accept: impl Fn(T) -> Option<R>,
) -> Result<R, NoPicture> {
    capture_with_pause(turn, frames, read, accept, Instant::now, std::thread::sleep)
}

/// Poll only the UI verdict before paint. Native reads can block the very draw we need.
fn capture_with_pause<T, R>(
    turn: Turn,
    frames: &FrameNumbers,
    mut read: impl FnMut() -> Result<(Instant, T), NoPicture>,
    accept: impl Fn(T) -> Option<R>,
    now: impl Fn() -> Instant,
    mut pause: impl FnMut(Duration),
) -> Result<R, NoPicture> {
    let mut reason = NoPicture::OutOfTime;
    while let Some(left) = turn
        .retry_until
        .checked_duration_since(now())
        .filter(|d| !d.is_zero())
    {
        if frames.refusal().is_some() {
            return Err(NoPicture::NotReadable);
        }
        if frames.is_empty() {
            pause(Duration::from_millis(1).min(left));
            continue;
        }
        let (obtained, raw) = read()?;
        if frames.refusal().is_some() {
            return Err(NoPicture::NotReadable);
        }
        if obtained < turn.pressed || turn.reply_left(obtained).is_zero() {
            return Err(NoPicture::OutOfTime);
        }
        if let Some(result) = accept(raw) {
            return Ok(result);
        }
        reason = NoPicture::Stale;
        let left = turn.retry_until.saturating_duration_since(now());
        pause(Duration::from_millis(3).min(left));
    }
    Err(reason)
}

/// An on-time still with a stalled or failed byte transfer cannot be verified.
#[cfg(any(target_os = "macos", test))]
fn copied_pixels(
    pixels: std::sync::mpsc::Receiver<anyhow::Result<RawClient>>,
    timeout: Duration,
) -> Result<RawClient, NoPicture> {
    pixels
        .recv_timeout(timeout)
        .ok()
        .and_then(Result::ok)
        .ok_or(NoPicture::NotReadable)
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
    /// Read one top-down RGB sample without allocating a second client buffer.
    fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        let px = self.rows.get(offset..offset + 4)?;
        let [r, g, b] = self.rgb_indices;
        Some([*px.get(r)?, *px.get(g)?, *px.get(b)?])
    }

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
