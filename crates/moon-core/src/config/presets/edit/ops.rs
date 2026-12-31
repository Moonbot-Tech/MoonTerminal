//! Editor gestures, divider motion and changes to individual block settings.

use serde::{Deserialize, Serialize};

use super::super::{
    Axis, DockId, PresetMode, PresetNode as Node, Sections,
    allocate::{Held, Slot, minimum, project, resize_split},
    ids::{BlockKind, kind_of},
    sections::{
        blocks::{BlockEntry, BlockSettings, ChartBlock},
        chart_tabs::TabKind,
        look::LookSection,
        windows::main_count,
    },
};
use super::{EditView, fold, view::main_tab};

/// Child indexes from the visible center, as returned by the allocator.
pub type NodePath = Vec<u16>;

/// The edge facing the new block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Paths and strip names refer to the layout before the gesture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Edge {
        path: NodePath,
        side: Side,
    },
    Window {
        side: Side,
    },
    /// The final zero-based index, after excluding the dragged tab.
    Tab {
        strip: String,
        index: usize,
    },
    Only,
}

/// A fresh card, a move or a copy of an existing instance.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    New(BlockKind),
    /// A card reuses its definition, unlike Duplicate which forks it.
    Library(BlockKind, super::super::library::LibraryId),
    Existing(String),
    Copy(String),
}

/// A single reversible edit. Divider coordinates refer to the workspace origin.
#[derive(Clone, Debug, PartialEq)]
pub enum EditOp {
    /// Ordered placements and their optional dock panel form one reversible step.
    Bars(super::bars::BarOp),
    /// Convert a library card or dock button into a row member without an intermediate history step.
    ButtonToRow {
        source: Source,
        row: super::super::sections::bars::BarId,
        index: usize,
    },
    /// A custom row member carried to the workspace resumes its standalone button form.
    ButtonToBlock {
        place: super::super::sections::bars::PlaceId,
        target: Target,
    },
    /// Create a panel at the indicated edge or tab and put the carried control in it atomically.
    PlaceButton {
        source: super::bars::Source,
        target: Target,
    },
    Place {
        source: Source,
        target: Target,
    },
    Add(BlockKind),
    Link(BlockKind, super::super::library::LibraryId),
    Duplicate(String),
    Remove(String),
    Resize {
        path: NodePath,
        divider: usize,
        to: f32,
    },
    SetBlock {
        name: String,
        entry: Box<BlockEntry>,
    },
    RailWidth(f32),
    Look(LookSection),
    Replace(Sections),
}

/// Workspace extent after subtracting chrome and any AUTO rail.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub size: [f32; 2],
    pub gap: f32,
}

/// Final outer bounds of a block, or the affected area for a workspace edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landing {
    pub name: String,
    pub rect: [f32; 4],
    pub tab: Option<usize>,
}

/// Typed feedback shared by drag highlights and committed gestures.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Refusal {
    Bars(super::bars::Refusal),
    NoRoom { need: [f32; 2], have: [f32; 2] },
    SmallestSize,
    SamePlace,
    UnknownBlock,
    Library(super::super::library::LibraryIssue),
    Limit,
    WrongMode,
    Invalid,
}

impl Refusal {
    /// Library admission failures retain a stable reason for translated editor feedback.
    pub(super) fn library(error: super::super::PresetError) -> Self {
        match error {
            super::super::PresetError::Library(issue) => Self::Library(issue),
            _ => Self::Library(super::super::library::LibraryIssue::Invalid),
        }
    }
}

impl Area {
    /// Reject invalid geometry before any size is turned into a stored fraction.
    pub(super) fn valid(self) -> bool {
        self.size
            .into_iter()
            .chain([self.gap])
            .all(|x| x.is_finite() && x >= 0.)
    }
}

/// One projection for painting, hit testing, placement and divider motion.
#[derive(Clone, Copy)]
pub(super) struct Layout<'a> {
    pub area: Area,
    pub held: &'a Held,
}

impl Layout<'_> {
    /// Recompute only the branches that no longer have a matching extent.
    pub fn slots(self, node: &Node) -> Vec<Slot> {
        project(node, self.area.size, self.area.gap, 0, self.held)
    }

    /// The new target is measured after all empty ancestors have collapsed.
    pub fn rect(self, node: &Node, path: &[u16]) -> Result<[f32; 4], Refusal> {
        self.slots(node)
            .into_iter()
            .find(|s| s.path == path)
            .map(|s| s.rect)
            .ok_or(Refusal::Invalid)
    }
}

/// Keep a held length only while its split still has the same children and wishes.
pub(super) fn retain_drawn(drawn: &mut Held, before: &Node, after: &Node) {
    drawn.retain(|path, _| {
        let (
            Some(Node::Split {
                axis: a,
                children: x,
                ..
            }),
            Some(Node::Split {
                axis: b,
                children: y,
                ..
            }),
        ) = (fold::at(before, path), fold::at(after, path))
        else {
            return false;
        };
        a == b
            && x.len() == y.len()
            && x.iter().zip(y).all(|((n, f), (m, g))| {
                f == g
                    && super::super::slots::fixed_px(n) == super::super::slots::fixed_px(m)
                    && fold::names(n).iter().any(|name| fold::contains(m, name))
            })
    });
}

/// Insert a distinct Main without repurposing any of the user's Add or Custom tabs.
pub(super) fn promote(chart: &mut ChartBlock) {
    let mut tab = main_tab();
    while chart.tabs.iter().any(|t| t.id == tab.id) {
        tab.id.push('1');
    }
    chart.tabs.insert(0, tab);
}

impl EditView {
    /// Settings are replaced atomically. The section codec checks values as well as variants.
    pub(super) fn set(
        &mut self,
        target: DockId,
        name: &str,
        entry: &BlockEntry,
    ) -> Result<(), Refusal> {
        if self.owner_of(name) != Some(target) {
            return Err(Refusal::UnknownBlock);
        }
        if let Some(BlockSettings::Chart(chart)) = &entry.settings {
            if chart.tabs.len() > 16 {
                return Err(Refusal::Limit);
            }
            if chart.tabs.is_empty()
                || chart
                    .tabs
                    .iter()
                    .filter(|t| t.kind == TabKind::Main)
                    .count()
                    > 1
            {
                return Err(Refusal::Invalid);
            }
        }
        let checked = BlockEntry::decode_checked(name, &serde_json::json!(entry))
            .map_err(|_| Refusal::Invalid)?;
        if checked != *entry {
            return Err(Refusal::Invalid);
        }
        if *entry == BlockEntry::default() {
            self.blocks.entries.remove(name);
        } else {
            self.blocks.entries.insert(name.into(), entry.clone());
        }
        Ok(())
    }

    /// The legacy dock promotes its first remaining chart here. Window sets reconcile both ends together.
    pub(super) fn remove(&mut self, target: DockId, name: &String) -> Result<(), Refusal> {
        if self.owner_of(name) != Some(target) {
            return Err(Refusal::UnknownBlock);
        }
        let dock = self.dock_mut(target)?;
        fold::prune(&mut dock.center, std::slice::from_ref(name), None);
        if name == BlockKind::Books.panel_name() {
            dock.exchange_books = None;
        }
        self.blocks.shown.retain(|p| p != name);
        let old = self.blocks.entries.remove(name);
        if self.windows.is_some()
            || kind_of(name) != Some(BlockKind::Chart)
            || main_count(old.as_ref()) == 0
        {
            return Ok(());
        }
        let Some(next) = fold::names(&self.dock.center)
            .into_iter()
            .find(|n| kind_of(n) == Some(BlockKind::Chart))
        else {
            return Ok(());
        };
        if main_count(self.blocks.entries.get(&next)) != 0 {
            return Ok(());
        }
        if let Some(BlockSettings::Chart(chart)) = self
            .blocks
            .entries
            .get_mut(&next)
            .and_then(|e| e.settings.as_mut())
        {
            if chart.tabs.len() >= 16 {
                // A full strip cannot promote Main without destroying a user's tab.
                return Ok(());
            }
            promote(chart);
        }
        Ok(())
    }

    /// The rail lives outside the center and can only be edited in a shared AUTO layout.
    pub(super) fn rail(&mut self, width: f32) -> Result<(), Refusal> {
        if self.mode != PresetMode::Auto {
            return Err(Refusal::WrongMode);
        }
        if !width.is_finite() {
            return Err(Refusal::Invalid);
        }
        self.dock.rail_width = Some(crate::config::clamp_auto_workspace_rail_width(width));
        Ok(())
    }
}

impl From<super::EditError> for Refusal {
    /// Only envelope size failures should surface as a capacity refusal.
    fn from(error: super::EditError) -> Self {
        if error == super::EditError::Limit {
            Self::Limit
        } else {
            Self::Invalid
        }
    }
}

/// Whether the slot is reserved for a fixed-height one-line strip.
pub(super) fn locked(node: &Node, d: usize) -> bool {
    d == 1 && matches!(node,Node::Panel{name,..} if kind_of(name)==Some(BlockKind::DetectsStrip))
}

/// A painted gap and the absolute range of its preceding edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub path: NodePath,
    pub index: usize,
    pub axis: Axis,
    pub rect: [f32; 4],
    pub limits: [f32; 2],
}

impl Divider {
    /// A fixed strip or exhausted neighbours can leave no legal travel.
    pub fn movable(&self) -> bool {
        self.limits[1] - self.limits[0] > 0.5
    }
}

/// Extract a split's immediate lengths without counting nested leaves.
pub(super) fn direct<'a>(
    slots: &'a [Slot],
    path: &'a [u16],
) -> impl Iterator<Item = &'a Slot> + 'a {
    let depth = path.len() + 1;
    slots
        .iter()
        .filter(move |s| s.path.len() == depth && s.path.starts_with(path))
}

/// Travel follows the same nearest-first donor floors and half-pixel dead zone as capture.
pub(super) fn dividers(root: &Node, slots: &[Slot], gap: f32) -> Vec<Divider> {
    let mut result = vec![];
    for slot in slots {
        let Some(Node::Split { axis, children, .. }) = fold::at(root, &slot.path) else {
            continue;
        };
        let d = usize::from(*axis == Axis::Vertical);
        let row: Vec<_> = direct(slots, &slot.path).collect();
        let spare: Vec<_> = row
            .iter()
            .zip(children)
            .map(|(s, (n, _))| {
                let px = s.rect[d + 2] - minimum(n, gap)[d];
                if px > 0.5 && !locked(n, d) { px } else { 0. }
            })
            .collect();
        for (index, pair) in row.windows(2).enumerate() {
            let mut rect = slot.rect;
            let edge = pair[0].rect[d] + pair[0].rect[d + 2];
            rect[d] = edge;
            rect[d + 2] = (pair[1].rect[d] - edge).max(0.);
            let mut limits = [edge, edge];
            if !locked(&children[index + 1].0, d) {
                limits[0] -= spare[..=index].iter().sum::<f32>();
            }
            if !locked(&children[index].0, d) {
                limits[1] += spare[index + 1..].iter().sum::<f32>();
            }
            result.push(Divider {
                path: slot.path.clone(),
                index,
                axis: *axis,
                rect,
                limits,
            });
        }
    }
    result
}

/// Resize from the painted lengths and keep the release separate from portable wishes.
pub(super) fn resize(
    root: &mut Node,
    path: &[u16],
    divider: usize,
    to: f32,
    layout: Layout<'_>,
    original: &Node,
) -> Result<([f32; 4], Vec<f32>), Refusal> {
    if !to.is_finite() {
        return Err(Refusal::Invalid);
    }
    let slots = layout.slots(root);
    let rect = slots
        .iter()
        .find(|s| s.path == path)
        .ok_or(Refusal::Invalid)?
        .rect;
    let Some(Node::Split { axis, children, .. }) = fold::at_mut(root, path) else {
        return Err(Refusal::Invalid);
    };
    if divider >= children.len().saturating_sub(1) {
        return Err(Refusal::Invalid);
    }
    let d = usize::from(*axis == Axis::Vertical);
    let mut sizes: Vec<_> = direct(&slots, path).map(|s| s.rect[d + 2]).collect();
    let edge = direct(&slots, path)
        .nth(divider)
        .ok_or(Refusal::Invalid)?
        .rect[d]
        + sizes[divider];
    if (to - edge).abs() <= 0.5 {
        return Err(Refusal::SamePlace);
    }
    let grow = if to > edge { divider } else { divider + 1 };
    if locked(&children[grow].0, d) {
        return Err(Refusal::SmallestSize);
    }
    let old = sizes[grow];
    resize_split(
        children,
        *axis,
        rect[d + 2],
        layout.area.gap,
        divider,
        to - rect[d],
        &mut sizes,
    );
    if sizes[grow] - old <= 0.5 {
        return Err(Refusal::SmallestSize);
    }
    restore_wishes(
        children,
        *axis,
        fold::at(original, path),
        &sizes,
        rect,
        layout.area.gap,
    );
    Ok((rect, sizes))
}

/// Returning a divider in a later gesture must also restore an implicit remainder.
/// Only restore wishes for the same run at its original projected lengths.
fn restore_wishes(
    children: &mut [(Node, Option<f32>)],
    axis: Axis,
    original: Option<&Node>,
    sizes: &[f32],
    rect: [f32; 4],
    gap: f32,
) {
    let Some(
        node @ Node::Split {
            axis: old,
            children: initial,
            ..
        },
    ) = original
    else {
        return;
    };
    if *old != axis
        || initial.len() != children.len()
        || !initial
            .iter()
            .zip(children.iter())
            .all(|((n, _), (m, _))| fold::names(n) == fold::names(m))
    {
        return;
    }
    let d = usize::from(axis == Axis::Vertical);
    let projected = super::super::allocate::allocate(node, [rect[2], rect[3]], gap);
    if direct(&projected, &[])
        .zip(sizes)
        .all(|(s, n)| (s.rect[d + 2] - n).abs() < 0.01)
    {
        for ((n, f), (start, share)) in children.iter_mut().zip(initial) {
            *f = *share;
            if let Node::Split { fixed_px, .. } | Node::Panel { fixed_px, .. } = n {
                *fixed_px = super::super::slots::fixed_px(start);
            }
        }
    }
}
