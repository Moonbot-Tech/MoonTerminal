//! Translate an editor layout into native dock slots without changing the saved wishes.

use moon_core::config::presets::{
    Axis, PresetMode, PresetNode as Node, PresetState, PresetTopology,
    allocate::{Slot, allocate},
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

/// Read the last portable choice, including edits made before restarting.
pub(in crate::shell) fn wish(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
) -> Option<PresetTopology> {
    if !marked(state, group, mode) {
        return None;
    }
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
        let rest = children
            .iter()
            .position(|(child, fraction)| fraction.is_none() && flexible(child))
            .or_else(|| children.iter().position(|(child, _)| flexible(child)))
            .unwrap_or(0);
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
    let mut slots = allocate(&root, extent, dividers(2)).into_iter();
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

/// A tab activation or reorder does not make the enclosing split a new slot.
fn same_slot(a: &Node, b: &Node) -> bool {
    let mut left = slots::names(a);
    let mut right = slots::names(b);
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

/// Recover lost wrappers and sizes by panel identity. A native drag changes only the
/// basis MoonUI wrote, even when it also moved the rendered edge of a flexible slot.
fn recover(out: &mut Node, live: &Node, saved: &Node, projected: &Node) {
    if let Node::Split {
        children,
        fixed_px,
        axis,
    } = saved
        && let [(only, fraction)] = children.as_slice()
        && same_slot(live, only)
    {
        recover(out, live, only, projected);
        *out = Node::Split {
            axis: *axis,
            fixed_px: *fixed_px,
            children: vec![(std::mem::take(out), *fraction)],
        };
        return;
    }
    if let Node::Panel { .. } = live
        && same_slot(live, saved)
    {
        *out = saved.clone();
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
    for ((child, fraction), (actual, px)) in children.iter_mut().zip(raw) {
        let Some((source, wish)) = wishes.iter().find(|(node, _)| same_slot(actual, node)) else {
            continue;
        };
        let Some((target, basis)) = expected.iter().find(|(node, _)| same_slot(actual, node))
        else {
            continue;
        };
        recover(child, actual, source, target);
        let fixed = slots::fixed_px(source);
        let floor = *axis == Axis::Vertical
            && fixed.is_some_and(|n| n < topology::MIN_SLOT_PX)
            && same_size(*px, Some(topology::MIN_SLOT_PX));
        if same_size(*px, *basis) || floor {
            *fraction = *wish;
        } else if fixed.is_some()
            && let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = child
        {
            *fixed_px = px.filter(|n| *n <= Node::MAX_FIXED_PX);
            if fixed_px.is_some() {
                *fraction = Some(0.);
            }
        }
    }
}

/// The portable tree is authoritative for unchanged slots. New placements use fresh fractions.
pub(in crate::shell) fn capture(
    live: PresetTopology,
    saved: &PresetTopology,
    extent: Extent,
) -> PresetTopology {
    let projected = topology::named_pixels(&project(saved, extent));
    let mut out = live.clone();
    out.engine = saved.engine;
    topology::scale(&mut out, extent, true);
    // The rail has its own live source and is added by the Auto glue.
    out.rail_width = None;
    out.exchange_books = saved.exchange_books;
    recover(
        &mut out.center,
        &live.center,
        &saved.center,
        &projected.center,
    );
    for (out, live, saved, expected) in [
        (&mut out.left, &live.left, &saved.left, &projected.left),
        (&mut out.right, &live.right, &saved.right, &projected.right),
        (
            &mut out.bottom,
            &live.bottom,
            &saved.bottom,
            &projected.bottom,
        ),
    ] {
        if let (
            Some((child, size)),
            Some((actual, px)),
            Some((source, wish)),
            Some((target, basis)),
        ) = (out, live, saved, expected)
        {
            if same_slot(actual, source) && same_size(Some(*px), Some(*basis)) {
                *size = *wish;
            }
            recover(child, actual, source, target);
        }
    }
    out
}
