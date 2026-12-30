//! A capture spans complete UI draws. Cached paint is covered by the union starting at refresh.

use super::{Kind, element};
use gpui::{AnyElement, Bounds, Pixels, Size, Window, WindowId};
use moon_core::config::UiThemeMode;
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

thread_local! {
    static ACTIVE: Cell<Option<WindowId>> = const { Cell::new(None) };
    static MAP: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

/// The reason a bitmap must be discarded even if its native capture succeeded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Busy,
    WrongWindow,
    MissingFrame,
    SizeChanged,
    ScaleChanged,
    UnreadableStamp,
    UnwrappedLayer,
    UnverifiedSurface(&'static str),
}

/// Half-open physical pixel edges, rounded outwards and clipped to the client area.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Plate {
    pub kind: Kind,
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// The native bitmap must match this size and one of these stamped frames.
#[derive(Debug)]
pub struct CoverMap {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub frames: Vec<u32>,
    pub plates: Vec<Plate>,
}

/// Publish a stamp and its painted palette together. No UI handles cross threads.
#[derive(Clone, Default)]
pub struct FrameNumbers {
    frames: Arc<Mutex<Vec<(u32, UiThemeMode)>>>,
    failure: Arc<OnceLock<Refusal>>,
}

impl FrameNumbers {
    /// A refusal is terminal even when a later draw paints a stamp.
    pub fn refusal(&self) -> Option<Refusal> {
        self.failure.get().copied()
    }

    /// Keep the first cause for both the worker and the final UI check.
    fn refuse(&self, reason: Refusal) {
        let _ = self.failure.set(reason);
    }

    /// No native read can succeed before the first stamp.
    pub fn is_empty(&self) -> bool {
        self.frames.lock().is_ok_and(|frames| frames.is_empty())
    }

    /// Reject a stale stamp even when it came from the same window. Several frames
    /// can share a cover union while showing different themes.
    pub fn theme(&self, number: u32) -> Option<UiThemeMode> {
        if self.refusal().is_some() {
            return None;
        }
        self.frames
            .lock()
            .ok()?
            .iter()
            .find_map(|&(id, mode)| (id == number).then_some(mode))
    }
}

/// UI-thread ownership. Dropping a timed-out request retires its numbers and geometry.
#[must_use]
pub struct Armed {
    pub numbers: FrameNumbers,
    cleanup: Option<gpui::AsyncWindowContext>,
}

/// An armed window must redraw cached children at least once before any bitmap is useful.
pub fn arm(window: &mut Window, cx: &mut gpui::App) -> Result<Armed, Refusal> {
    if active() {
        return Err(Refusal::Busy);
    }
    super::layers::reset_tooltips(window, cx);
    let numbers = FrameNumbers::default();
    let size = window.viewport_size();
    let scale = window.scale_factor();
    if !crate::problem_report::frame::readable(scale) {
        return Err(Refusal::UnreadableStamp);
    }
    let physical = size.to_device_pixels(scale);
    MAP.set(Some(Recording {
        size,
        map: CoverMap {
            width: physical.width.0 as u32,
            height: physical.height.0 as u32,
            scale,
            frames: Vec::new(),
            plates: Vec::new(),
        },
        seen: HashSet::new(),
        charts_due: 0,
        pending: None,
        numbers: numbers.clone(),
    }));
    ACTIVE.set(Some(window.window_handle().window_id()));
    window.refresh();
    Ok(Armed {
        numbers,
        cleanup: Some(window.to_async(cx)),
    })
}

impl Armed {
    /// Consume between draws, after deferred children have added their own rectangles.
    /// The caller drops this guard instead if the capture misses its deadline.
    pub fn take_union(mut self, window: &mut Window, cx: &gpui::App) -> Result<CoverMap, Refusal> {
        if !matches_window(window) {
            return Err(Refusal::WrongWindow);
        }
        super::layers::check_popovers(window, cx);
        let mut recording = MAP.take().ok_or(Refusal::MissingFrame)?;
        self.cleanup = None;
        window.refresh();
        recording.check(window);
        if let Some(reason) = recording.numbers.refusal() {
            return Err(reason);
        }
        if recording.pending.is_some()
            || recording.map.frames.is_empty()
            || recording.charts_due != 0
        {
            return Err(Refusal::MissingFrame);
        }
        Ok(recording.map)
    }
}

impl Drop for Armed {
    /// Invalidate outstanding worker predicates, including on early return.
    fn drop(&mut self) {
        ACTIVE.set(None);
        MAP.set(None);
        self.numbers.refuse(Refusal::MissingFrame);
        // A timeout may drop the guard inside an entity update. Re-enter only after it returns.
        if let Some(window) = self.cleanup.take() {
            window
                .spawn(async |cx| {
                    let _ = cx.update(|window, _| {
                        if !matches_window(window) {
                            window.refresh();
                        }
                    });
                })
                .detach();
        }
    }
}

/// Fast path for ordinary builds, with no registry borrow or geometry work.
pub(crate) fn active() -> bool {
    ACTIVE.get().is_some()
}

/// Ignore other windows redrawing while the capture is in flight.
pub(super) fn matches_window(window: &Window) -> bool {
    ACTIVE.get() == Some(window.window_handle().window_id())
}

/// One outstanding root stamp, from its construction through its paint.
struct Pending {
    number: u32,
    began: bool,
}

/// A failed frame poisons this entire interval, even if a later frame looks valid.
struct Recording {
    size: Size<Pixels>,
    map: CoverMap,
    seen: HashSet<Plate>,
    charts_due: usize,
    pending: Option<Pending>,
    numbers: FrameNumbers,
}

impl Recording {
    /// Test both logical size and scale so compensating changes cannot go unnoticed.
    fn check(&mut self, window: &Window) {
        if window.scale_factor() != self.map.scale {
            self.numbers.refuse(Refusal::ScaleChanged);
        } else if window.viewport_size() != self.size {
            self.numbers.refuse(Refusal::SizeChanged);
        }
    }

    /// Inflate the visible pixels by two device pixels. Sums never shrink a tall line to 14 px.
    fn insert(&mut self, bounds: Bounds<Pixels>, kind: Kind) {
        if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
            return;
        }
        let scale = self.map.scale;
        let edge = |px: Pixels| f32::from(px) * scale;
        let top = edge(bounds.top());
        let bottom = edge(bounds.bottom());
        let extra = if kind == Kind::Sum {
            (14. - (bottom - top)).max(0.) / 2.
        } else {
            0.
        };
        let plate = Plate {
            kind,
            left: (edge(bounds.left()).floor() - 2.) as u32,
            top: ((top - extra).floor() - 2.) as u32,
            right: ((edge(bounds.right()).ceil() + 2.) as u32).min(self.map.width),
            bottom: (((bottom + extra).ceil() + 2.) as u32).min(self.map.height),
        };
        if plate.left < plate.right && plate.top < plate.bottom && self.seen.insert(plate) {
            self.map.plates.push(plate);
        }
    }
}

/// A root must reserve a new number on every draw, before prepaint starts.
pub(super) fn stamp(window: &Window, refusal: Option<Refusal>) -> Option<AnyElement> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    if !matches_window(window) {
        return None;
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    MAP.with_borrow_mut(|state| {
        let map = state.as_mut()?;
        map.check(window);
        if map.pending.is_some() {
            map.numbers.refuse(Refusal::MissingFrame);
        }
        if let Some(reason) = refusal {
            map.numbers.refuse(reason);
        }
        if map.numbers.refusal().is_some() {
            return None;
        }
        map.pending = Some(Pending {
            number,
            began: false,
        });
        Some(element::stamp(number, map.map.scale))
    })
}

/// A skipped root prepaint cannot certify any paint that follows it.
pub(super) fn begin(window: &Window, number: u32) {
    if matches_window(window) {
        MAP.with_borrow_mut(|state| {
            if let Some(map) = state {
                map.check(window);
                match &mut map.pending {
                    Some(pending) if pending.number == number && !pending.began => {
                        pending.began = true
                    }
                    _ => map.numbers.refuse(Refusal::MissingFrame),
                }
            }
        });
    }
}

/// Admit a candidate stamp. Deferred children may still extend or invalidate this map.
pub(super) fn painted(window: &Window, number: u32, cx: &gpui::App) {
    if matches_window(window) {
        MAP.with_borrow_mut(|state| {
            if let Some(map) = state {
                if map
                    .pending
                    .take()
                    .is_some_and(|p| p.number == number && p.began)
                    && map.numbers.refusal().is_none()
                    && let Ok(mut numbers) = map.numbers.frames.lock()
                {
                    map.map.frames.push(number);
                    let palette = moon_ui::MoonPalette::active(cx);
                    numbers.push((number, crate::design::window_look::palette_mode(palette)));
                } else {
                    map.numbers.refuse(Refusal::MissingFrame);
                }
            }
        });
    }
}

/// A late layer or an incomplete canvas pass invalidates even a previously admitted stamp.
pub(crate) fn refuse(window: WindowId, reason: Refusal) {
    if ACTIVE.get() == Some(window) {
        MAP.with_borrow_mut(|state| {
            if let Some(map) = state {
                map.numbers.refuse(reason);
            }
        });
    }
}

/// A failed canvas borrow also makes its owning window inaccessible. Discard the active map.
pub(crate) fn invalidate_chart() {
    if let Some(window) = ACTIVE.get() {
        refuse(window, Refusal::MissingFrame);
    }
}

/// GPUI calls all canvas frame decisions before preparing text. Require one completion
/// per visible canvas before accepting the native read, even when the previous text fits.
pub(crate) fn request_chart(window: WindowId) -> bool {
    if ACTIVE.get() != Some(window) {
        return false;
    }
    MAP.with_borrow_mut(|state| {
        let Some(map) = state else { return false };
        map.charts_due += 1;
        true
    })
}

/// A retained canvas can update its labels without a new GPUI draw or stamp.
pub(crate) fn chart_frame(
    window: WindowId,
    scale: f32,
    runs: impl Iterator<Item = (Bounds<Pixels>, Kind)>,
) {
    if ACTIVE.get() != Some(window) {
        return;
    }
    MAP.with_borrow_mut(|state| {
        if let Some(map) = state
            && map.numbers.refusal().is_none()
        {
            let Some(remaining) = map.charts_due.checked_sub(1) else {
                map.numbers.refuse(Refusal::MissingFrame);
                return;
            };
            map.charts_due = remaining;
            if map.map.scale != scale {
                map.numbers.refuse(Refusal::ScaleChanged);
                return;
            }
            for (bounds, kind) in runs {
                map.insert(bounds, kind);
            }
        }
    });
}

/// Preserve earlier cells across cache hits and later movements of the same view.
pub(crate) fn record(window: &Window, bounds: Bounds<Pixels>, kind: Kind) {
    if matches_window(window) {
        MAP.with_borrow_mut(|state| {
            if let Some(map) = state
                && map.numbers.refusal().is_none()
            {
                map.insert(bounds.intersect(&window.content_mask().bounds), kind);
            }
        });
    }
}

/// Preserve the production union for a cached panel, or split the draws when a region
/// must register fresh plates even at identical coordinates. Neither path refreshes the window.
#[cfg(test)]
pub(super) fn frame_plates(keep_for_replay: bool) -> Vec<Plate> {
    MAP.with_borrow_mut(|state| {
        let recording = state.as_mut().expect("active capture");
        if keep_for_replay {
            return recording.map.plates.clone();
        }
        recording.seen.clear();
        std::mem::take(&mut recording.map.plates)
    })
}

#[cfg(test)]
mod tests;
