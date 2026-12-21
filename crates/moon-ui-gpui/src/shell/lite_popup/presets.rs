//! Mode-scoped workspace catalogue, native file dialogs and reversible picker actions.

use crate::{
    Backend, design,
    presets::builtin,
    shell::{
        Shell,
        presets::{factory, sections::manual_dock},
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
    File,
    Version,
    Write,
    Name,
}

/// Editing and notification state is local even when the Auto selection is shared.
#[derive(Default)]
pub(in crate::shell) struct Picker {
    editor: Option<Entity<MoonInputState>>,
    error: Option<Problem>,
    message: Option<String>,
    undo: Option<Undo>,
    timer: Option<Task<()>>,
}

impl Picker {
    /// An outside click cancels the draft without touching the live settings.
    pub(in crate::shell) fn close_editor(&mut self) {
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

/// Resolve the eye tooltip without capturing any live section on a closed popup.
pub(crate) fn active_name(b: &Backend, group: &str) -> String {
    let mode = b.workspace_mode(group).into();
    let id = b.presets.active(group, mode);
    if id == mine(mode) {
        return t!("presets.name.mine").to_string();
    }
    builtin::find(mode, &id)
        .or_else(|| {
            b.presets
                .users
                .iter()
                .find(|p| p.id == id && p.mode == mode)
        })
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
fn rows(state: &PresetState, group: &str, mode: PresetMode) -> Vec<Row> {
    let active = state.active(group, mode);
    let mut list = Vec::new();
    let mut append = |id: &PresetId, name: String, description: String, own: bool| {
        list.push(Row {
            id: id.clone(),
            name,
            description,
            active: id == &active,
            edited: state.is_edited(group, id, |id| factory(mode, id)),
            own,
        });
    };
    for p in builtin::BUILTINS.iter().filter(|p| p.mode == mode) {
        append(&p.id, label(&p.name), label(&p.description), false);
    }
    let personal = mine(mode);
    if state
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
) -> AnyElement {
    let send = dispatch.clone();
    div()
        .flex_none()
        .debug_selector(move || id.into())
        .child(
            MoonButton::new(id)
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
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let mut group = v_flex()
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
                    .cursor_pointer()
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
                        div()
                            .w(relative(0.28))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(p.text_muted))
                            .child(row.description.clone()),
                    )
                    .child(
                        div()
                            .w(design::font_w_px(cx, 78.))
                            .truncate()
                            .text_right()
                            .text_color(rgb(p.text_muted))
                            .when(row.edited, |el| el.child(t!("presets.edited").to_string())),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .size(design::ui_px(cx, 20.))
                    .when(row.own, |el| {
                        el.child(
                            MoonButton::new(("preset-delete", index))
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
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 6.))
                .border_t_1()
                .border_color(rgb(p.border))
                .px(design::ui_px(cx, 10.))
                .py(design::ui_px(cx, 6.))
                .child(
                    div()
                        .flex_1()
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
                ))
                .child(button(
                    "preset-cancel",
                    t!("presets.cancel").to_string(),
                    || Action::Cancel,
                    &dispatch,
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
        ))
        .child(button(
            "preset-export",
            t!("presets.export").to_string(),
            || Action::Export,
            &dispatch,
        ));
    if let Some(current) = list.iter().find(|r| r.active && r.edited) {
        let id = current.id.clone();
        let send = dispatch.clone();
        let mut name = current.name.chars().take(18).collect::<String>();
        if name != current.name {
            name.push('…');
        }
        actions = actions.child(
            div()
                .flex_none()
                .debug_selector(|| "preset-reset".into())
                .child(
                    MoonButton::new("preset-reset")
                        .label(t!("presets.reset", name = name).to_string())
                        .variant(MoonButtonVariant::Soft)
                        .rounded(5.)
                        .padding_x(12.)
                        .tooltip(current.name.clone())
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
    ));
    v_flex()
        .w_full()
        .flex_none()
        .gap(design::ui_px(cx, 8.))
        .font_family(design::ui_font())
        .text_color(rgb(p.text))
        .child(group)
        .when_some(error, |el, error| {
            let (title, details) = match error {
                Problem::Version => (t!("presets.future"), t!("presets.update")),
                Problem::File => (t!("presets.corrupt"), t!("presets.damaged")),
                Problem::Write => (t!("presets.write_error"), t!("presets.retry")),
                Problem::Name => (t!("presets.invalid_name"), t!("presets.name_rule")),
            };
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
                                    .child(title.to_string()),
                            )
                            .child(div().truncate().child(details.to_string())),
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
        let mut state = self.backend.read(cx).presets.clone();
        let active = state.active(&self.group, mode);
        if let Some(snapshot) = self.preset_snapshot(window, cx) {
            state.remember(&self.group, &active, snapshot);
        }
        let list = rows(&state, &self.group, mode);
        let name = active_name(self.backend.read(cx), &self.group);
        let shell = cx.entity().downgrade();
        let send = Rc::new(move |action, w: &mut Window, c: &mut App| {
            let _ = shell.update(c, |this, cx| {
                if PresetMode::from(this.applied_workspace_mode) == mode {
                    this.preset_action(action, w, cx);
                }
            });
        });
        (
            catalogue(
                &list,
                self.picker.editor.as_ref(),
                self.picker.error,
                send,
                p,
                cx,
            ),
            name,
        )
    }

    /// Enforce current ownership and serialize every selection through the existing guarded methods.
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
        match action {
            Action::Select(id) => {
                if rows(&b.presets, &self.group, mode)
                    .iter()
                    .any(|r| r.id == id)
                    && self.switch_preset(mode, &id, window, cx)
                {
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
                if was_active && !self.switch_preset(mode, &mode_default(mode), window, cx) {
                    return;
                }
                let result = self.backend.update(cx, |b, app| {
                    let removed = b.presets.remove_user(&paths::user_presets_dir(), &id)?;
                    b.presets_dirty = true;
                    app.notify();
                    Ok::<_, PresetError>(removed)
                });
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
                        if was_active {
                            self.switch_preset(mode, &id, window, cx);
                        }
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
            let reserved = rows(&b.presets, &self.group, mode)
                .into_iter()
                .filter(|r| !r.own)
                .map(|r| r.name)
                .collect::<Vec<_>>();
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
        } else {
            self.switch_preset(mode, &id, window, cx);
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
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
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
        self.show_notice(text, None, cx);
    }

    /// Replacing the task cancels the previous expiry so an older message cannot dismiss a new one.
    fn show_notice(&mut self, text: String, undo: Option<Undo>, cx: &mut Context<Self>) {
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
        let done = match &undo {
            Undo::Reset(generation) => self.undo_preset_reset(*generation, window, cx),
            Undo::Delete(removed, selected) => {
                let mode = removed.preset.mode;
                let b = self.backend.read(cx);
                let switch = *selected
                    && PresetMode::from(self.applied_workspace_mode) == mode
                    && b.presets.active(&self.group, mode) == mode_default(mode);
                if switch && self.preset_snapshot(window, cx).is_none() {
                    self.picker.undo = Some(undo);
                    return;
                }
                let restored = self.backend.update(cx, |b, app| {
                    if !b.presets_writable
                        || !b.persist_allowed
                        || b.presets
                            .restore_user(&paths::user_presets_dir(), removed)
                            .is_err()
                    {
                        return false;
                    }
                    b.presets_dirty = true;
                    app.notify();
                    true
                });
                restored && (!switch || self.switch_preset(mode, &removed.preset.id, window, cx))
            }
        };
        if done {
            self.picker.message = None;
        } else {
            self.picker.undo = Some(undo);
        }
        cx.notify();
    }

    /// Bottom-left overlay independent of the popup's scroll position.
    pub(in crate::shell) fn preset_toast(
        &self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let message = self.picker.message.clone()?;
        Some(
            h_flex()
                .absolute()
                .left(px(12.))
                .bottom(px(12.))
                .max_w(relative(0.94))
                .occlude()
                .rounded(design::ui_px(cx, 6.))
                .bg(rgb(p.text))
                .text_color(rgb(p.panel))
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .px(design::ui_px(cx, 10.))
                .py(design::ui_px(cx, 6.))
                .gap(design::ui_px(cx, 10.))
                .child(div().min_w_0().truncate().child(message))
                .when(self.picker.undo.is_some(), |el| {
                    el.child(
                        div()
                            .id("preset-undo")
                            .tab_index(0)
                            .cursor_pointer()
                            .flex_none()
                            .underline()
                            .font_weight(FontWeight::BOLD)
                            .child(t!("presets.undo").to_string())
                            .on_click(cx.listener(|this, _, w, cx| this.undo_picker(w, cx))),
                    )
                })
                .into_any_element(),
        )
    }
}
