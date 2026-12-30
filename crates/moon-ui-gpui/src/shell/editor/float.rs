//! A second dock painted in the editor's viewport. Only monitor-map operations
//! change desktop position. Moving this frame changes the local view alone.

use gpui::*;
use moon_core::config::presets::edit::windows::window_body;
use moon_core::config::presets::{DockId, edit::Area};
use moon_ui::{MoonButton, MoonPalette, h_flex};
use rust_i18n::t;

use super::{
    Editor, GAP, Screen,
    drag::Gesture,
    pane::monitor_map::Adjustment,
    scene::{at, bounds},
};
use crate::{design, problem_report::covers};

const HEADER: f32 = 32.;
const GRIP: f32 = 7.;
const CORNER: f32 = 15.;
/// Keep a draggable label and a complete Close button above a narrow portrait projection.
const FRAME_MIN: f32 = 156.;

/// The draft always uses the real logical extent. The paint and hit maps apply this
/// single transform after allocation, leaving the main scene at its original scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Projection {
    pub target: DockId,
    pub area: Area,
    pub body: Bounds<Pixels>,
    pub scale: f32,
    frame_width: Pixels,
}

impl Projection {
    /// The main surface always fills the space between the rail and the inspector.
    pub fn main(extent: Size<Pixels>) -> Self {
        Self {
            target: DockId::Main,
            area: Area {
                size: [extent.width.as_f32(), extent.height.as_f32()],
                gap: GAP,
            },
            body: Bounds::new(Point::default(), extent),
            scale: 1.,
            frame_width: extent.width,
        }
    }

    /// Keep the editing controls outside the scale transform of the actual native dock.
    pub fn floating(state: &Screen, extent: Size<Pixels>, cx: &App) -> Option<Self> {
        let target = DockId::Window(state.desk.opened?);
        let view = state.editor.read(cx).record.draft.view();
        view.dock_for(target)?;
        let r = state.desk.rect(view.windows.as_ref()?, target)?;
        let (width, height) = (extent.width.as_f32(), extent.height.as_f32());
        if width < 1. || height <= HEADER || r.w == 0 || r.h == 0 {
            return None;
        }
        let zoom = state.desk.zoom;
        let size = window_body([r.w as f32 / zoom, r.h as f32 / zoom]);
        let scale = ((width - 60.).max(width * 0.50) / size[0])
            .min((height - 72.).max((height - HEADER) * 0.55) / size[1])
            .min(1.);
        let w = (size[0] * scale).min(width);
        let frame_width = w.max(FRAME_MIN).min(width);
        let h = (size[1] * scale).min(height - HEADER);
        let offset = state.desk.offset.unwrap_or(point(px(30.), px(20.)));
        let x = offset.x.as_f32().clamp(0., (width - frame_width).max(0.));
        let y = offset.y.as_f32().clamp(0., (height - h - HEADER).max(0.));
        Some(Self {
            target,
            area: Area { size, gap: GAP },
            frame_width: px(frame_width),
            body: bounds([x + (frame_width - w) * 0.5, y + HEADER, w, h]),
            scale,
        })
    }

    /// Transform a dock-local rectangle into the coordinates shared by both hit maps.
    pub fn project(self, rect: Bounds<Pixels>) -> Bounds<Pixels> {
        let mut result = rect.map(|v| v * self.scale);
        result.origin += self.body.origin;
        result
    }

    /// Only the floating scene has a draggable title above its body.
    pub fn frame(self) -> Bounds<Pixels> {
        if self.target == DockId::Main {
            return self.body;
        }
        let mut frame = self.body;
        frame.origin.x -= (self.frame_width - frame.size.width) * 0.5;
        frame.size.width = self.frame_width;
        frame.origin.y -= px(HEADER);
        frame.size.height += px(HEADER);
        frame
    }

    /// The last square of the header owns Close even at the smallest viewport width.
    fn close(self) -> Bounds<Pixels> {
        let frame = self.frame();
        let width = frame.size.width.min(px(HEADER));
        Bounds::new(
            point(frame.right() - width, frame.top()),
            size(width, px(HEADER)),
        )
    }

    /// East, south and corner share the same model limits, without changing the map position.
    fn handles(self) -> [(Bounds<Pixels>, [bool; 2]); 3] {
        let body = self.body;
        let corner = px(CORNER)
            .min(body.size.width * 0.45)
            .min(body.size.height * 0.45);
        let edge = px(GRIP).min(corner);
        let x = body.right();
        let y = body.bottom();
        [
            (
                Bounds::from_corners(point(x - edge, body.top()), point(x, y - corner)),
                [true, false],
            ),
            (
                Bounds::from_corners(point(body.left(), y - edge), point(x - corner, y)),
                [false, true],
            ),
            (
                Bounds::from_corners(point(x - corner, y - corner), point(x, y)),
                [true, true],
            ),
        ]
    }

    /// The real dimensions remain legible even when the scene must be projected.
    pub fn chrome(self, state: &Screen, p: MoonPalette, cx: &App) -> Option<Div> {
        let DockId::Window(id) = self.target else {
            return None;
        };
        let desk = &state.desk;
        let set = state.editor.read(cx).record.draft.view().windows.as_ref()?;
        let item = set.get(id)?;
        let r = desk.rect(set, self.target)?;
        let display = desk.display_label(set, r);
        let frame = self.frame();
        let mut dimensions = format!("{} × {}", r.w, r.h);
        let long = format!("{dimensions} · {display}");
        if frame.size.width.as_f32() >= design::ui_body_text_width(cx, &long, 400.) + 136. {
            dimensions = long;
        }
        let label = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .debug_selector(|| "editor-float-title".into())
            .child(desk.title(set, self.target));
        let label = if item.name.is_some() {
            covers::covered(covers::Kind::Name(covers::Alias::Preset), label)
        } else {
            label.into_any_element()
        };
        Some(
            at(frame)
                .debug_selector(|| "editor-float".into())
                .bg(rgb(p.shell))
                .rounded(px(6.))
                .shadow_lg()
                .overflow_hidden()
                .occlude()
                .child(
                    h_flex()
                        .debug_selector(|| "editor-float-header".into())
                        .w_full()
                        .h(px(HEADER))
                        .items_center()
                        .pl(px(11.))
                        .gap(px(9.))
                        .cursor_grab()
                        .text_color(rgb(p.text))
                        .text_size(design::t_body(cx))
                        .bg(rgb(p.shell_high))
                        .child(label)
                        .child(
                            div()
                                .min_w_0()
                                .max_w((frame.size.width - px(80.)).max(px(0.)))
                                .truncate()
                                .text_size(design::t_body_step_px(cx, -1.))
                                .text_color(rgb(p.text_muted))
                                .debug_selector(|| "editor-float-size".into())
                                .child(dimensions),
                        )
                        .child(
                            div()
                                .flex_none()
                                .size(px(HEADER))
                                .flex()
                                .items_center()
                                .justify_center()
                                .debug_selector(|| "editor-float-close".into())
                                .cursor_pointer()
                                .child(
                                    MoonButton::new("editor-float-close")
                                        .ghost()
                                        .xsmall()
                                        .icon("icons/close.svg")
                                        .tooltip(t!("editor.windows.close").to_string()),
                                ),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(2.))
                        .debug_selector(|| "editor-float-accent".into())
                        .bg(rgb(p.accent)),
                )
                .child(
                    div()
                        .absolute()
                        .left(self.body.left() - frame.left())
                        .w(self.body.size.width)
                        .top(px(HEADER))
                        .bottom_0()
                        .debug_selector(|| "editor-float-body".into())
                        .bg(rgb(p.gutter)),
                ),
        )
    }

    /// Keep a full-size readout above the projected dock even while the map page is hidden.
    pub fn readout(self, state: &Screen, p: MoonPalette, cx: &App) -> Option<Div> {
        let (target, r) = state.desk.preview?;
        if target != self.target || target == DockId::Main {
            return None;
        }
        let text = format!("{} × {}", r.w, r.h);
        let width = (design::mono_body_text_width(cx, &text, 600.).ceil() + 16.)
            .min(self.frame_width.as_f32());
        let center = self.body.center();
        Some(
            at(bounds([
                center.x.as_f32() - width * 0.5,
                center.y.as_f32() - 13.,
                width,
                26.,
            ]))
            .debug_selector(|| "editor-float-readout".into())
            .rounded(px(5.))
            .bg(rgb(p.text))
            .text_color(rgb(p.panel_high))
            .font_family(design::mono())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(design::t_body_step_px(cx, -0.5))
            .line_height(px(26.))
            .text_center()
            .whitespace_nowrap()
            .child(text),
        )
    }

    /// Draw on top of the last leaf so that the cursor matches the captured edge.
    pub fn grips(self, state: &Screen, p: MoonPalette, cx: &App) -> Vec<Div> {
        let DockId::Window(id) = self.target else {
            return Vec::new();
        };
        let set = &state.editor.read(cx).record.draft.view().windows;
        if set
            .as_ref()
            .and_then(|s| state.desk.size_limits(s, id))
            .is_none()
        {
            return Vec::new();
        }
        self.handles()
            .into_iter()
            .map(|(r, axes)| {
                let (name, cursor) = match axes {
                    [true, false] => ("editor-float-e", CursorStyle::ResizeLeftRight),
                    [false, true] => ("editor-float-s", CursorStyle::ResizeUpDown),
                    _ => ("editor-float-se", CursorStyle::ResizeUpLeftDownRight),
                };
                let grip = at(r).debug_selector(move || name.into()).cursor(cursor);
                if axes == [true, true] {
                    grip.group("editor-float-corner").child(
                        div()
                            .absolute()
                            .bottom(px(3.))
                            .right(px(3.))
                            .size(px(7.))
                            .debug_selector(|| "editor-float-grip".into())
                            .border_r_2()
                            .border_b_2()
                            .border_color(rgb(p.text_muted))
                            .group_hover("editor-float-corner", move |d| {
                                d.border_color(rgb(p.accent))
                            }),
                    )
                } else {
                    grip.hover(move |d| d.bg(design::moon_alpha(p.accent, 0.3)))
                }
            })
            .collect()
    }
}

impl Editor {
    /// Preserve a divider gesture in the same dock. A real switch finishes its predecessor.
    pub(super) fn focus_surface(&mut self, projection: Projection, cx: &mut Context<Self>) -> bool {
        if self.saving {
            return false;
        }
        if self.record.draft.focused_window() != projection.target {
            if self.record.draft.open_window(projection.target).is_err() {
                return false;
            }
            self.select(None, cx);
        }
        self.area = projection.area;
        true
    }
}

/// A header drag or its close button never writes to the draft.
pub(super) enum FrameGesture {
    Move {
        press: Point<Pixels>,
        from: Point<Pixels>,
        previous: Option<Point<Pixels>>,
    },
    Close(Bounds<Pixels>),
}

impl FrameGesture {
    /// Reserve the whole header and the three resize grips ahead of the covered scene.
    pub fn begin(
        state: &Screen,
        surface: Projection,
        pos: Point<Pixels>,
        cx: &App,
    ) -> Option<Gesture> {
        if surface.target == DockId::Main {
            return None;
        }
        let local = pos - state.bounds.origin;
        if surface.close().contains(&local) {
            return Some(Gesture::Frame(Self::Close(surface.close())));
        }
        if local.y < surface.body.top() {
            return Some(Gesture::Frame(Self::Move {
                press: pos,
                from: surface.frame().origin,
                previous: state.desk.offset,
            }));
        }
        let (_, axes) = surface
            .handles()
            .into_iter()
            .find(|(r, _)| r.contains(&local))?;
        Adjustment::resize(
            state,
            surface.target,
            pos,
            surface.scale / state.desk.zoom,
            axes,
            cx,
        )
        .map(Gesture::Window)
    }

    /// Clamping belongs to layout so a simultaneous terminal resize cannot strand the header.
    pub fn sample(&self, state: &mut Screen, pos: Point<Pixels>) {
        if let Self::Move { press, from, .. } = self {
            state.desk.offset = Some(*from + (pos - *press));
        }
    }

    /// Cancel restores the old frame, while Close leaves the preset window enabled.
    pub fn finish(
        self,
        state: &mut Screen,
        release: Option<Point<Pixels>>,
        cx: &mut Context<Screen>,
    ) {
        match (self, release) {
            (Self::Move { previous, .. }, None) => state.desk.offset = previous,
            (Self::Close(r), Some(pos)) if r.contains(&(pos - state.bounds.origin)) => {
                state.open_dock(None, cx)
            }
            _ => {}
        }
    }
}
