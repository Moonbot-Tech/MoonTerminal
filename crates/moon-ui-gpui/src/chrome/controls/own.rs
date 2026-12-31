//! A library command takes its host's height and font. Its activation has the same lifetime
//! and validation path as a standalone button, independent of wrapping or folding.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    library::{Button, ButtonColor, LibraryId, OwnBlock},
    sections::bars::BarId,
};
use moon_ui::{MoonPalette, h_flex};

use super::{ControlHost, Drawn, PopupAnchor};
use crate::{
    Backend,
    chrome::lite::LiteView,
    design,
    panels::{
        common::LiveTip,
        own_button_block::{self as block, Input, Placement, Target},
    },
    problem_report::covers,
    shell::own_button::ButtonState,
};

/// The state includes the resolved chart, direction and target, not just the visible text.
/// Include the definition as well: an icon or colour change must invalidate a disabled face.
#[derive(Clone, PartialEq)]
pub(crate) struct Snapshot {
    link: LibraryId,
    button: Button,
    state: ButtonState,
}

/// Only an actual row placement can resolve a link. Preview frames never fall through to
/// the live library when the draft has removed the command.
pub(super) fn snapshot(
    host: &ControlHost<'_>,
    view: Option<&LiteView>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Snapshot> {
    let b = backend.read(cx);
    let link = match view {
        Some(view) => view.link(host.row, host.place)?,
        None => b.bars(host.group).link(host.row, host.place)?,
    };
    let button = if let Some(editor) = view.and_then(|rows| rows.editor.as_ref()) {
        editor.definition(link, cx)?
    } else {
        let OwnBlock::Button(button) = b.presets.library.get(link)? else {
            return None;
        };
        button.clone()
    };
    let state = ButtonState::at(&button, host.group, host.place, b);
    Some(Snapshot {
        link,
        button,
        state,
    })
}

/// Store no focus state for a button that might still be replaced by More.
#[derive(Clone, IntoElement)]
struct Face {
    key: SharedString,
    snapshot: Snapshot,
    backend: Option<Entity<Backend>>,
    group: String,
    row: BarId,
    place: String,
    width: f32,
    reach_width: f32,
    command_width: f32,
}

impl RenderOnce for Face {
    /// Keep the command independent of both ellipses, even in a narrow More menu.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Snapshot {
            link,
            button,
            state,
        } = self.snapshot;
        let p = MoonPalette::active(cx);
        let compact = self.row == BarId::Chart;
        let height = match self.row {
            BarId::Chart => design::micro_control_h(cx),
            BarId::Panel(_) => design::fit_h_px(cx, 30., 13., 8.5),
            _ => design::action_control_h_px(cx),
        };
        let empty = button.action.is_none();
        let muted = !state.enabled() && self.backend.is_some();
        let ink = if muted {
            p.text_muted
        } else {
            block::tone(button.color).color(p)
        };
        let border = if muted || button.color == ButtonColor::Neutral {
            p.border
        } else {
            ink
        };
        let tooltip = state.tooltip;
        let gap = design::ui_value(cx, 4.);
        let room = self.width - design::ui_value(cx, 18.);
        let only_command = state.command.is_some() && self.command_width + gap >= room;
        let show_icon = !empty
            && (state.command.is_none()
                || room >= self.command_width + gap + design::ui_value(cx, 18.));
        let icon = button.icon.filter(|_| show_icon);
        let room = room
            - if icon.is_some() {
                design::ui_value(cx, 18.)
            } else {
                0.
            };
        let reach_width = if state.command.is_some() {
            self.reach_width
                .min((room - self.command_width - gap * 2. - design::ui_value(cx, 24.)).max(0.))
        } else {
            self.reach_width
        };
        let mut face = h_flex()
            .id(self.key.clone())
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .text_color(rgb(ink))
            .font_family(design::ui_font())
            .text_size(if compact {
                design::t_caption(cx)
            } else {
                design::t_body(cx)
            })
            .font_weight(FontWeight::SEMIBOLD)
            .gap(design::ui_px(cx, 4.))
            .px(design::ui_px(cx, 7.))
            .rounded(design::ui_px(cx, 5.))
            .border_1()
            .border_color(rgb(border))
            .bg(design::moon_alpha(
                ink,
                if state.pressed { 0.15 } else { 0.05 },
            ))
            .when(empty, |d| d.border_dashed())
            .when(state.pressed, |d| {
                d.border_2().debug_selector(|| "own-row-pressed".into())
            })
            .when_some(icon, |d, icon| {
                d.child(
                    svg()
                        .path(block::icon(icon))
                        .debug_selector(|| "own-row-icon".into())
                        .flex_none()
                        .size(design::ui_px(cx, 14.))
                        .text_color(rgb(ink)),
                )
            })
            .when(!only_command, |d| {
                d.child(covers::covered_if(
                    button.label.is_some(),
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .child(state.caption),
                ))
            })
            .when_some(state.command.as_deref(), |d, command| {
                let text = if only_command {
                    command.to_owned()
                } else {
                    format!("· {command}")
                };
                let size = if compact {
                    design::t_caption(cx)
                } else {
                    design::t_body(cx)
                };
                d.child(block::command_line(text, size, self.command_width, room))
            })
            .when(!state.reach.is_empty() && reach_width > 0., |d| {
                d.child(covers::covered_whole(
                    div()
                        .flex_none()
                        .w(px(reach_width))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .debug_selector(|| "own-row-reach".into())
                        .child(format!("· {}", state.reach)),
                ))
            });
        let mut root = div()
            .flex_none()
            .w(px(self.width))
            .h(height)
            .debug_selector(|| format!("own-row-{}", self.place));
        if let Some(backend) = self.backend {
            let input_key = SharedString::from(format!("command-input-{}", self.key));
            let holder = window.use_keyed_state(input_key, cx, |_, cx| {
                let focus = cx.focus_handle();
                let input = Input::new(focus.clone(), cx);
                (focus, input)
            });
            let (focus, input) = holder.read(cx);
            root = root.track_focus(focus);
            let target = Target {
                backend,
                placement: Placement::Row {
                    group: self.group,
                    row: self.row,
                    place: self.place,
                },
                link,
                input: input.clone(),
            };
            face = face.when(state.activation.is_some(), |d| {
                d.hover(move |s| {
                    s.bg(design::moon_alpha(
                        ink,
                        if state.pressed { 0.25 } else { 0.19 },
                    ))
                })
            });
            face = target.bind(face, state.activation, p.accent);
            return root.child(LiveTip {
                id: self.key,
                text: tooltip,
                root: face,
            });
        }
        root.child(face)
    }
}

/// Price both directions in the row's font. The fixed recipient slot prevents a new
/// chart or core from shifting nearby controls. The tooltip keeps the full recipient.
fn measured(
    host: &ControlHost<'_>,
    view: Option<&LiteView>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<(Face, f32)> {
    let snapshot = snapshot(host, view, backend, cx)?;
    let measure = |text: &str| {
        if *host.row == BarId::Chart {
            design::ui_caption_text_width(cx, text, 600.)
        } else {
            design::ui_body_text_width(cx, text, 600.)
        }
        .ceil()
    };
    let icon = if snapshot.button.action.is_some() && snapshot.button.icon.is_some() {
        design::ui_value(cx, 18.)
    } else {
        0.
    };
    let state = &snapshot.state;
    let suffix = |name: &String| measure(&format!("· {name}"));
    let command_width = state.command.as_ref().map_or(0., suffix);
    let alternate = state.alternate_caption.as_ref();
    let caption = measure(&state.caption).max(alternate.map_or(0., |(text, _)| measure(text)));
    let reserved = command_width.max(
        alternate
            .and_then(|(_, name)| name.as_ref())
            .map_or(0., suffix),
    );
    let command_slot = if reserved > 0. {
        reserved + design::ui_value(cx, 4.)
    } else {
        0.
    };
    let reach_width = if state.variable_reach {
        design::ui_value(cx, 84.)
    } else if state.reach.is_empty() {
        0.
    } else {
        measure(&format!("· {}", state.reach))
    };
    let fixed = icon
        + design::ui_value(cx, 18.)
        + reach_width
        + if reach_width > 0. {
            design::ui_value(cx, 4.)
        } else {
            0.
        };
    let key = host.key();
    let live = view.is_none_or(|rows| rows.editor.is_none());
    let width = fixed + caption + command_slot;
    let face = Face {
        key,
        snapshot,
        backend: live.then(|| backend.clone()),
        group: host.group.into(),
        row: host.row.clone(),
        place: host.place.into(),
        width,
        reach_width,
        command_width,
    };
    Some((face, fixed + command_slot))
}

impl Face {
    /// Keep a separate recipient, leaving the rest for the caption even in a detached menu.
    fn in_menu(mut self, room: f32, fixed: f32) -> AnyElement {
        let chrome = fixed - self.reach_width;
        self.width = room;
        self.reach_width = self.reach_width.min(((room - chrome) * 0.6).max(0.));
        self.into_any_element()
    }
}

/// A menu in the editor is draggable and has a live command tooltip, but no action binding.
pub(crate) fn editor_command(
    host: &ControlHost<'_>,
    view: &LiteView,
    backend: &Entity<Backend>,
    width: f32,
    cx: &App,
) -> Option<(AnyElement, String)> {
    view.editor.as_ref()?;
    let (mut face, fixed) = measured(host, Some(view), backend, cx)?;
    let tooltip = std::mem::take(&mut face.snapshot.state.tooltip);
    Some((face.in_menu(width, fixed), tooltip))
}

/// The available space determines the caption form, never the command's current direction.
pub(super) fn draw(
    host: &ControlHost<'_>,
    view: Option<&LiteView>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Drawn> {
    let (face, fixed) = measured(host, view, backend, cx)?;
    let width = face.width;
    let key = face.key.clone();
    // Give up caption space before reducing the recipient slot.
    let compact = fixed + design::ui_value(cx, 112.);
    let mut folded = Vec::new();
    if compact < width {
        folded.push((
            compact,
            Face {
                width: compact,
                ..face.clone()
            }
            .into_any_element(),
        ));
    }
    let narrow_menu = if matches!(host.row, BarId::Panel(_)) {
        let face = face.clone();
        let wrap: Box<dyn FnOnce(f32) -> AnyElement> =
            Box::new(move |room| face.in_menu(room, fixed));
        Some(wrap)
    } else {
        None
    };
    Some(Drawn {
        narrow_menu,
        anchor: PopupAnchor::new(key),
        width,
        body: face.into_any_element(),
        folded,
    })
}
