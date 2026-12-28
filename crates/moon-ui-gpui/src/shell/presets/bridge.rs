//! Translate an editor layout into native dock slots without changing the saved wishes.

use moon_core::config::presets::{
    Axis, PresetMode, PresetNode as Node, PresetState, PresetTopology,
    allocate::{Slot, allocate, allocate_dock, minimum, native_lengths, resize_split},
};
use moon_ui::{DockTopologyByName, DockTopologySide};

use super::{
    factory,
    fit::dividers,
    slots,
    topology::{self, Extent},
};

/// Read the live engine independently of the preset definition. A section can be absent or refused.
pub(in crate::shell) fn marked(state: &PresetState, group: &str, mode: PresetMode) -> bool {
    match mode {
        PresetMode::Manual => state
            .groups
            .get(group)
            .is_some_and(|g| g.live_manual.engine.is_some()),
        PresetMode::Auto => state.live_auto.engine.is_some(),
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static DECODES:std::cell::Cell<usize>=const {std::cell::Cell::new(0)};
}

/// Read the last portable choice, including edits made before restarting.
pub(in crate::shell) fn wish(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
) -> Option<PresetTopology> {
    if !marked(state, group, mode) {
        return None;
    }
    #[cfg(test)]
    DECODES.with(|count| count.set(count.get() + 1));
    let tree = match mode {
        PresetMode::Manual => slots::manual_reference(state, group),
        PresetMode::Auto => {
            let id = state.active(group, mode);
            let mut sections = state.resolved(group, &id, |id| factory(mode, id));
            serde_json::from_value(sections.remove("auto_dock")?).ok()
        }
    }?;
    tree.engine.map(|_| tree)
}

/// Model the full-width bottom and the two side docks as temporary splits for allocation.
fn split(axis: Axis, children: Vec<(Node, Option<f32>)>) -> Node {
    Node::Split {
        axis,
        children,
        fixed_px: None,
    }
}

/// Consume the allocator's preorder once. Exactly one child fills the remaining space:
/// otherwise MoonUI implicitly flexes the first one, even when it has a fixed wish.
fn resolve(node: &mut Node, slots: &mut impl Iterator<Item = Slot>) -> Extent {
    let Some(slot) = slots.next() else {
        return [0.; 2];
    };
    let extent = [slot.rect[2], slot.rect[3]];
    if let Node::Split { axis, children, .. } = node {
        let d = usize::from(*axis == Axis::Vertical);
        let flexible = |child: &Node| {
            slots::fixed_px(child).is_none()
                && !(d == 1
                    && matches!(child, Node::Panel { name, .. }
                    if crate::persistence::panel_meta::strip_height(name).is_some()))
        };
        // The last divider writes the last slot. Every other divider writes the
        // preceding slot. Only the penultimate slot is never overwritten.
        let rest = children.len().saturating_sub(2);
        let rest = if children.get(rest).is_some_and(|(node, _)| flexible(node)) {
            rest
        } else {
            children
                .iter()
                .position(|(child, _)| flexible(child))
                .unwrap_or(rest)
        };
        for (i, (child, size)) in children.iter_mut().enumerate() {
            let child_extent = resolve(child, slots);
            *size = (i != rest).then_some(child_extent[d]);
        }
    }
    extent
}

/// A collapsed root consumes no space but must still be ready to open.
fn closed(side: &Option<(Node, f32)>, extent: Extent, d: usize) -> Option<DockTopologySide> {
    let (mut child, fraction) = side.clone()?;
    let mut area = extent;
    area[d] *= fraction;
    let mut slots = allocate(&child, area, dividers(2)).into_iter();
    resolve(&mut child, &mut slots);
    Some(DockTopologySide {
        item: topology::node(child),
        size: area[d],
        open: false,
    })
}

/// Keep native side roots, including their collapse controls, around the measured center.
pub(in crate::shell) fn project(tree: &PresetTopology, extent: Extent) -> DockTopologyByName {
    let mut row = vec![(tree.center.clone(), None)];
    let left = tree.left.is_some() && !tree.left_closed;
    let right = tree.right.is_some() && !tree.right_closed;
    if let Some((node, size)) = &tree.left
        && left
    {
        row.insert(0, (node.clone(), Some(*size)));
    }
    if let Some((node, size)) = &tree.right
        && right
    {
        row.push((node.clone(), Some(*size)));
    }
    let mut roots = vec![(split(Axis::Horizontal, row), None)];
    if let Some((node, size)) = &tree.bottom
        && !tree.bottom_closed
    {
        roots.push((node.clone(), Some(*size)));
    }
    let root = split(Axis::Vertical, roots);
    let mut slots = allocate_dock(&root, extent, dividers(2)).into_iter();
    let _ = slots.next();
    let row_extent = slots
        .next()
        .map(|s| [s.rect[2], s.rect[3]])
        .unwrap_or(extent);
    let mut take = |mut child: Node, d: usize| {
        let size = resolve(&mut child, &mut slots)[d];
        DockTopologySide {
            item: topology::node(child),
            size,
            open: true,
        }
    };
    let left = if left {
        tree.left.as_ref().map(|(node, _)| take(node.clone(), 0))
    } else {
        closed(&tree.left, row_extent, 0)
    };
    let center = take(tree.center.clone(), 0).item;
    let right = if right {
        tree.right.as_ref().map(|(node, _)| take(node.clone(), 0))
    } else {
        closed(&tree.right, row_extent, 0)
    };
    let bottom = if tree.bottom_closed {
        closed(&tree.bottom, extent, 1)
    } else {
        tree.bottom.as_ref().map(|(node, _)| take(node.clone(), 1))
    };
    DockTopologyByName {
        center,
        left,
        right,
        bottom,
    }
    .normalized()
}

/// Register all copy factories before MoonUI resolves the first saved panel.
pub(in crate::shell) fn register(
    backend: &gpui::Entity<crate::Backend>,
    tree: &PresetTopology,
    app: &mut gpui::App,
) {
    let epoch = backend.read(app).epoch;
    crate::persistence::dock_persist::register_instances(app, backend, epoch, tree.panel_names());
}

/// Match allocation bases rather than rounded edges. A divider rewrites one native size.
fn same_size(live: Option<f32>, projected: Option<f32>) -> bool {
    match (live, projected) {
        (Some(a), Some(b)) => (a - b).abs() <= 0.5,
        (None, None) => true,
        _ => false,
    }
}

/// Pair successors by largest overlap first. Equal overlaps prefer the old position,
/// and a moved tab cannot make two strips inherit the same slot.
fn successors(live: &[(Node, Option<f32>)], saved: &[(Node, Option<f32>)]) -> Vec<Option<usize>> {
    let names = |children: &[(Node, Option<f32>)]| {
        children
            .iter()
            .map(|(n, _)| slots::names(n))
            .collect::<Vec<_>>()
    };
    let (a, b) = (names(live), names(saved));
    let mut candidates = Vec::new();
    for (i, current) in a.iter().enumerate() {
        for (j, old) in b.iter().enumerate() {
            let shared = current.iter().filter(|n| old.contains(n)).count();
            if shared > 0 {
                candidates.push((std::cmp::Reverse(shared), i.abs_diff(j), i, j));
            }
        }
    }
    candidates.sort_unstable();
    let mut result = vec![None; live.len()];
    let mut used = vec![false; saved.len()];
    for (_, _, i, j) in candidates {
        if result[i].is_none() && !used[j] {
            result[i] = Some(j);
            used[j] = true;
        }
    }
    result
}

/// A new strip keeps its own height. A native drag down to the floor is a touch,
/// not an instruction to make a one-line strip four lines high.
fn short_row(node: &Node) -> bool {
    slots::fixed_px(node)
        .or_else(|| match node {
            Node::Panel { name, .. } => crate::persistence::panel_meta::strip_height(name),
            _ => None,
        })
        .is_some_and(|h| h < topology::MIN_SLOT_PX)
}

/// Restore the sizing policy through tab moves and MoonUI's collapsed singletons.
/// Recurse with the projected parent length: moving an outer edge is not an inner drag.
fn recover(out: &mut Node, live: &Node, saved: &Node, projected: &mut Node, extent: Extent) {
    if let Node::Split {
        children,
        fixed_px,
        axis,
    } = saved
        && let [(only, fraction)] = children.as_slice()
    {
        recover(out, live, only, projected, extent);
        *out = Node::Split {
            axis: *axis,
            fixed_px: *fixed_px,
            children: vec![(std::mem::take(out), *fraction)],
        };
        return;
    }
    if let Node::Tabs { panels, active } = out {
        if let Node::Tabs { active: choice, .. } = saved {
            *active = choice.clone().filter(|n| panels.contains(n));
        }
        if let Some(px) = slots::fixed_px(saved) {
            *out = Node::Split {
                axis: Axis::Vertical,
                fixed_px: Some(px),
                children: vec![(std::mem::take(out), None)],
            };
        }
        return;
    }
    if let Node::Panel { name, .. } = live {
        match saved {
            Node::Panel { name: old, .. } if old == name => *out = saved.clone(),
            Node::Tabs { panels, active } if panels.contains(name) => {
                *out = Node::Tabs {
                    panels: vec![name.clone()],
                    active: active.clone().filter(|n| n == name),
                };
            }
            _ => {}
        }
        return;
    }
    let (
        Node::Split {
            axis,
            children,
            fixed_px,
        },
        Node::Split { children: raw, .. },
        Node::Split {
            axis: original,
            children: wishes,
            fixed_px: fixed,
        },
        Node::Split {
            children: expected, ..
        },
    ) = (out, live, saved, projected)
    else {
        return;
    };
    if axis != original {
        return;
    }
    *fixed_px = *fixed;
    let d = usize::from(*axis == Axis::Vertical);
    let bases: Vec<_> = expected.iter().map(|(_, size)| *size).collect();
    let mut lengths = native_lengths(&bases, extent[d], dividers(2));
    let matched = successors(raw, wishes);
    let same_order =
        raw.len() == wishes.len() && matched.iter().enumerate().all(|(i, j)| *j == Some(i));
    let mut drag = None;
    for (i, ((child, fraction), (actual, px))) in children.iter_mut().zip(raw).enumerate() {
        let Some(j) = matched[i] else {
            continue;
        };
        let Some((target, basis)) = expected.get_mut(j) else {
            continue;
        };
        let (source, wish) = &wishes[j];
        let mut inner = extent;
        inner[d] = lengths[j];
        recover(child, actual, source, target, inner);
        *fraction = *wish;
        if same_order
            && !same_size(*px, *basis)
            && let Some(size) = px
            && !(d == 1 && short_row(source) && same_size(*px, Some(topology::MIN_SLOT_PX)))
        {
            drag = Some((i, *size));
        }
    }
    if let Some((i, basis)) = drag {
        let live_bases: Vec<_> = raw.iter().map(|(_, size)| *size).collect();
        let actual = native_lengths(&live_bases, extent[d], dividers(2));
        // A fully specified native split ignores the first basis while painting.
        // Its newly recorded position still expresses the requested edge.
        if (i == 0 && live_bases.iter().all(Option::is_some))
            || actual
                .iter()
                .zip(&lengths)
                .any(|(a, b)| (a - b).abs() > 0.5)
        {
            let before = lengths.clone();
            resize_split(
                children,
                *axis,
                extent[d],
                dividers(2),
                i,
                basis,
                &mut lengths,
            );
            for (j, ((target, size), length)) in expected.iter_mut().zip(lengths).enumerate() {
                if length == before[j] {
                    continue;
                }
                *size = size.map(|_| length);
                if matches!(target, Node::Split { .. }) {
                    let mut area = extent;
                    area[d] = length;
                    let mut child = children[j].0.clone();
                    let mut slots = allocate(&child, area, dividers(2)).into_iter();
                    resolve(&mut child, &mut slots);
                    *target = child;
                }
            }
        }
    }
}

/// Restore natural heights only for new strips. An untouched portable strip may
/// intentionally omit its fixed height and must round-trip without an edit.
fn new_strips(node: &mut Node, saved: &[String]) {
    let Node::Split { axis, children, .. } = node else {
        return;
    };
    for (child, size) in children {
        if *axis == Axis::Vertical
            && let Node::Panel {
                name,
                fixed_px,
                bare,
            } = child
            && !saved.contains(name)
            && let Some(own) = topology::settled_strip(name, None)
        {
            *fixed_px = Some(own);
            *bare = true;
            *size = Some(0.);
        }
        new_strips(child, saved);
    }
}

/// The portable tree is authoritative for unchanged slots. New placements use fresh fractions.
pub(in crate::shell) fn capture(
    live: PresetTopology,
    saved: &PresetTopology,
    extent: Extent,
) -> PresetTopology {
    let mut pixels = topology::named_pixels(&project(saved, extent));
    let mut out = capture_against(live, saved, extent, &mut pixels);
    out.rail_width = None;
    out
}

/// A window owns its last released bases. Only the portable tree may cross
/// a window or persistence boundary.
#[derive(Clone)]
pub(in crate::shell) struct Projection {
    pub(in crate::shell) tree: PresetTopology,
    pub(in crate::shell) extent: Extent,
    pub(in crate::shell) layout: DockTopologyByName,
}

impl Projection {
    /// Start with the shared wishes when either the host or the layout changes.
    pub(in crate::shell) fn new(tree: PresetTopology, extent: Extent) -> Self {
        Self {
            layout: project(&tree, extent),
            tree,
            extent,
        }
    }

    /// Include detached slots only in the permanent record. The local projection
    /// always describes the visible part of the window.
    pub(in crate::shell) fn snapshot(
        &mut self,
        dump: &moon_ui::DockAreaState,
        detached: &[String],
        reference: PresetTopology,
    ) -> PresetTopology {
        let captured = self.capture(topology::raw_pixels(dump));
        if detached.is_empty() {
            captured
        } else {
            slots::keep(captured, reference, detached, self.extent)
        }
    }

    /// Compare a gesture with the actual previous projection, including any
    /// earlier drag in a split whose wishes cannot encode all of its pixels.
    pub(in crate::shell) fn capture(&mut self, live: PresetTopology) -> PresetTopology {
        let mut pixels = topology::named_pixels(&self.layout);
        let out = capture_against(live, &self.tree, self.extent, &mut pixels);
        let released = native_layout(pixels);
        if released != self.layout {
            self.layout = released;
        } else if out != self.tree {
            self.layout = project(&out, self.extent);
        }
        self.tree.clone_from(&out);
        out
    }
}

/// Convert the already measured slots without treating them as fractions again.
fn native_layout(pixels: PresetTopology) -> DockTopologyByName {
    let side = |(item, size), closed: bool| DockTopologySide {
        item: topology::node(item),
        size,
        open: !closed,
    };
    DockTopologyByName {
        center: topology::node(pixels.center),
        left: pixels.left.map(|s| side(s, pixels.left_closed)),
        right: pixels.right.map(|s| side(s, pixels.right_closed)),
        bottom: pixels.bottom.map(|s| side(s, pixels.bottom_closed)),
    }
    .normalized()
}

/// Compare sides and inner splits at the extent used for the last installation.
fn capture_against(
    live: PresetTopology,
    saved: &PresetTopology,
    extent: Extent,
    projected: &mut PresetTopology,
) -> PresetTopology {
    let mut out = live.clone();
    out.engine = saved.engine;
    topology::scale(&mut out, extent, true);
    out.rail_width = saved.rail_width;
    out.exchange_books = live.exchange_books.or(saved.exchange_books);
    let mut center = extent;
    let names = saved.panel_names();
    let center_min = minimum(&saved.center, dividers(2));
    let mut remaining = extent;
    for (side, closed, d) in [
        (&projected.left, projected.left_closed, 0),
        (&projected.right, projected.right_closed, 0),
        (&projected.bottom, projected.bottom_closed, 1),
    ] {
        if let Some((_, size)) = side
            && !closed
        {
            remaining[d] -= size + dividers(2);
        }
    }
    let mut outer_drag = false;
    let mut released = saved.clone();
    for (side, actual, source, expected, local, d, closed) in [
        (
            &mut out.bottom,
            &live.bottom,
            &saved.bottom,
            &mut projected.bottom,
            &mut released.bottom,
            1,
            projected.bottom_closed,
        ),
        (
            &mut out.left,
            &live.left,
            &saved.left,
            &mut projected.left,
            &mut released.left,
            0,
            projected.left_closed,
        ),
        (
            &mut out.right,
            &live.right,
            &saved.right,
            &mut projected.right,
            &mut released.right,
            0,
            projected.right_closed,
        ),
    ] {
        let mut area = [extent[0], center[1]];
        if let Some((_, basis)) = expected.as_ref() {
            area[d] = *basis;
            if !closed {
                center[d] = (center[d] - basis - dividers(2)).max(0.);
            }
        }
        if let (
            Some((child, size)),
            Some((actual, px)),
            Some((source, wish)),
            Some((target, basis)),
        ) = (side.as_mut(), actual, source, expected)
            && slots::names(actual)
                .iter()
                .any(|n| slots::names(source).contains(n))
        {
            *size = *wish;
            if !closed && !same_size(Some(*px), Some(*basis)) && extent[d] > 0. {
                // A side borrows from the centre only, never from the opposite side.
                let max = remaining[d] + *basis - center_min[d];
                let min = minimum(source, dividers(2))[d];
                if max >= min {
                    *size = px.clamp(min, max) / extent[d];
                    outer_drag = true;
                }
            }
            if let Some((_, local_size)) = local
                && extent[d] > 0.
            {
                *local_size = if same_size(Some(*px), Some(*basis)) {
                    *basis / extent[d]
                } else {
                    *size
                };
            }
            recover(child, actual, source, target, area);
        }
        if let Some((child, _)) = side {
            new_strips(child, &names);
            slots::normalize(child, true);
        }
    }
    recover(
        &mut out.center,
        &live.center,
        &saved.center,
        &mut projected.center,
        center,
    );
    new_strips(&mut out.center, &names);
    slots::normalize(&mut out.center, true);
    if outer_drag {
        *projected = topology::named_pixels(&project(&released, extent));
    }
    out
}
