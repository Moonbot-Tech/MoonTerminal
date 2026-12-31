//! Pointer ownership and placement. All coordinates passed to the draft are scene-local.

use gpui::*;
use moon_core::config::presets::edit::windows::WindowRefusal;
use moon_core::config::presets::{
    DockId, PresetMode,
    allocate::need,
    edit::{EditOp, Landing, Refusal, Side, Source, Target, bars::BarOp},
    ids::{BlockKind, kind_of},
    sections::bars::{self, BarId},
};

use super::{
    Screen, buttons,
    dividers::Resize,
    float::{FrameGesture, Projection},
    gate,
    pane::{self, chart},
    scene::{Leaf, Quick, bounds},
};

/// Never infer a new source from the block under the pointer after a drag starts.
pub(super) enum Gesture {
    Block(BlockDrag),
    Control(Box<buttons::Drag>),
    Resize(Resize),
    Scale(pane::ScaleDrag),
    Button(String, Command),
    Reorder(pane::Reorder),
    Window(pane::monitor_map::Adjustment),
    Frame(FrameGesture),
}

/// A button acts on release only when the pointer is still on the same command.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Command {
    Quick(Quick),
    Chart(chart::Action),
    DockTabs,
}

/// A short press selects an instance or inserts a card. Crossing the threshold starts a drag.
pub(super) struct BlockDrag {
    pub source: Source,
    start: Point<Pixels>,
    pub position: Point<Pixels>,
    pub height: f32,
    pub moving: bool,
    surface: Projection,
    proposal: Option<Proposal>,
}

/// The operation accepted on release is the same operation that supplied the displayed rectangle.
pub(super) struct Proposal {
    pub refusal: Option<WindowRefusal>,
    pub op: EditOp,
    pub result: Result<Landing, Refusal>,
    pub fallback: Bounds<Pixels>,
    pub caret: Option<Bounds<Pixels>>,
}

impl BlockDrag {
    /// Preserve the source's native scale. A strip keeps its own height.
    pub(super) fn new(source: Source, start: Point<Pixels>, height: f32) -> Self {
        Self {
            source,
            start,
            position: start,
            height: height.min(170.),
            moving: false,
            surface: Projection::main(Size::default()),
            proposal: None,
        }
    }

    /// A carried control and a whole block use the same threshold in window coordinates.
    pub(super) fn advance(&mut self, pos: Point<Pixels>) -> bool {
        self.position = pos;
        let delta = pos - self.start;
        self.moving |= delta.x.abs().max(delta.y.abs()) >= px(4.);
        self.moving
    }

    /// Keep a drop outside the editor from reusing a target left by the last sample.
    pub(super) fn leave(&mut self) {
        self.proposal = None;
    }

    /// Moving between pixels of the same drop zone should not simulate an edit each time.
    fn sample(&mut self, state: &Screen, pos: Point<Pixels>, cx: &App) {
        if !self.advance(pos) {
            return;
        }
        let button = match &self.source {
            Source::New(BlockKind::Button) | Source::Library(BlockKind::Button, _) => true,
            Source::Existing(name) => kind_of(name) == Some(BlockKind::Button),
            _ => false,
        };
        let row = button.then(|| state.button_row(pos, None, cx)).flatten();
        let drop = row
            .map(|gap| {
                (
                    EditOp::ButtonToRow {
                        source: self.source.clone(),
                        row: gap.row,
                        index: gap.index,
                    },
                    gap.lane,
                    Some(gap.caret),
                )
            })
            .or_else(|| destination(state, &self.source, pos));
        let Some((op, fallback, caret)) = drop else {
            self.proposal = None;
            return;
        };
        self.stage(state, op, fallback, caret, cx);
    }

    /// Use the same destination projection for moving a block, a panel member or an
    /// individual row button. The terminal rows lie outside the dock's rectangle.
    pub(super) fn stage(
        &mut self,
        state: &Screen,
        op: EditOp,
        fallback: Bounds<Pixels>,
        caret: Option<Bounds<Pixels>>,
        cx: &App,
    ) {
        let draft = &state.editor.read(cx).record.draft;
        let surface = match &op {
            EditOp::Remove(_) | EditOp::Bars(BarOp::Remove(_)) => {
                state.layout.dock(draft.focused_window())
            }
            EditOp::ButtonToRow {
                row: BarId::Header | BarId::Trading,
                ..
            }
            | EditOp::Bars(BarOp::Place {
                row: BarId::Header | BarId::Trading,
                ..
            }) => state.layout.dock(DockId::Main),
            _ => state.layout.surface(self.position - state.bounds.origin),
        };
        let Some(surface) = surface.map(|s| s.projection) else {
            self.proposal = None;
            return;
        };
        if self.surface != surface {
            self.proposal = None;
            self.surface = surface;
        }
        let mut refusal = None;
        self.propose(op, fallback, caret, |op| {
            draft
                .preview_for(surface.target, op, surface.area)
                .map_err(|why| {
                    refusal = Some(why);
                    why.into()
                })
        });
        if refusal.is_some()
            && let Some(proposal) = self.proposal.as_mut()
        {
            proposal.refusal = refusal;
        }
    }

    /// Keep a refused answer for the entire zone, including a return to the source slot.
    fn propose(
        &mut self,
        op: EditOp,
        fallback: Bounds<Pixels>,
        caret: Option<Bounds<Pixels>>,
        preview: impl FnOnce(&EditOp) -> Result<Landing, Refusal>,
    ) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|p| p.op == op && p.fallback == fallback && p.caret == caret)
        {
            return;
        }
        let result = preview(&op);
        self.proposal = Some(Proposal {
            refusal: None,
            op,
            result,
            fallback,
            caret,
        });
    }

    /// Drawing and release use one projection. Returning to the original slot has no target.
    pub(super) fn target(&self) -> Option<(Projection, &Proposal)> {
        self.proposal
            .as_ref()
            .filter(|p| p.result != Err(Refusal::SamePlace))
            .map(|p| (self.surface, p))
    }

    /// Do not commit a stale highlight if geometry changed between the last move and release.
    pub(super) fn release(self, state: &Screen, cx: &mut App) {
        state.editor.update(cx, |e, cx| {
            if !self.moving {
                match self.source {
                    Source::New(kind) => e.place_card(kind, None, cx),
                    Source::Library(kind, id) => e.place_card(kind, Some(id), cx),
                    Source::Existing(name) => e.select(Some(name), cx),
                    Source::Copy(_) => {}
                }
                return;
            }
            let Some((surface, proposal)) = self.target() else {
                return;
            };
            if state
                .layout
                .dock(surface.target)
                .is_none_or(|s| s.projection != surface)
            {
                return;
            }
            let current = e
                .record
                .draft
                .preview_for(surface.target, &proposal.op, surface.area);
            if let Err(why) = current {
                if why != WindowRefusal::Edit(Refusal::Bars(bars::Refusal::SamePlace)) {
                    e.refuse_window(why, cx);
                }
            } else if current.as_ref().ok() == proposal.result.as_ref().ok()
                && e.focus_surface(surface, cx)
            {
                if matches!(proposal.op, EditOp::Remove(_)) {
                    let _ = e.apply(proposal.op.clone(), cx);
                } else if matches!(
                    proposal.op,
                    EditOp::ButtonToRow { .. } | EditOp::PlaceButton { .. } | EditOp::Bars(_)
                ) {
                    e.put_button(proposal.op.clone(), cx);
                } else {
                    e.place(proposal.op.clone(), cx);
                }
            }
        });
    }
}

impl super::Editor {
    /// Pointer and keyboard select a library definition by id or create a fresh placement.
    pub(super) fn place_card(
        &mut self,
        kind: BlockKind,
        link: Option<moon_core::config::presets::library::LibraryId>,
        cx: &mut Context<Self>,
    ) {
        self.place(
            link.map_or(EditOp::Add(kind), |id| EditOp::Link(kind, id)),
            cx,
        );
    }
}

/// A card inside the marked side panel receives a normal GPUI press.
pub(super) fn card(
    screen: &Entity<Screen>,
    kind: BlockKind,
    pos: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    library_card(screen, kind, None, pos, window, cx);
}

/// Keep the same address through a short press, a moving preview and the final admission.
pub(super) fn library_card(
    screen: &Entity<Screen>,
    kind: BlockKind,
    link: Option<moon_core::config::presets::library::LibraryId>,
    pos: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    window.blur();
    screen.update(cx, |state, cx| {
        if state.editor.read(cx).saving {
            return;
        }
        let height = need(kind).preferred[1].unwrap_or(170.);
        state.gesture = Some(Gesture::Block(BlockDrag::new(
            link.map_or(Source::New(kind), |id| Source::Library(kind, id)),
            pos,
            height,
        )));
        cx.notify();
    });
}

/// Window capture must precede the lock. The preview underneath never receives the press.
pub(super) fn listen(screen: &Entity<Screen>) -> impl IntoElement {
    let screen = screen.downgrade();
    canvas(
        |_, _, _| (),
        move |_, (), window, cx| {
            if let Some(state) = screen.upgrade() {
                state.read(cx).editor.read(cx).buttons.begin_frame();
            }
            let wheel = screen.clone();
            window.on_mouse_event::<ScrollWheelEvent>(move |event, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = wheel.update(cx, |state, cx| {
                        if state.enabled(window, cx)
                            && state.editor.read(cx).buttons.wheel(event, window)
                        {
                            cx.notify();
                            cx.stop_propagation();
                        }
                    });
                }
            });
            let down = screen.clone();
            window.on_mouse_event::<MouseDownEvent>(move |ev, phase, w, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    let _ = down.update(cx, |state, cx| state.press(ev.position, w, cx));
                }
            });
            let exit = screen.clone();
            window.on_mouse_event::<MouseExitEvent>(move |_, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = exit.update(cx, |state, cx| {
                        let marks = state.editor.read(cx).buttons.clone();
                        marks.hover_menu(None, cx);
                    });
                }
            });
            let sample = screen.clone();
            window.on_mouse_event::<MouseMoveEvent>(move |ev, phase, w, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = sample.update(cx, |state, cx| {
                        state.motion(
                            ev.position,
                            ev.pressed_button == Some(MouseButton::Left),
                            w,
                            cx,
                        )
                    });
                }
            });
            window.on_mouse_event::<MouseUpEvent>(move |ev, phase, w, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    let _ = screen.update(cx, |state, cx| state.release(ev.position, w, cx));
                }
            });
        },
    )
    .absolute()
    .size_0()
}

impl Screen {
    /// A modal above a live scene owns even the capture phase of pointer input.
    fn enabled(&self, w: &Window, cx: &App) -> bool {
        let e = self.editor.read(cx);
        !e.saving
            && e.window == w.window_handle()
            && gate::is_edited(e.backend.read(cx), e.window)
            && !gate::dialog_open(w, cx)
    }

    /// Only the editor itself may interpret presses within a covered preview or AUTO rail.
    fn press(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled(window, cx) {
            return;
        }
        self.cancel_gesture(cx);
        if self.press_button(pos, window, cx) {
            self.adding_tab = None;
            cx.notify();
            return;
        }
        let local = pos - self.bounds.origin;
        if self.adding_tab.is_some()
            && self
                .layout
                .hit(local)
                .is_none_or(|leaf| !matches!(command(leaf, local, true), Some(Command::Chart(_))))
        {
            self.adding_tab = None;
            cx.notify();
        }
        if !self.bounds.contains(&pos) {
            if self.editor.read(cx).mode == PresetMode::Auto
                && local.x < px(0.)
                && local.x >= -px(super::GAP)
                && local.y >= px(0.)
                && local.y < self.bounds.size.height
            {
                if !self.finish_window_field(cx) {
                    return;
                }
                window.blur();
                let main = Projection::main(self.bounds.size);
                if !self.editor.update(cx, |e, c| e.focus_surface(main, c)) {
                    return;
                }
                self.gesture = Some(Gesture::Resize(Resize::rail(self, pos)));
                cx.notify();
            }
            return;
        }
        if !self.finish_window_field(cx) {
            return;
        }
        window.blur();
        let Some(surface) = self.layout.surface(local) else {
            return;
        };
        let projection = surface.projection;
        if let Some(gesture) = FrameGesture::begin(self, projection, pos, cx) {
            if matches!(gesture, Gesture::Frame(FrameGesture::Move { .. }))
                && !self
                    .editor
                    .update(cx, |e, c| e.focus_surface(projection, c))
            {
                return;
            }
            self.gesture = Some(gesture);
            cx.notify();
            return;
        }
        if !self
            .editor
            .update(cx, |e, c| e.focus_surface(projection, c))
        {
            return;
        }
        if let Some(gap) = surface
            .dividers
            .iter()
            .find(|gap| projection.project(bounds(gap.rect)).contains(&local))
        {
            self.gesture = Resize::split(self, gap.clone(), pos, cx).map(Gesture::Resize);
        } else if let Some(leaf) = self.layout.hit(local) {
            let active = self.hover.as_ref() == Some(&leaf.name)
                || self.editor.read(cx).selected.as_ref() == Some(&leaf.name);
            if let Some(cmd) = command(leaf, local, active) {
                self.gesture = Some(Gesture::Button(leaf.name.clone(), cmd));
            } else {
                let name = leaf
                    .tabs
                    .iter()
                    .find(|tab| tab.rect.contains(&local))
                    .map_or_else(|| leaf.name.clone(), |tab| tab.name.clone());
                self.gesture = Some(Gesture::Block(BlockDrag::new(
                    Source::Existing(name),
                    pos,
                    leaf.rect.size.height.as_f32(),
                )));
            }
        } else {
            self.editor.update(cx, |e, cx| e.select(None, cx));
        }
        cx.notify();
    }

    /// Suppress repaint on ordinary pointer movement within a single block.
    fn motion(&mut self, pos: Point<Pixels>, held: bool, w: &Window, cx: &mut Context<Self>) {
        let enabled = self.enabled(w, cx);
        let marks = self.editor.read(cx).buttons.clone();
        marks.hover_menu((enabled && !held).then_some(pos), cx);
        if !enabled {
            return;
        }
        if self.gesture.is_some() {
            if !held {
                self.cancel_gesture(cx);
                return;
            }
            self.sample(pos, w, cx);
            cx.notify();
        } else {
            let hover = self.layout.hit(pos - self.bounds.origin).map(|l| &l.name);
            if self.hover.as_ref() != hover {
                self.hover = hover.cloned();
                cx.notify();
            }
        }
    }

    /// Fold the last sample into the gesture even on platforms which coalesce pointer moves.
    fn sample(&mut self, pos: Point<Pixels>, window: &Window, cx: &mut App) {
        let Some(mut gesture) = self.gesture.take() else {
            return;
        };
        match &mut gesture {
            Gesture::Block(block) => block.sample(self, pos, cx),
            Gesture::Control(button) => button.sample(self, pos, cx),
            Gesture::Resize(resize) => resize.sample(self, pos, cx),
            Gesture::Scale(slider) => slider.sample(self, pos, window, cx),
            Gesture::Reorder(row) => row.sample(pos),
            Gesture::Window(change) => change.sample(self, pos, cx),
            Gesture::Frame(change) => change.sample(self, pos),
            Gesture::Button(..) => {}
        }
        self.gesture = Some(gesture);
    }

    /// Outside drops cancel. Buttons and rows always retain their original instance identity.
    fn release(&mut self, pos: Point<Pixels>, w: &Window, cx: &mut Context<Self>) {
        if self.gesture.is_none() || !self.enabled(w, cx) {
            return;
        }
        self.sample(pos, w, cx);
        self.carried = None;
        match self.gesture.take() {
            Some(Gesture::Block(block)) => block.release(self, cx),
            Some(Gesture::Control(button)) => button.release(self, cx),
            Some(Gesture::Resize(resize)) => resize.finish(self, true, cx),
            Some(Gesture::Scale(slider)) => slider.finish(self, true, cx),
            Some(Gesture::Reorder(row)) => row.finish(&self.editor, cx),
            Some(Gesture::Window(change)) => change.finish(self, true, cx),
            Some(Gesture::Frame(change)) => change.finish(self, Some(pos), cx),
            Some(Gesture::Button(name, cmd)) => {
                let local = pos - self.bounds.origin;
                if self.layout.hit(local).is_some_and(|leaf| {
                    leaf.name == name && command(leaf, local, true).as_ref() == Some(&cmd)
                }) {
                    let dock_tabs = cmd == Command::DockTabs;
                    let open = matches!(cmd, Command::Chart(chart::Action::Menu))
                        && self.adding_tab.as_deref() != Some(&name);
                    self.adding_tab = open.then(|| name.clone());
                    self.editor.update(cx, |e, cx| match cmd {
                        Command::Quick(Quick::Duplicate) => e.place(EditOp::Duplicate(name), cx),
                        Command::Quick(Quick::Remove) => {
                            let _ = e.apply(EditOp::Remove(name), cx);
                        }
                        Command::Chart(action) => chart::edit(e, &name, action, cx),
                        Command::DockTabs => e.select(Some(name), cx),
                    });
                    if dock_tabs {
                        // Selection resets the previous form before this list opens.
                        cx.defer_in(w, |state, _, cx| {
                            state.pane.open_dock_tabs();
                            cx.notify();
                        });
                    }
                }
            }
            None => {}
        }
        cx.notify();
    }

    /// Escape and loss of activation restore an unfinished resize or slider and clear its overlay.
    pub(super) fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        match gesture {
            Gesture::Resize(resize) => resize.finish(self, false, cx),
            Gesture::Window(change) => change.finish(self, false, cx),
            Gesture::Frame(change) => change.finish(self, None, cx),
            Gesture::Scale(slider) => slider.finish(self, false, cx),
            _ => {}
        }
        self.carried = None;
        cx.notify();
    }

    /// Only a started drag obscures the source and paints the block under the pointer.
    pub(super) fn block_drag(&self) -> Option<&BlockDrag> {
        match &self.gesture {
            Some(Gesture::Block(block)) if block.moving => Some(block),
            _ => None,
        }
    }

    /// Hide corner actions during any block move.
    pub(super) fn dragging_block(&self) -> bool {
        self.block_drag().is_some()
            || matches!(&self.gesture, Some(Gesture::Control(drag)) if drag.motion.moving)
    }

    /// An existing entity must not be mounted a second time in its moving preview.
    pub(super) fn moving(&self, name: &str) -> bool {
        self.block_drag()
            .is_some_and(|block| matches!(&block.source,Source::Existing(n) if n==name))
    }
}

/// Map the corner buttons and both strips without activating the underlying view.
fn command(leaf: &Leaf, pos: Point<Pixels>, active: bool) -> Option<Command> {
    if leaf.overflow.is_some_and(|more| more.contains(&pos)) {
        return Some(Command::DockTabs);
    }
    if active
        && let Some(rect) = leaf.quick()
        && rect.contains(&pos)
    {
        return Some(Command::Quick(if pos.x < rect.center().x {
            Quick::Duplicate
        } else {
            Quick::Remove
        }));
    }
    leaf.chart
        .iter()
        .find(|c| c.rect.contains(&pos))
        .map(|c| Command::Chart(c.action.clone()))
}

/// The nearest side uses either absolute distances or fractions of the individual leaf.
fn nearest(rect: Bounds<Pixels>, pos: Point<Pixels>, relative: bool) -> (Side, f32) {
    let x = if relative {
        rect.size.width.as_f32()
    } else {
        1.
    };
    let y = if relative {
        rect.size.height.as_f32()
    } else {
        1.
    };
    [
        (Side::Left, (pos.x - rect.left()).as_f32() / x),
        (Side::Right, (rect.right() - pos.x).as_f32() / x),
        (Side::Top, (pos.y - rect.top()).as_f32() / y),
        (Side::Bottom, (rect.bottom() - pos.y).as_f32() / y),
    ]
    .into_iter()
    .min_by(|a, b| a.1.total_cmp(&b.1))
    .unwrap_or((Side::Left, 0.))
}

/// Insert before the first midpoint on the right, excluding the moving member from the final index.
fn between(leaf: &Leaf, source: &Source, x: Pixels) -> Option<(Target, Bounds<Pixels>)> {
    let slot = leaf
        .tabs
        .iter()
        .position(|tab| x < tab.rect.center().x)
        .unwrap_or(leaf.tabs.len());
    let before = leaf
        .tabs
        .get(slot)
        .map_or(leaf.tabs.last()?.index + 1, |tab| tab.index);
    let from = leaf
        .members
        .iter()
        .position(|name| matches!(source,Source::Existing(n) if n==name));
    if from.is_some_and(|i| i == before || i + 1 == before) {
        return None;
    }
    let index = before - usize::from(from.is_some_and(|i| i < before));
    let x = leaf
        .tabs
        .get(slot)
        .map_or(leaf.tabs.last()?.rect.right(), |tab| tab.rect.left());
    let caret = Bounds::new(
        point(x - px(1.5), leaf.rect.top() + px(3.)),
        size(px(3.), px(24.)),
    );
    Some((
        Target::Tab {
            strip: leaf.name.clone(),
            index,
        },
        caret,
    ))
}

/// Split edges, tab centres and the outer rim all feed the same core placement operation.
pub(super) fn destination(
    state: &Screen,
    source: &Source,
    pos: Point<Pixels>,
) -> Option<(EditOp, Bounds<Pixels>, Option<Bounds<Pixels>>)> {
    let local = pos - state.bounds.origin;
    if !state.bounds.contains(&pos) {
        if let Source::Existing(name) = source
            && let Some(pane) = state.pane.bounds.get()
            && pane.contains(&pos)
        {
            let mut relative = pane;
            relative.origin -= state.bounds.origin;
            return Some((EditOp::Remove(name.clone()), relative, None));
        }
        return None;
    }
    let surface = state.layout.surface(local)?;
    let whole = surface.projection.body;
    if !whole.contains(&local) {
        return None;
    }
    let leaf = state.layout.hit(local);
    let (side, edge) = nearest(whole, local, false);
    let (target, fallback, caret) = if surface.leaves.is_empty() {
        (Target::Only, whole, None)
    } else if let Some(leaf) = leaf.filter(|leaf| leaf.strip_hit(local)) {
        let (target, caret) = between(leaf, source, local.x)?;
        (target, leaf.rect, Some(caret))
    } else if edge < 14. * surface.projection.scale
        && surface.leaves.len() > 1
        && leaf.is_none_or(|leaf| nearest(leaf.rect, local, true).1 < 0.28)
    {
        (Target::Window { side }, whole, None)
    } else {
        let leaf = leaf?;
        let (side, distance) = nearest(leaf.rect, local, true);
        let same = matches!(source,Source::Existing(n) if leaf.members.contains(n));
        if same && (leaf.members.len() < 2 || distance >= 0.28) {
            return None;
        }
        let target = if distance < 0.28 {
            Target::Edge {
                path: leaf.path.clone(),
                side,
            }
        } else {
            Target::Tab {
                strip: leaf.name.clone(),
                index: leaf.members.len(),
            }
        };
        (target, leaf.rect, None)
    };
    Some((
        EditOp::Place {
            source: source.clone(),
            target,
        },
        fallback,
        caret,
    ))
}

#[cfg(test)]
mod tests;
