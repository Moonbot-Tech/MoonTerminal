//! Reversible window edits and navigation over the same draft as the main dock.

use super::{
    EditError, EditView, Refusal, fold,
    history::{Frame, Journal, MainDrag, WindowHome},
    view::{self, main_tab},
};
use crate::config::layout::GeomRect;
use crate::config::presets::{
    DockEngine, PresetMode, PresetTopology, PresetWindow, SectionCodec, Sections,
    allocate::minimum,
    ids::{BlockKind, kind_of},
    sections::{
        bars,
        blocks::{BLOCKS, BlockSettings, BlocksSection, ChartBlock, ChartTab},
        chart_tabs::TabKind,
        windows::{
            self, DockId, WINDOWS, WindowsSection,
            placement::{Monitor, resolve},
        },
    },
};
use std::collections::BTreeSet;
use uuid::Uuid;

/// A separate chart needs a Main of its own. Preserve the detached tab and its active selection,
/// even if an imported file gave that Add or Custom the usual Main identifier.
pub fn detached_chart(tab: ChartTab) -> ChartBlock {
    let mut main = main_tab();
    if main.id == tab.id {
        main.id.push('1');
    }
    ChartBlock {
        shown: Some(tab.id.clone()),
        strip: None,
        tabs: vec![main, tab],
    }
}

/// A monitor drag supplies a new display and its work-area-relative offset together.
/// Enabling captures the actual open windows. Adding always starts with an empty dock.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowOp {
    Enable {
        windows: WindowsSection,
        /// Local entries and tab selections for captured panels are part of the same undo step.
        blocks: BlocksSection,
    },
    Disable,
    Add {
        id: Uuid,
        /// None asks the map for a fresh name. A typed empty name is still refused.
        name: Option<String>,
        rect: GeomRect,
        monitor: Monitor,
    },
    Delete(Uuid),
    Rename {
        id: Uuid,
        /// None restores the automatic title, which follows the active blocks.
        name: Option<String>,
    },
    SetEnabled {
        id: Uuid,
        enabled: bool,
    },
    /// A map gesture starts with the actual terminal size, even if a stale hint was saved.
    PlaceMain {
        monitor: Monitor,
        rect: GeomRect,
    },
    /// Moving back to the current native position cancels the outstanding main move.
    FollowMain,
    Move {
        target: DockId,
        monitor: Monitor,
        position: [i32; 2],
    },
    Resize {
        id: Uuid,
        monitors: Vec<Monitor>,
        size: [u32; 2],
    },
}

/// Keep window feedback distinct from the main dock's existing gesture vocabulary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowRefusal {
    Missing,
    Disabled,
    DuplicateId,
    InvalidName,
    NameTaken,
    InvalidMonitor,
    TooSmall { minimum: [u32; 2] },
    TooLarge { maximum: [u32; 2] },
    LastMain,
    Edit(Refusal),
}

impl From<Refusal> for WindowRefusal {
    /// Keep the allocator's exact refusal for a block gesture.
    fn from(reason: Refusal) -> Self {
        Self::Edit(reason)
    }
}

impl From<EditError> for WindowRefusal {
    /// The file limit applies to the complete preset after a window change.
    fn from(error: EditError) -> Self {
        Self::Edit(error.into())
    }
}

impl From<WindowRefusal> for Refusal {
    /// The original main-dock API has no window-specific feedback.
    fn from(reason: WindowRefusal) -> Self {
        match reason {
            WindowRefusal::Edit(reason) => reason,
            _ => Self::Invalid,
        }
    }
}

impl EditView {
    /// All docks reserve their instance names, even when they are not currently being painted.
    pub fn panel_names(&self) -> Vec<String> {
        windows::docks(Some(&self.dock), self.windows.as_ref())
            .flat_map(|d| d.tree.panel_names())
            .collect()
    }

    /// The main dock is always addressable. An inactive window cannot receive gestures.
    pub fn dock_for(&self, target: DockId) -> Option<&PresetTopology> {
        match target {
            DockId::Main => Some(&self.dock),
            DockId::Window(id) => self
                .windows
                .as_ref()?
                .get(id)
                .filter(|w| w.enabled)
                .map(|w| &w.dock),
        }
    }

    /// Mutation only takes place in a temporary projection, before admission into history.
    pub(super) fn dock_mut(&mut self, target: DockId) -> Result<&mut PresetTopology, Refusal> {
        match target {
            DockId::Main => Ok(&mut self.dock),
            DockId::Window(id) => self
                .windows
                .as_mut()
                .and_then(|set| set.windows.iter_mut().find(|w| w.id == id && w.enabled))
                .map(|w| &mut w.dock)
                .ok_or(Refusal::Invalid),
        }
    }

    /// Resolve a drag source by its instance name, never by a stale tree index.
    pub(super) fn owner_of(&self, name: &str) -> Option<DockId> {
        windows::docks(Some(&self.dock), self.windows.as_ref())
            .find(|d| d.enabled && fold::contains(&d.tree.center, name))
            .map(|d| d.id)
    }

    /// Retain the native encoding of untouched docks, including open side roots folded for editing.
    pub(super) fn write_windows(&self, sections: &mut Sections, before: &Self) {
        if self.windows == before.windows {
            return;
        }
        let key = windows::for_mode(self.mode).key();
        let original = windows::effective(sections, self.mode).ok().flatten();
        sections.remove(WINDOWS.key());
        let Some(mut set) = self.windows.clone() else {
            sections.remove(key);
            return;
        };
        if let (Some(prior), Some(raw)) = (&before.windows, original) {
            for w in &mut set.windows {
                if prior.get(w.id).is_some_and(|p| p.dock == w.dock) {
                    if let Some(saved) = raw.get(w.id) {
                        w.dock.clone_from(&saved.dock);
                    }
                }
            }
        }
        sections.insert(key.into(), serde_json::json!(set));
    }

    /// A dragged Main becomes an Add beside the destination's Main. Promotion never evicts a tab.
    pub(super) fn ensure_mains(
        &mut self,
        incoming: Option<&str>,
        setting: bool,
    ) -> Result<(), WindowRefusal> {
        let Some(set) = &self.windows else {
            return Ok(());
        };
        for dock in std::iter::once(&self.dock).chain(set.windows.iter().map(|w| &w.dock)) {
            let charts: Vec<_> = dock
                .panel_names()
                .into_iter()
                .filter(|name| kind_of(name) == Some(BlockKind::Chart))
                .collect();
            if charts.is_empty() {
                continue;
            }
            let mut mains: Vec<_> = charts
                .iter()
                .filter(|name| windows::main_count(self.blocks.entries.get(*name)) > 0)
                .collect();
            if mains.len() == 1 {
                continue;
            }
            if setting {
                return Err(WindowRefusal::LastMain);
            }
            if mains.is_empty() {
                let successor = charts
                    .iter()
                    .find_map(|name| {
                        let entry = self.blocks.entries.get(name)?;
                        match &entry.settings {
                            Some(BlockSettings::Chart(chart)) if chart.tabs.len() < 16 => {
                                Some(name)
                            }
                            _ => None,
                        }
                    })
                    .ok_or(WindowRefusal::LastMain)?;
                let Some(BlockSettings::Chart(chart)) = self
                    .blocks
                    .entries
                    .get_mut(successor)
                    .and_then(|entry| entry.settings.as_mut())
                else {
                    return Err(Refusal::Invalid.into());
                };
                super::ops::promote(chart);
            } else {
                mains.sort_by_key(|name| Some(name.as_str()) == incoming);
                for name in mains.into_iter().skip(1) {
                    let entry = self.blocks.entries.entry(name.clone()).or_default();
                    let settings = entry.settings.get_or_insert_with(|| {
                        BlockSettings::Chart(ChartBlock {
                            tabs: vec![main_tab()],
                            shown: None,
                            strip: None,
                        })
                    });
                    if let BlockSettings::Chart(chart) = settings {
                        for tab in &mut chart.tabs {
                            if tab.kind == TabKind::Main {
                                tab.kind = TabKind::Add;
                                tab.main_detects = None;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// The native title and each edge of the client frame occupy content pixels.
pub const WINDOW_HEADER: f32 = 34.;
const FRAME_EDGE: f32 = 1.;

/// A saved rectangle includes the whole native frame. The dock allocator sees only its body.
pub fn window_body([width, height]: [f32; 2]) -> [f32; 2] {
    [
        (width - 2. * FRAME_EDGE).max(1.),
        (height - WINDOW_HEADER - 2. * FRAME_EDGE).max(1.),
    ]
}

/// Use the same split folding as the draft, without counting hidden side reservations.
/// Fit only after adding the native chrome so a small display can still accept the window.
pub fn window_minimum(
    dock: &PresetTopology,
    gap: f32,
    zoom: f32,
    monitor: Monitor,
) -> Result<[u32; 2], WindowRefusal> {
    let (_, _, max_w, max_h) = monitor
        .logical_work()
        .ok_or(WindowRefusal::InvalidMonitor)?;
    if !zoom.is_finite() || zoom <= 0. || !gap.is_finite() || gap < 0. {
        return Err(Refusal::Invalid.into());
    }
    let [width, height] = if (dock.left.is_some() && !dock.left_closed)
        || (dock.right.is_some() && !dock.right_closed)
        || (dock.bottom.is_some() && !dock.bottom_closed)
    {
        let mut visible = dock.clone();
        fold::fold(&mut visible);
        minimum(&visible.center, gap)
    } else {
        minimum(&dock.center, gap)
    };
    Ok([
        (((width + 2. * FRAME_EDGE) * zoom).ceil().max(320.) as u32).min(max_w),
        (((height + WINDOW_HEADER + 2. * FRAME_EDGE) * zoom)
            .ceil()
            .max(200.) as u32)
            .min(max_h),
    ])
}

/// The same fitted origin bounds a field, a resize handle and the final admission check.
#[derive(Clone, Copy, Debug)]
pub struct WindowLimits {
    pub minimum: [u32; 2],
    pub maximum: [u32; 2],
    fitted: GeomRect,
}

/// The right and bottom edges cannot exceed the work area from the fitted top left.
pub fn window_limits(
    w: &PresetWindow,
    monitor: Monitor,
    gap: f32,
    zoom: f32,
) -> Result<WindowLimits, WindowRefusal> {
    let minimum = window_minimum(&w.dock, gap, zoom, monitor)?;
    let fitted = monitor
        .fit(w.rect, minimum)
        .ok_or(WindowRefusal::InvalidMonitor)?;
    Ok(WindowLimits {
        minimum,
        maximum: [
            monitor.work.2 - fitted.x as u32,
            monitor.work.3 - fitted.y as u32,
        ],
        fitted,
    })
}

/// Reject names that would become ambiguous after the field is trimmed.
fn name_for(
    set: &WindowsSection,
    id: Uuid,
    name: Option<&str>,
) -> Result<Option<String>, WindowRefusal> {
    let Some(name) = name else { return Ok(None) };
    if !windows::valid_name(name) {
        return Err(WindowRefusal::InvalidName);
    }
    let name = name.trim();
    if set
        .windows
        .iter()
        .any(|w| w.id != id && w.name.as_deref().map(str::trim) == Some(name))
    {
        return Err(WindowRefusal::NameTaken);
    }
    Ok(Some(name.into()))
}

/// Check both edges before touching the rectangle. Size refusals never move the origin.
fn resize(
    w: &mut PresetWindow,
    monitor: Monitor,
    size: [u32; 2],
    gap: f32,
    zoom: f32,
) -> Result<(), WindowRefusal> {
    let WindowLimits {
        minimum,
        maximum,
        fitted,
    } = window_limits(w, monitor, gap, zoom)?;
    if size[0] < minimum[0] || size[1] < minimum[1] {
        return Err(WindowRefusal::TooSmall { minimum });
    }
    if size[0] > maximum[0] || size[1] > maximum[1] {
        return Err(WindowRefusal::TooLarge { maximum });
    }
    w.rect = GeomRect {
        w: size[0],
        h: size[1],
        ..fitted
    };
    Ok(())
}

impl WindowsSection {
    /// A stale selection must never edit the next list entry.
    fn window_mut(&mut self, id: Uuid) -> Result<&mut PresetWindow, WindowRefusal> {
        self.windows
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or(WindowRefusal::Missing)
    }

    /// A closed window can be renamed, deleted or enabled but cannot be moved or resized.
    fn enabled_mut(&mut self, id: Uuid) -> Result<&mut PresetWindow, WindowRefusal> {
        let w = self.window_mut(id)?;
        if !w.enabled {
            return Err(WindowRefusal::Disabled);
        }
        Ok(w)
    }

    /// Apply a map edit to a copy. Capturing and releasing the entire set are handled by the draft.
    fn edit(
        &mut self,
        op: WindowOp,
        gap: f32,
        zoom: f32,
        original: Option<&WindowsSection>,
    ) -> Result<(), WindowRefusal> {
        match op {
            WindowOp::Enable { .. } | WindowOp::Disable | WindowOp::FollowMain => {
                return Err(Refusal::SamePlace.into());
            }
            WindowOp::Add {
                id,
                name,
                mut rect,
                monitor,
            } => {
                if self.get(id).is_some() {
                    return Err(WindowRefusal::DuplicateId);
                }
                let dock = PresetTopology {
                    engine: Some(DockEngine::Editor),
                    ..Default::default()
                };
                let name = name_for(self, id, name.as_deref())?;
                let size = [rect.w, rect.h];
                rect = monitor
                    .fit(rect, [0; 2])
                    .ok_or(WindowRefusal::InvalidMonitor)?;
                let mut w = PresetWindow {
                    id,
                    name,
                    enabled: true,
                    rect,
                    dock,
                };
                resize(&mut w, monitor, size, gap, zoom)?;
                self.windows.push(w);
            }
            WindowOp::Delete(id) => {
                let index = self
                    .windows
                    .iter()
                    .position(|w| w.id == id)
                    .ok_or(WindowRefusal::Missing)?;
                self.windows.remove(index);
            }
            WindowOp::Rename { id, name } => {
                let name = name_for(self, id, name.as_deref())?;
                self.window_mut(id)?.name = name;
            }
            WindowOp::SetEnabled { id, enabled } => self.window_mut(id)?.enabled = enabled,
            WindowOp::PlaceMain { monitor, rect } => {
                if rect.w == 0 || rect.h == 0 {
                    return Err(Refusal::Invalid.into());
                }
                self.main = Some(
                    monitor
                        .fit(rect, [0; 2])
                        .ok_or(WindowRefusal::InvalidMonitor)?,
                );
            }
            WindowOp::Move {
                target,
                monitor,
                position: [x, y],
            } => {
                let (rect, floor) = match target {
                    DockId::Main => (self.main.as_mut().ok_or(WindowRefusal::Missing)?, [0; 2]),
                    DockId::Window(id) => {
                        let w = self.enabled_mut(id)?;
                        (&mut w.rect, window_minimum(&w.dock, gap, zoom, monitor)?)
                    }
                };
                *rect = monitor
                    .fit(GeomRect { x, y, ..*rect }, floor)
                    .ok_or(WindowRefusal::InvalidMonitor)?;
                let saved = original.and_then(|set| match target {
                    DockId::Main => set.main,
                    DockId::Window(id) => Some(set.get(id)?.rect),
                });
                restore_implicit_display(rect, monitor, saved);
            }
            WindowOp::Resize { id, monitors, size } => {
                let window = self.enabled_mut(id)?;
                let monitor = resolve(&monitors, window.rect.display_uuid)
                    .map_err(|_| WindowRefusal::InvalidMonitor)?;
                resize(window, monitor, size, gap, zoom)?;
                restore_implicit_display(
                    &mut window.rect,
                    monitor,
                    original.and_then(|set| set.get(id)).map(|w| w.rect),
                );
            }
        }
        Ok(())
    }
}

/// A file without a display hint describes the primary. Keep an explicit change to a
/// different display, but undo the materialized hint on returning to that exact position.
fn restore_implicit_display(rect: &mut GeomRect, monitor: Monitor, saved: Option<GeomRect>) {
    if monitor.primary
        && saved
            == Some(GeomRect {
                display_uuid: None,
                ..*rect
            })
    {
        rect.display_uuid = None;
    }
}

impl WindowHome {
    /// Only the dock, its per-instance settings and its button rows can lose a reservation.
    pub(super) fn owns(mode: PresetMode, key: &str) -> bool {
        let (dock, blocks) = view::keys(mode);
        [dock, blocks, BLOCKS.key(), bars::for_mode(mode).key()].contains(&key)
    }

    /// Save the state immediately before capture, which can differ from the start of the draft.
    fn take(
        view: &mut EditView,
        frame: &mut Frame,
        mut set: WindowsSection,
        blocks: BlocksSection,
    ) -> Result<(), WindowRefusal> {
        set.check().map_err(|_| Refusal::Invalid)?;
        let taken: BTreeSet<_> = set.panel_names().collect();
        if blocks
            .entries
            .keys()
            .chain(&blocks.shown)
            .any(|name| !taken.contains(name))
        {
            return Err(Refusal::Invalid.into());
        }
        if !taken.is_empty() {
            let sections = frame
                .sections
                .iter()
                .filter(|(k, _)| Self::owns(view.mode, k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            view.dock.retain_panels(|name| !taken.contains(name));
            frame.home = Self { taken, sections }.into();
        }
        for w in &mut set.windows {
            fold::fold(&mut w.dock);
        }
        view.blocks.entries.extend(blocks.entries);
        view.blocks
            .shown
            .retain(|name| !blocks.shown.contains(name));
        view.blocks.shown.extend(blocks.shown);
        view.windows = Some(set);
        view.ensure_mains(None, false)
    }

    /// Do not replay an old main layout over later gestures. Only restore the reservations
    /// whose panels have not already been dragged back into the edited main dock.
    fn release(
        &self,
        journal: &Journal,
        dock: &PresetTopology,
        sections: &mut Sections,
    ) -> Result<(), EditError> {
        let mode = journal.start.mode;
        let (layout, entries) = view::keys(mode);
        let present = dock.panel_names();
        let returning: Vec<_> = self
            .taken
            .iter()
            .filter(|n| !present.contains(n))
            .cloned()
            .collect();
        let original = journal.visible(&self.sections, &[])?.dock;
        let mut pruned = journal.visible(&self.sections, &journal.detached)?.dock;
        pruned.retain_panels(|n| !self.taken.contains(n));
        if dock == &pruned {
            restore_key(sections, &self.sections, layout);
        } else {
            let mut merged = dock.clone();
            for (side, old, closed, was_closed) in [
                (
                    &mut merged.left,
                    &original.left,
                    &mut merged.left_closed,
                    original.left_closed,
                ),
                (
                    &mut merged.right,
                    &original.right,
                    &mut merged.right_closed,
                    original.right_closed,
                ),
                (
                    &mut merged.bottom,
                    &original.bottom,
                    &mut merged.bottom_closed,
                    original.bottom_closed,
                ),
            ] {
                let Some((node, size)) = old else { continue };
                let missing: Vec<_> = returning
                    .iter()
                    .filter(|n| fold::contains(node, n))
                    .cloned()
                    .collect();
                if missing.is_empty() {
                    continue;
                }
                let mut live = PresetTopology::default();
                let fraction = if let Some((current, width)) = side.take() {
                    live.center = current;
                    width
                } else {
                    *closed = was_closed;
                    *size
                };
                let reference = PresetTopology {
                    center: node.clone(),
                    ..Default::default()
                };
                fold::restore_detached(&mut live, &reference, &missing, None);
                *side = Some((live.center, fraction));
            }
            let center: Vec<_> = returning
                .iter()
                .filter(|n| fold::contains(&original.center, n))
                .cloned()
                .collect();
            fold::restore_detached(&mut merged, &original, &center, None);
            sections.insert(layout.into(), serde_json::json!(merged));
        }
        for key in BTreeSet::from([BLOCKS.key(), entries]) {
            let old: BlocksSection = view::decode(&self.sections, key)?;
            let mut current: BlocksSection = view::decode(sections, key)?;
            current.entries.retain(|n, _| !returning.contains(n));
            current.entries.extend(
                old.entries
                    .iter()
                    .filter(|(n, _)| returning.contains(n))
                    .map(|(n, v)| (n.clone(), v.clone())),
            );
            current.shown.retain(|n| !returning.contains(n));
            for (i, name) in old.shown.iter().enumerate() {
                if returning.contains(name) {
                    current
                        .shown
                        .insert(i.min(current.shown.len()), name.clone());
                }
            }
            if current == old {
                restore_key(sections, &self.sections, key);
            } else {
                sections.insert(key.into(), serde_json::json!(current));
            }
        }
        let rows = bars::for_mode(mode).key();
        if let (Some(old), Some(current)) = (
            self.sections.get(rows),
            sections.get_mut(rows).and_then(|v| v.as_object_mut()),
        ) {
            for name in returning.iter().filter(|n| bars::panel_name(n)) {
                if let Some(row) = old.get(name) {
                    current.insert(name.clone(), row.clone());
                }
            }
        }
        Ok(())
    }
}

/// Recover even the absence of an implicit section and its original optional field spelling.
fn restore_key(sections: &mut Sections, original: &Sections, key: &str) {
    if let Some(raw) = original.get(key) {
        sections.insert(key.into(), raw.clone());
    } else {
        sections.remove(key);
    }
}

/// Admit a whole window operation or leave the draft and both history branches untouched.
pub(super) fn change(
    journal: &Journal,
    before: &EditView,
    original: Option<&WindowsSection>,
    op: WindowOp,
    gap: f32,
    zoom: f32,
) -> Result<(Frame, EditView), WindowRefusal> {
    if !gap.is_finite() || gap < 0. || !zoom.is_finite() || zoom <= 0. {
        return Err(Refusal::Invalid.into());
    }
    let mut frame = journal.current.clone();
    let mut view = before.clone();
    match op {
        WindowOp::Enable { windows, blocks } if view.windows.is_none() => {
            WindowHome::take(&mut view, &mut frame, windows, blocks)?;
        }
        WindowOp::Disable => {
            view.windows = None;
            frame.identity.main_drag = None;
        }
        WindowOp::FollowMain => {
            let drag = frame.identity.main_drag.take().ok_or(Refusal::SamePlace)?;
            view.windows.as_mut().ok_or(WindowRefusal::Disabled)?.main = drag.previous;
        }
        op => {
            let set = view.windows.as_mut().ok_or(WindowRefusal::Disabled)?;
            // Only a move from the live map can request native placement.
            // A change to a saved hint alone carries no such instruction.
            if matches!(op, WindowOp::PlaceMain { .. }) {
                frame
                    .identity
                    .main_drag
                    .get_or_insert(MainDrag { previous: set.main });
            }
            set.edit(op, gap, zoom, original)?;
        }
    }
    if view.windows == before.windows
        && frame.identity.main_drag == journal.current.identity.main_drag
    {
        return Err(Refusal::SamePlace.into());
    }
    let surviving = view.panel_names();
    for retired in before.windows.iter().flat_map(WindowsSection::panel_names) {
        if !surviving.contains(&retired) {
            view.blocks.entries.remove(&retired);
            view.blocks.shown.retain(|p| p != &retired);
            frame.identity.added.remove(&retired);
        }
    }
    if view.windows.is_none() && !frame.home.taken.is_empty() {
        view.store(&mut frame.sections, &[], None, &journal.numbers, None)?;
        frame
            .home
            .release(journal, &view.dock, &mut frame.sections)?;
        frame.home = Default::default();
    } else {
        view.store(
            &mut frame.sections,
            &journal.detached,
            None,
            &journal.numbers,
            None,
        )?;
    }
    bars::reconcile_stored(&mut frame.sections, view.mode).map_err(|_| Refusal::Invalid)?;
    journal.check(&frame.sections)?;
    let saved = journal.visible(&frame.sections, &journal.detached)?;
    frame.retain_drawn(before, &saved);
    Ok((frame, saved))
}
