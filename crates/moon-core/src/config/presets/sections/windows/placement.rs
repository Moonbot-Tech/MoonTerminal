//! Monitor-aware fitting and capture of saved window geometry.

use std::collections::BTreeSet;

use super::{DockId, WindowsSection};
use crate::config::layout::{GeomRect, most_covered_display};
use uuid::Uuid;

/// The display's visible bounds (left, top, width, height) in the toolkit's logical pixels.
/// The platform has already applied this monitor's DPI, including to its origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub id: Uuid,
    pub work: (i32, i32, u32, u32),
    pub primary: bool,
}

/// An actual desktop rectangle in logical pixels, with the resolved display in the rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub target: DockId,
    pub rect: GeomRect,
}

/// The host must wait for a usable display or more space instead of hiding one window behind another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementError {
    NoMonitor,
    NoDistinctRect(DockId),
}

impl Monitor {
    /// Validate the complete logical work area before computing offsets or map limits.
    pub fn logical_work(self) -> Option<(i32, i32, u32, u32)> {
        let (x, y, w, h) = self.work;
        if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
            return None;
        }
        x.checked_add((w - 1) as i32)?;
        y.checked_add((h - 1) as i32)?;
        Some((x, y, w, h))
    }

    /// Keep a relative offset inside the work area. A small display wins over the preferred floor.
    pub fn fit(self, rect: GeomRect, min: [u32; 2]) -> Option<GeomRect> {
        let (_, _, width, height) = self.logical_work()?;
        let w = rect.w.max(min[0]).max(1).min(width);
        let h = rect.h.max(min[1]).max(1).min(height);
        Some(GeomRect {
            x: rect.x.clamp(0, (width - w) as i32),
            y: rect.y.clamp(0, (height - h) as i32),
            w,
            h,
            display_uuid: Some(self.id),
            ..rect
        })
    }

    /// Use the actual display at release, including on platforms with per-screen coordinates.
    pub fn capture(self, desktop: GeomRect) -> Result<GeomRect, PlacementError> {
        let (left, top, _, _) = self.logical_work().ok_or(PlacementError::NoMonitor)?;
        self.fit(
            GeomRect {
                x: desktop.x.saturating_sub(left),
                y: desktop.y.saturating_sub(top),
                ..desktop
            },
            [0; 2],
        )
        .ok_or(PlacementError::NoMonitor)
    }
}

/// Prefer the primary when an identity is lost. A missing primary flag uses stable system order.
pub fn resolve(monitors: &[Monitor], id: Option<Uuid>) -> Result<Monitor, PlacementError> {
    let usable = monitors
        .iter()
        .copied()
        .filter(|m| m.logical_work().is_some());
    usable
        .clone()
        .find(|m| Some(m.id) == id)
        .or_else(|| usable.min_by_key(|m| (!m.primary, m.id)))
        .ok_or(PlacementError::NoMonitor)
}

/// Capture logical desktop coordinates with the display reported at release. The rectangle's
/// previous hint is stale. Use overlap when the release id is absent or has disappeared.
pub fn capture_move(
    rect: GeomRect,
    display: Option<Uuid>,
    monitors: &[Monitor],
) -> Result<GeomRect, PlacementError> {
    if let Some(monitor) = monitors
        .iter()
        .find(|m| Some(m.id) == display && m.logical_work().is_some())
    {
        return monitor.capture(rect);
    }
    let work: Vec<_> = monitors
        .iter()
        .map(|m| m.logical_work().unwrap_or_default())
        .collect();
    let monitor = match most_covered_display((rect.x, rect.y, rect.w, rect.h), &work) {
        Some(i) => monitors.get(i).copied().ok_or(PlacementError::NoMonitor)?,
        None => resolve(monitors, None)?,
    };
    monitor.capture(rect)
}

/// A different size or restore flag does not make a covered title bar reachable.
type Occupied = BTreeSet<(Uuid, u32, u32)>;

/// Probe offsets in both directions from the user's saved origin, including near the far edge.
fn offsets(start: u32, limit: u32, step: u32) -> impl Iterator<Item = u32> {
    (start..=limit)
        .step_by(step as usize)
        .chain((1..=start / step).map(move |i| start - i * step))
}

/// Prefer a full title-bar offset, shrinking a full-size window only as much as necessary.
/// Exhaust the coarser grid before considering smaller offsets on a crowded display.
fn place_one(
    monitor: Monitor,
    saved: GeomRect,
    min: [u32; 2],
    used: &mut Occupied,
) -> Option<GeomRect> {
    let (left, top, width, height) = monitor.logical_work()?;
    let rect = monitor.fit(saved, min)?;
    let limit = |extent: u32, floor: u32| {
        // A smaller screen already requires proportional compression.
        if floor >= extent {
            extent - 1
        } else {
            extent - floor.max(1)
        }
    };
    let preferred = (width - rect.w, height - rect.h);
    let compressed = (limit(width, min[0]), limit(height, min[1]));
    for step in [24, 1] {
        for (max_x, max_y) in [preferred, compressed] {
            for x in offsets(rect.x as u32, max_x, step) {
                for y in offsets(rect.y as u32, max_y, step) {
                    if used.insert((monitor.id, x, y)) {
                        return Some(GeomRect {
                            x: left + x as i32,
                            y: top + y as i32,
                            w: rect.w.min(width - x),
                            h: rect.h.min(height - y),
                            ..rect
                        });
                    }
                }
            }
        }
    }
    None
}

/// Resolve enabled windows and the optional main rectangle without rewriting stored monitor choices.
pub fn place_windows(
    windows: &WindowsSection,
    monitors: &[Monitor],
    mut minimum: impl FnMut(DockId) -> [u32; 2],
) -> Result<Vec<Placement>, PlacementError> {
    let mut occupied = Occupied::new();
    let main = windows.main.map(|rect| (DockId::Main, rect));
    let others = windows
        .windows
        .iter()
        .filter(|w| w.enabled)
        .map(|w| (DockId::Window(w.id), w.rect));
    main.into_iter()
        .chain(others)
        .map(|(target, saved)| {
            let monitor = resolve(monitors, saved.display_uuid)?;
            let rect = place_one(monitor, saved, minimum(target), &mut occupied)
                .ok_or(PlacementError::NoDistinctRect(target))?;
            Ok(Placement { target, rect })
        })
        .collect()
}

#[cfg(test)]
mod tests;
