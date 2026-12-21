//! Mode-scoped workspace catalogue, native file dialogs and reversible picker actions.

use crate::{
    Backend, design,
    presets::builtin,
    shell::{
        Shell,
        presets::{PresetRefusal, factory, sections::manual_dock},
    },
};
use gpui::{prelude::FluentBuilder, *};
use moon_core::config::{
    paths,
    presets::{
        MINE_AUTO, MINE_MANUAL, Preset, PresetError, PresetId, PresetMode, PresetName, PresetState,
        PresetTopology, mode_default, user,
    },
};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInput, MoonInputState, MoonPalette, h_flex, rgba_from,
    v_flex,
};
use rust_i18n::t;
use std::{rc::Rc, time::Duration};

/// The timer owns exactly one undo opportunity in this window.
enum Undo {
    Reset(u64),
    Delete(Box<user::Removed>, bool),
}

/// Import, version and write errors stay in the popup for the next attempt.
#[derive(Clone, Copy)]
pub(super) enum Problem {
    Unavailable(PresetRefusal),
    File,
    Version,
    Write,
    Name,
}

impl Problem {
    /// Keep a one-line reason below the same short title used for other picker errors.
    fn message(self) -> (String, String) {
        let (title, details) = match self {
            Problem::Unavailable(reason) => {
                let details = match reason {
                    PresetRefusal::ReadOnly => t!("presets.read_only"),
                    PresetRefusal::MissingGroup => t!("presets.missing_group"),
                    PresetRefusal::ModeChanged => t!("presets.mode_changed"),
                    PresetRefusal::OrderEdit => t!("presets.finish_edit"),
                };
                (t!("presets.blocked"), details)
            }
            Problem::Version => (t!("presets.future"), t!("presets.update")),
            Problem::File => (t!("presets.corrupt"), t!("presets.damaged")),
            Problem::Write => (t!("presets.write_error"), t!("presets.retry")),
            Problem::Name => (t!("presets.invalid_name"), t!("presets.name_rule")),
        };
        (title.to_string(), details.to_string())
    }
}

/// Keep ordinary undo silent and report the exact name when a collision changed it.
fn restore_notice(
    original: &PresetName,
    restored: &PresetName,
    switch_failed: bool,
) -> Option<String> {
    if switch_failed {
        Some(t!("presets.restored_only", name = label(restored)).to_string())
    } else if original != restored {
        Some(t!("presets.restored_as", name = label(restored)).to_string())
    } else {
        None
    }
}

/// A rendered row keeps its catalogue identity even if a layout event drops its cached label.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowKey {
    revision: u64,
    mode: PresetMode,
    blocked: bool,
}

impl RowKey {
    /// Only selections rely on a catalogue entry. Editor actions survive a sibling's changes.
    fn accepts(self, action: &Action, mode: PresetMode, revision: u64) -> bool {
        self.mode == mode && (!matches!(action, Action::Select(_)) || self.revision == revision)
    }
}

/// Editing and notification state is local even when the Auto selection is shared.
#[derive(Default)]
pub(in crate::shell) struct Picker {
    editor: Option<Entity<MoonInputState>>,
    error: Option<Problem>,
    message: Option<String>,
    undo: Option<Undo>,
    timer: Option<Task<()>>,
    info: Option<String>,
    info_timer: Option<Task<()>>,
    cached: Option<(RowKey, Vec<Row>)>,
}

impl Picker {
    /// A miss requires a new live snapshot before exposing the edited marker and Reset.
    fn rows_for(&self, key: RowKey) -> Option<&[Row]> {
        self.cached
            .as_ref()
            .filter(|(old, _)| *old == key)
            .map(|(_, rows)| rows.as_slice())
    }

    /// Return whether visible rows need repainting before the next persisted revision.
    pub(in crate::shell) fn invalidate(&mut self) -> bool {
        self.cached.take().is_some()
    }

    /// An outside click cancels the draft without touching the live settings.
    pub(in crate::shell) fn close_editor(&mut self) {
        self.invalidate();
        self.editor = None;
        self.error = None;
    }
}

/// The personal snapshot only exists for established groups.
fn mine(mode: PresetMode) -> PresetId {
    PresetId::from(match mode {
        PresetMode::Manual => MINE_MANUAL,
        PresetMode::Auto => MINE_AUTO,
    })
}

/// Only bundled keys are translated. User labels are always literal.
fn label(name: &PresetName) -> String {
    match name {
        PresetName::Key(key) => t!(key.as_str()).to_string(),
        PresetName::Text(name) => name.clone(),
    }
}

/// Resolve the header label without capturing any live section on a closed popup.
pub(crate) fn active_name(b: &Backend, group: &str) -> String {
    let mode = b.workspace_mode(group).into();
    let id = b.presets.active(group, mode);
    if id == mine(mode) {
        return t!("presets.name.mine").to_string();
    }
    crate::shell::presets::definition(&b.presets, mode, &id)
        .map(|p| label(&p.name))
        .unwrap_or_else(|| t!("presets.title").to_string())
}

/// One aligned row of the picker.
pub(super) struct Row {
    pub id: PresetId,
    pub name: String,
    pub description: String,
    pub active: bool,
    pub edited: bool,
    pub own: bool,
}

/// Display the current mode's built-ins, optional upgrade snapshot and local definitions.
pub(super) fn rows(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
    extent: [f32; 2],
    detached: &[String],
) -> Vec<Row> {
    let active = state.active(group, mode);
    let mut list = Vec::new();
    let mut append = |id: &PresetId, name: String, description: String, own: bool| {
        list.push(Row {
            id: id.clone(),
            name,
            description,
            active: id == &active,
            edited: state.edited_with(
                group,
                id,
                |id| factory(mode, id),
                |key, value| {
                    if matches!(key, "manual_dock" | "auto_dock") {
                        crate::shell::presets::topology::effective(
                            value,
                            extent,
                            detached,
                            mode == PresetMode::Auto,
                        );
                    }
                },
            ),
            own,
        });
    };
    for p in builtin::BUILTINS.iter().filter(|p| p.mode == mode) {
        append(&p.id, label(&p.name), label(&p.description), false);
    }
    let personal = mine(mode);
    if active == personal
        || state
            .baselines
            .get(group)
            .is_some_and(|items| items.contains_key(&personal))
    {
        append(
            &personal,
            t!("presets.name.mine").to_string(),
            t!("presets.description.mine").to_string(),
            false,
        );
    }
    for p in state.users.iter().filter(|p| p.mode == mode) {
        let description = if state.imported.contains(&p.id) {
            t!("presets.from_file")
        } else {
            t!("presets.own")
        };
        append(&p.id, label(&p.name), description.to_string(), true);
    }
    list
}

/// A single dispatch point keeps click and keyboard activation identical.
pub(super) enum Action {
    Select(PresetId),
    Delete(PresetId),
    Reset(PresetId),
    SaveAs,
    Save,
    Cancel,
    Import,
    Export,
}

type Dispatch = Rc<dyn Fn(Action, &mut Window, &mut App)>;

/// Soft actions share the mockup's padding and radius with the primary save button.
fn button(
    id: &'static str,
    text: String,
    action: fn() -> Action,
    dispatch: &Dispatch,
    blocked: bool,
) -> AnyElement {
    let send = dispatch.clone();
    div()
        .flex_none()
        .debug_selector(move || id.into())
        .child(
            MoonButton::new(id)
                .disabled(blocked)
                .label(text)
                .variant(if id == "preset-save" {
                    MoonButtonVariant::Solid
                } else {
                    MoonButtonVariant::Soft
                })
                .rounded(5.)
                .padding_x(12.)
                .on_click(move |_, window, cx| send(action(), window, cx))
                .render(),
        )
        .into_any_element()
}

/// Share the exact list, inline editor and action geometry with the GPUI layout probe.
pub(super) fn catalogue(
    list: &[Row],
    editor: Option<&Entity<MoonInputState>>,
    error: Option<Problem>,
    dispatch: Dispatch,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let blocked = matches!(error, Some(Problem::Unavailable(PresetRefusal::OrderEdit)));
    let stacked = width < design::font_w(cx, 360.);
    let mut group = v_flex()
        .when(blocked, |g| g.opacity(0.55))
        .flex_none()
        .w_full()
        .border_1()
        .border_color(rgb(p.border))
        .rounded(design::ui_px(cx, 6.))
        .overflow_hidden();
    for (index, row) in list.iter().enumerate() {
        let select = dispatch.clone();
        let key_select = dispatch.clone();
        let id = row.id.clone();
        let key_id = id.clone();
        let delete_id = id.clone();
        let delete = dispatch.clone();
        let color = if row.active { p.accent } else { p.text_muted };
        let dot = div()
            .flex_none()
            .size(design::ui_px(cx, 12.))
            .rounded_full()
            .border_1()
            .border_color(rgb(color))
            .flex()
            .items_center()
            .justify_center()
            .when(row.active, |dot| {
                dot.child(
                    div()
                        .size(design::ui_px(cx, 6.))
                        .rounded_full()
                        .bg(rgb(p.accent)),
                )
            });
        let entry = h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap(design::ui_px(cx, 10.))
            .debug_selector(move || format!("preset-row-{index}"))
            .px(design::ui_px(cx, 10.))
            .py(design::ui_px(cx, 6.))
            .when(index > 0, |el| el.border_t_1().border_color(rgb(p.border)))
            .when(row.active, |el| el.bg(rgba_from(p.accent, 0.12)))
            .child(
                h_flex()
                    .id(("preset-select", index))
                    .tab_index(0)
                    .when(!blocked, |el| el.cursor_pointer())
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(design::ui_px(cx, 10.))
                    .text_size(design::t_body_lg(cx))
                    .hover(|s| s.text_color(rgb(p.accent)))
                    .focus(|s| s.text_color(rgb(p.accent)))
                    .tooltip(crate::panels::common::text_tooltip(format!(
                        "{} — {}",
                        row.name, row.description
                    )))
                    .on_click(move |_, window, cx| select(Action::Select(id.clone()), window, cx))
                    .on_key_down(move |e, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            key_select(Action::Select(key_id.clone()), window, cx)
                        }
                    })
                    .child(dot)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .when(stacked, |el| el.flex_col().items_start())
                            .when(!stacked, |el| el.items_center().gap(design::ui_px(cx, 10.)))
                            .child(
                                div()
                                    .debug_selector(move || format!("preset-name-{index}"))
                                    .when(stacked, |el| el.w_full())
                                    .when(!stacked, |el| el.w(relative(0.28)))
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row.name.clone()),
                            )
                            .child(
                                div()
                                    .debug_selector(move || format!("preset-description-{index}"))
                                    .when(stacked, |el| el.w_full())
                                    .when(!stacked, |el| el.flex_1())
                                    .min_w_0()
                                    .text_color(rgb(p.text_muted))
                                    .child(row.description.clone()),
                            )
                            .when(!stacked || row.edited, |el| {
                                el.child(
                                    div()
                                        .when(!stacked, |el| {
                                            el.w(design::font_w_px(cx, 78.)).text_right()
                                        })
                                        .text_color(rgb(p.text_muted))
                                        .when(row.edited, |el| {
                                            el.child(t!("presets.edited").to_string())
                                        }),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .size(design::ui_px(cx, 20.))
                    .when(row.own, |el| {
                        el.child(
                            MoonButton::new(("preset-delete", index))
                                .disabled(blocked)
                                .icon("icons/close.svg")
                                .ghost()
                                .xsmall()
                                .tooltip(t!("presets.delete").to_string())
                                .on_click(move |_, window, cx| {
                                    delete(Action::Delete(delete_id.clone()), window, cx)
                                })
                                .render(),
                        )
                    }),
            );
        group = group.child(entry);
    }
    if let Some(editor) = editor {
        group = group.child(
            h_flex()
                .flex_wrap()
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 6.))
                .border_t_1()
                .border_color(rgb(p.border))
                .px(design::ui_px(cx, 10.))
                .py(design::ui_px(cx, 6.))
                .child(
                    div()
                        .when(width < 350., |el| el.w_full().flex_none())
                        .when(width >= 350., |el| el.flex_1())
                        .min_w_0()
                        .rounded(design::ui_px(cx, 5.))
                        .border_1()
                        .border_color(rgb(p.accent))
                        .child(
                            MoonInput::new("preset-name")
                                .state(editor)
                                .placeholder(t!("presets.placeholder").to_string())
                                .size(design::INPUT_SIZE),
                        ),
                )
                .child(button(
                    "preset-save",
                    t!("presets.save").to_string(),
                    || Action::Save,
                    &dispatch,
                    blocked,
                ))
                .child(button(
                    "preset-cancel",
                    t!("presets.cancel").to_string(),
                    || Action::Cancel,
                    &dispatch,
                    false,
                )),
        );
    }
    let mut actions = h_flex()
        .flex_none()
        .w_full()
        .justify_end()
        .flex_wrap()
        .gap(design::ui_px(cx, 6.))
        .child(button(
            "preset-import",
            t!("presets.import").to_string(),
            || Action::Import,
            &dispatch,
            false,
        ))
        .child(button(
            "preset-export",
            t!("presets.export").to_string(),
            || Action::Export,
            &dispatch,
            blocked,
        ));
    if let Some(current) = list.iter().find(|r| r.active && r.edited) {
        let id = current.id.clone();
        let send = dispatch.clone();
        let caption = t!("presets.reset", name = current.name.clone()).to_string();
        let (fitted, _) = design::fit_text(
            &caption,
            (width - design::ui_value(cx, 42.)).max(0.),
            |text| design::ui_text_width(cx, text, design::BODY_TEXT, 600., false),
        );
        actions = actions.child(
            div()
                .flex_none()
                .debug_selector(|| "preset-reset".into())
                .child(
                    MoonButton::new("preset-reset")
                        .label(fitted)
                        .disabled(blocked)
                        .variant(MoonButtonVariant::Soft)
                        .rounded(5.)
                        .padding_x(12.)
                        .tooltip(caption)
                        .on_click(move |_, w, c| send(Action::Reset(id.clone()), w, c))
                        .render(),
                ),
        );
    }
    actions = actions.child(button(
        "preset-save-as",
        t!("presets.save_as").to_string(),
        || Action::SaveAs,
        &dispatch,
        blocked,
    ));
    v_flex()
        .w_full()
        .flex_none()
        .gap(design::ui_px(cx, 8.))
        .font_family(design::ui_font())
        .text_color(rgb(p.text))
        .child(group)
        .when_some(error, |el, error| {
            let (title, details) = error.message();
            el.child(
                h_flex()
                    .items_start()
                    .gap(design::ui_px(cx, 8.))
                    .w_full()
                    .flex_none()
                    .border_1()
                    .border_color(rgb(p.red))
                    .rounded(design::ui_px(cx, 6.))
                    .bg(rgba_from(p.red, 0.12))
                    .px(design::ui_px(cx, 10.))
                    .py(design::ui_px(cx, 6.))
                    .child(
                        svg()
                            .path("icons/triangle-alert.svg")
                            .size(design::ui_px(cx, 14.))
                            .text_color(rgb(p.red)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(p.red))
                                    .child(title),
                            )
                            .child(div().truncate().child(details)),
                    ),
            )
        })
        .child(actions)
        .into_any_element()
}

/// Show unsupported panels and chart kinds in one notice without applying an imported file.
fn skipped(preset: &Preset) -> Vec<String> {
    let auto = preset.mode == PresetMode::Auto;
    let mut skipped = preset
        .sections
        .get(if auto { "auto_dock" } else { "manual_dock" })
        .and_then(|v| serde_json::from_value::<PresetTopology>(v.clone()).ok())
        .map(|mut tree| manual_dock::available(&mut tree, &[], auto).skipped)
        .unwrap_or_default();
    if let Some(value) = preset.sections.get("chart_tabs")
        && let Ok((_, names)) = moon_core::config::presets::sections::chart_tabs::split(value)
    {
        skipped.extend(names);
    }
    skipped.sort();
    skipped.dedup();
    skipped
}

impl Shell {
    /// Capture into a disposable state for the edited marker. Rendering never consumes a crash guard.
    pub(super) fn preset_picker(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, String) {
        let mode = self.applied_workspace_mode.into();
        let revision = self.backend.read(cx).presets.revision;
        let blocked = self.preset_blocked(mode, cx);
        let key = RowKey {
            revision,
            mode,
            blocked,
        };
        if self.picker.rows_for(key).is_none() {
            // The first measured snapshot also finalizes the personal dock's coordinates.
            let snapshot = self.preset_snapshot(window, cx);
            let mut state = self.backend.read(cx).presets.clone();
            let active = state.active(&self.group, mode);
            if let Some(snapshot) = snapshot {
                state.remember(&self.group, &active, snapshot);
            }
            let mut size = self.dock_extent.get();
            if size.width <= px(0.) || size.height <= px(0.) {
                size = window.viewport_size();
            }
            let detached = self
                .backend
                .read(cx)
                .detached_panel_windows
                .keys()
                .filter(|(owner, _)| owner == &self.group)
                .map(|(_, name)| name.clone())
                .collect::<Vec<_>>();
            let list = rows(
                &state,
                &self.group,
                mode,
                [size.width.into(), size.height.into()],
                &detached,
            );
            self.picker.cached = Some((key, list));
        }
        let list = self.picker.rows_for(key).unwrap_or_default();
        let name = active_name(self.backend.read(cx), &self.group);
        let shell = cx.entity().downgrade();
        let send = Rc::new(move |action, w: &mut Window, c: &mut App| {
            let _ = shell.update(c, |this, cx| {
                if key.accepts(
                    &action,
                    this.applied_workspace_mode.into(),
                    this.backend.read(cx).presets.revision,
                ) {
                    this.preset_action(action, w, cx);
                } else {
                    cx.notify();
                }
            });
        });
        (
            catalogue(
                list,
                self.picker.editor.as_ref(),
                if blocked {
                    Some(Problem::Unavailable(PresetRefusal::OrderEdit))
                } else {
                    self.picker.error.filter(|error| {
                        !matches!(error, Problem::Unavailable(PresetRefusal::OrderEdit))
                    })
                },
                send,
                super::popup_width(window.viewport_size().width.into(), cx) - 26.,
                p,
                cx,
            ),
            name,
        )
    }

    /// Recheck live ownership and order guards before dispatching a validated action.
    fn preset_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        if !b.presets_writable
            || !b.persist_allowed
            || b.workspace_mode(&self.group) != self.applied_workspace_mode
        {
            self.picker.error = Some(Problem::Write);
            cx.notify();
            return;
        }
        let mode = self.applied_workspace_mode.into();
        let active = b.presets.active(&self.group, mode);
        let name = active_name(b, &self.group);
        self.picker.error = None;
        if !matches!(action, Action::Cancel | Action::Import) && self.preset_blocked(mode, cx) {
            self.picker.error = Some(Problem::Unavailable(PresetRefusal::OrderEdit));
            self.picker.invalidate();
            cx.notify();
            return;
        }
        match action {
            Action::Select(id) => {
                if self.switch_preset(mode, &id, window, cx) {
                    self.picker.close_editor();
                }
            }
            Action::SaveAs => {
                let editor = cx.new(|cx| MoonInputState::new(window, cx));
                window.focus(&editor.read(cx).focus_handle(cx), cx);
                self.picker.editor = Some(editor);
            }
            Action::Cancel => self.picker.close_editor(),
            Action::Save => {
                let Some(input) = &self.picker.editor else {
                    return;
                };
                let typed = input.read(cx).value().to_string();
                let Some(fields) = self.preset_snapshot(window, cx) else {
                    return;
                };
                match user::snapshot(&typed, mode, fields) {
                    Ok(preset) => self.register_preset(preset, false, window, cx),
                    Err(_) => self.picker.error = Some(Problem::Name),
                }
            }
            Action::Delete(id) => {
                let Some(preset) = b
                    .presets
                    .users
                    .iter()
                    .find(|p| p.id == id && p.mode == mode)
                else {
                    return;
                };
                let deleted = label(&preset.name);
                let was_active = active == id;
                let result = if was_active {
                    self.transition(mode, &mode_default(mode), true, window, cx)
                        .and_then(|removed| {
                            removed.ok_or_else(|| PresetError::Malformed("missing deletion".into()))
                        })
                } else {
                    self.backend.update(cx, |b, app| {
                        let removed = b.presets.remove_user(&paths::user_presets_dir(), &id)?;
                        b.presets_dirty = true;
                        app.notify();
                        Ok::<_, PresetError>(removed)
                    })
                };
                match result {
                    Ok(removed) => {
                        let text = if was_active {
                            let fallback = active_name(self.backend.read(cx), &self.group);
                            t!("presets.returned", name = deleted, fallback = fallback).to_string()
                        } else {
                            t!("presets.deleted", name = deleted).to_string()
                        };
                        self.show_notice(
                            text,
                            Some(Undo::Delete(Box::new(removed), was_active)),
                            cx,
                        );
                    }
                    Err(_) => {
                        self.picker.error = Some(Problem::Write);
                    }
                }
            }
            Action::Reset(id) => {
                if active == id && self.reset_preset(mode, &id, window, cx) {
                    let generation = self.backend.read(cx).presets.reset_generation;
                    self.show_notice(
                        t!("presets.reset_done", name = name).to_string(),
                        Some(Undo::Reset(generation)),
                        cx,
                    );
                }
            }
            Action::Import => self.import_preset(window, cx),
            Action::Export => {
                if let Some(fields) = self.preset_snapshot(window, cx) {
                    if let Ok(preset) = user::snapshot(&name, mode, fields) {
                        self.export_preset(preset, window, cx);
                    } else {
                        self.picker.error = Some(Problem::Write);
                    }
                }
            }
        }
        cx.notify();
    }

    /// An import only grows the catalogue. Save-as also selects the newly captured definition.
    fn register_preset(
        &mut self,
        preset: Preset,
        imported: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = preset.mode;
        let unavailable = if imported {
            skipped(&preset)
        } else {
            Vec::new()
        };
        let result = self.backend.update(cx, |b, app| {
            if !b.presets_writable || !b.persist_allowed {
                return None;
            }
            let mut reserved = builtin::BUILTINS
                .iter()
                .filter(|p| p.mode == mode)
                .map(|p| label(&p.name))
                .collect::<Vec<_>>();
            if b.presets
                .baselines
                .values()
                .any(|items| items.contains_key(&mine(mode)))
            {
                reserved.push(t!("presets.name.mine").to_string());
            }
            let id = b
                .presets
                .add_user(&paths::user_presets_dir(), preset, &reserved, imported)
                .ok()?;
            b.presets_dirty = true;
            app.notify();
            Some(id)
        });
        let Some(id) = result else {
            self.picker.error = Some(Problem::Write);
            cx.notify();
            return;
        };
        self.picker.close_editor();
        if imported {
            let Some(preset) = self
                .backend
                .read(cx)
                .presets
                .users
                .iter()
                .find(|p| p.id == id)
            else {
                return;
            };
            let text = if unavailable.is_empty() {
                let mode = match mode {
                    PresetMode::Manual => "MANUAL",
                    PresetMode::Auto => "AUTO",
                };
                t!("presets.added", name = label(&preset.name), mode = mode).to_string()
            } else {
                t!("presets.skipped", names = unavailable.join(", ")).to_string()
            };
            self.picker_notice(text, cx);
        } else if let Err(reason) = self.adopt_copy(mode, &id, window, cx) {
            self.picker.error = Some(Problem::Unavailable(reason));
        }

        cx.notify();
    }

    /// The native dialog and bounded read finish before any live store is borrowed for mutation.
    fn import_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("presets.import").to_string().into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = match selection.await {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    cx.background_spawn(async move { user::read(&path) }).await
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => Err(PresetError::Malformed(err.to_string())),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.set_lite_settings_open(true, window, cx);
                match result {
                    Ok(preset) => this.register_preset(preset, true, window, cx),
                    Err(PresetError::UnsupportedFormat(version))
                        if version > moon_core::config::presets::PRESET_FORMAT_VERSION =>
                    {
                        this.picker.error = Some(Problem::Version)
                    }
                    Err(_) => this.picker.error = Some(Problem::File),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Export the snapshot taken at click time even if a different preset is selected later.
    fn export_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        let home = paths::preset_export_home().unwrap_or_default();
        let destination = cx.prompt_for_new_path(&home, Some("preset.json"));
        cx.spawn_in(window, async move |view, cx| {
            let failed = match destination.await {
                Ok(Ok(Some(path))) => cx
                    .background_spawn(async move { user::export(&path, &preset) })
                    .await
                    .is_err(),
                Ok(Err(_)) => true,
                _ => false,
            };
            if failed {
                let _ = view.update_in(cx, |this, w, cx| {
                    this.set_lite_settings_open(true, w, cx);
                    this.picker.error = Some(Problem::Write);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Share the same notification surface for partial apply and import.
    pub(in crate::shell) fn picker_notice(&mut self, text: String, cx: &mut Context<Self>) {
        // Keep the original Undo action and deadline when a file arrives during its lifetime.
        self.lite_settings_open = false;
        self.picker.close_editor();
        self.picker.info = Some(text);
        self.picker.info_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.picker.info = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Replacing the task cancels the previous expiry so an older message cannot dismiss a new one.
    fn show_notice(&mut self, text: String, undo: Option<Undo>, cx: &mut Context<Self>) {
        self.lite_settings_open = false;
        self.picker.close_editor();
        self.picker.message = Some(text);
        self.picker.undo = undo;
        self.picker.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.picker.message = None;
                this.picker.undo = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A later selection or changed mode wins over the previous delete's fallback.
    fn undo_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.picker.undo.take() else {
            return;
        };
        if self.preset_blocked(self.applied_workspace_mode.into(), cx) {
            self.picker.undo = Some(undo);
            self.picker_notice(t!("presets.finish_edit").to_string(), cx);
            return;
        }
        let done = match &undo {
            Undo::Reset(generation) => self.undo_preset_reset(*generation, window, cx),
            Undo::Delete(removed, selected) => {
                let mode = removed.preset.mode;
                let b = self.backend.read(cx);
                let switch = *selected
                    && PresetMode::from(self.applied_workspace_mode) == mode
                    && b.presets.active(&self.group, mode) == mode_default(mode);

                let restored = self.backend.update(cx, |b, app| {
                    if !b.presets_writable || !b.persist_allowed {
                        return None;
                    }
                    let name = b
                        .presets
                        .restore_user(&paths::user_presets_dir(), removed)
                        .ok()?;
                    b.presets_dirty = true;
                    app.notify();
                    Some(name)
                });
                if let Some(name) = &restored {
                    let failed =
                        switch && !self.switch_preset(mode, &removed.preset.id, window, cx);
                    if let Some(text) = restore_notice(&removed.preset.name, name, failed) {
                        self.picker_notice(text, cx);
                    }
                }
                restored.is_some()
            }
        };
        if done {
            self.picker.message = None;
        } else if matches!(undo, Undo::Delete(..)) {
            self.picker.undo = Some(undo);
            self.picker_notice(t!("presets.write_error").to_string(), cx);
        } else {
            self.picker.message = None;
        }
        cx.notify();
    }

    /// Bottom-left overlay independent of the popup's scroll position.
    pub(in crate::shell) fn preset_toast(
        &self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let undo_valid = match &self.picker.undo {
            Some(Undo::Reset(generation)) => self
                .backend
                .read(cx)
                .presets
                .undo
                .as_ref()
                .is_some_and(|u| u.generation == *generation && u.group == self.group),
            Some(Undo::Delete(..)) => true,
            None => false,
        };
        let message = self.picker.message.as_ref().filter(|_| undo_valid);
        if message.is_none() && self.picker.info.is_none() {
            return None;
        }
        let undo = div()
            .id("preset-undo")
            .tab_index(0)
            .cursor_pointer()
            .flex_none()
            .underline()
            .font_weight(FontWeight::BOLD)
            .child(t!("presets.undo").to_string())
            .on_click(cx.listener(|this, _, w, cx| this.undo_picker(w, cx)))
            .into_any_element();
        Some(notices(
            self.picker.info.as_deref(),
            message.map(|text| (text.as_str(), undo)),
            p,
            cx,
        ))
    }
}

/// Constrain both messages to one line each. The tooltip keeps the full name, suffix and mode.
pub(super) fn notices(
    info: Option<&str>,
    action: Option<(&str, AnyElement)>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let line = |id: &'static str, text: &str| {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        h_flex()
            .id(id)
            .occlude()
            .max_w_full()
            .rounded(design::ui_px(cx, 6.))
            .bg(rgb(p.text))
            .text_color(rgb(p.panel))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .px(design::ui_px(cx, 10.))
            .py(design::ui_px(cx, 6.))
            .gap(design::ui_px(cx, 10.))
            .tooltip(crate::panels::common::text_tooltip(text.clone()))
            .child(div().min_w_0().truncate().child(text))
    };
    v_flex()
        .absolute()
        .left(px(12.))
        .bottom(px(12.))
        .right(px(12.))
        .items_start()
        .gap(px(4.))
        .when_some(info, |el, text| el.child(line("preset-info", text)))
        .when_some(action, |el, (text, undo)| {
            el.child(line("preset-notice", text).child(undo))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests;
