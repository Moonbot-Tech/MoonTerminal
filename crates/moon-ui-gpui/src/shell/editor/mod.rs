//! Workspace editing owns input independently of the live dock and its stores.

pub(crate) mod buttons;
mod dividers;
mod drag;
mod empty;
mod float;
pub(crate) mod gate;
mod overlay;
mod pane;
mod preferences;
pub(crate) mod preview;
mod scale;
mod scene;
pub(crate) mod session;
mod strip;
pub(in crate::shell) use strip::library_reason;

use std::{collections::BTreeSet, rc::Rc};

use gpui::{AnyWindowHandle, Context, Entity, EventEmitter, Modifiers, SharedString};
use moon_core::config::presets::{
    DockId, PresetMode,
    edit::{Area, DraftRecord, EditOp, Landing, NodePath, Refusal, WindowOp},
};

use super::Shell;
use crate::{Backend, chart_tabs};
use gpui::{App, Bounds, Pixels, WeakEntity, Window};
use preview::Previews;
pub(super) use scene::mount;
pub(crate) use scene::{chart_strip, coin_row_width, corner_control, drawing_lite};

/// One frame is measured in content pixels, including the eight-pixel drag targets.
pub(in crate::shell) const GAP: f32 = 8.;

/// Keep gestures and control state out of the serializable record.
struct Screen {
    shell: WeakEntity<Shell>,
    editor: Entity<Editor>,
    strip: strip::Strip,
    pane: pane::Pane,
    desk: pane::windows::Desktop,
    preferences: preferences::Preferences,
    previews: Option<Previews>,
    dirty: bool,
    bounds: Bounds<Pixels>,
    layout: scene::Layout,
    hover: Option<String>,
    adding_tab: Option<String>,
    gesture: Option<drag::Gesture>,
    carried: Option<Result<overlay::Carried, Refusal>>,
}

impl Screen {
    /// The window retains this entity only while this particular editing session is mounted.
    fn new(
        shell: WeakEntity<Shell>,
        editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        editor.read(cx).buttons.bind(&editor);
        cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &EditorEvent, window, cx| {
                match event {
                    EditorEvent::Selected => this
                        .pane
                        .selection_changed(this.editor.read(cx).has_selection()),
                    EditorEvent::Changed => {
                        this.pane.invalidate_uses();
                        this.dirty = true;
                        this.sync_windows(cx);
                    }
                    EditorEvent::ScaleRefused => this.show_page(pane::Page::Look, window, cx),
                    EditorEvent::Closed => return,
                }
                this.strip.sync(&this.editor, window, cx);
                cx.notify();
            },
        )
        .detach();
        cx.observe_in(&editor, window, |this, _, window, cx| {
            this.strip.sync(&this.editor, window, cx);
            this.pane.sync_look(&this.editor, window, cx);
            cx.notify();
        })
        .detach();
        cx.observe_global_in::<moon_ui::MoonTheme>(window, |this, window, cx| {
            this.pane.sync_look(&this.editor, window, cx);
        })
        .detach();
        cx.subscribe_in(&editor, window, |this, _, event: &Shortcut, window, cx| {
            this.shortcut(*event, window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.cancel_gesture(cx);
            } else {
                this.refresh_desktop(window, cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| this.refresh_desktop(window, cx))
            .detach();
        let backend = editor.read(cx).backend.clone();
        let mut library = std::sync::Arc::downgrade(&backend.read(cx).presets.library);
        cx.observe(&backend, move |screen, backend, cx| {
            let current = &backend.read(cx).presets.library;
            let next = std::sync::Arc::downgrade(current);
            if !library.ptr_eq(&next) {
                library = next;
                let live = current.clone();
                screen.editor.update(cx, |editor, app| {
                    if !editor.saving {
                        match editor.record.draft.refresh_library(&live) {
                            Ok(()) => editor.changed(app),
                            Err(_) => editor.refuse(Refusal::Invalid, app),
                        }
                    }
                });
            }
        })
        .detach();
        let revision = backend.read(cx).market_catalog_revision();
        cx.observe(&revision, |screen, _, cx| {
            screen.pane.catalog_changed(&screen.editor, cx);
        })
        .detach();
        let strip = strip::Strip::new(&editor, window, cx);
        let width = editor.read(cx).backend.read(cx).layout.editor_pane_width;
        cx.subscribe(
            &strip.input,
            |this, _, event: &moon_ui::MoonInputEvent, cx| {
                if matches!(
                    event,
                    moon_ui::MoonInputEvent::Focus | moon_ui::MoonInputEvent::Blur
                ) {
                    this.editor
                        .update(cx, |e, _| e.record.draft.finish_rename());
                }
            },
        )
        .detach();
        let mut pane = pane::Pane::new(width, window, cx);
        pane.sync_look(&editor, window, cx);
        Self {
            shell,
            editor,
            strip,
            pane,
            desk: pane::windows::Desktop::new(window, cx),
            preferences: preferences::Preferences::default(),
            previews: None,
            dirty: true,
            bounds: Bounds::default(),
            layout: scene::Layout::default(),
            hover: None,
            adding_tab: None,
            gesture: None,
            carried: None,
        }
    }

    /// Keep a drop or a column reorder from surviving a keyboard change to its source.
    fn shortcut(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).saving {
            return;
        }
        if self.gesture.is_some() {
            if matches!(shortcut, Shortcut::Escape) {
                self.cancel_gesture(cx);
            }
            return;
        }
        match shortcut {
            Shortcut::Card(back) => {
                if !self.editor.read(cx).has_selection() {
                    self.pane.move_card_focus(back, window, cx);
                }
            }
            Shortcut::Scale(direction) => self.pane.step_focused(self, direction, window, cx),
            Shortcut::Place => {
                if !self.editor.read(cx).has_selection() {
                    self.pane.place_focused(self, window, cx);
                }
            }
            Shortcut::Undo => self.editor.update(cx, Editor::undo),
            Shortcut::Redo => self.editor.update(cx, Editor::redo),
            Shortcut::Delete if self.pane.page == pane::Page::Windows => {
                if let DockId::Window(id) = self.desk.selected {
                    self.window_edit(WindowOp::Delete(id), cx);
                }
            }
            Shortcut::Delete => {
                self.editor.update(cx, |editor, cx| {
                    if editor.buttons.selected().is_some() {
                        editor.remove_button(cx);
                    } else if let Some(name) = editor.selected.clone() {
                        let _ = editor.apply(EditOp::Remove(name), cx);
                    }
                });
            }
            Shortcut::Escape => {
                if self.pane.page == pane::Page::Windows {
                    // Clearing pending input before Blur keeps the draft and redo cursor intact.
                    self.sync_fields(cx);
                }
                window.blur();
                if self.editor.read(cx).buttons.dismiss()
                    || self.adding_tab.take().is_some()
                    || self.pane.dismiss()
                    || self.strip.close_copy(&self.editor, cx)
                {
                    cx.notify();
                } else {
                    self.editor.update(cx, |editor, cx| {
                        if editor.has_selection() {
                            editor.select(None, cx);
                        }
                    });
                }
            }
        }
    }

    /// Session actions may outlive their button by a frame. Never send one to the next edit.
    fn session(
        &self,
        window: &mut Window,
        cx: &mut App,
        action: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
    ) {
        let _ = self.shell.update(cx, |shell, cx| {
            if shell.editing.as_ref() == Some(&self.editor)
                && self.editor.read(cx).window == window.window_handle()
            {
                action(shell, window, cx);
            }
        });
    }
}

/// The editor of one window. The shell holds it while the window is edited.
pub(crate) struct Editor {
    pub backend: Entity<Backend>,
    pub dock: gpui::EntityId,
    pub group: String,
    pub mode: PresetMode,
    pub window: AnyWindowHandle,
    /// The draft with the identity of its preset. These operations are its only writers.
    pub record: DraftRecord,
    /// Size and gap of the scene, written by the scene when its bounds change.
    pub area: Area,
    pub selected: Option<String>,
    /// The inspector follows a placement id even as the containing row refits.
    pub(super) buttons: buttons::Tracking,
    /// The one line of trouble in the strip, gone with its cause.
    pub issue: Option<Issue>,
    /// Scale admission and its local explanation are independent of save failures.
    scale: scale::ScaleFit,
    pub saving: bool,
    /// Source name only. The copy field and its proposed name live in the strip.
    pub name: String,
}

/// Selection also changes the inspector. Closure retires window-local screen state.
pub(crate) enum EditorEvent {
    Changed,
    Selected,
    /// Done found that even the minimum zoom would clip the fixed controls.
    ScaleRefused,
    Closed,
}

impl EventEmitter<EditorEvent> for Editor {}

/// Only the shell translates a refused operation.
pub(crate) enum Issue {
    Refused(Refusal),
    Window(moon_core::config::presets::edit::windows::WindowRefusal),
    Capture,
    Name(NameIssue),
    Blocked(SharedString),
    Write,
}

/// A collision suggests the next available label without authorizing a second submission.
pub(crate) enum NameIssue {
    Invalid,
    Taken { free: String },
}

/// The screen owns active gestures. Give it first refusal before changing history.
#[derive(Clone, Copy)]
enum Shortcut {
    Card(bool),
    Scale(i8),
    Place,
    Escape,
    Delete,
    Undo,
    Redo,
}

impl EventEmitter<Shortcut> for Editor {}

/// Hand text editing to the focused field, keeping Tab and unused commands inside the lock.
pub(crate) fn key_hook(editor: &Entity<Editor>) -> gate::KeyHook {
    key_hook_with_layout(editor, crate::hotkeys::layout::us_letter)
}

/// Resolve the physical letter on the window thread that received the event.
fn key_hook_with_layout(
    editor: &Entity<Editor>,
    us_letter: fn(&str) -> Option<String>,
) -> gate::KeyHook {
    let editor = editor.downgrade();
    Rc::new(move |event, window, cx| {
        let Some(editor) = editor.upgrade() else {
            return false;
        };
        if editor.read(cx).saving || editor.read(cx).window != window.window_handle() {
            return false;
        }
        let letter = us_letter(&event.keystroke.key);
        let key = letter.as_deref().unwrap_or(&event.keystroke.key);
        let mods = event.keystroke.modifiers;
        let command = Modifiers::secondary_key();
        let shortcut = match key {
            "tab"
                if !event.is_held
                    && (!mods.modified()
                        || mods
                            == Modifiers {
                                shift: true,
                                ..Default::default()
                            }) =>
            {
                Shortcut::Card(mods.shift)
            }
            "tab" => return false,
            "escape" if !event.is_held => Shortcut::Escape,
            _ if window.is_text_input_active() => return key != "escape",
            "left" | "down" if !mods.modified() => Shortcut::Scale(-1),
            "right" | "up" if !mods.modified() => Shortcut::Scale(1),
            "enter" | "space" if !mods.modified() && !event.is_held => Shortcut::Place,
            "delete" if !mods.modified() && !event.is_held => Shortcut::Delete,
            "z" if mods == command => Shortcut::Undo,
            "z" if mods
                == (Modifiers {
                    shift: true,
                    ..command
                }) =>
            {
                Shortcut::Redo
            }
            "y" if mods == command => Shortcut::Redo,
            _ => return false,
        };
        editor.update(cx, |_, cx| cx.emit(shortcut));
        false
    })
}

/// The inspector requests a number for one window, but the definition can reach every
/// group. Use the same reservations as a duplicated strip without advancing live counters.
fn free_set(b: &Backend, held: &BTreeSet<u32>) -> Option<u32> {
    chart_tabs::hosts::SetNumbers::for_editor(b, None).issue(held.iter().copied())
}

impl Editor {
    /// Rebuild the scene from a private library delta, leaving every live panel untouched.
    fn change_own(
        &mut self,
        id: moon_core::config::presets::library::LibraryId,
        block: moon_core::config::presets::library::OwnBlock,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        match self
            .record
            .draft
            .change_own(&self.backend.read(cx).presets.library, id, block)
        {
            Ok(()) => self.changed(cx),
            Err(error) => self.refuse(error, cx),
        }
    }

    /// Deletion from the card list, unlike removing one placement, edits the definition.
    fn delete_own(
        &mut self,
        id: moon_core::config::presets::library::LibraryId,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        match self
            .record
            .draft
            .delete_own(&self.backend.read(cx).presets.library, id)
        {
            Ok(()) => self.changed(cx),
            Err(error) => self.refuse(error, cx),
        }
    }

    /// Only a removed owner can lend its comparison to another strip on installation.
    pub(super) fn set_available(&self, host: &str, number: u32, cx: &App) -> bool {
        let draft = &self.record.draft;
        !self.backend.read(cx).chart_specs.iter().any(|spec| {
            spec.group == self.group
                && spec.num == number
                && spec.custom_coins.is_some()
                && spec.host != host
                && draft.block_state(&spec.host).is_some()
        })
    }

    /// A portable declaration can coincide with a local strip's address.
    /// Its candle settings must stay editable without claiming another set.
    fn declares_set(&self, host: &str, number: u32) -> bool {
        use moon_core::config::presets::sections::{blocks::BlockSettings, chart_tabs::TabKind};
        let current = self
            .record
            .draft
            .view()
            .blocks
            .entries
            .get(host)
            .and_then(|block| block.settings.as_ref());
        matches!(current, Some(BlockSettings::Chart(chart))
            if chart_tabs::blocks::numbered(chart)
                .any(|(tab, n)| tab.kind == TabKind::Custom && n == number))
    }

    /// Notify the preview and the journal only after the admitted view is ready to read.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if self
            .selected
            .as_deref()
            .is_some_and(|s| self.record.draft.block_state(s).is_none())
        {
            self.selected = None;
            cx.emit(EditorEvent::Selected);
        }
        self.reconcile_button(cx);
        cx.emit(EditorEvent::Changed);
        self.remember(cx);
    }

    /// Geometry, selection and text need a repaint and a journal update without rebuilding panels.
    fn remember(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.issue,
            Some(Issue::Refused(_) | Issue::Window(_) | Issue::Capture)
        ) {
            self.issue = None;
        }
        session::remember(self, cx);
        cx.notify();
    }

    /// The input owns individual keystrokes. The editor keeps one undo step per focus session.
    fn rename(&mut self, name: String, cx: &mut Context<Self>) {
        if self.saving || self.name == name {
            return;
        }
        self.record.draft.rename(&name, false);
        self.name = name;
        if matches!(self.issue, Some(Issue::Name(_))) {
            self.issue = None;
        }
        self.remember(cx);
    }

    /// Read the admitted history after a reset, Undo or Redo before persisting its label.
    fn sync_name(&mut self) {
        let draft = &self.record.draft;
        self.name = draft
            .typed_name()
            .map_or_else(|| session::label(&draft.preset().name), str::to_owned);
        if matches!(self.issue, Some(Issue::Name(_))) {
            self.issue = None;
        }
    }

    /// Keep a refusal visible until its cause changes, without creating an undo step.
    fn refuse(&mut self, why: Refusal, cx: &mut Context<Self>) {
        if !matches!(why, Refusal::SamePlace) {
            self.issue = Some(Issue::Refused(why));
            cx.notify();
        }
    }

    /// Recheck picker choices at acceptance in case another strip claimed the set meanwhile.
    pub fn apply(&mut self, op: EditOp, cx: &mut Context<Self>) -> Result<Landing, Refusal> {
        use moon_core::config::presets::sections::{blocks::BlockSettings, chart_tabs::TabKind};
        if self.saving {
            return Err(Refusal::Invalid);
        }
        if let EditOp::SetBlock { name, entry } = &op
            && let Some(BlockSettings::Chart(chart)) = &entry.settings
            && chart_tabs::blocks::numbered(chart).any(|(tab, number)| {
                tab.kind == TabKind::Custom
                    && !self.declares_set(name, number)
                    && !self.set_available(name, number, cx)
            })
        {
            self.refuse(Refusal::Invalid, cx);
            return Err(Refusal::Invalid);
        }
        let reset = matches!(op, EditOp::Replace(_));
        let mut numbers = None;
        let result = self.record.draft.apply_block_in(
            &self.backend.read(cx).presets.library,
            op,
            self.area,
            |held| {
                numbers
                    .get_or_insert_with(|| {
                        chart_tabs::hosts::SetNumbers::for_editor(self.backend.read(cx), None)
                    })
                    .issue(held.iter().copied())
            },
        );
        match result {
            Ok(_) => {
                if reset {
                    self.sync_name();
                    self.selected = None;
                }
                self.changed(cx);
            }
            Err(error) => self.refuse_window(error, cx),
        }
        result.map_err(Into::into)
    }

    /// Capture the press once, before the first sample.
    pub fn begin_resize(
        &mut self,
        path: NodePath,
        divider: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), Refusal> {
        if self.saving {
            return Err(Refusal::Invalid);
        }
        self.record
            .draft
            .begin_resize(path, divider)
            .inspect_err(|&error| self.refuse(error, cx))
    }

    /// Recompute from the press, retaining only one undo step for this gesture.
    pub fn continue_resize(
        &mut self,
        path: NodePath,
        divider: usize,
        to: f32,
        cx: &mut Context<Self>,
    ) -> Result<Landing, Refusal> {
        if self.saving {
            return Err(Refusal::Invalid);
        }
        let result = self
            .record
            .draft
            .continue_resize(path, divider, to, self.area);
        match result {
            Ok(_) => self.remember(cx),
            Err(Refusal::SmallestSize | Refusal::SamePlace) => {}
            Err(error) => self.refuse(error, cx),
        }
        result
    }

    /// A rejected final file restores the press view, including its redo branch.
    pub fn end_resize(&mut self, cx: &mut Context<Self>) -> Result<(), Refusal> {
        let result = self.record.draft.end_resize();
        if let Err(error) = result {
            self.remember(cx);
            self.refuse(error, cx);
        }
        result
    }

    /// Return to the preceding admitted view, including its tab choices.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.saving && self.record.draft.undo() {
            self.sync_name();
            self.changed(cx);
        }
    }

    /// Replay one edit without issuing new panel identities.
    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if !self.saving && self.record.draft.redo() {
            self.sync_name();
            self.changed(cx);
        }
    }

    /// Opening a tab is remembered but does not count as a layout edit.
    pub fn select(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let opened = if let Some(name) = &name {
            if self.record.draft.block_state(name).is_none() {
                return;
            }
            self.record.draft.show(name)
        } else {
            false
        };
        if self.buttons.clear_selection() || self.selected != name {
            self.selected = name;
            cx.emit(EditorEvent::Selected);
        }
        if opened {
            self.changed(cx);
        } else {
            self.remember(cx);
        }
    }

    /// Select newly placed blocks so that their settings are immediately accessible.
    fn place(&mut self, op: EditOp, cx: &mut Context<Self>) {
        if let Ok(landing) = self.apply(op, cx) {
            self.buttons.clear_selection();
            self.selected = Some(landing.name);
            cx.emit(EditorEvent::Selected);
        }
    }

    /// Work from the latest entry, preserving unrelated options and future defaults.
    fn configure(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut moon_core::config::presets::sections::blocks::BlockEntry),
        cx: &mut Context<Self>,
    ) {
        let mut entry = self
            .record
            .draft
            .view()
            .blocks
            .entries
            .get(name)
            .cloned()
            .unwrap_or_default();
        change(&mut entry);
        let _ = self.apply(
            EditOp::SetBlock {
                name: name.into(),
                entry: Box::new(entry),
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests;
