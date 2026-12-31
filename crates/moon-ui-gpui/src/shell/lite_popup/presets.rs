//! Mode-scoped workspace catalogue, native file dialogs and reversible picker actions.

mod catalogue;
mod transfer;
pub(super) use catalogue::catalogue;

use crate::{
    Backend,
    presets::builtin,
    shell::{
        Shell,
        editor::session::{self, Entry, label, reserved},
        notices::{Notices, Undo},
        presets::{PresetRefusal, factory, sections::manual_dock},
    },
};
use gpui::*;
use moon_core::config::{
    Language, paths,
    presets::{
        MINE_AUTO, MINE_MANUAL, Preset, PresetError, PresetId, PresetMode, PresetState, Sections,
        mode_default, sections::windows::WorkspaceDocks, user,
    },
};
use moon_ui::{MoonInputState, MoonPalette};
use rust_i18n::t;
use std::rc::Rc;

/// Import, version and write errors stay in the popup for the next attempt.
#[derive(Clone, Copy)]
pub(super) enum Problem {
    Unavailable(PresetRefusal),
    Library(moon_core::config::presets::library::LibraryIssue),
    File,
    Version,
    Write,
    Name,
    Taken,
}

impl PresetRefusal {
    /// The picker and the editor use the same remedy for a standing refusal.
    pub(in crate::shell) fn explanation(self) -> String {
        Problem::Unavailable(self).message().1
    }
}

impl Problem {
    /// Reserved formats and unknown sections in existing formats are invalid files.
    fn import(error: PresetError) -> Self {
        match error {
            PresetError::UnsupportedFormat(version)
                if version > moon_core::config::presets::PRESET_FORMAT_VERSION =>
            {
                Self::Version
            }
            PresetError::Library(issue) => Self::Library(issue),
            _ => Self::File,
        }
    }

    /// Keep a one-line reason below the same short title used for other picker errors.
    fn message(self) -> (String, String) {
        let (title, details) = match self {
            Problem::Library(issue) => {
                return (
                    t!("presets.blocked").to_string(),
                    crate::shell::editor::library_reason(issue),
                );
            }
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
            Problem::Taken => (t!("presets.taken"), t!("presets.suggested")),
        };
        (title.to_string(), details.to_string())
    }
}

/// A rendered row keeps its catalogue identity even if a layout event drops its cached label.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowKey {
    revision: u64,
    mode: PresetMode,
    blocked: bool,
    /// The rows hold translated names and descriptions.
    language: Language,
}

impl RowKey {
    /// Rows drawn now, in the language that is current now.
    fn new(revision: u64, mode: PresetMode, blocked: bool) -> Self {
        Self {
            revision,
            mode,
            blocked,
            language: Language::from_code(&rust_i18n::locale()).unwrap_or(Language::En),
        }
    }

    /// Only selections rely on a catalogue entry. Editor actions survive a sibling's changes.
    fn accepts(self, action: &Action, mode: PresetMode, revision: u64) -> bool {
        self.mode == mode && (!matches!(action, Action::Select(_)) || self.revision == revision)
    }
}

/// Editing and notification state is local even when the Auto selection is shared.
#[derive(Default)]
pub(in crate::shell) struct Picker {
    pub(in crate::shell) retry: Option<session::Retry>,
    pub(super) editor: Option<Entity<MoonInputState>>,
    /// The New preset menu is open. The picker outlives presses outside it until this clears.
    new_menu: bool,
    error: Option<Problem>,
    pub(in crate::shell) notices: Notices,
    cached: Option<(RowKey, Vec<Row>)>,
    pub(super) popup: ScrollHandle,
    personal: ScrollHandle,
    reveal: Rc<std::cell::Cell<bool>>,
    fresh: Option<PresetId>,
}

impl Picker {
    /// Standing guards take precedence over a previous gesture and disappear as soon as it clears.
    pub(super) fn problem(&self, writable: bool, order_edit: bool) -> Option<Problem> {
        if !writable {
            Some(Problem::Unavailable(PresetRefusal::ReadOnly))
        } else if order_edit {
            Some(Problem::Unavailable(PresetRefusal::OrderEdit))
        } else {
            self.error.filter(|error| {
                !matches!(
                    error,
                    Problem::Unavailable(PresetRefusal::OrderEdit | PresetRefusal::ReadOnly)
                )
            })
        }
    }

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
        self.new_menu = false;
        self.error = None;
        self.fresh = None;
        self.reveal.set(true);
    }
}

/// The personal snapshot only exists for established groups.
fn mine(mode: PresetMode) -> PresetId {
    PresetId::from(match mode {
        PresetMode::Manual => MINE_MANUAL,
        PresetMode::Auto => MINE_AUTO,
    })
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

/// The upgrade snapshot is personal even though, like the built-ins, it cannot be deleted.
fn builtin_count(list: &[Row]) -> usize {
    list.partition_point(|row| !row.own && !matches!(row.id.0.as_str(), MINE_AUTO | MINE_MANUAL))
}

/// Compare the disposable picker copy in one coordinate system. Stored fractions
/// stay portable even when this particular window clamps them to a minimum.
pub(super) fn rows(
    mut state: PresetState,
    group: &str,
    mode: PresetMode,
    extent: [f32; 2],
    detached: &[String],
) -> Vec<Row> {
    let (memory, dock_key) = match mode {
        PresetMode::Manual => (&mut state.group_mut(group).memory, "manual_dock"),
        PresetMode::Auto => (&mut state.auto_memory, "auto_dock"),
    };
    let project = |value: &mut serde_json::Value| {
        crate::shell::presets::topology::effective(
            value,
            extent,
            detached,
            mode == PresetMode::Auto,
        );
    };
    for sections in memory.values_mut() {
        if let Some(value) = sections.get_mut(dock_key) {
            project(value);
        }
    }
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
                    if key == dock_key {
                        project(value);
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
            t!("presets.migrated").to_string(),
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
    let start = builtin_count(&list);
    list[start..].sort_by_cached_key(|row| row.name.to_lowercase());
    list
}

/// A single dispatch point keeps click and keyboard activation identical.
#[derive(Clone)]
pub(super) enum Action {
    Select(PresetId),
    Edit,
    New {
        empty: bool,
    },
    /// The New preset menu opened or closed.
    NewMenu(bool),
    Delete(PresetId),
    Reset(PresetId),
    SaveAs,
    Save,
    Cancel,
    Import,
    Export,
    Tour,
}

type Dispatch = Rc<dyn Fn(Action, &mut Window, &mut App)>;

/// Read panel order before filtering out unavailable panels or installing the import.
fn imported_docks(preset: &Preset) -> WorkspaceDocks {
    WorkspaceDocks::read(&preset.sections, preset.mode).unwrap_or_default()
}

/// Disambiguate copies as the dock does without exposing private instance IDs in a notice.
fn widened_titles(preset: &Preset, widened: &[String]) -> Vec<String> {
    use crate::{panels::instance::twin_label, persistence::panel_meta};
    use moon_core::config::presets::sections::blocks::BlocksSection;
    use serde::Deserialize;

    if widened.is_empty() {
        return Vec::new();
    }
    let entries = ["auto_blocks", "blocks"]
        .into_iter()
        .filter_map(|key| BlocksSection::deserialize(preset.sections.get(key)?).ok())
        .flat_map(|section| section.entries)
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut seen = std::collections::HashSet::new();
    let mut names: Vec<_> = imported_docks(preset)
        .all()
        .flat_map(|d| d.tree.panel_names())
        .filter(|name| seen.insert(name.clone()))
        .collect();
    if names.is_empty() {
        names.extend(entries.keys().cloned());
    }
    widened
        .iter()
        .map(|name| {
            let title = panel_meta::panel_title(name);
            match twin_label::distinguish(name, &names, |n| entries.get(n), |_| None) {
                Some(word) => format!("{title} · {word}"),
                None => title.to_string(),
            }
        })
        .collect()
}

/// Show unsupported panels and chart kinds in one notice without applying an imported file.
fn skipped(preset: &Preset) -> Vec<String> {
    let auto = preset.mode == PresetMode::Auto;
    let mut skipped = Vec::new();
    for dock in imported_docks(preset).all() {
        skipped.extend(manual_dock::available(&mut dock.tree.clone(), &[], auto).skipped);
    }
    if let Some(value) = preset.sections.get("chart_tabs")
        && let Ok((_, names)) = moon_core::config::presets::sections::chart_tabs::split(value)
    {
        skipped.extend(names);
    }
    skipped.sort();
    skipped.dedup();
    skipped
}

/// Use only counts from the sanitized file. Omitted blocks and disabled windows
/// cannot contribute a visible placement, even when their settings survive.
fn export_line(name: &str, facts: moon_core::config::presets::library::Transfer) -> String {
    use crate::display_text::plural_key;

    let mut parts = if facts.own > 0 {
        vec![
            t!(
                "editor.export_own",
                name = name,
                blocks = facts.blocks,
                buttons = facts.buttons,
                count = facts.own
            )
            .to_string(),
        ]
    } else if facts.buttons > 0 {
        vec![
            t!(
                "editor.export_rows",
                name = name,
                blocks = facts.blocks,
                buttons = facts.buttons
            )
            .to_string(),
        ]
    } else {
        vec![
            t!("presets.exported", name = name).to_string(),
            t!(
                &plural_key("presets.export_blocks", facts.blocks as u64),
                n = facts.blocks
            )
            .to_string(),
        ]
    };
    if facts.windows > 0 {
        parts.push(
            t!(
                &plural_key("presets.export_windows", facts.windows as u64),
                n = facts.windows
            )
            .to_string(),
        );
    }
    parts.join(" · ")
}

impl Shell {
    /// Capture into a disposable state for the edited marker. Rendering never consumes a crash guard.
    pub(super) fn preset_picker(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode = self.applied_workspace_mode.into();
        let revision = self.backend.read(cx).presets.revision;
        let blocked = self.preset_blocked(mode, cx);
        let key = RowKey::new(revision, mode, blocked);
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
            let detached = self.preset_detached(cx);
            let list = rows(
                state,
                &self.group,
                mode,
                [size.width.into(), size.height.into()],
                &detached,
            );
            self.picker.cached = Some((key, list));
        }
        if blocked {
            // The disabled button draws no menu and never reports it closed.
            self.picker.new_menu = false;
        }
        let list = self.picker.rows_for(key).unwrap_or_default();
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
        catalogue(
            list,
            &self.picker,
            self.picker.problem(
                self.backend.read(cx).presets_writable && self.backend.read(cx).persist_allowed,
                blocked,
            ),
            send,
            super::picker::Room::new(
                super::picker::content_limit(window.viewport_size().width.into(), cx),
                window,
            ),
            p,
            cx,
        )
    }

    /// The header keeps the picker open while a press may still land on this menu, part of which
    /// lies outside the picker.
    pub(crate) fn new_preset_menu_open(&self) -> bool {
        self.picker.new_menu
    }

    /// Use the same projected extents and detached names before following another window's edit.
    pub(in crate::shell) fn picker_edited(
        &self,
        captured: &Sections,
        id: &PresetId,
        window: &Window,
        cx: &App,
    ) -> bool {
        let state = &self.backend.read(cx).presets;
        let mut size = self.dock_extent.get();
        if size.width <= px(0.) || size.height <= px(0.) {
            size = window.viewport_size();
        }
        let extent = [size.width.into(), size.height.into()];
        let detached = self.preset_detached(cx);
        state.edited_after_capture(
            &self.group,
            id,
            |id| factory(PresetMode::Manual, id),
            captured.clone(),
            |key, value| {
                if key == "manual_dock" {
                    crate::shell::presets::topology::effective(value, extent, &detached, false);
                }
            },
        )
    }

    /// A resume link over the workspace has no open picker in which to explain a refusal.
    pub(in crate::shell) fn editor_problem(
        &mut self,
        reason: Option<PresetRefusal>,
        cx: &mut Context<Self>,
    ) {
        let problem = reason.map_or(Problem::Write, Problem::Unavailable);
        if self.preset_picker_open {
            self.picker.error = Some(problem);
            self.picker.invalidate();
            cx.notify();
        } else {
            let (title, details) = problem.message();
            self.inform(format!("{title} · {details}"), cx);
        }
    }

    /// Recheck live ownership and order guards before dispatching a validated action.
    fn preset_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        // Not a picker action: no guard applies to it, and a refusal on show stays there.
        if let Action::NewMenu(open) = action {
            self.picker.new_menu = open;
            cx.notify();
            return;
        }
        let b = self.backend.read(cx);
        let mode = self.applied_workspace_mode.into();
        let active = b.presets.active(&self.group, mode);
        let name = active_name(b, &self.group);
        self.picker.error = None;
        if !matches!(action, Action::Cancel | Action::Tour) {
            if !b.presets_writable || !b.persist_allowed {
                self.editor_problem(Some(PresetRefusal::ReadOnly), cx);
                return;
            }
            if b.persistence.borrow().committing()
                || (matches!(action, Action::Delete(_))
                    && !b.persistence.borrow().catalogue_ready())
            {
                self.editor_problem(None, cx);
                return;
            }
            if !matches!(action, Action::Import | Action::Edit | Action::New { .. })
                && let Some(reason) = self.preset_refusal(mode, cx)
            {
                self.editor_problem(Some(reason), cx);
                return;
            }
        }
        match action {
            Action::Edit => session::open(self, Entry::Current, window, cx),
            Action::New { empty } => session::open(self, Entry::New { empty }, window, cx),
            Action::NewMenu(_) => {}
            Action::Select(id) => {
                if self.switch_preset(mode, &id, window, cx) {
                    self.picker.close_editor();
                }
            }
            Action::SaveAs => {
                let free = b
                    .presets
                    .check_name(&name, mode, &reserved(&b.presets, mode), None)
                    .map(|name| name.suggested())
                    .unwrap_or_default();
                let editor = cx.new(|cx| MoonInputState::new(window, cx));
                editor.update(cx, |field, c| field.set_value(free, window, c));
                self.pending_preset_selection = Some(editor.clone());
                window.focus(&editor.read(cx).focus_handle(cx), cx);
                self.picker.editor = Some(editor);
            }
            Action::Cancel => self.picker.close_editor(),
            Action::Tour => {
                self.set_preset_picker_open(false, window, cx);
                crate::tour::start(&self.backend, window, cx);
            }
            Action::Save => {
                let Some(input) = self.picker.editor.clone() else {
                    return;
                };
                let typed = input.read(cx).value().to_string();
                let typed =
                    match b
                        .presets
                        .check_name(&typed, mode, &reserved(&b.presets, mode), None)
                    {
                        Ok(user::NameCheck::Available(valid)) => valid,
                        Ok(user::NameCheck::Taken { free }) => {
                            input.update(cx, |field, c| field.set_value(free, window, c));
                            self.pending_preset_selection = Some(input.clone());
                            window.focus(&input.read(cx).focus_handle(cx), cx);
                            self.picker.error = Some(Problem::Taken);
                            cx.notify();
                            return;
                        }
                        Err(_) => {
                            self.picker.error = Some(Problem::Name);
                            cx.notify();
                            return;
                        }
                    };
                let Some(fields) = self.preset_snapshot(window, cx) else {
                    return;
                };
                match user::snapshot(&typed, mode, fields) {
                    Ok(preset) => self.register_preset(preset, window, cx),
                    Err(_) => self.picker.error = Some(Problem::Name),
                }
            }
            Action::Delete(id) => {
                if b.presets.drafts.open.values().any(|(key, _)| key == &id) {
                    session::focus_owner(self, mode, &id, window, cx);
                    return;
                }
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
                        crate::problem_report::work::remember_settings(b, app);
                        let removed = b.presets.remove_user(&paths::user_presets_dir(), &id)?;
                        crate::problem_report::work::remember_settings(b, app);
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

    /// Recheck the window when accepting a local copy.
    fn register_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.preset_refusal(preset.mode, cx) {
            self.picker.error = Some(Problem::Unavailable(reason));
            cx.notify();
        } else {
            session::save_copy(self, preset, window, cx);
        }
    }

    /// Keep scope changes alongside the assigned name and skipped entries for this import only.
    fn register_import(&mut self, preset: Preset, widened: Vec<String>, cx: &mut Context<Self>) {
        if moon_core::config::presets::library::Library::has_links(&preset) {
            self.import_cards(preset, widened, cx);
            return;
        }
        let mode = preset.mode;
        let unavailable = skipped(&preset);
        let titles = widened_titles(&preset, &widened);
        let result = self.backend.update(cx, |b, app| {
            if !b.presets_writable
                || !b.persist_allowed
                || !b.persistence.borrow().catalogue_ready()
            {
                return None;
            }
            let reserved = reserved(&b.presets, mode);
            crate::problem_report::work::remember_settings(b, app);
            let id = b
                .presets
                .add_user(&paths::user_presets_dir(), preset, &reserved, true)
                .ok()?;
            crate::problem_report::work::remember_settings(b, app);
            b.presets_dirty = true;
            app.notify();
            b.presets
                .users
                .iter()
                .find(|p| p.id == id)
                .map(|p| (id, label(&p.name)))
        });
        let Some((id, name)) = result else {
            self.editor_problem(None, cx);
            return;
        };
        self.finish_import((id, name), mode, titles, unavailable, (0, Vec::new()), cx);
    }

    /// Only a committed import announces the trading commands added to the library.
    fn finish_import(
        &mut self,
        (id, name): (PresetId, String),
        mode: PresetMode,
        titles: Vec<String>,
        unavailable: Vec<String>,
        (own, commands): (usize, Vec<String>),
        cx: &mut Context<Self>,
    ) {
        let mode = match mode {
            PresetMode::Manual => "MANUAL",
            PresetMode::Auto => "AUTO",
        };
        let mut text = t!("presets.added", name = name, mode = mode).to_string();
        if own > 0 {
            text.push_str(" · ");
            text.push_str(&t!("editor.import_own", count = own));
        }
        if !titles.is_empty() {
            text = format!(
                "{} · {text}",
                t!("presets.cores_widened", names = titles.join(", "))
            );
        }
        if !unavailable.is_empty() {
            text.push_str(" · ");
            text.push_str(&t!("presets.skipped", names = unavailable.join(", ")));
        }
        if !commands.is_empty() {
            text.push('\n');
            text.push_str(&t!("editor.import_trading", commands = commands.join(", ")));
        }
        self.picker.close_editor();
        self.picker.fresh = Some(id);
        self.inform(text, cx);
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
                    cx.background_spawn(async move { user::read_import(&path) })
                        .await
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => Err(PresetError::Malformed(err.to_string())),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.set_preset_picker_open(true, window, cx);
                match result {
                    Ok((preset, widened)) => this.register_import(preset, widened, cx),
                    Err(error) => this.picker.error = Some(Problem::import(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Export the snapshot taken at click time even if a different preset is selected later.
    fn export_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.backend.read(cx).presets.library.clone();
        let name = label(&preset.name);
        let home = paths::preset_export_home().unwrap_or_default();
        let destination = cx.prompt_for_new_path(&home, Some("preset.json"));
        cx.spawn_in(window, async move |view, cx| {
            let result = match destination.await {
                Ok(Ok(Some(path))) => {
                    cx.background_spawn(async move {
                        let path = crate::persistence::with_ending(
                            path,
                            "preset.json",
                            std::path::Path::exists,
                        );
                        user::export_with_library(&path, &preset, &library)
                    })
                    .await
                }
                Ok(Err(error)) => Err(PresetError::Malformed(error.to_string())),
                _ => return,
            };
            let _ = view.update_in(cx, |this, w, cx| match result {
                Ok(facts) => this.picker_notice(export_line(&name, facts), cx),
                Err(PresetError::Library(issue)) => {
                    this.set_preset_picker_open(true, w, cx);
                    this.picker.error = Some(Problem::Library(issue));
                    cx.notify();
                }
                Err(_) => {
                    this.set_preset_picker_open(true, w, cx);
                    this.picker.error = Some(Problem::Write);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub(super) use crate::shell::notices::{notices, restore_notice};

#[cfg(test)]
mod tests;
