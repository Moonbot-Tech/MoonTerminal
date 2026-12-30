//! A field commits once, on acceptance or focus loss, against the id it started editing.

use gpui::{AppContext, Div, InteractiveElement, ParentElement, Styled, div, px, rgb};
use moon_ui::{MoonInput, MoonInputEvent, MoonInputState, h_flex, v_flex};

use super::*;
use crate::{design, problem_report::covers};

/// Field order also fixes keyboard navigation within one selected row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Name,
    X,
    Y,
    Width,
    Height,
}

const KEYS: [Key; 5] = [Key::Name, Key::X, Key::Y, Key::Width, Key::Height];

/// One set for the selected window only. Map gestures never synthesize input events.
pub(super) struct Fields {
    inputs: [Entity<MoonInputState>; 5],
    pending: Option<(Key, DockId)>,
}

impl Fields {
    /// Resizing the outer terminal must not overwrite an in-progress field.
    pub(super) fn editing(&self) -> bool {
        self.pending.is_some()
    }

    /// A blur after Enter sees no pending change.
    pub(super) fn new(window: &mut Window, cx: &mut Context<Screen>) -> Self {
        let inputs = KEYS.map(|key| {
            let input = cx.new(|c| MoonInputState::new(window, c));
            cx.subscribe_in(
                &input,
                window,
                move |s, _, event: &MoonInputEvent, w, c| match event {
                    MoonInputEvent::Change => s.desk.fields.pending = Some((key, s.desk.selected)),
                    MoonInputEvent::PressEnter { .. } => {
                        if s.finish_window_field(c) {
                            w.blur();
                        }
                    }
                    MoonInputEvent::Blur => {
                        s.finish_window_field(c);
                    }
                    _ => {}
                },
            )
            .detach();
            input
        });
        Self {
            inputs,
            pending: None,
        }
    }

    /// Keep a typed title out of the picture, with the size and position still readable.
    fn cell(&self, key: Key, disabled: bool) -> Div {
        let input = &self.inputs[key as usize];
        let id = match key {
            Key::Name => "editor-win-name",
            Key::X => "editor-win-x",
            Key::Y => "editor-win-y",
            Key::Width => "editor-win-width",
            Key::Height => "editor-win-height",
        };
        let field = MoonInput::new(id)
            .state(input)
            .size(design::INPUT_SIZE)
            .disabled(disabled);
        let slot = div()
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .overflow_hidden();
        if key == Key::Name {
            slot.child(covers::covered_input(
                input,
                field.placeholder(t!("editor.windows.automatic").to_string()),
            ))
        } else {
            slot.child(field)
        }
    }

    /// Numeric pairs keep their natural reading order even in the narrow pane.
    pub(super) fn form(
        &self,
        target: DockId,
        locked: bool,
        fixed: bool,
        p: MoonPalette,
        cx: &App,
    ) -> Div {
        let caption = |text: String| {
            div()
                .text_size(design::t_body_step_px(cx, -0.5))
                .text_color(rgb(p.text_muted))
                .child(text)
        };
        let pair = |a, b| {
            h_flex()
                .w_full()
                .gap(px(6.))
                .child(self.cell(a, fixed))
                .child(self.cell(b, fixed))
        };
        let mut form = v_flex().w_full().flex_none().gap(px(5.));
        if target != DockId::Main {
            form = form
                .child(caption(t!("editor.windows.name").to_string()))
                .child(h_flex().w_full().child(self.cell(Key::Name, locked)));
        }
        form = form
            .child(caption(t!("editor.windows.position").to_string()))
            .child(pair(Key::X, Key::Y));
        if target != DockId::Main {
            form = form
                .child(caption(t!("editor.windows.size").to_string()))
                .child(pair(Key::Width, Key::Height));
        }
        form
    }
}

impl Screen {
    /// On undo, selection changes and pointer motion, refresh from the source of the map.
    pub(in crate::shell::editor) fn sync_fields(&mut self, cx: &mut App) {
        let desk = &mut self.desk;
        let target = desk.selected;
        desk.fields.pending = None;
        let Some(set) = &self.editor.read(cx).record.draft.view().windows else {
            return;
        };
        let Some(r) = desk.rect(set, target) else {
            return;
        };
        let name = match target {
            DockId::Main => None,
            DockId::Window(id) => set.get(id).and_then(|w| w.name.clone()),
        };
        let values = [
            name.unwrap_or_default(),
            r.x.to_string(),
            r.y.to_string(),
            r.w.to_string(),
            r.h.to_string(),
        ];
        for (field, value) in desk.fields.inputs.iter().zip(values) {
            if field.read(cx).value().as_ref() != value {
                field.update(cx, |f, c| f.sync_value(value, c));
            }
        }
    }

    /// A bad number cannot become zero or silently switch a missing display to the primary.
    pub(in crate::shell::editor) fn finish_window_field(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((key, target)) = self.desk.fields.pending.take() else {
            return true;
        };
        let text = self.desk.fields.inputs[key as usize].read(cx).value();
        let value = text.trim();
        let Some(set) = &self.editor.read(cx).record.draft.view().windows else {
            return false;
        };
        let Some(r) = self.desk.saved(set, target) else {
            return false;
        };
        let monitor = self
            .desk
            .number(r)
            .and_then(|n| self.desk.monitors.get(n - 1))
            .copied();
        // Work areas cannot exceed the signed desktop coordinate range.
        let result = match (key, target, monitor, value.parse::<i32>()) {
            (Key::Name, DockId::Window(id), _, _) => self.window_edit(
                WindowOp::Rename {
                    id,
                    name: (!value.is_empty()).then(|| value.to_owned()),
                },
                cx,
            ),
            (Key::X | Key::Y, _, Some(m), Ok(n)) => {
                let pos = if key == Key::X { [n, r.y] } else { [r.x, n] };
                self.move_to(target, m, pos, cx)
            }
            (Key::Width | Key::Height, DockId::Window(id), Some(_), Ok(n @ 0..)) => {
                let n = n as u32;
                let size = if key == Key::Width {
                    [n, r.h]
                } else {
                    [r.w, n]
                };
                self.window_edit(
                    WindowOp::Resize {
                        id,
                        monitors: self.desk.monitors.clone(),
                        size,
                    },
                    cx,
                )
            }
            _ => {
                self.editor.update(cx, |e, c| {
                    e.issue = Some(Issue::Window(WindowRefusal::Edit(Refusal::Invalid)));
                    c.notify();
                });
                false
            }
        };
        self.sync_fields(cx);
        result
    }
}
