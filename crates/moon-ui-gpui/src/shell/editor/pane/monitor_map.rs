//! A single projection of all work areas. Saved coordinates are always relative to a
//! display, even on desktops whose primary is above or to the right of another display.

mod gestures;

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::{
    layout::GeomRect,
    presets::{
        DockId, WindowsSection,
        edit::Area,
        sections::windows::placement::{self, Monitor},
    },
};
use moon_ui::MoonPalette;
use rust_i18n::t;
use std::{cell::Cell, rc::Rc};
use uuid::Uuid;

use super::{Screen, windows::Desktop};
use crate::{
    design,
    panels::common::text_tooltip,
    shell::editor::{GAP, scene},
    window::preset_window::geometry,
};
pub(in crate::shell::editor) use gestures::Adjustment;

const PAD: f32 = 12.;
const CAPTION: f32 = 16.;

/// The origin follows scrolling. Capture it only at the start of a gesture.
#[derive(Default)]
pub(in crate::shell::editor) struct Map {
    origin: Rc<Cell<Point<Pixels>>>,
}

/// Keep logical monitor sizes for the portable file. GPUI on Windows divides the
/// global origin by each display's own scale, so its intervals can overlap.
pub(super) fn displays(cx: &App) -> (Vec<Monitor>, Vec<Monitor>) {
    #[cfg(test)]
    if let Some(displays) = cx.try_global::<crate::shell::editor::tests::TestMonitors>() {
        let pixels = cx
            .try_global::<crate::shell::editor::tests::TestPhysical>()
            .map_or_else(|| displays.0.clone(), |p| p.0.clone());
        return (displays.0.clone(), pixels);
    }
    let logical = geometry::monitors(cx);
    let mut desktop = logical.clone();
    #[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
    for display in cx.displays() {
        let Some(m) = desktop
            .iter_mut()
            .find(|m| Some(m.id) == display.uuid().ok())
        else {
            continue;
        };
        #[cfg(target_os = "macos")]
        {
            // AppKit's native placement is screen-local. Draw in Quartz desktop coordinates.
            let origin = core_graphics::display::CGDisplay::new(u64::from(display.id()) as u32)
                .bounds()
                .origin;
            m.work.0 = m.work.0.saturating_add(origin.x.round() as i32);
            m.work.1 = m.work.1.saturating_add(origin.y.round() as i32);
        }
        #[cfg(target_os = "windows")]
        if let Some(work) = physical_work(display.id()) {
            m.work = work;
        }
    }
    desktop.retain(|m| m.logical_work().is_some());
    (logical, desktop)
}

/// The display handle in this Windows toolkit is the native HMONITOR. Read the work
/// rectangle directly to avoid rounding an origin independently of its neighbor.
#[cfg(all(target_os = "windows", not(test)))]
fn physical_work(display: DisplayId) -> Option<(i32, i32, u32, u32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let monitor = HMONITOR(u64::from(display) as *mut _);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The OS verifies the handle and writes the size-tagged local structure.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let area = info.rcWork;
    let width = u32::try_from(area.right.checked_sub(area.left)?).ok()?;
    let height = u32::try_from(area.bottom.checked_sub(area.top)?).ok()?;
    (width > 0 && height > 0).then_some((area.left, area.top, width, height))
}

/// The same ratio converts saved lengths to map pixels and pointer samples back.
#[derive(Clone, Copy)]
struct Scale(f32);

impl Scale {
    /// Include the target monitor DPI exactly once.
    fn draw(self, logical: f32) -> f32 {
        logical * self.0
    }

    /// The caller rounds only the final position, never the intermediate grab offset.
    fn read(self, pixels: Pixels) -> f32 {
        pixels.as_f32() / self.0
    }
}

/// A missing display has a schematic extent but no drop target or claimed resolution.
#[derive(Clone, Copy)]
struct Tile {
    id: Uuid,
    display: Option<Monitor>,
    scale: Scale,
    pixels: [u32; 2],
    bounds: Bounds<Pixels>,
}

/// Stable throughout a drag, including when the last window leaves a missing display.
struct Drawing {
    tiles: Vec<Tile>,
    height: f32,
}

impl Drawing {
    /// Translate the desktop into positive coordinates, adding a gutter only at cuts
    /// that cross no display. This also keeps stacked display numbers out of the next row.
    fn new(desk: &Desktop, set: &WindowsSection, width: f32) -> Self {
        let mut monitors = desk.desktop.clone();
        let fallback = placement::resolve(&monitors, None)
            .ok()
            .map_or((1920, 1080), |m| (m.work.2, m.work.3));
        for id in desk.offline(set) {
            let right = monitors
                .iter()
                .map(|m| m.work.0.saturating_add_unsigned(m.work.2))
                .max()
                .unwrap_or_default();
            monitors.push(Monitor {
                id,
                primary: false,
                work: (right, 0, fallback.0, fallback.1),
            });
        }
        let axis = |vertical: bool, extent: f32, gutter: f32| {
            let spans: Vec<_> = monitors
                .iter()
                .map(|m| {
                    let (x, y, w, h) = m.work;
                    let (start, len) = if vertical { (y, h) } else { (x, w) };
                    (i64::from(start), i64::from(start) + i64::from(len))
                })
                .collect();
            let min = spans.iter().map(|s| s.0).min().unwrap_or(0);
            let max = spans.iter().map(|s| s.1).max().unwrap_or(1);
            let mut cuts: Vec<_> = spans
                .iter()
                .map(|s| s.0)
                .filter(|&x| x > min && !spans.iter().any(|&(a, b)| a < x && x < b))
                .collect();
            cuts.sort_unstable();
            cuts.dedup();
            let margin = gutter.min(extent * 0.4 / (cuts.len().max(1) as f32));
            let space = margin * cuts.len() as f32;
            let length = (max - min).max(1) as f32;
            let translate = move |x: i32, k: f32| {
                (i64::from(x) - min) as f32 * k
                    + margin * cuts.partition_point(|&a| a <= i64::from(x)) as f32
            };
            (translate, (extent - space) / length, length, space)
        };
        let available = (width - 2. * PAD).max(1.);
        let (x, kx, w, gx) = axis(false, available, 5.);
        let (y, ky, h, gy) = axis(true, 184., CAPTION + 3.);
        let scale = kx.min(ky);
        let left = PAD + (available - w * scale - gx) * 0.5;
        let mut tiles: Vec<_> = monitors
            .into_iter()
            .map(|m| {
                let (a, b, w, h) = m.work;
                let display = desk.monitors.iter().copied().find(|d| d.id == m.id);
                let density = display.map_or(1., |d| w as f32 / d.work.2 as f32);
                // A spanning display can prevent a gutter at an otherwise shared
                // edge. Snap the two ends, so neighboring hit areas meet exactly.
                let x = left + x(a, scale);
                let y = PAD + y(b, scale);
                Tile {
                    id: m.id,
                    display,
                    pixels: [w, h],
                    scale: Scale(scale * density),
                    bounds: scene::bounds([
                        x.round(),
                        y.round(),
                        ((x + w as f32 * scale).round() - x.round()).max(1.),
                        ((y + h as f32 * scale).round() - y.round()).max(1.),
                    ]),
                }
            })
            .collect();
        // A portrait monitor may straddle a cut between stacked screens. Reserve
        // caption space locally without stretching that unrelated monitor.
        let mut height = h * scale + gy + 2. * PAD + CAPTION;
        let mut order: Vec<_> = (0..tiles.len()).collect();
        order.sort_by(|&a, &b| {
            tiles[a]
                .bounds
                .top()
                .as_f32()
                .total_cmp(&tiles[b].bounds.top().as_f32())
        });
        for (i, &lower) in order.iter().enumerate() {
            let mut r = tiles[lower].bounds;
            for &upper in &order[..i] {
                let prior = tiles[upper].bounds;
                if prior.left() + px(0.1) < r.right() && r.left() + px(0.1) < prior.right() {
                    r.origin.y = r.top().max(prior.bottom() + px(CAPTION + 3.));
                }
            }
            tiles[lower].bounds = r;
            height = height.max(r.bottom().as_f32() + PAD + CAPTION);
        }
        Self { tiles, height }
    }

    /// The primary is used for an unspecified id only. A remembered missing id gets its own tile.
    fn tile(&self, desk: &Desktop, r: GeomRect) -> Option<Tile> {
        let id = r
            .display_uuid
            .or_else(|| placement::resolve(&desk.monitors, None).ok().map(|m| m.id))?;
        self.tiles.iter().copied().find(|t| t.id == id)
    }

    /// Keep a move target beside the 13-unit corner, including on dense virtual desktops.
    fn miniature(&self, desk: &Desktop, r: GeomRect) -> Option<Bounds<Pixels>> {
        let Tile {
            bounds: tile,
            scale,
            ..
        } = self.tile(desk, r)?;
        let width = tile.size.width.as_f32();
        let height = tile.size.height.as_f32();
        let w = scale.draw(r.w as f32).max(30.).min(width);
        let h = scale.draw(r.h as f32).max(22.).min(height);
        let x = scale.draw(r.x as f32).clamp(0., width - w);
        let y = scale.draw(r.y as f32).clamp(0., height - h);
        Some(Bounds::new(
            tile.origin + point(px(x), px(y)),
            size(px(w), px(h)),
        ))
    }
}

/// The caption number is local to this map and stable across its list and selector.
fn display(tile: Tile, n: usize, active: bool, p: MoonPalette, cx: &App) -> impl IntoElement {
    let (label, hint) = match tile.display {
        Some(_) => (
            n.to_string(),
            format!(
                "{} · {} × {}",
                t!("editor.windows.monitor", n = n),
                tile.pixels[0],
                tile.pixels[1]
            ),
        ),
        None => (
            n.to_string(),
            format!(
                "{} · {}",
                t!("editor.windows.monitor", n = n),
                t!("editor.windows.offline")
            ),
        ),
    };
    let color = match tile.display {
        None => p.amber,
        Some(_) if active => p.accent,
        Some(_) => p.text_muted,
    };
    scene::at(tile.bounds)
        .id(("editor-monitor", n))
        .debug_selector(move || format!("editor-monitor-{n}"))
        .rounded(px(3.))
        .bg(design::moon_alpha(color, 0.07))
        .border_1()
        .border_color(design::moon_alpha(color, 0.65))
        .when(tile.display.is_none(), |d| d.border_dashed())
        .tooltip(text_tooltip(hint))
        .child(
            div()
                .absolute()
                .top(tile.bounds.size.height)
                .debug_selector(move || format!("editor-monitor-caption-{n}"))
                .w_full()
                .h(px(CAPTION))
                .overflow_hidden()
                .text_center()
                .line_height(px(CAPTION))
                .text_size(design::t_body_step_px(cx, -1.))
                .text_color(rgb(color))
                .child(label),
        )
}

/// Each split miniature uses the real draft measurements, including fixed split lengths.
fn miniature(
    screen: &Entity<Screen>,
    drawing: &Rc<Drawing>,
    target: DockId,
    index: usize,
    p: MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    let state = screen.read(cx);
    let desk = &state.desk;
    let e = state.editor.read(cx);
    let view = e.record.draft.view();
    view.dock_for(target)?;
    let r = desk.rect(view.windows.as_ref()?, target)?;
    let rect = drawing.miniature(desk, r)?;
    let selected = target == desk.selected;
    let color = if selected {
        p.accent
    } else if target == DockId::Main {
        p.text
    } else {
        p.text_muted
    };
    let (w, h) = (rect.size.width.as_f32(), rect.size.height.as_f32());
    let owner = screen.downgrade();
    let map = drawing.clone();
    let mut tile = scene::at(rect)
        .id(("editor-win-map", index))
        .occlude()
        .debug_selector(move || format!("editor-win-map-{index}"))
        .overflow_hidden()
        .rounded(px(2.))
        .bg(rgb(p.panel_high))
        .border_1()
        .border_color(rgb(color))
        .cursor(CursorStyle::OpenHand)
        .on_mouse_down(MouseButton::Left, move |ev, w, c| {
            w.blur();
            let _ = owner.update(c, |s, c| {
                s.start_map(target, ev.position, map.clone(), rect, false, c)
            });
            c.stop_propagation();
        })
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(3.))
                .bg(rgb(color)),
        );
    let outer = [r.w as f32 / desk.zoom, r.h as f32 / desk.zoom];
    let area = Area {
        size: if target == DockId::Main {
            outer
        } else {
            moon_core::config::presets::edit::windows::window_body(outer)
        },
        gap: GAP,
    };
    for slot in e.record.draft.slots_for(target, area) {
        let [x, y, a, b] = slot.rect;
        let sx = (w - 4.).max(0.) / area.size[0].max(1.);
        let sy = (h - 7.).max(0.) / area.size[1].max(1.);
        tile = tile.child(
            scene::at(scene::bounds([1. + x * sx, 4. + y * sy, a * sx, b * sy]))
                .border_1()
                .border_color(rgb(p.panel_high))
                .bg(design::moon_alpha(color, 0.22)),
        );
    }
    if target != DockId::Main && desk.number(r).is_some() {
        let owner = screen.downgrade();
        let map = drawing.clone();
        let edge = 13.;
        tile = tile.child(
            div()
                .absolute()
                .bottom_0()
                .right_0()
                .size(px(edge))
                .id(("editor-win-resize", index))
                .cursor(CursorStyle::ResizeUpLeftDownRight)
                .debug_selector(move || format!("editor-win-resize-{index}"))
                .border_b_2()
                .border_r_2()
                .border_color(rgb(p.text_muted))
                .hover(move |d| d.border_color(rgb(p.accent)))
                .on_mouse_down(MouseButton::Left, move |ev, w, c| {
                    w.blur();
                    let _ = owner.update(c, |s, c| {
                        s.start_map(target, ev.position, map.clone(), rect, true, c)
                    });
                    c.stop_propagation();
                }),
        );
    }
    Some(tile.into_any_element())
}

/// A final pass paints the selected window above overlapping neighbors.
pub(super) fn view(
    screen: &Entity<Screen>,
    set: &WindowsSection,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let desk = &screen.read(cx).desk;
    let drawing = Rc::new(Drawing::new(desk, set, width));
    let origin = desk.map.origin.clone();
    let hover = desk.preview.and_then(|(_, r)| r.display_uuid);
    let mut map = div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(drawing.height))
        .rounded(px(6.))
        .bg(rgb(p.shell))
        .overflow_hidden()
        .debug_selector(|| "editor-monitor-map".into())
        .child(
            canvas(move |b, _, _| origin.set(b.origin), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        );
    for (i, &tile) in drawing.tiles.iter().enumerate() {
        map = map.child(display(tile, i + 1, hover == Some(tile.id), p, cx));
    }
    let mut windows: Vec<_> = std::iter::once(DockId::Main)
        .chain(set.windows.iter().map(|w| DockId::Window(w.id)))
        .enumerate()
        .collect();
    windows.sort_by_key(|(_, id)| *id == desk.selected);
    for (index, target) in windows {
        map = map.children(miniature(screen, &drawing, target, index, p, cx));
    }
    if let Some((_, r)) = desk.preview {
        map = map.child(
            div()
                .absolute()
                .bottom_0()
                .right(px(4.))
                .rounded(px(4.))
                .px(px(6.))
                .text_size(design::t_body_step_px(cx, -1.))
                .bg(rgb(p.panel_high))
                .text_color(rgb(p.accent))
                .child(format!("{} × {}", r.w, r.h)),
        );
    }
    map
}
