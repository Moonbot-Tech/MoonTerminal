//! Simulate a complete placement against the tree the user saw before the drag.

use super::super::{
    Axis, DockId, PresetNode as Node,
    allocate::{minimum, need, set_lengths},
    ids::{BlockKind, issue, kind_of},
    sections::blocks::{BlockEntry, BlockSettings, BooksBlock, CoinRef},
    sections::windows::MAX_BLOCKS,
};
use super::{
    Area, EditView, Landing, Refusal, Side, Source, Target, fold,
    ops::{Layout, direct, locked},
};

/// The divider axis and the new child's order on it.
fn direction(side: Side) -> (Axis, bool) {
    match side {
        Side::Left => (Axis::Horizontal, true),
        Side::Right => (Axis::Horizontal, false),
        Side::Top => (Axis::Vertical, true),
        Side::Bottom => (Axis::Vertical, false),
    }
}

/// Report the workspace the new arrangement actually needs, gaps included.
fn fits(need: [f32; 2], have: [f32; 2]) -> Result<(), Refusal> {
    if (0..2).any(|i| have[i] + 0.001 < need[i]) {
        Err(Refusal::NoRoom { need, have })
    } else {
        Ok(())
    }
}

/// Locate a leaf by stable identity, independent of collapsed slot indexes.
fn path_for(root: &Node, name: &str) -> Result<Vec<u16>, Refusal> {
    if !fold::contains(root, name) {
        return Err(Refusal::UnknownBlock);
    }
    Ok(fold::enclosing(root, &[name.into()]))
}

/// Resolve the final painted rectangle, including for a tab hidden before the edit.
pub(super) fn landing(root: &Node, name: &str, area: Layout<'_>) -> Result<Landing, Refusal> {
    let path = path_for(root, name)?;
    let tab = match fold::at(root, &path) {
        Some(Node::Tabs { panels, .. }) => panels.iter().position(|p| p == name),
        _ => None,
    };
    Ok(Landing {
        name: name.into(),
        rect: area.rect(root, &path)?,
        tab,
    })
}

/// Choose the largest free dimension, keeping dock order for equal candidates.
fn automatic(
    root: &Node,
    source: &Source,
    layout: Layout<'_>,
    kind: BlockKind,
) -> Result<Target, Refusal> {
    if matches!(root, Node::Empty) {
        return Ok(Target::Only);
    }
    let mut best = None;
    let mut fallback = None;
    let mut largest = -1.;
    let mut space = f32::NEG_INFINITY;
    let area = layout.area;
    for slot in layout.slots(root) {
        let Some(node) = fold::at(root, &slot.path) else {
            continue;
        };
        if !matches!(node, Node::Panel { .. } | Node::Tabs { .. }) {
            continue;
        }
        let panels = fold::names(node);
        let index = match source {
            Source::Copy(name) => {
                let Some(i) = panels.iter().position(|p| p == name) else {
                    continue;
                };
                i
            }
            _ => panels.len().saturating_sub(1),
        };
        let Some(strip) = panels.get(index) else {
            continue;
        };
        let have = [slot.rect[2], slot.rect[3]];
        let min = minimum(node, area.gap);
        let new = need(kind).min;
        for (d, side) in [Side::Right, Side::Bottom].into_iter().enumerate() {
            if d == 0 && kind == BlockKind::DetectsStrip {
                continue;
            }
            let free = have[d] - min[d] - area.gap;
            if free >= new[d] && have[1 - d] >= new[1 - d] && free > space {
                best = Some(Target::Edge {
                    path: slot.path.clone(),
                    side,
                });
                space = free;
            }
        }
        let surface = have[0] * have[1];
        if surface > largest {
            largest = surface;
            fallback = Some(Target::Tab {
                strip: strip.clone(),
                index: index + 1,
            });
        }
    }
    best.or(fallback).ok_or(Refusal::UnknownBlock)
}

/// Give copied charts independent identities without changing which tab is open.
fn copy_entry(mut entry: BlockEntry, host: &str) -> BlockEntry {
    if let Some(BlockSettings::Chart(chart)) = &mut entry.settings {
        let occupied: Vec<_> = chart.tabs.iter().map(|t| t.id.clone()).collect();
        for (i, t) in chart.tabs.iter_mut().enumerate() {
            let mut next = format!("{host}~{i:x}");
            while occupied.contains(&next) {
                next.push('0');
            }
            if chart.shown.as_ref() == Some(&t.id) {
                chart.shown = Some(next.clone());
            }
            t.id = next;
        }
    }
    entry
}

/// Keep the same strip addressable even when its identifying tab is the one being moved.
fn destination(
    root: &Node,
    target: &Target,
    moving: Option<&String>,
) -> Result<Vec<String>, Refusal> {
    let node = match target {
        Target::Edge { path, .. } => fold::at(root, path).ok_or(Refusal::Invalid)?,
        Target::Tab { strip, .. } => {
            let path = path_for(root, strip)?;
            fold::at(root, &path).ok_or(Refusal::Invalid)?
        }
        Target::Only | Target::Window { .. } => return Ok(vec![]),
    };
    let mut anchors = fold::names(node);
    anchors.retain(|p| Some(p) != moving);
    if anchors.is_empty() {
        return Err(Refusal::SamePlace);
    }
    Ok(anchors)
}

/// A middle drop needs no extra slot, including on an already compressed workspace.
fn tab(node: &mut Node, name: &str, index: usize) {
    let mut panels = fold::names(node);
    panels.insert(index.min(panels.len()), name.into());
    let strip = Node::Tabs {
        panels,
        active: Some(name.into()),
    };
    *node = match fold::take_fixed(node) {
        Some(px) => Node::Split {
            axis: Axis::Vertical,
            children: vec![(strip, None)],
            fixed_px: Some(px),
        },
        None => strip,
    };
}

/// Scale a run of neighbours by their displayed sizes, freezing each one at its floor.
fn shrink(lengths: &mut [f32], floors: &[f32], mut cost: f32) {
    while cost > 0.001 {
        let total: f32 = lengths
            .iter()
            .zip(floors)
            .filter(|(px, min)| px > min)
            .map(|(px, _)| *px)
            .sum();
        if total <= 0. {
            break;
        }
        let mut given = 0.;
        for (px, min) in lengths.iter_mut().zip(floors) {
            let take = (*px - *min).max(0.).min(cost * (*px / total));
            *px -= take;
            given += take;
        }
        if given <= 0. {
            break;
        }
        cost -= given;
    }
}

/// Keep an existing split flat so its dividers still have the same neighbours.
fn extend(
    node: &mut Node,
    fresh: Node,
    before: bool,
    size: f32,
    area: Area,
    mut lengths: Vec<f32>,
) {
    let Node::Split { children, axis, .. } = node else {
        return;
    };
    let d = usize::from(*axis == Axis::Vertical);
    let extent = area.size[d];
    let floors: Vec<_> = children
        .iter()
        .zip(&lengths)
        .map(|((n, _), px)| {
            if locked(n, d) {
                *px
            } else {
                minimum(n, area.gap)[d]
            }
        })
        .collect();
    let natural = locked(&fresh, d);
    let px = if natural {
        minimum(&fresh, area.gap)[d]
    } else {
        size
    };
    shrink(&mut lengths, &floors, px + area.gap);
    for ((n, _), length) in children.iter_mut().zip(&lengths) {
        if let Node::Panel {
            fixed_px: Some(px), ..
        }
        | Node::Split {
            fixed_px: Some(px), ..
        } = n
        {
            *px = length.min(Node::MAX_FIXED_PX);
        }
    }
    let at = if before { 0 } else { children.len() };
    children.insert(at, (fresh, Some(0.)));
    lengths.insert(at, px);
    set_lengths(children, d, extent, area.gap, &lengths);
}

/// Subdivide only the target. Its outer wish stays with the slot in its parent.
fn split(
    node: &mut Node,
    name: &str,
    side: Side,
    window: bool,
    area: Area,
    lengths: Vec<f32>,
) -> Result<(), Refusal> {
    let (axis, before) = direction(side);
    let d = usize::from(axis == Axis::Vertical);
    let extent = area.size[d];
    let room = extent - area.gap;
    let fresh = fold::panel(name, Some(axis));
    let new = minimum(&fresh, area.gap);
    let old = minimum(node, area.gap);
    let mut demand = [old[0].max(new[0]), old[1].max(new[1])];
    demand[d] = old[d] + new[d] + area.gap;
    fits(demand, area.size)?;
    let desired = if window { extent / 3. } else { room / 2. };
    let size = desired.max(new[d]).min(room - old[d]);
    if matches!(node,Node::Split{axis:own,..} if *own==axis) {
        extend(node, fresh, before, size, area, lengths);
        return Ok(());
    }
    let fixed_px = fold::take_fixed(node);
    let mut original = std::mem::take(node);
    if let Node::Panel { fixed_px, name, .. } = &mut original {
        *fixed_px = kind_of(name).and_then(|k| need(k).preferred[d]);
    }
    let (a, b) = if locked(&original, d) {
        (Some(0.), None)
    } else {
        (None, Some(0.))
    };
    let px = if locked(&fresh, d) {
        new[d]
    } else if locked(&original, d) {
        room - old[d]
    } else {
        size
    };
    let mut lengths = [room - px, px];
    let mut children = vec![(original, a), (fresh, b)];
    if before {
        children.reverse();
        lengths.reverse();
    }
    set_lengths(&mut children, d, extent, area.gap, &lengths);
    *node = Node::Split {
        axis,
        fixed_px,
        children,
    };
    Ok(())
}

/// Historical names cannot inherit another instance's saved table preferences.
pub(super) struct Names<'a> {
    pub seed: u64,
    pub reserved: &'a std::collections::BTreeSet<String>,
    pub detached: &'a [String],
}

impl EditView {
    /// Resolve a source and reserve every hidden name before issuing a new one.
    fn source(
        &mut self,
        source: &Source,
        names: &Names<'_>,
    ) -> Result<(BlockKind, String), Refusal> {
        let (kind, origin) = match source {
            Source::New(k) | Source::Library(k, _) => (*k, None),
            Source::Existing(p) | Source::Copy(p) => {
                let owner = self.owner_of(p).ok_or(Refusal::UnknownBlock)?;
                (
                    kind_of(p).ok_or(Refusal::UnknownBlock)?,
                    self.dock_for(owner),
                )
            }
        };
        if let Source::Existing(p) = source {
            return Ok((kind, p.clone()));
        }
        let book_style = origin.and_then(|dock| dock.exchange_books);
        let taken = self.panel_names();
        if taken.len() + names.detached.iter().filter(|p| !taken.contains(p)).count() >= MAX_BLOCKS
        {
            return Err(Refusal::Limit);
        }
        let name = issue(kind, names.seed, &|p| {
            names.reserved.contains(p) || taken.iter().chain(names.detached).any(|s| s == p)
        });
        self.blocks.entries.remove(&name);
        if let Source::Copy(from) = source {
            let mut original = self.blocks.entries.get(from).cloned();
            if let (true, Some(style)) = (from == BlockKind::Books.panel_name(), book_style) {
                let entry = original.get_or_insert_default();
                if let BlockSettings::Books(book) =
                    entry
                        .settings
                        .get_or_insert(BlockSettings::Books(BooksBlock {
                            style: None,
                            coin: CoinRef::Shared,
                            venues: None,
                        }))
                {
                    book.style.get_or_insert(style);
                }
            }
            if let Some(entry) = original {
                self.blocks
                    .entries
                    .insert(name.clone(), copy_entry(entry, &name));
            }
        }
        Ok((kind, name))
    }

    /// Take out a moving name, resolve surviving anchors, then allocate exactly once for the result.
    pub(super) fn place(
        &mut self,
        dock: DockId,
        source: &Source,
        target: Option<&Target>,
        layout: Layout<'_>,
        names: &Names<'_>,
    ) -> Result<String, Refusal> {
        let area = layout.area;
        let (kind, name) = self.source(source, names)?;
        let moving = matches!(source, Source::Existing(_)).then_some(&name);
        if let Some(p) = moving {
            let origin = self.owner_of(p).ok_or(Refusal::UnknownBlock)?;
            if origin != dock {
                let from = self.dock_mut(origin)?;
                fold::prune(&mut from.center, std::slice::from_ref(p), None);
                if p == BlockKind::Books.panel_name() {
                    let style = from.exchange_books.take();
                    self.dock_mut(dock)?.exchange_books = style;
                }
            }
            self.blocks.shown.retain(|s| s != p);
        }
        let root = &mut self.dock_mut(dock)?.center;
        let picked;
        let target = match target {
            Some(t) => t,
            None => {
                picked = automatic(root, source, layout, kind)?;
                &picked
            }
        };
        let moving = moving.filter(|name| fold::contains(root, name));
        let anchors = destination(root, target, moving)?;
        if let Some(p) = moving {
            fold::prune(root, std::slice::from_ref(p), None);
        }
        let path = if anchors.is_empty() {
            vec![]
        } else {
            fold::enclosing(root, &anchors)
        };
        let slots = layout.slots(root);
        let rect = slots
            .iter()
            .find(|s| s.path == path)
            .ok_or(Refusal::Invalid)?
            .rect;
        let node = fold::at_mut(root, &path).ok_or(Refusal::Invalid)?;
        match target {
            Target::Only if matches!(node, Node::Empty) => *node = fold::panel(&name, None),
            Target::Only => return Err(Refusal::Invalid),
            Target::Tab { index, .. } => tab(node, &name, *index),
            Target::Edge { side, .. } | Target::Window { side } => {
                if matches!(node, Node::Empty) {
                    return Err(Refusal::SamePlace);
                }
                let d = usize::from(direction(*side).0 == Axis::Vertical);
                split(
                    node,
                    &name,
                    *side,
                    matches!(target, Target::Window { .. }),
                    Area {
                        size: [rect[2], rect[3]],
                        ..area
                    },
                    direct(&slots, &path).map(|s| s.rect[d + 2]).collect(),
                )?;
            }
        }
        // An edge inside a fixed strip replaces its only child with a split.
        // Transfer the outer dimension before writing the portable tree.
        fold::prune(root, &[], None);
        if !matches!(target, Target::Tab { .. }) {
            fits(minimum(root, area.gap), area.size)?;
        }
        Ok(name)
    }
}
