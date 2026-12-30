//! Pointer samples update a projection. Only a valid release enters the shared history.

use super::*;
use crate::shell::editor::drag::Gesture;
use moon_core::config::presets::edit::windows::{WindowOp, window_minimum};

/// The anchor is in map coordinates, the resize ratio in screen pixels per saved pixel.
enum Change {
    Place {
        map: Rc<Drawing>,
        origin: Point<Pixels>,
        anchor: [f32; 2],
    },
    Resize {
        axes: [bool; 2],
        scale: Scale,
        min: [u32; 2],
        max: [u32; 2],
    },
}

/// Remember the starting rectangle so rounding never accumulates between motion samples.
pub(in crate::shell::editor) struct Adjustment {
    target: DockId,
    start: Point<Pixels>,
    original: GeomRect,
    change: Change,
}

impl Screen {
    /// A simple press selects the miniature without changing its monitor or maximizing flags.
    pub(super) fn start_map(
        &mut self,
        target: DockId,
        pos: Point<Pixels>,
        map: Rc<Drawing>,
        tile: Bounds<Pixels>,
        resize: bool,
        cx: &mut Context<Self>,
    ) {
        if self.editor.read(cx).saving || !self.finish_window_field(cx) {
            return;
        }
        self.select_window(target, cx);
        let Some(set) = &self.editor.read(cx).record.draft.view().windows else {
            return;
        };
        let Some(original) = self.desk.saved(set, target) else {
            return;
        };
        let gesture = if resize {
            map.tile(&self.desk, original).and_then(|tile| {
                Adjustment::resize(self, target, pos, tile.scale.0, [true, true], cx)
            })
        } else {
            let origin = self.desk.map.origin.get();
            // Fractions preserve the grab point even when the miniature has a
            // minimum hit area or the destination uses a different DPI.
            let grab = pos - origin - tile.origin;
            let anchor = [
                grab.x.as_f32() / tile.size.width.as_f32(),
                grab.y.as_f32() / tile.size.height.as_f32(),
            ];
            Some(Adjustment {
                target,
                start: pos,
                original,
                change: Change::Place {
                    map,
                    origin,
                    anchor,
                },
            })
        };
        self.gesture = gesture.map(Gesture::Window);
    }
}

impl Adjustment {
    /// Map and scene share the same zoom-aware minimum and available space to the right and below.
    pub(in crate::shell::editor) fn resize(
        state: &Screen,
        target: DockId,
        start: Point<Pixels>,
        scale: f32,
        axes: [bool; 2],
        cx: &App,
    ) -> Option<Self> {
        let DockId::Window(id) = target else {
            return None;
        };
        let set = state.editor.read(cx).record.draft.view().windows.as_ref()?;
        let original = state.desk.saved(set, target)?;
        let (min, max) = state.desk.size_limits(set, id)?;
        (scale.is_finite() && scale > 0.).then_some(Self {
            target,
            start,
            original,
            change: Change::Resize {
                axes,
                scale: Scale(scale),
                min,
                max,
            },
        })
    }

    /// The pointer decides which display accepts the window. Its original grab point
    /// stays under the pointer up to the nearest work-area edge.
    fn candidate(&self, state: &Screen, pos: Point<Pixels>, cx: &App) -> Option<GeomRect> {
        let delta = pos - self.start;
        if delta.x.abs().max(delta.y.abs()) < px(1.) {
            return None;
        }
        let set = state.editor.read(cx).record.draft.view().windows.as_ref()?;
        if state.desk.saved(set, self.target)? != self.original {
            return None;
        }
        match &self.change {
            Change::Place {
                map,
                origin,
                anchor,
            } => {
                let local = pos - *origin;
                let tile = map.tiles.iter().rev().find(|t| t.bounds.contains(&local))?;
                let monitor = tile.display?;
                let floor = match self.target {
                    DockId::Main => [0; 2],
                    DockId::Window(id) => {
                        window_minimum(&set.get(id)?.dock, GAP, state.desk.zoom, monitor).ok()?
                    }
                };
                let relative = local - tile.bounds.origin;
                let original = self.original;
                let [x, y] = if map.tile(&state.desk, original)?.id == tile.id {
                    [
                        original.x as f32 + tile.scale.read(delta.x),
                        original.y as f32 + tile.scale.read(delta.y),
                    ]
                } else {
                    [
                        tile.scale.read(relative.x) - anchor[0] * original.w as f32,
                        tile.scale.read(relative.y) - anchor[1] * original.h as f32,
                    ]
                };
                monitor.fit(
                    GeomRect {
                        x: x.round() as i32,
                        y: y.round() as i32,
                        ..self.original
                    },
                    floor,
                )
            }
            Change::Resize {
                axes,
                scale,
                min,
                max,
            } => {
                let next = |i: usize, old: u32, d: Pixels| {
                    let delta = if axes[i] { scale.read(d) } else { 0. };
                    ((old as f32 + delta).round() as u32).clamp(min[i], max[i])
                };
                let r = self.original;
                let monitor = state.desk.monitors.get(state.desk.number(r)? - 1)?;
                Some(GeomRect {
                    w: next(0, r.w, delta.x),
                    h: next(1, r.h, delta.y),
                    ..monitor.fit(r, *min)?
                })
            }
        }
    }

    /// The form, map and floating header all read the same in-flight rectangle.
    pub(in crate::shell::editor) fn sample(
        &self,
        state: &mut Screen,
        pos: Point<Pixels>,
        cx: &mut App,
    ) {
        let preview = self.candidate(state, pos, cx).map(|r| (self.target, r));
        if state.desk.preview != preview {
            state.desk.preview = preview;
            state.sync_fields(cx);
        }
    }

    /// A canceled drag has no persistent effect and a valid one goes through the core once.
    pub(in crate::shell::editor) fn finish(
        self,
        state: &mut Screen,
        commit: bool,
        cx: &mut Context<Screen>,
    ) {
        let preview = state.desk.preview.take();
        if let Some((target, r)) = preview
            && commit
            && target == self.target
            && let Some(monitor) = state
                .desk
                .monitors
                .iter()
                .find(|m| Some(m.id) == r.display_uuid)
                .copied()
        {
            match self.change {
                Change::Place { .. } => {
                    state.move_to(target, monitor, [r.x, r.y], cx);
                }
                Change::Resize { .. } => {
                    if let DockId::Window(id) = target {
                        state.window_edit(
                            WindowOp::Resize {
                                id,
                                monitors: state.desk.monitors.clone(),
                                size: [r.w, r.h],
                            },
                            cx,
                        );
                    }
                }
            }
        }
        state.sync_fields(cx);
    }
}
