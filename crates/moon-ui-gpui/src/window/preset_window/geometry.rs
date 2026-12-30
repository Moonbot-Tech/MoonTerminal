//! Translate between portable display offsets and the toolkit's logical desktop bounds.

use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use moon_core::config::{
    layout::GeomRect,
    presets::{
        DockId, WindowsSection,
        edit::windows::window_minimum,
        sections::windows::placement::{self, Monitor, PlacementError},
    },
};
use uuid::Uuid;

use crate::window::windowing;

/// Include only addressable work areas. The map number and the group window are never display ids.
pub(crate) fn monitors(cx: &App) -> Vec<Monitor> {
    #[cfg(test)]
    if cx.has_global::<tests::NoDisplays>() {
        return Vec::new();
    }
    let primary = cx.primary_display().map(|d| d.id());
    cx.displays()
        .into_iter()
        .filter_map(|d| {
            let work = d.visible_bounds();
            let monitor = Monitor {
                id: d.uuid().ok()?,
                work: (
                    f32::from(work.origin.x).round() as i32,
                    f32::from(work.origin.y).round() as i32,
                    f32::from(work.size.width).floor() as u32,
                    f32::from(work.size.height).floor() as u32,
                ),
                primary: Some(d.id()) == primary,
            };
            monitor.logical_work().map(|_| monitor)
        })
        .collect()
}

/// Preserve both native flags, including when a display has been disconnected since the last save.
pub(crate) fn capture(window: &Window, cx: &App) -> Option<GeomRect> {
    let actual = window.display(cx).and_then(|d| d.uuid().ok());
    relative(
        windowing::window_geom_rect(window, cx),
        actual,
        &monitors(cx),
    )
}

/// Old detached specs use desktop coordinates. Their stored hint can be stale after a drag.
pub(crate) fn relative(
    rect: GeomRect,
    display: Option<Uuid>,
    monitors: &[Monitor],
) -> Option<GeomRect> {
    placement::capture_move(rect, display, monitors).ok()
}

/// A new cascade point is already relative. Only a previously saved desktop rectangle
/// needs the display origin subtracted.
pub(crate) fn detached(
    raw: GeomRect,
    cascade: bool,
    owner: Option<Uuid>,
    monitors: &[Monitor],
) -> Option<GeomRect> {
    if cascade {
        placement::resolve(monitors, owner).ok()?.fit(raw, [1, 1])
    } else {
        relative(raw, raw.display_uuid, monitors)
    }
}

/// Retain the native minimum and physical display alongside each fitted rectangle.
#[derive(Clone, Copy)]
pub(crate) struct Placement {
    pub target: DockId,
    pub rect: GeomRect,
    pub minimum: [u32; 2],
}

impl Placement {
    /// Constrain the platform hint to the actual fitted work area.
    pub(crate) fn minimum_size(&self) -> gpui::Size<Pixels> {
        size(
            px(self.minimum[0].min(self.rect.w) as f32),
            px(self.minimum[1].min(self.rect.h) as f32),
        )
    }

    /// Resolve the native display id as late as possible, without consulting the owner.
    pub(crate) fn native(self, cx: &App) -> Option<(DisplayId, WindowBounds)> {
        let display = windowing::display_id_for_uuid(self.rect.display_uuid?, cx)?;
        let bounds = windowing::reachable_window_bounds(self.bounds(), Some(display), None, cx);
        Some((
            display,
            windowing::window_bounds_for(self.rect.maximized, self.rect.fullscreen, bounds),
        ))
    }

    /// The window API uses logical pixels independently of the content's zoom.
    pub(crate) fn bounds(self) -> Bounds<Pixels> {
        let r = self.rect;
        Bounds {
            origin: point(px(r.x as f32), px(r.y as f32)),
            size: size(px(r.w as f32), px(r.h as f32)),
        }
    }
}

/// A retained host can change zoom, dock or work area without being recreated.
/// Read the cached screens after a settled move, never on a raw drag sample.
pub(crate) fn sync_minimum(
    backend: &gpui::Entity<crate::Backend>,
    window: &mut Window,
    cx: &mut App,
) {
    let b = backend.read(cx);
    let Some(live) = b
        .preset_windows
        .live
        .get(&window.window_handle().window_id())
        .filter(|host| host.current(b))
    else {
        return;
    };
    let Some(screens) = b.preset_windows.screens.as_deref() else {
        return;
    };
    let item = &live.item.window;
    let Ok(monitor) = placement::resolve(screens, item.rect.display_uuid) else {
        return;
    };
    if let Ok([w, h]) = window_minimum(
        &item.dock,
        crate::shell::presets::windows::divider(),
        window.content_zoom(),
        monitor,
    ) {
        window.set_min_size(Some(size(px(w as f32), px(h as f32))), cx);
    }
}

/// Fit all restore positions together so a returning window cannot cover another title bar.
pub(crate) fn arrange(
    windows: &WindowsSection,
    monitors: &[Monitor],
    zoom: f32,
    gap: f32,
) -> Result<Vec<Placement>, PlacementError> {
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
    let mut limits = std::collections::BTreeMap::new();
    if windows.main.is_some() {
        limits.insert(
            DockId::Main,
            [
                GROUP_WINDOW_MIN_W.ceil() as u32,
                GROUP_WINDOW_MIN_H.ceil() as u32,
            ],
        );
    }
    for w in windows.windows.iter().filter(|w| w.enabled) {
        let monitor = placement::resolve(monitors, w.rect.display_uuid)?;
        let minimum =
            window_minimum(&w.dock, gap, zoom, monitor).map_err(|_| PlacementError::NoMonitor)?;
        limits.insert(DockId::Window(w.id), minimum);
    }
    let places = placement::place_windows(windows, monitors, |target| limits[&target])?;
    Ok(places
        .into_iter()
        .map(|p| Placement {
            target: p.target,
            rect: p.rect,
            minimum: limits[&p.target],
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests;
