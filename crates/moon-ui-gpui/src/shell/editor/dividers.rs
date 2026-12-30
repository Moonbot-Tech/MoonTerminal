//! A press owns the split projection until release. Window fitting never creates history.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::{
    AUTO_WORKSPACE_RAIL_WIDTH_MIN, clamp_auto_workspace_rail_width,
    presets::{
        Axis, PresetMode,
        edit::{Divider, EditOp},
    },
};
use moon_ui::{MoonPalette, h_flex};
use rust_i18n::t;

use super::{
    GAP, Screen,
    drag::Gesture,
    float::Projection,
    pane,
    scene::{at, bounds},
};
use crate::design;

/// Leave the scene one ordinary block even at the largest content zoom.
pub(super) fn rail_width(state: &Screen, room: f32, cx: &App) -> f32 {
    let preferred = match &state.gesture {
        Some(Gesture::Resize(Resize::Rail { current, .. })) => *current,
        _ => state
            .editor
            .read(cx)
            .record
            .draft
            .view()
            .dock
            .auto_rail_width(),
    };
    clamp_auto_workspace_rail_width(preferred).min(rail_limit(room))
}

/// Window fitting is a projection. Never write the cap to a preset on a resize event.
fn rail_limit(room: f32) -> f32 {
    (room - GAP - pane::SCENE_MIN).max(AUTO_WORKSPACE_RAIL_WIDTH_MIN)
}

/// The rail divider lives outside the draft's tree.
pub(super) fn rail_grip(p: MoonPalette) -> Div {
    div()
        .w(px(GAP))
        .flex_none()
        .h_full()
        .bg(rgb(p.gutter))
        .cursor_col_resize()
        .debug_selector(|| "editor-rail-grip".into())
        .hover(move |d| d.bg(rgb(p.accent)))
}

/// The gap is the whole drag target. No border is deducted from the adjacent previews.
pub(super) fn gap(
    surface: Projection,
    index: usize,
    gap: &Divider,
    state: &Screen,
    p: MoonPalette,
) -> Div {
    let active = matches!(&state.gesture,Some(Gesture::Resize(Resize::Split{press,projection,..}))
        if projection.target==surface.target && press.path==gap.path && press.index==gap.index);
    at(surface.project(bounds(gap.rect)))
        .debug_selector(|| {
            if surface.target == moon_core::config::presets::DockId::Main {
                format!("editor-gap-{index}")
            } else {
                format!("editor-win-gap-{index}")
            }
        })
        .bg(rgb(if active { p.accent } else { p.gutter }))
        .when(gap.movable(), |d| {
            d.cursor(if gap.axis == Axis::Horizontal {
                CursorStyle::ResizeColumn
            } else {
                CursorStyle::ResizeRow
            })
            .hover(move |d| d.bg(rgb(p.accent)))
        })
}

/// The rail and library need only a provisional width. The core owns split history.
pub(super) enum Resize {
    Split {
        press: Divider,
        projection: Projection,
        origin: f32,
        limited: bool,
    },
    Rail {
        origin: f32,
        width: f32,
        current: f32,
        max: f32,
    },
    Pane {
        origin: f32,
        width: f32,
        preferred: f32,
        viewport: f32,
        auto: bool,
        ratio: f32,
    },
}

impl Resize {
    /// Preserve the user's offset within the gutter on every sample.
    pub fn split(state: &Screen, press: Divider, pos: Point<Pixels>, cx: &mut App) -> Option<Self> {
        if !press.movable() {
            return None;
        }
        state
            .editor
            .update(cx, |e, cx| {
                e.begin_resize(press.path.clone(), press.index, cx)
            })
            .ok()?;
        let projection = state.layout.surface(pos - state.bounds.origin)?.projection;
        let origin = coordinate(pos, press.axis);
        Some(Self::Split {
            press,
            projection,
            origin,
            limited: false,
        })
    }

    /// The left edge of the scene follows the rail's rendered width, including a fitted wish.
    pub fn rail(state: &Screen, pos: Point<Pixels>) -> Self {
        let width = state.bounds.left().as_f32() - GAP;
        let max = rail_limit(state.bounds.right().as_f32());
        Self::Rail {
            origin: pos.x.as_f32(),
            width,
            current: width,
            max,
        }
    }

    /// Start at the drawn size but restore the preference if the drag is cancelled.
    pub fn pane(state: &Screen, pos: Point<Pixels>, width: f32, window: &Window, cx: &App) -> Self {
        Self::Pane {
            origin: pos.x.as_f32(),
            width,
            preferred: state.pane.width,
            viewport: window.viewport_size().width.as_f32(),
            auto: state.editor.read(cx).mode == PresetMode::Auto,
            ratio: super::scene::chrome_ratio(window, cx),
        }
    }

    /// Compare to the original range so a fast pointer may reverse immediately at a stop.
    pub fn sample(&mut self, state: &mut Screen, pos: Point<Pixels>, cx: &mut App) {
        match self {
            Self::Split {
                press,
                projection,
                origin,
                limited,
            } => {
                if state
                    .layout
                    .dock(projection.target)
                    .is_none_or(|s| s.projection != *projection)
                {
                    return;
                }
                let edge = press.rect[usize::from(press.axis == Axis::Vertical)];
                let requested = edge + (coordinate(pos, press.axis) - *origin) / projection.scale;
                let to = requested.clamp(press.limits[0], press.limits[1]);
                *limited = to != requested;
                let _ = state.editor.update(cx, |e, cx| {
                    e.continue_resize(press.path.clone(), press.index, to, cx)
                });
            }
            Self::Rail {
                origin,
                width,
                current,
                max,
            } => {
                *current =
                    clamp_auto_workspace_rail_width((*width + pos.x.as_f32() - *origin).round())
                        .min(*max);
            }
            Self::Pane {
                origin,
                width,
                viewport,
                auto,
                ratio,
                ..
            } => {
                state.pane.width = pane::fitted(
                    ((*width + *origin - pos.x.as_f32()) / *ratio).round(),
                    *viewport,
                    *auto,
                    *ratio,
                ) / *ratio;
            }
        }
    }

    /// Returning to the press restores the previous redo branch as well as the visible geometry.
    pub fn finish(self, state: &mut Screen, commit: bool, cx: &mut App) {
        match self {
            Self::Split {
                press, projection, ..
            } => {
                let area = projection.area;
                let changed = state
                    .layout
                    .dock(projection.target)
                    .is_none_or(|s| s.projection != projection);
                state.editor.update(cx, |e, cx| {
                    if !commit || changed || e.area != area {
                        let current = e.area;
                        e.area = area;
                        let edge = press.rect[usize::from(press.axis == Axis::Vertical)];
                        let _ = e.continue_resize(press.path, press.index, edge, cx);
                        e.area = current;
                    }
                    let _ = e.end_resize(cx);
                });
            }
            Self::Rail { width, current, .. } => {
                if commit && (current - width).abs() > 0.5 {
                    let _ = state
                        .editor
                        .update(cx, |e, cx| e.apply(EditOp::RailWidth(current), cx));
                }
            }
            Self::Pane {
                width,
                preferred,
                ratio,
                ..
            } => {
                if commit && (width / ratio - state.pane.width).abs() > 0.5 {
                    state.pane.store(&state.editor.read(cx).backend.clone(), cx);
                } else {
                    state.pane.width = preferred;
                }
            }
        }
    }
}

/// Read the pointer along the same dimension as the allocator.
fn coordinate(pos: Point<Pixels>, axis: Axis) -> f32 {
    if axis == Axis::Horizontal {
        pos.x.as_f32()
    } else {
        pos.y.as_f32()
    }
}

/// Read the actual adjacent lengths, even when several neighbours funded the movement.
pub(super) fn readout(state: &Screen, p: MoonPalette, cx: &App) -> Option<AnyElement> {
    let Some(Gesture::Resize(Resize::Split {
        press,
        limited,
        projection,
        ..
    })) = &state.gesture
    else {
        return None;
    };
    let editor = state.editor.read(cx);
    let slots = editor.record.draft.slots(editor.area);
    let gap = state
        .layout
        .dock(projection.target)?
        .dividers
        .iter()
        .find(|d| d.path == press.path && d.index == press.index)?;
    let dim = usize::from(press.axis == Axis::Vertical);
    let mut row = slots
        .iter()
        .filter(|s| s.path.starts_with(&gap.path) && s.path.len() == gap.path.len() + 1)
        .skip(gap.index);
    let left = format!("{:.0}", row.next()?.rect[dim + 2]);
    let right = if *limited {
        t!("editor.minimum").to_string()
    } else {
        format!("{:.0}", row.next()?.rect[dim + 2])
    };
    let width = design::mono_caption_text_width(cx, &left, 600.)
        + design::mono_caption_text_width(cx, &right, 600.)
        + 38.;
    let mid = state.bounds.origin + projection.project(bounds(gap.rect)).center();
    let x = (mid.x.as_f32() - width / 2.).clamp(
        state.bounds.left().as_f32(),
        (state.bounds.right().as_f32() - width).max(state.bounds.left().as_f32()),
    );
    let y = (mid.y - px(12.))
        .max(state.bounds.top())
        .min(state.bounds.bottom() - px(24.));
    Some(
        h_flex()
            .absolute()
            .left(px(x))
            .top(y)
            .h(px(24.))
            .px(px(8.))
            .gap(px(8.))
            .debug_selector(|| "editor-readout".into())
            .bg(rgb(p.text))
            .rounded(px(5.))
            .text_size(design::t_caption(cx))
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(design::mono())
            .whitespace_nowrap()
            .text_color(rgb(p.panel_high))
            .child(left)
            .child(div().h(px(12.)).w(px(1.)).bg(rgb(p.text_faint)))
            .child(
                div()
                    .when(*limited, |d| {
                        d.debug_selector(|| "editor-limit".into())
                            .text_color(rgb(p.amber))
                    })
                    .child(right),
            )
            .into_any_element(),
    )
}
