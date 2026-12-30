//! A single native reader lease spans the click. Each map ends before the next arm.
#[cfg(any(windows, target_os = "macos"))]
use super::{
    super::{capture, covers},
    adapter::{self, Native},
};
use super::{
    super::{
        model::{NoPicture, Offer, Shot},
        picture::{Body, Strip},
    },
    ui::{Candidate, Ui},
};
use std::time::Instant;

/// Keep the accepted frame's palette next to the pixels until redaction is complete.
struct ClientFrame {
    image: image::RgbImage,
    map: super::super::covers::CoverMap,
    theme: moon_core::config::UiThemeMode,
}

/// The only retained pixels already have all their private regions replaced.
pub(super) struct ShotBody {
    pub offer: Offer,
    pub group: Option<String>,
    pub body: Option<Body>,
    pub chart: Option<super::super::facts::ChartAtPress>,
}

/// Disambiguate the complete offer list, including closed windows retained on a retake.
/// Only these editor copies receive a suffix. The image and chart never see it.
pub(super) fn offers(shots: &[ShotBody]) -> Vec<Offer> {
    let mut offers: Vec<_> = shots.iter().map(|s| s.offer.clone()).collect();
    for (i, offer) in offers.iter_mut().enumerate() {
        let same = |other: &&ShotBody| other.offer.title == shots[i].offer.title;
        if shots.iter().filter(same).nth(1).is_none() {
            continue;
        }
        let group = shots[i].group.as_deref().unwrap_or_default().trim();
        let unique = !group.is_empty()
            && group != "default"
            && shots
                .iter()
                .filter(same)
                .filter(|s| s.group.as_deref().map(str::trim) == Some(group))
                .nth(1)
                .is_none();
        let suffix = if unique {
            group.to_owned()
        } else {
            // A trader can also name a group "#2". Keep each fallback in its own
            // sequence of numbers while skipping every literal group name.
            let mut ordinal = shots[..i].iter().filter(same).count() + 1;
            let count = shots.iter().filter(same).count();
            loop {
                let number = format!("#{ordinal}");
                if !shots
                    .iter()
                    .filter(same)
                    .any(|s| s.group.as_deref().map(str::trim) == Some(number.as_str()))
                {
                    break number;
                }
                ordinal += count;
            }
        };
        offer.title.push_str(" · ");
        offer.title.push_str(&suffix);
    }
    offers
}

/// Re-enumerate without disturbing a previously captured window that is no longer open.
pub(super) fn retake(
    ui: &Ui,
    front: Option<gpui::AnyWindowHandle>,
    known: &[ShotBody],
    requested: Option<Shot>,
) -> Option<(Option<Shot>, Vec<ShotBody>)> {
    let pressed = Instant::now();
    let at = moon_core::util::now_unix_ms_i64();
    let mut windows =
        ui.read(move |local, cx| super::ui::inventory(&local.backend, front, cx).0)?;
    let target = requested.or_else(|| {
        first_readable(
            front.map(|w| Shot(w.window_id().as_u64())),
            windows
                .iter()
                .filter(|w| w.refusal.is_none())
                .map(|w| w.shot),
        )
    });
    windows.sort_by_key(|w| Some(w.shot) != target);
    windows.retain(|w| wanted(known, target, w.shot));
    for window in &mut windows {
        if let Some(chart) = &mut window.chart {
            chart.retaken_ms = Some(at);
        }
    }
    Some((target, capture_all(ui, windows, pressed, at, || {})))
}

/// A closed or minimized opening owner cannot be the default for an incident retake.
pub(super) fn first_readable(
    front: Option<Shot>,
    mut readable: impl Iterator<Item = Shot>,
) -> Option<Shot> {
    let first = readable.next()?;
    Some(
        front
            .filter(|id| readable.any(|s| s == *id))
            .unwrap_or(first),
    )
}

/// An existing shot costs no capture time unless it is the explicit target.
pub(super) fn wanted(known: &[ShotBody], target: Option<Shot>, shot: Shot) -> bool {
    target == Some(shot)
        || !known
            .iter()
            .any(|s| s.offer.shot == shot && s.body.is_some())
}

/// Preserve eligibility refusals even if another click currently owns the reader.
pub(super) fn capture_all(
    ui: &Ui,
    windows: Vec<Candidate>,
    pressed: Instant,
    at: i64,
    first_picture: impl FnOnce(),
) -> Vec<ShotBody> {
    #[cfg(any(windows, target_os = "macos"))]
    let mut results = read(ui, &windows, pressed, first_picture);
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut results = {
        let _ = (ui, pressed, first_picture);
        Vec::<Result<ClientFrame, NoPicture>>::new()
    };
    let mut images = results.drain(..);
    windows
        .into_iter()
        .map(|w| {
            let result = if let Some(reason) = w.refusal {
                Err(reason)
            } else {
                images
                    .next()
                    .unwrap_or(Err(NoPicture::NotReadable))
                    .and_then(|frame| {
                        let strip = Strip {
                            core: w.strip.core,
                            exchange: w.strip.exchange,
                            labels: w.strip.labels,
                            taken_ms: at,
                            theme: frame.theme,
                        };
                        Body::cover(frame.image, frame.map, strip, &ui.history.masks)
                            .ok_or(NoPicture::NotReadable)
                    })
            };
            let (body, picture) = match result {
                Ok(body) => (Some(body), Ok(None)),
                Err(reason) => (None, Err(reason)),
            };
            ShotBody {
                group: w.group,
                offer: Offer {
                    shot: w.shot,
                    title: w.title,
                    retake: None,
                    picture,
                },
                body,
                chart: w.chart,
            }
        })
        .collect()
}

/// Resolve the native request while GPUI still owns the surface.
#[cfg(windows)]
fn native(window: &gpui::Window) -> Result<Native, NoPicture> {
    #[cfg(test)]
    if std::env::var_os("MOON_REPORT_SIZE").is_some() {
        return super::tests::four::native_handle(window).ok_or(NoPicture::NotReadable);
    }
    crate::window::windowing::window_hwnd(window).ok_or(NoPicture::NotReadable)
}

/// The chart reader performs the OS and framework checks before asking AppKit.
#[cfg(target_os = "macos")]
fn native(window: &gpui::Window) -> Result<Native, NoPicture> {
    use objc2_foundation::{NSOperatingSystemVersion, NSProcessInfo};
    if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 4,
        patchVersion: 0,
    }) {
        return Err(NoPicture::OldSystem);
    }
    capture::client_request(window)
        .map(|request| Box::new(request) as Native)
        .ok_or(NoPicture::NotReadable)
}

/// Bound foreground round trips too. RestoreLayouts retires a guard even if the
/// worker has already stopped waiting when the UI finally consumes this request.
#[cfg(any(windows, target_os = "macos"))]
fn on_ui<T: Send + 'static>(
    ui: &Ui,
    end: Instant,
    request: impl FnOnce(&mut super::ui::Local, &mut gpui::App) -> Result<T, NoPicture> + Send + 'static,
) -> Result<T, NoPicture> {
    if Instant::now() >= end {
        return Err(NoPicture::OutOfTime);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    ui.post(move |local, cx| {
        if Instant::now() < end {
            let _ = tx.send(request(local, cx));
        } else {
            let _ = tx.send(Err(NoPicture::OutOfTime));
        }
    });
    rx.recv_timeout(end.saturating_duration_since(Instant::now()))
        .unwrap_or_else(|e| {
            Err(match e {
                std::sync::mpsc::RecvTimeoutError::Timeout => NoPicture::OutOfTime,
                std::sync::mpsc::RecvTimeoutError::Disconnected => NoPicture::NotReadable,
            })
        })
}

/// Start the individual clock on the UI thread, alongside the guard's refresh.
#[cfg(any(windows, target_os = "macos"))]
fn arm(
    ui: &Ui,
    handle: gpui::AnyWindowHandle,
    end: Instant,
) -> Result<(Instant, Native, f32, covers::FrameNumbers), NoPicture> {
    on_ui(ui, end, move |local, cx| {
        handle
            .update(cx, |_, window, cx| {
                let native = native(window)?;
                if Instant::now() >= end {
                    return Err(NoPicture::OutOfTime);
                }
                let guard = adapter::start(window, cx)?;
                let armed = Instant::now();
                let numbers = guard.numbers.clone();
                local.armed = Some(guard);
                Ok((armed, native, window.scale_factor(), numbers))
            })
            .map_err(|_| NoPicture::NotReadable)?
    })
}

/// Layout decisions in cached table and chart children can run without a Window argument.
/// A client refreshed after its own shot may have redrawn under the next client's guard.
#[cfg(any(windows, target_os = "macos"))]
struct RestoreLayouts<'a>(&'a Ui);

#[cfg(any(windows, target_os = "macos"))]
impl Drop for RestoreLayouts<'_> {
    /// Queue behind all outstanding arm requests, including a request that missed its deadline.
    fn drop(&mut self) {
        self.0.post(|local, cx| {
            drop(local.armed.take());
            cx.refresh_windows();
        });
    }
}

/// Hand raw results back one by one. Encoding must not consume another window's budget.
#[cfg(any(windows, target_os = "macos"))]
fn read(
    ui: &Ui,
    windows: &[Candidate],
    pressed: Instant,
    first_picture: impl FnOnce(),
) -> Vec<Result<ClientFrame, NoPicture>> {
    let mut results = Vec::new();
    let end = pressed + capture::SET_LIMIT;
    let mut first_picture = Some(first_picture);
    let mut restore = None;
    let requests = windows.iter().filter(|w| w.refusal.is_none()).map(|w| {
        restore.get_or_insert_with(|| RestoreLayouts(ui));
        let armed = arm(ui, w.handle, end);
        (
            armed.as_ref().map_or(end, |a| a.0),
            (w.handle, w.identity.clone(), armed),
        )
    });
    let acquired = capture::pictures(
        pressed,
        requests,
        |job, (_, _, armed)| {
            let (_, native, scale, numbers) = armed.as_ref().map_err(Clone::clone)?;
            super::attempt(|| adapter::picture(job, native, *scale, numbers))
                .unwrap_or(Err(NoPicture::NotReadable))
        },
        |(handle, identity, armed), image, turn_end| {
            if let Err(reason) = armed {
                results.push(Err(reason));
                return;
            }
            let union = on_ui(ui, turn_end, move |local, cx| {
                let guard = local.armed.take().ok_or(NoPicture::NotReadable)?;
                identity.verify_live(local.backend.read(cx), handle.window_id(), cx)?;
                handle
                    .update(cx, |_, window, cx| adapter::finish(guard, window, cx))
                    .map_err(|_| NoPicture::NotReadable)?
            });
            if matches!(union, Err(NoPicture::OutOfTime)) {
                // FIFO cleanup must precede the next arm even if the UI was
                // already late when we tried to post the finish request.
                ui.post(|local, _| drop(local.armed.take()));
            }
            let result = match union {
                Ok(map) => image.map(|pixels| (pixels, map)),
                Err(reason @ (NoPicture::NotReadable | NoPicture::OutOfTime)) => {
                    Err(image.err().unwrap_or(reason))
                }
                Err(reason) => Err(reason),
            };
            if result.is_ok()
                && let Some(signal) = first_picture.take()
            {
                signal();
            }
            results.push(result);
        },
    );
    drop(restore);
    if acquired.is_err() {
        return windows
            .iter()
            .filter(|w| w.refusal.is_none())
            .map(|_| Err(NoPicture::OutOfTime))
            .collect();
    }
    results
        .into_iter()
        .map(|result| {
            let (pixels, map) = result?;
            let theme = pixels.theme;
            let image = pixels.finish().ok_or(NoPicture::NotReadable)?;
            Ok(ClientFrame { image, map, theme })
        })
        .collect()
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;
