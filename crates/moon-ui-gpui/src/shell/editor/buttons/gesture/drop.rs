//! Insert against painted midpoints on the closest visible line, preserving every unseen member.

use super::{Drag, Hit, Screen};
use crate::shell::editor::drag;
use gpui::*;
use moon_core::config::presets::{
    edit::{
        EditOp,
        bars::{BarOp, Source},
    },
    sections::bars::{BarId, Item},
};

/// Remove a moving source from the destination index only when it precedes that gap.
pub(super) fn adjust(slot: usize, source: &Source, list: &[Item]) -> usize {
    let before =
        matches!(source, Source::Move(id) if list.iter().take(slot).any(|item| item.place() == id));
    slot.saturating_sub(usize::from(before))
}

/// Several copies of a strip can share the same ids. Ignore every other host and every
/// item outside the clip. More occupies the place of its first folded member.
fn slot(
    lane: Bounds<Pixels>,
    pos: Point<Pixels>,
    row: &BarId,
    items: &[Item],
    spots: &[(Hit, Bounds<Pixels>)],
) -> (usize, Bounds<Pixels>) {
    let mut line = Vec::new();
    let mut distance = None;
    for (hit, rect) in spots {
        if !lane.contains(&rect.center()) {
            continue;
        }
        let place = match hit {
            Hit::Button(place) => place,
            Hit::More(_, ids) => {
                let Some(place) = ids.first() else { continue };
                place
            }
            _ => continue,
        };
        let Some(index) = items.iter().position(|item| item.place() == place) else {
            continue;
        };
        let delta = (rect.center().y - pos.y).abs();
        if let Some(y) = distance {
            // Different heights of neighbours on a centred line can differ by one device pixel.
            if delta > y + px(1.) {
                continue;
            }
            if delta + px(1.) < y {
                line.clear();
            }
        }
        distance = Some(delta);
        line.push((index, *rect));
    }
    line.sort_by_key(|(_, rect)| rect.left());
    let last = items
        .len()
        .saturating_sub(usize::from(*row == BarId::Header));
    let first = if *row == BarId::Header {
        3.min(last)
    } else {
        0
    };
    let (slot, x, slot_rect) = if let Some((i, rect)) = line
        .iter()
        .find(|(i, r)| *i >= first && r.center().x > pos.x)
    {
        (*i, rect.left() - px(4.), *rect)
    } else if let Some((i, rect)) = line.last() {
        let next = if line.iter().any(|(index, _)| index > i) {
            last
        } else {
            i + 1
        };
        (next, rect.right() + px(4.), *rect)
    } else {
        (last, lane.left() + px(10.), lane)
    };
    let x = x.min(lane.right() - px(3.)).max(lane.left());
    let h = (slot_rect.size.height - px(4.)).clamp(px(4.), px(36.));
    let caret = Bounds::new(point(x, slot_rect.center().y - h * 0.5), size(px(3.), h));
    (slot.clamp(first, last), caret)
}

/// A painted gap is in window coordinates even when a dock block enters the row.
pub(in crate::shell::editor) struct Gap {
    pub row: BarId,
    pub index: usize,
    pub lane: Bounds<Pixels>,
    pub caret: Bounds<Pixels>,
}

impl Screen {
    /// Block cards, dock buttons and individual members share the exact same drop surface.
    pub(in crate::shell::editor) fn button_row(
        &self,
        pos: Point<Pixels>,
        source: Option<&Source>,
        cx: &App,
    ) -> Option<Gap> {
        let frame = self.editor.read(cx).buttons.0.borrow();
        let spots = frame.foreground(pos);
        for (hit, rect) in spots.iter().rev() {
            if let Hit::Lane(row) = hit
                && rect.contains(&pos)
            {
                let lite = self.preferences.lite()?;
                let list = lite.row(row);
                let (before, caret) = slot(*rect, pos, row, list, spots);
                let index = source.map_or(before, |source| adjust(before, source, list));
                return Some(Gap {
                    row: row.clone(),
                    index,
                    lane: *rect,
                    caret,
                });
            }
        }
        None
    }
}

impl Drag {
    /// An existing row wins over its containing block, including whitespace in an empty panel.
    pub(super) fn destination(
        &self,
        state: &Screen,
        pos: Point<Pixels>,
        cx: &App,
    ) -> Option<(EditOp, Bounds<Pixels>, Option<Bounds<Pixels>>)> {
        if let Some(pane) = state
            .pane
            .bounds
            .get()
            .filter(|bounds| bounds.contains(&pos))
        {
            if !self.from_pane
                && !self.spare
                && let Source::Move(id) = &self.source
            {
                return Some((EditOp::Bars(BarOp::Remove(id.clone())), pane, None));
            }
            return None;
        }
        if let Some(gap) = state.button_row(pos, Some(&self.source), cx) {
            let op = BarOp::Place {
                source: self.source.clone(),
                row: gap.row,
                index: gap.index,
            };
            return Some((EditOp::Bars(op), gap.lane, Some(gap.caret)));
        }
        let (EditOp::Place { target, .. }, rect, caret) =
            drag::destination(state, &self.motion.source, pos)?
        else {
            return None;
        };
        let op = match &self.source {
            Source::Move(place)
                if self.key == moon_core::config::presets::sections::bars::OWN_BUTTON =>
            {
                EditOp::ButtonToBlock {
                    place: place.clone(),
                    target,
                }
            }
            _ => EditOp::PlaceButton {
                source: self.source.clone(),
                target,
            },
        };
        Some((op, rect, caret))
    }
}
