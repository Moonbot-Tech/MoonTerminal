//! Appearance is edited on the same history cursor as the scene. The pane retains only
//! control state, never a second copy of the active preset or the application settings.

mod anchor;
mod view;

use gpui::{App, AppContext as _, Bounds, Context, Entity, Pixels, Point, ScrollHandle, Window};
use moon_core::config::{
    UiThemeMode,
    presets::{
        EditOp,
        edit::scale,
        sections::look::{LookSection, THEMES},
    },
};
use moon_ui::{MoonPalette, MoonSliderEvent, MoonSliderState};

use super::{Gesture, Pane, Screen};
use crate::{
    design::window_look::common_zoom,
    settings::card_palette,
    shell::editor::{Editor, gate},
};

pub(super) use view::view;

/// Freeze the track in native logical pixels at press. The scale changes on every tick,
/// and in a narrow window the fitting pane itself can also move under the pointer.
pub(in crate::shell::editor) struct ScaleDrag {
    remembered: Option<u16>,
    limited: bool,
    left: Pixels,
    width: Pixels,
    pub(super) center_y: Pixels,
    pub(in crate::shell::editor) pane_width: f32,
}

impl ScaleDrag {
    /// Route the press through the editor before the slider can start a second drag.
    fn start(
        state: &mut Screen,
        track: Bounds<Pixels>,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Screen>,
    ) {
        let editor = state.editor.read(cx);
        if editor.saving || !state.pane.appearance_open() || track.is_empty() {
            return;
        }
        window.blur();
        let drag = Self {
            remembered: state.pane.look.percent,
            limited: editor.scale.limited,
            left: track.left() * window.content_zoom(),
            width: track.size.width * window.content_zoom(),
            center_y: track.center().y * window.content_zoom(),
            pane_width: state.pane.look.scroll.bounds().size.width.as_f32() * window.content_zoom()
                + common_zoom(cx),
        };
        drag.sample(state, pos, window, cx);
        state.gesture = Some(Gesture::Scale(drag));
        cx.notify();
    }

    /// The editor's root samples moves even when the pointer has crossed the input lock.
    pub(in crate::shell::editor) fn sample(
        &self,
        state: &Screen,
        pos: Point<Pixels>,
        window: &Window,
        cx: &mut App,
    ) {
        let fraction = ((pos.x * window.content_zoom() - self.left) / self.width).clamp(0., 1.);
        let requested =
            scale::snap(scale::MIN as f32 + fraction * (scale::MAX - scale::MIN) as f32);
        let limit = state.editor.read(cx).scale.limit;
        state
            .editor
            .update(cx, |e, cx| sample(e, requested, limit, cx));
    }

    /// Restore the draft and the selector's last private choice when the drag is cancelled.
    pub(in crate::shell::editor) fn finish(self, state: &mut Screen, commit: bool, cx: &mut App) {
        if !commit {
            state.pane.look.percent = self.remembered;
        }
        state.editor.update(cx, |e, cx| {
            if commit {
                let _ = e.end_resize(cx);
            } else {
                if e.record.draft.cancel_scale() {
                    e.remember(cx);
                }
                e.report_limit(self.limited, cx);
            }
        });
    }
}

/// Address the visible controls by role so a redraw after Undo keeps keyboard focus.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Source { theme: bool, common: UiThemeMode },
    Theme(UiThemeMode),
    Scale,
}

impl Choice {
    /// Enter and Space activate the focused choice. Tab never changes inheritance.
    pub(super) fn activate(self, state: &Screen, cx: &mut App) {
        if !state.pane.appearance_open() {
            return;
        }
        let current = state.editor.read(cx).record.draft.look();
        match self {
            Self::Source { theme, common } => {
                let inherit = if theme {
                    current.theme().is_none()
                } else {
                    current.scale().is_none()
                };
                toggle(state, theme, inherit, common, cx);
            }
            Self::Theme(mode) => state.editor.update(cx, |e, cx| {
                if !e.saving && current.theme() != Some(mode) {
                    let _ = e.apply(
                        EditOp::Look(LookSection::new(Some(mode), current.scale())),
                        cx,
                    );
                }
            }),
            Self::Scale => key_scale(state, 0, cx),
        }
    }
}

/// A key stroke is one complete gesture. Move to the adjacent grid point even
/// when Settings supplies a percentage between two ticks.
pub(super) fn key_scale(state: &Screen, direction: i8, cx: &mut App) {
    if !state.pane.appearance_open() {
        return;
    }
    state.editor.update(cx, |e, cx| {
        if e.saving {
            return;
        }
        let step = f32::from(scale::STEP);
        let percent = preview_percent(e, e.record.draft.look(), cx);
        let requested = match direction {
            -1 => ((percent / step).ceil() - 1.) * step,
            1 => ((percent / step).floor() + 1.) * step,
            _ => percent,
        };
        sample(e, scale::snap(requested), e.scale.limit, cx);
        let _ = e.end_resize(cx);
    });
}

/// Keep the private picks while toggling inheritance during one editing session.
pub(super) struct Controls {
    pub(super) scroll: ScrollHandle,
    /// Once the notice has been revealed the user owns the scroll position again.
    showing_limit: bool,
    slider: Entity<MoonSliderState>,
    theme: Option<UiThemeMode>,
    percent: Option<u16>,
}

/// Display the actual Settings percentage. Only an own choice belongs on the slider grid.
fn common_percent(cx: &App) -> f32 {
    (common_zoom(cx) * 100.).round()
}

/// The editor uses common zoom. Both the thumb and its label must show the fitted
/// workspace zoom while the draft remembers the actual choice for a larger monitor.
fn preview_percent(editor: &Editor, value: LookSection, cx: &App) -> f32 {
    gate::preview_look(editor.backend.read(cx), editor.window, value)
        .scale()
        .map_or_else(|| common_percent(cx), f32::from)
}

impl Controls {
    /// MoonUI still owns wheel notch accumulation. A pointer gesture has its own release.
    pub(super) fn new(window: &mut Window, cx: &mut Context<Screen>) -> Self {
        let slider = cx.new(|_| {
            MoonSliderState::new()
                .max(scale::MAX as f32)
                .min(scale::MIN as f32)
                .step(scale::STEP as f32)
                .default_value(100.)
        });
        cx.subscribe_in(
            &slider,
            window,
            |state, _, event: &MoonSliderEvent, window, cx| {
                let editor = &state.editor;
                if editor.read(cx).saving || state.gesture.is_some() {
                    state.pane.sync_look(editor, window, cx);
                    return;
                }
                match event {
                    MoonSliderEvent::Change(value) if state.pane.appearance_open() => {
                        let requested = scale::snap(value.end());
                        let limit = editor.read(cx).scale.limit;
                        editor.update(cx, |e, cx| sample(e, requested, limit, cx));
                        state.pane.sync_look(editor, window, cx);
                    }
                    MoonSliderEvent::Release(_) => {
                        editor.update(cx, |e, cx| {
                            let _ = e.end_resize(cx);
                        });
                    }
                    _ => {}
                }
            },
        )
        .detach();
        Self {
            scroll: ScrollHandle::new(),
            showing_limit: false,
            slider,
            theme: None,
            percent: None,
        }
    }
}

impl Pane {
    /// Reconcile the thumb on entry, undo, redo, reset and after an overshooting pointer.
    pub(in crate::shell::editor) fn sync_look(
        &mut self,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = editor.read(cx);
        let show_limit = self.appearance_open() && editor.scale.limited;
        if show_limit && !self.look.showing_limit {
            self.look.scroll.scroll_to_bottom();
        }
        self.look.showing_limit = show_limit;
        let value = editor.record.draft.look();
        self.look.theme = value.theme().or(self.look.theme);
        self.look.percent = value.scale().or(self.look.percent);
        let percent = preview_percent(editor, value, cx);
        if self.look.slider.read(cx).value().end() != percent {
            self.look
                .slider
                .update(cx, |state, cx| state.set_value(percent, window, cx));
        }
    }
}

/// Live samples share the press frame. The final file check runs on release, like a divider.
fn sample(e: &mut Editor, requested: u16, limit: Option<u16>, cx: &mut Context<Editor>) {
    let Some(limit) = limit else {
        return e.report_limit(true, cx);
    };
    let next = requested.min(limit);
    if e.record.draft.look().scale() != Some(next) {
        match e.record.draft.continue_scale(next, e.area) {
            Ok(()) => e.remember(cx),
            Err(error) => return e.refuse(error, cx),
        }
    }
    e.report_limit(requested > limit, cx);
}

/// The two scope selectors work independently. Re-enabling a choice recalls the last pick.
fn toggle(state: &Screen, theme: bool, own: bool, common: UiThemeMode, cx: &mut App) {
    let controls = &state.pane.look;
    state.editor.update(cx, |e, cx| {
        if e.saving || !state.pane.appearance_open() {
            return;
        }
        let current = e.record.draft.look();
        let mut limited = false;
        let next = if theme {
            LookSection::new(
                own.then_some(controls.theme.unwrap_or(common)),
                current.scale(),
            )
        } else {
            let scale = if own {
                let Some(limit) = e.scale.limit else {
                    return e.report_limit(true, cx);
                };
                let requested = controls
                    .percent
                    .unwrap_or_else(|| scale::snap(common_percent(cx)));
                limited = requested > limit;
                Some(requested.min(limit))
            } else {
                None
            };
            LookSection::new(current.theme(), scale)
        };
        if next != current && e.apply(EditOp::Look(next), cx).is_ok() && !theme {
            e.report_limit(limited, cx);
        }
    });
}
