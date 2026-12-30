//! The window list edits the same draft as the block library. Only the acknowledged
//! commit can apply the main placement or replace the user's physical desktop.

mod controls;
mod fields;

use gpui::{App, Context, Entity, ScrollHandle, Window};
use moon_core::config::presets::edit::windows::{WindowOp, WindowRefusal, window_limits};
use moon_core::config::presets::sections::windows::placement::{self, Monitor};
use moon_core::config::{
    layout::GeomRect,
    presets::{
        DockId, PresetWindow, WindowsSection, edit::Refusal, sections::blocks::BlocksSection,
    },
};
use moon_ui::MoonPalette;
use rust_i18n::t;
use uuid::Uuid;

use super::{Page, Screen, monitor_map};
use crate::{
    shell::{
        editor::{Editor, EditorEvent, GAP, Issue, strip},
        presets::windows as hosts,
    },
    window::preset_window::geometry,
};

/// An entry owns a single monitor snapshot. The map and form project their temporary
/// gesture over one saved rectangle, so the undo cursor moves just once on release.
pub(in crate::shell::editor) struct Desktop {
    pub scroll: ScrollHandle,
    pub selected: DockId,
    pub opened: Option<Uuid>,
    pub monitors: Vec<Monitor>,
    pub desktop: Vec<Monitor>,
    pub main: Option<GeomRect>,
    placed_main: bool,
    pub preview: Option<(DockId, GeomRect)>,
    pub map: monitor_map::Map,
    pub offset: Option<gpui::Point<gpui::Pixels>>,
    pub zoom: f32,
    fields: fields::Fields,
    captured: Option<(WindowsSection, BlocksSection)>,
    _closed: gpui::Subscription,
    paused: Option<(WindowsSection, BlocksSection)>,
    titles: std::cell::RefCell<hosts::Titles>,
}

impl Desktop {
    /// Input entities outlive scrolling and stay local to this screen.
    pub fn new(window: &mut Window, cx: &mut Context<Screen>) -> Self {
        let screen = cx.weak_entity();
        let closed = cx.on_window_closed(move |app, _| {
            let _ = screen.update(app, |s, _| s.desk.captured = None);
        });
        Self {
            scroll: ScrollHandle::new(),
            selected: DockId::Main,
            opened: None,
            monitors: Vec::new(),
            desktop: Vec::new(),
            main: None,
            placed_main: false,
            preview: None,
            map: Default::default(),
            offset: None,
            zoom: window.content_zoom(),
            fields: fields::Fields::new(window, cx),
            captured: None,
            _closed: closed,
            paused: None,
            titles: Default::default(),
        }
    }

    /// Keep a private caption and its automatic replacement identical to the native host.
    pub fn title(&self, set: &WindowsSection, target: DockId) -> String {
        let DockId::Window(id) = target else {
            return t!("editor.windows.main").to_string();
        };
        self.titles
            .borrow_mut()
            .get(id, None, || set.titles(hosts::caption))
            .unwrap_or_default()
    }

    /// Show today's terminal until the owner actually moves it in this draft.
    pub fn saved(&self, set: &WindowsSection, target: DockId) -> Option<GeomRect> {
        match target {
            DockId::Main if !self.placed_main => self.main.or(set.main),
            DockId::Main => set.main,
            DockId::Window(id) => Some(set.get(id)?.rect),
        }
    }

    /// Pending movement is never written to the session before the gesture is accepted.
    pub fn rect(&self, set: &WindowsSection, target: DockId) -> Option<GeomRect> {
        self.preview
            .filter(|(dock, _)| *dock == target)
            .map(|(_, r)| r)
            .or_else(|| self.saved(set, target))
    }

    /// A disconnected display is a separate map entry, never an alias for the primary.
    pub fn number(&self, rect: GeomRect) -> Option<usize> {
        let id = rect
            .display_uuid
            .or_else(|| placement::resolve(&self.monitors, None).ok().map(|m| m.id))?;
        self.monitors.iter().position(|m| m.id == id).map(|i| i + 1)
    }

    /// Only enabled windows occupy space on the map. A disabled row can refer to
    /// an already visible fallback, but never creates a blank display of its own.
    pub fn offline(&self, set: &WindowsSection) -> Vec<Uuid> {
        let mut ids = Vec::new();
        for r in self
            .saved(set, DockId::Main)
            .into_iter()
            .chain(set.windows.iter().filter(|w| w.enabled).map(|w| w.rect))
        {
            if let Some(id) = r.display_uuid
                && self.number(r).is_none()
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        ids
    }

    /// The temporary number is for display only. Never store it in place of a UUID.
    pub fn map_number(&self, set: &WindowsSection, r: GeomRect) -> Option<usize> {
        self.number(r).or_else(|| {
            let id = r.display_uuid?;
            let index = self.offline(set).iter().position(|&d| d == id)?;
            Some(self.monitors.len() + index + 1)
        })
    }

    /// Always keep a disconnected monitor identifiable alongside its status.
    pub fn display_label(&self, set: &WindowsSection, r: GeomRect) -> String {
        match self.map_number(set, r) {
            Some(n) if self.number(r).is_some() => t!("editor.windows.monitor", n = n).to_string(),
            Some(n) => format!(
                "{} · {}",
                t!("editor.windows.monitor", n = n),
                t!("editor.windows.offline")
            ),
            None => t!("editor.windows.offline").to_string(),
        }
    }

    /// The field, the map corner and the floating editor share the native work-area limits.
    pub fn size_limits(&self, set: &WindowsSection, id: Uuid) -> Option<([u32; 2], [u32; 2])> {
        let item = set.get(id).filter(|w| w.enabled)?;
        let monitor = *self.monitors.get(self.number(item.rect)? - 1)?;
        let limits = window_limits(item, monitor, GAP, self.zoom).ok()?;
        Some((limits.minimum, limits.maximum))
    }
}

/// A rejected field or drop stays in the editor and never clears a valid redo branch.
pub(in crate::shell::editor) fn refusal(reason: WindowRefusal) -> String {
    match reason {
        WindowRefusal::Edit(Refusal::Invalid) => t!("editor.windows.invalid").to_string(),
        WindowRefusal::Edit(why) => strip::refusal(why),
        WindowRefusal::NameTaken => t!("presets.taken").to_string(),
        WindowRefusal::TooSmall { minimum: [w, h] } => {
            format!("{} · {w} × {h}", t!("editor.minimum"))
        }
        WindowRefusal::TooLarge { maximum: [w, h] } => {
            format!("{} · {w} × {h}", t!("editor.windows.maximum"))
        }
        WindowRefusal::InvalidMonitor => t!("editor.windows.display_error").to_string(),
        WindowRefusal::LastMain => t!("editor.windows.last_main").to_string(),
        _ => t!("editor.windows.invalid").to_string(),
    }
}

impl Editor {
    /// Keep a window-specific refusal such as losing the last Main tab on the affected dock.
    pub(in crate::shell::editor) fn refuse_window(
        &mut self,
        reason: WindowRefusal,
        cx: &mut Context<Self>,
    ) {
        if let WindowRefusal::Edit(why) = reason {
            self.refuse(why, cx);
        } else {
            self.issue = Some(Issue::Window(reason));
            cx.notify();
        }
    }

    /// A single window gesture has the same durability boundary as an accepted block edit.
    fn apply_window(&mut self, op: WindowOp, zoom: f32, cx: &mut Context<Self>) -> bool {
        if self.saving {
            return false;
        }
        match self.record.draft.apply_window(op, GAP, zoom) {
            Ok(()) => {
                self.changed(cx);
                true
            }
            Err(WindowRefusal::Edit(Refusal::SamePlace)) => true,
            Err(error) => {
                self.issue = Some(Issue::Window(error));
                cx.notify();
                false
            }
        }
    }
}

impl Screen {
    /// Inspect live hosts once on opening the page. A form repaint never enumerates OS windows.
    pub(in crate::shell::editor) fn show_page(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.read(cx).saving || !self.finish_window_field(cx) {
            return;
        }
        window.blur();
        self.cancel_gesture(cx);
        self.pane.page = page;
        self.pane.dismiss();
        if page != Page::Blocks {
            self.editor.update(cx, |e, c| e.select(None, c));
        }
        self.pane.sync_look(&self.editor, window, cx);
        if page == Page::Windows {
            self.refresh_desktop(window, cx);
            self.sync_windows(cx);
        }
        cx.notify();
    }

    /// Bounds and activation changes can reveal a different monitor arrangement or
    /// a host closed on the native desktop while the editor was in the background.
    pub(in crate::shell::editor) fn refresh_desktop(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane.page != Page::Windows && self.desk.opened.is_none() {
            return;
        }
        let (monitors, desktop) = monitor_map::displays(cx);
        let zoom = window.content_zoom();
        if self.desk.monitors != monitors || self.desk.desktop != desktop || self.desk.zoom != zoom
        {
            self.cancel_gesture(cx);
            self.desk.monitors = monitors;
            self.desk.desktop = desktop;
            self.desk.zoom = zoom;
        }
        let raw = crate::window::windowing::window_geom_rect(window, cx);
        let display = window.display(cx).and_then(|d| d.uuid().ok());
        self.desk.main = geometry::relative(raw, display, &self.desk.monitors);
        let e = self.editor.read(cx);
        if e.record.draft.view().windows.is_none() && self.desk.paused.is_none() {
            self.desk.captured =
                hosts::open_windows(e.backend.read(cx), &e.group, e.mode, window, cx).ok();
        }
        if self.pane.page == Page::Windows && !self.desk.fields.editing() {
            self.sync_fields(cx);
        }
        cx.notify();
    }

    /// Reconcile presentation-only state after undo, redo, reset or an accepted edit.
    pub(in crate::shell::editor) fn sync_windows(&mut self, cx: &mut Context<Self>) {
        self.desk.titles.take();
        self.desk.preview = None;
        self.desk.placed_main = self.editor.read(cx).record.draft.places_main();
        let set = self.editor.read(cx).record.draft.view().windows.as_ref();
        if set.is_some() {
            self.desk.paused = None;
        }
        if let DockId::Window(id) = self.desk.selected
            && set.and_then(|s| s.get(id)).is_none()
        {
            self.desk.selected = DockId::Main;
        }
        if let Some(id) = self.desk.opened
            && !set.and_then(|s| s.get(id)).is_some_and(|w| w.enabled)
        {
            self.desk.opened = None;
            self.desk.offset = None;
        }
        if self.pane.page == Page::Windows {
            self.sync_fields(cx);
        }
    }

    /// Release a drag or a typed value against its original id.
    pub(in crate::shell::editor) fn window_edit(
        &mut self,
        op: WindowOp,
        cx: &mut Context<Self>,
    ) -> bool {
        self.editor
            .update(cx, |e, c| e.apply_window(op, self.desk.zoom, c))
    }

    /// Disable without destroying the in-progress desktop. A new enable takes the open set,
    /// while a second enable in this editing session restores the set just switched off.
    fn include_windows(&mut self, on: bool, window: &Window, cx: &mut Context<Self>) {
        let e = self.editor.read(cx);
        if e.saving || on == e.record.draft.view().windows.is_some() {
            return;
        }
        if on {
            let capture = self
                .desk
                .paused
                .clone()
                .or_else(|| self.desk.captured.take())
                .or_else(|| {
                    hosts::open_windows(e.backend.read(cx), &e.group, e.mode, window, cx).ok()
                });
            let Some((windows, blocks)) = capture else {
                self.editor.update(cx, |e, c| {
                    e.issue = Some(Issue::Capture);
                    c.notify();
                });
                return;
            };
            if self.window_edit(WindowOp::Enable { windows, blocks }, cx) {
                self.desk.paused = None;
            }
        } else if let Some(set) = &e.record.draft.view().windows {
            let mut entries = e.record.draft.view().blocks.clone();
            let names = set.panel_names().collect::<std::collections::HashSet<_>>();
            entries.entries.retain(|name, _| names.contains(name));
            entries.shown.retain(|name| names.contains(name));
            let paused = (set.clone(), entries);
            if self.window_edit(WindowOp::Disable, cx) {
                self.desk.paused = Some(paused);
            }
        }
    }

    /// A new window starts empty, on the selected monitor when that monitor still exists.
    fn add_window(&mut self, cx: &mut Context<Self>) {
        let Some(set) = self.editor.read(cx).record.draft.view().windows.as_ref() else {
            return;
        };
        let display = self
            .desk
            .rect(set, self.desk.selected)
            .and_then(|r| r.display_uuid);
        let Ok(monitor) = placement::resolve(&self.desk.monitors, display) else {
            return;
        };
        let Ok(id) = PresetWindow::new_id() else {
            self.editor.update(cx, |e, c| e.refuse(Refusal::Invalid, c));
            return;
        };
        let n = set.windows.len() as i32;
        let Some(rect) = monitor.fit(
            GeomRect {
                x: 200 + n * 90,
                y: 140 + n * 70,
                w: 900,
                h: 620,
                maximized: false,
                fullscreen: false,
                display_uuid: Some(monitor.id),
            },
            [0; 2],
        ) else {
            return;
        };
        if self.window_edit(
            WindowOp::Add {
                id,
                name: None,
                rect,
                monitor,
            },
            cx,
        ) {
            self.open_dock(Some(id), cx);
            self.pane.page = Page::Blocks;
            self.pane.library.set_offset(Default::default());
        }
    }

    /// Open a second scene in the same viewport. No platform handle or live entity is moved.
    pub(in crate::shell::editor) fn open_dock(&mut self, id: Option<Uuid>, cx: &mut Context<Self>) {
        let target = id.map_or(DockId::Main, DockId::Window);
        let ok = self.editor.update(cx, |e, c| {
            if e.saving || e.record.draft.open_window(target).is_err() {
                return false;
            }
            if e.selected.take().is_some() {
                c.emit(EditorEvent::Selected);
            }
            c.notify();
            true
        });
        if !ok {
            return;
        }
        self.desk.opened = id;
        self.desk.selected = target;
        self.desk.offset = None;
        self.hover = None;
        self.adding_tab = None;
        self.dirty = true;
        self.sync_fields(cx);
        cx.notify();
    }

    /// Changing the selected row must not close another scene or move focus in its draft.
    pub(in crate::shell::editor) fn select_window(
        &mut self,
        target: DockId,
        cx: &mut Context<Self>,
    ) {
        self.desk.selected = target;
        self.editor.update(cx, |e, c| e.select(None, c));
        self.pane.dismiss();
        self.sync_fields(cx);
        cx.notify();
    }

    /// Resolve dimensions from the same rectangle as the miniature before sending a move.
    pub(in crate::shell::editor) fn move_to(
        &mut self,
        target: DockId,
        monitor: Monitor,
        position: [i32; 2],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(set) = &self.editor.read(cx).record.draft.view().windows else {
            return false;
        };
        if target == DockId::Main {
            let Some(rect) = self.desk.saved(set, target) else {
                return false;
            };
            if self.desk.main.is_some_and(|live| {
                live.display_uuid == Some(monitor.id) && [live.x, live.y] == position
            }) {
                return self.desk.placed_main && self.window_edit(WindowOp::FollowMain, cx);
            }
            self.window_edit(
                WindowOp::PlaceMain {
                    monitor,
                    rect: GeomRect {
                        x: position[0],
                        y: position[1],
                        ..rect
                    },
                },
                cx,
            )
        } else {
            self.window_edit(
                WindowOp::Move {
                    target,
                    monitor,
                    position,
                },
                cx,
            )
        }
    }
}

/// Render a scrollable window list below its fixed page tabs.
pub(super) fn view(screen: &Entity<Screen>, width: f32, p: MoonPalette, cx: &App) -> gpui::Div {
    controls::view(screen, width, p, cx)
}
