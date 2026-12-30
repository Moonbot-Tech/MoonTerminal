//! The editor command strip, its live name field and a single, fully visible refusal.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::{
    Language,
    presets::{PresetMode, edit::Refusal, library::LibraryIssue, sections::bars, user::NameCheck},
};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInput, MoonInputEvent, MoonInputState, MoonPalette,
    MoonTone, h_flex, v_flex,
};
use rust_i18n::t;

use super::{Editor, Issue, NameIssue, Screen, session};
use crate::{
    design, panels::common::text_tooltip, problem_report::covers, shell::select_input_after_render,
};

/// Keep text selection and copy mode separate from the record that is being edited.
pub(super) struct Strip {
    pub(super) input: Entity<MoonInputState>,
    copy_input: Option<Entity<MoonInputState>>,
    focus: bool,
    checked: std::cell::RefCell<Option<CheckedName>>,
}

/// One editor has a stable preset identity. Recheck only when the text or catalogue changes.
struct CheckedName {
    value: SharedString,
    revision: u64,
    copy: bool,
    language: Language,
    invalid: bool,
    suggestion: Option<String>,
}

impl Strip {
    /// Only a new, untouched preset starts with its proposed name selected.
    pub fn new(editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Screen>) -> Self {
        let e = editor.read(cx);
        let name = e.name.clone();
        let preset = e.record.draft.preset();
        let focus = e
            .backend
            .read(cx)
            .presets
            .drafts
            .get(&preset.id, e.mode)
            .is_some_and(|item| item.previous.is_some())
            && !e.record.draft.is_changed()
            && name == session::label(&preset.name);
        let input = cx.new(|cx| MoonInputState::new(window, cx).default_value(name));
        cx.subscribe_in(
            &input,
            window,
            |state, input, event: &MoonInputEvent, window, cx| match event {
                MoonInputEvent::Change if state.strip.copy_input.is_none() => {
                    let value = input.read(cx).value().to_string();
                    state.editor.update(cx, |e, cx| e.rename(value, cx));
                }
                MoonInputEvent::PressEnter { .. } => window.blur(),
                _ => {}
            },
        )
        .detach();
        Self {
            input,
            copy_input: None,
            focus,
            checked: Default::default(),
        }
    }

    /// Use the same reserved names and rename exception as Done, without modifying either field.
    fn check(&self, editor: &Editor, cx: &App) -> (bool, Option<String>) {
        let value = self.field().read(cx).value();
        let copy = self.copy_input.is_some();
        let state = &editor.backend.read(cx).presets;
        let language = Language::from_code(&rust_i18n::locale()).unwrap_or(Language::En);
        let mut cached = self.checked.borrow_mut();
        if let Some(last) = cached.as_ref()
            && last.value == value
            && last.copy == copy
            && last.language == language
            && last.revision == state.revision
        {
            return (last.invalid, last.suggestion.clone());
        }
        let result = state.check_name(
            &value,
            editor.mode,
            &session::reserved(state, editor.mode),
            (!copy).then_some(&editor.record.draft.preset().id),
        );
        let invalid = result.is_err();
        let suggestion = match result {
            Ok(NameCheck::Taken { free }) => Some(free),
            _ => None,
        };
        *cached = Some(CheckedName {
            value,
            revision: state.revision,
            copy,
            language,
            invalid,
            suggestion: suggestion.clone(),
        });
        (invalid, suggestion)
    }

    /// Only the session can rename the source on refusal. A copy suggestion belongs to its field.
    pub fn sync(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        let e = editor.read(cx);
        if let Some(copy) = &self.copy_input {
            if let Some(Issue::Name(NameIssue::Taken { free })) = &e.issue
                && copy.read(cx).value().as_ref() != free.as_str()
            {
                let free = free.clone();
                copy.update(cx, |input, cx| input.set_value(free, window, cx));
            }
            return;
        }
        if self.input.read(cx).value().as_ref() != e.name {
            let value = e.name.clone();
            self.input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// Two independent input histories keep a copied name out of the source, also after Escape.
    fn field(&self) -> &Entity<MoonInputState> {
        self.copy_input.as_ref().unwrap_or(&self.input)
    }

    /// An interrupted Save As has no record. Only Done or Retry can hand its text to the session.
    fn copy(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Screen>) {
        let e = editor.read(cx);
        let next = session::free_name(e, e.backend.read(cx));
        let copy = cx.new(|cx| MoonInputState::new(window, cx).default_value(next));
        cx.subscribe_in(
            &copy,
            window,
            |state, field, event: &MoonInputEvent, window, cx| {
                if state.strip.copy_input.as_ref() != Some(field) {
                    return;
                }
                match event {
                    MoonInputEvent::Change => {
                        if matches!(state.editor.read(cx).issue, Some(Issue::Name(_))) {
                            state.editor.update(cx, |e, cx| {
                                e.issue = None;
                                cx.notify();
                            });
                        }
                        cx.notify();
                    }
                    MoonInputEvent::PressEnter { .. } => window.blur(),
                    _ => {}
                }
            },
        )
        .detach();
        self.copy_input = Some(copy);
        editor.update(cx, |e, cx| {
            e.issue = None;
            cx.notify();
        });
        self.focus = true;
    }

    /// Discard the unsaved copy label and its failure, retaining the current source identity.
    pub fn close_copy(&mut self, editor: &Entity<Editor>, cx: &mut App) -> bool {
        if self.copy_input.take().is_none() {
            return false;
        }
        self.focus = false;
        editor.update(cx, |e, cx| {
            e.issue = None;
            cx.notify();
        });
        true
    }
}

/// A disabled control cannot mutate the draft even if the click follows an asynchronous save.
#[derive(Clone, Copy)]
enum Action {
    Undo,
    Redo,
    Reset,
    Copy,
    Cancel,
    Save,
    Retry,
}

impl Action {
    /// Use the same write route for Done and Retry, including after a failed Save As.
    fn run(self, state: &mut Screen, window: &mut Window, cx: &mut Context<Screen>) {
        if state.editor.read(cx).saving {
            return;
        }
        state.cancel_gesture(cx);
        if matches!(self, Self::Save | Self::Retry | Self::Copy) && !state.finish_window_field(cx) {
            return;
        }
        match self {
            Self::Undo => state.editor.update(cx, Editor::undo),
            Self::Redo => state.editor.update(cx, Editor::redo),
            Self::Cancel => state.session(window, cx, session::cancel),
            Self::Reset => state.session(window, cx, session::reset),
            Self::Copy => {
                state.strip.copy(&state.editor, window, cx);
                cx.notify();
            }
            Self::Save | Self::Retry => {
                let editor = state.editor.read(cx);
                let editable = state.strip.copy_input.is_some()
                    || session::name_editable(editor, editor.backend.read(cx));
                if editable && state.strip.check(editor, cx).0 {
                    return;
                }
                if let Some(copy) = &state.strip.copy_input {
                    let name = copy.read(cx).value().to_string();
                    state.session(window, cx, move |s, w, cx| session::save_as(s, name, w, cx));
                } else {
                    state.session(window, cx, session::save);
                }
            }
        }
    }
}

/// The carried button and the inspector use the same checked placement operations.
fn bar_refusal(reason: bars::Refusal) -> String {
    match reason {
        bars::Refusal::PlacementLimit => {
            t!("editor.placement_limit", limit = bars::MAX_PLACEMENTS).to_string()
        }
        bars::Refusal::AlwaysVisible | bars::Refusal::Pinned => {
            t!("editor.buttons.required").to_string()
        }
        bars::Refusal::HeaderOrTradingOnly => t!("editor.buttons.rows_only").to_string(),
        bars::Refusal::PanelLimit => t!("editor.limit").to_string(),
        bars::Refusal::SamePlace => String::new(),
        _ => t!("presets.blocked").to_string(),
    }
}

/// Include both sides of a failed fit so users can choose a different target.
pub(super) fn refusal(reason: Refusal) -> String {
    match reason {
        Refusal::Bars(reason) => bar_refusal(reason),
        Refusal::NoRoom {
            need: [w, h],
            have: [a, b],
        } => {
            let need = format!("{w:.0} × {h:.0}");
            let have = format!("{a:.0} × {b:.0}");
            t!("editor.no_room", need = need, have = have).to_string()
        }
        Refusal::SmallestSize => t!("editor.minimum").to_string(),
        Refusal::Limit => t!("editor.limit").to_string(),
        Refusal::WrongMode => t!("presets.mode_changed").to_string(),
        Refusal::Library(reason) => library_reason(reason),
        Refusal::UnknownBlock | Refusal::Invalid => t!("presets.blocked").to_string(),
        Refusal::SamePlace => String::new(),
    }
}

/// The editor and native file picker share the same library admission reasons.
pub(in crate::shell) fn library_reason(issue: LibraryIssue) -> String {
    match issue {
        LibraryIssue::Protected => t!("editor.library_protected"),
        LibraryIssue::Full => t!("editor.library_full"),
        LibraryIssue::Missing => t!("editor.library_missing"),
        LibraryIssue::Invalid => t!("editor.library_invalid"),
    }
    .to_string()
}

/// One transient reason takes precedence over a stale refusal while the user is typing.
fn trouble(e: &Editor, bad: bool, suggestion: Option<String>) -> Option<(String, bool)> {
    if bad || matches!(e.issue, Some(Issue::Name(NameIssue::Invalid))) {
        return Some((
            format!(
                "{} · {}",
                t!("presets.invalid_name"),
                t!("presets.name_rule")
            ),
            false,
        ));
    }
    if let Some(free) = suggestion {
        return Some((
            format!(
                "{} · {}",
                t!("presets.taken"),
                t!("editor.available", name = free)
            ),
            false,
        ));
    }
    Some(match e.issue.as_ref()? {
        Issue::Name(NameIssue::Taken { .. }) => (t!("editor.taken").to_string(), false),
        Issue::Name(NameIssue::Invalid) => return None,
        Issue::Blocked(reason) => (
            format!(
                "{} · {}",
                t!("editor.not_applied"),
                crate::display_text::flatten_lines(reason)
            ),
            true,
        ),
        Issue::Write => (
            format!("{} · {}", t!("presets.write_error"), t!("presets.retry")),
            true,
        ),
        Issue::Refused(why) => (refusal(*why), false),
        Issue::Window(why) => (super::pane::windows::refusal(*why), false),
        Issue::Capture => (t!("editor.windows.capture_error").to_string(), false),
    })
}

/// The measured action widths leave the name the only shrinkable slot on an ordinary row.
fn cost(label: &str, cx: &App) -> f32 {
    design::ui_body_text_width(cx, label, 600.).ceil() + design::ui_value(cx, 24.)
}

/// The name is never replaced by a tooltip-only control. A locked name retains its full tooltip.
fn name(state: &Screen, editable: bool, bad: bool, p: MoonPalette, cx: &App) -> Div {
    let editor = state.editor.read(cx);
    let value = editor.name.clone();
    let mut slot = div()
        .min_w(design::ui_px(cx, 40.))
        .max_w(design::ui_px(cx, 440.))
        .flex_1()
        .overflow_hidden()
        .debug_selector(|| "editor-name".into());
    if editable {
        slot = slot.child(covers::covered_input(
            state.strip.field(),
            MoonInput::new(if state.strip.copy_input.is_some() {
                "editor-copy-name"
            } else {
                "editor-preset-name"
            })
            .state(state.strip.field())
            .size(design::INPUT_SIZE)
            .disabled(editor.saving)
            .placeholder(t!("presets.placeholder").to_string())
            .tone(if bad {
                MoonTone::Negative
            } else {
                MoonTone::Default
            }),
        ));
    } else {
        slot = slot.child(
            div()
                .id("editor-name-label")
                .w_full()
                .truncate()
                .text_size(design::t_body_lg(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .tooltip(text_tooltip(value.clone()))
                .child(value),
        );
    }
    slot
}

/// Use a second control row only after measuring the current translated labels and chip.
pub(super) fn bar(
    screen: &Entity<Screen>,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    if screen.read(cx).strip.focus {
        let input = screen.update(cx, |s, _| {
            s.strip.focus = false;
            s.strip.field().clone()
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        select_input_after_render(&input, window, cx);
    }
    let state = screen.read(cx);
    let e = state.editor.read(cx);
    let backend = e.backend.read(cx);
    let copying = state.strip.copy_input.is_some();
    let editable = copying || session::name_editable(e, backend);
    let reset = session::can_reset(e, backend);
    let (bad, suggestion) = if editable {
        state.strip.check(e, cx)
    } else {
        (false, None)
    };
    let chip = [
        reset.then(|| t!("presets.edited").to_string()),
        (e.mode == PresetMode::Auto).then(|| t!("presets.auto_scope").to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let done = if e.saving {
        t!("editor.saving")
    } else {
        t!("dialogs.done")
    }
    .to_string();
    let labels = [
        t!("presets.reset").to_string(),
        t!("presets.save_as").to_string(),
        t!("presets.cancel").to_string(),
        done,
    ];
    let row = window.viewport_size().width.as_f32() - design::ui_value(cx, 24.);
    let right = labels
        .iter()
        .skip(usize::from(!reset))
        .map(|l| cost(l, cx))
        .sum::<f32>();
    let left = design::ui_caption_text_width(cx, &chip, 500.).ceil() + design::ui_value(cx, 132.);
    let narrow = left + right > row;
    let private = suggestion.is_some() || matches!(e.issue, Some(Issue::Blocked(_)));
    let message = trouble(e, bad, suggestion);
    let retry = t!("editor.retry").to_string();
    let retry_w = if message.as_ref().is_some_and(|(_, retry)| *retry) {
        cost(&retry, cx)
    } else {
        0.
    };
    // Both row gaps and the warning's own padding are outside the measured text.
    let icon_size = design::ui_value(cx, 14.);
    let icon_gap = design::ui_value(cx, 6.);
    let text_room = row - left - right - design::ui_value(cx, 38.) - retry_w - icon_size - icon_gap;
    let extra = message.as_ref().is_some_and(|(reason, _)| {
        narrow || text_room < design::ui_value(cx, 120.) || !fits_message(reason, text_room, cx)
    });
    // At 2x zoom a stacked header and a two-line warning still leave a usable preview.
    // Reclaim the outer padding before taking space from fields or the warning text.
    let compact = narrow && extra;
    let action = |id: &'static str, cmd: Action, enabled: bool, button: MoonButton| {
        let screen = screen.clone();
        div().flex_none().debug_selector(move || id.into()).child(
            button
                .small()
                .rounded(5.)
                .padding_x(6.)
                .disabled(!enabled || e.saving)
                .on_click(move |_, w, cx| screen.update(cx, |s, cx| cmd.run(s, w, cx))),
        )
    };
    let history = |id, cmd, enabled, icon, word: String| {
        action(
            id,
            cmd,
            enabled,
            MoonButton::new(id).ghost().icon(icon).tooltip(word),
        )
    };
    let button = |id, cmd, enabled, text: String| {
        action(
            id,
            cmd,
            enabled,
            MoonButton::new(id)
                .label(text)
                .variant(if matches!(cmd, Action::Save) {
                    MoonButtonVariant::Solid
                } else {
                    MoonButtonVariant::Ghost
                }),
        )
    };
    // This is the one flexible group. A second growing spacer would divide its remaining
    // width in half and the chip and history controls would spill over the refusal.
    let first = h_flex()
        .flex_1()
        .min_w(px(left.min(row)))
        .gap(design::ui_px(cx, 6.))
        .child(name(state, editable, bad, p, cx))
        .when(!chip.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(rgb(p.text_muted))
                    .text_size(design::t_caption(cx))
                    .line_height(design::ui_px(cx, 18.))
                    .debug_selector(|| "editor-chip".into())
                    .child(chip),
            )
        })
        .child(
            div()
                .w(design::ui_px(cx, 1.))
                .h(design::ui_px(cx, 16.))
                .mx(design::ui_px(cx, 5.))
                .bg(rgb(p.border)),
        )
        .child(history(
            "editor-undo",
            Action::Undo,
            e.record.draft.can_undo(),
            "icons/undo-2.svg",
            t!("editor.undo").to_string(),
        ))
        .child(history(
            "editor-redo",
            Action::Redo,
            e.record.draft.can_redo(),
            "icons/redo-2.svg",
            t!("editor.redo").to_string(),
        ));
    let [reset_label, copy, cancel, save] = labels;
    let actions = h_flex()
        .gap(design::ui_px(cx, 6.))
        .flex_none()
        .when(reset, |d| {
            d.child(button("editor-reset", Action::Reset, true, reset_label))
        })
        .child(button("editor-save-as", Action::Copy, !copying, copy))
        .child(button("editor-cancel", Action::Cancel, true, cancel))
        .child(button("editor-done", Action::Save, !bad, save));
    let mut warning = message.map(|(text, again)| {
        let width = if extra {
            row - design::ui_value(cx, 26.) - retry_w - icon_size - icon_gap
        } else {
            text_room
        };
        let lines = message_lines(&text, width, cx);
        h_flex()
            .flex_none()
            .gap(design::ui_px(cx, 6.))
            .max_w_full()
            .child(
                h_flex()
                    .px(design::ui_px(cx, 10.))
                    .py(design::ui_px(cx, if compact { 1. } else { 2. }))
                    .gap(px(icon_gap))
                    .items_center()
                    .rounded(design::ui_px(cx, 5.))
                    .debug_selector(|| "editor-trouble".into())
                    .bg(design::moon_alpha(p.red, 0.12))
                    .text_color(rgb(p.text))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(design::t_caption(cx))
                    .line_height(design::ui_px(cx, 15.))
                    .child(
                        div()
                            .size(px(icon_size))
                            .flex_none()
                            .debug_selector(|| "editor-trouble-icon".into())
                            .child(
                                svg()
                                    .path("icons/triangle-alert.svg")
                                    .size_full()
                                    .text_color(rgb(design::danger_color(p))),
                            ),
                    )
                    .child(covers::covered_if(
                        private,
                        v_flex()
                            .debug_selector(|| "editor-trouble-text".into())
                            .children(
                                lines
                                    .into_iter()
                                    .map(|(line, _)| div().whitespace_nowrap().child(line)),
                            ),
                    )),
            )
            .when(again, |d| {
                d.child(button("editor-retry", Action::Retry, !bad, retry))
            })
    });
    let mut body = v_flex()
        .w_full()
        .flex_none()
        .px(design::ui_px(cx, 12.))
        .py(design::ui_px(cx, if narrow && !compact { 3. } else { 0. }))
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .bg(design::moon_alpha(p.accent, p.accent_tint_a))
        .border_t(design::ui_px(cx, 2.))
        .border_color(rgb(p.accent));
    if narrow {
        body = body
            .child(h_flex().h(design::ui_px(cx, 28.)).w_full().child(first))
            .child(
                h_flex()
                    .w_full()
                    .h(design::ui_px(cx, 28.))
                    .justify_end()
                    .child(actions),
            );
    } else {
        body = body.child(
            h_flex()
                .w_full()
                .gap(design::ui_px(cx, 6.))
                .h(design::ui_px(cx, 37.))
                .child(first)
                .when(!extra, |d| d.children(warning.take()))
                .child(actions),
        );
    }
    div()
        .w_full()
        .flex_none()
        .bg(rgb(p.panel_high))
        .border_b(design::ui_px(cx, 1.))
        .border_color(rgb(p.border))
        .debug_selector(|| "editor-strip".into())
        .child(body.children(warning))
}

/// Wrap with the same metrics as the visible text, including languages without spaces.
fn message_lines(text: &str, width: f32, cx: &App) -> Vec<(String, f32)> {
    design::wrap_text(text, width.max(1.), 2, |line| {
        design::ui_caption_text_width(cx, line, 500.)
    })
}

/// Prefer a dedicated warning row to losing the end of the reason.
fn fits_message(text: &str, width: f32, cx: &App) -> bool {
    message_lines(text, width, cx)
        .last()
        .is_some_and(|(line, _)| !line.ends_with('…'))
}
