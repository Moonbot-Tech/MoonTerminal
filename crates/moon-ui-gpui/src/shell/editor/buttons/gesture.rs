//! A row gesture owns the pressed placement. Refolding during a drag cannot change the source.

mod drop;
mod paint;

use gpui::*;
use moon_core::config::presets::{
    DockId,
    edit::{
        EditOp, Source as Block,
        bars::{BarOp, Source},
    },
    ids::BlockKind,
    sections::bars::{self, BarId, PlaceId, controls},
};

use super::super::drag::{BlockDrag, Gesture};
use super::{LiteView, Screen, marks::Hit};

/// A click on a shelf chip places it. A click on an existing member selects it.
pub(in crate::shell::editor) struct Drag {
    pub(in crate::shell::editor) motion: BlockDrag,
    source: Source,
    spare: bool,
    from_pane: bool,
    key: String,
    count: Option<usize>,
    row: BarId,
}

/// Resolve a source against this preview once, before a click or refit can move it.
fn origin<'a>(rows: &'a LiteView, source: &'a Source) -> Option<(BarId, &'a str, Option<usize>)> {
    let (row, key, count) = match source {
        Source::Move(place) | Source::Duplicate(place) => {
            let (row, item) = rows.placements().find(place)?;
            (row.clone(), item.key(), item.count())
        }
        Source::Button(_) => (BarId::Trading, bars::OWN_BUTTON, None),
        Source::Add(key) => (controls::home(key)?, *key, None),
        Source::Return(item) => (controls::home(item.key())?, item.key(), item.count()),
    };
    Some((row, key, count))
}

impl Screen {
    /// Resolve a missing strip on demand, so repainting the library never walks history.
    fn returning(&self, source: Source, cx: &App) -> Source {
        match source {
            Source::Add(key) => self.editor.read(cx).record.draft.shelf_source(key),
            _ => source,
        }
    }

    /// The heading and the activation of a private shelf chip must agree even if its window closed.
    pub(in crate::shell::editor) fn private_home(
        &self,
        rows: &LiteView,
        source: &Source,
        cx: &App,
    ) -> BarId {
        let view = self.editor.read(cx).record.draft.view();
        if let Some((row, _, _)) = origin(rows, source)
            && view.row_state(&row) == bars::RowState::Shown
        {
            return row;
        }
        if view.row_state(&BarId::Chart) == bars::RowState::Shown {
            BarId::Chart
        } else {
            BarId::Trading
        }
    }

    /// Read in reverse paint order. A menu can cover the trading strip or a block underneath it.
    pub(in crate::shell::editor) fn press_button(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marks = self.editor.read(cx).buttons.clone();
        let hit = marks
            .0
            .borrow()
            .foreground(pos)
            .iter()
            .rev()
            .find_map(|(hit, rect)| {
                (rect.contains(&pos) && !matches!(hit, Hit::Lane(_) | Hit::Scroll(_) | Hit::Window))
                    .then(|| hit.clone())
            });
        // A folded menu can straddle two previews. Its trigger already focused the owner.
        if matches!(hit, Some(Hit::More(..) | Hit::Button(_))) {
            if !self.finish_window_field(cx) {
                return true;
            }
            let surface = self
                .layout
                .surface(pos - self.bounds.origin)
                .or_else(|| self.layout.dock(DockId::Main));
            if let Some(projection) = surface.map(|s| s.projection)
                && !self
                    .editor
                    .update(cx, |e, cx| e.focus_surface(projection, cx))
            {
                return true;
            }
        }
        if let Some(Hit::More(key, _)) = hit {
            window.blur();
            marks.toggle(key);
            return true;
        }
        let menu = matches!(hit, Some(Hit::Folded(_)));
        if marks.dismiss() && !menu {
            cx.notify();
            return true;
        }
        let Some(Hit::Button(place) | Hit::Folded(place)) = hit else {
            return false;
        };
        let Some(rows) = self.preferences.lite() else {
            return false;
        };
        let Some((_, item)) = rows.placements().find(&place) else {
            return false;
        };
        if controls::PINNED.contains(&item.key()) {
            return false;
        }
        self.carry_button(Source::Move(place), false, pos, window, cx);
        true
    }

    /// The inspector shelf starts exactly the same motion as a placement in the window.
    pub(in crate::shell::editor) fn carry_button(
        &mut self,
        source: Source,
        spare: bool,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rows) = self.preferences.lite() else {
            return;
        };
        let source = self.returning(source, cx);
        let Some((row, key, count)) = origin(&rows, &source) else {
            return;
        };
        let count = if key == controls::SELLS
            && count.unwrap_or(0) == 0
            && !matches!(source, Source::Duplicate(_))
        {
            Some(moon_core::config::lite::SELL_BUTTONS_MAX)
        } else {
            count
        };
        if self.editor.read(cx).saving {
            return;
        }
        window.blur();
        self.gesture = Some(Gesture::Control(Box::new(Drag {
            key: key.to_owned(),
            spare,
            from_pane: self.pane.bounds.get().is_some_and(|b| b.contains(&pos)),
            row,
            count,
            motion: BlockDrag::new(
                Block::New(if key == bars::OWN_BUTTON {
                    BlockKind::Button
                } else {
                    BlockKind::Buttons
                }),
                pos,
                32.,
            ),
            source,
        })));
        cx.notify();
    }

    /// Restore at home if available. A closed chart strip must not swallow a shelf click.
    pub(in crate::shell::editor) fn add_spare(&self, source: Source, cx: &mut App) {
        let Some(rows) = self.preferences.lite() else {
            return;
        };
        let source = self.returning(source, cx);
        let Some((_, key, _)) = origin(&rows, &source) else {
            return;
        };
        let mut row = if key == bars::OWN_BUTTON {
            self.private_home(&rows, &source, cx)
        } else {
            controls::home(key).unwrap_or(BarId::Trading)
        };
        if matches!(row, BarId::Chart | BarId::Detects)
            && self.editor.read(cx).record.draft.view().row_state(&row) == bars::RowState::Off
        {
            row = BarId::Trading;
        }
        let list = rows.row(&row);
        let slot = list.len().saturating_sub(usize::from(row == BarId::Header));
        let index = drop::adjust(slot, &source, list);
        self.editor.update(cx, |e, cx| {
            e.put_button(EditOp::Bars(BarOp::Place { source, row, index }), cx)
        });
    }
}

impl Drag {
    /// A duplicate with the same command has its own identity and stays fully visible.
    pub(in crate::shell::editor) fn moving_place(&self) -> Option<&PlaceId> {
        match &self.source {
            Source::Move(id) if self.motion.moving => Some(id),
            _ => None,
        }
    }

    /// Reuse an answer until the order, slot or receiving panel changes.
    pub(in crate::shell::editor) fn sample(
        &mut self,
        state: &Screen,
        pos: Point<Pixels>,
        cx: &App,
    ) {
        if !self.motion.advance(pos) {
            return;
        }
        let Some((op, rect, caret)) = self.destination(state, pos, cx) else {
            self.motion.leave();
            return;
        };
        self.motion.stage(state, op, rect, caret, cx);
    }

    /// A release rechecks the proposal against the current draft. It can commit at most one edit.
    pub(in crate::shell::editor) fn release(self, state: &Screen, cx: &mut App) {
        if !self.motion.moving
            || (self.from_pane
                && !self.spare
                && state
                    .pane
                    .bounds
                    .get()
                    .is_some_and(|b| b.contains(&self.motion.position)))
        {
            if self.spare {
                state.add_spare(self.source, cx);
            } else if let Source::Move(place) = self.source {
                state.editor.update(cx, |e, cx| e.choose_button(place, cx));
            }
            return;
        }
        self.motion.release(state, cx);
    }
}
