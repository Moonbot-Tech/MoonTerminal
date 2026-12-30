//! Fold visible legacy docks and keep detached panels in the portable layout only.

use super::super::{
    Axis, DockEngine, PresetNode as Node, PresetTopology,
    allocate::need,
    ids::{BlockKind, kind_of},
    slots,
};

/// A split child carries a share of the entire parent extent.
pub(super) type Child = (Node, Option<f32>);

/// A standalone strip only fixes its height in a stack.
pub(super) fn panel(name: &str, axis: Option<Axis>) -> Node {
    let strip = kind_of(name) == Some(BlockKind::DetectsStrip);
    Node::Panel {
        name: name.into(),
        bare: strip,
        fixed_px: if strip && axis == Some(Axis::Vertical) {
            need(BlockKind::DetectsStrip).preferred[1]
        } else {
            None
        },
    }
}

/// Preserve child proportions when separate side wishes would overflow a single split.
pub(super) fn normalize(children: &mut [Child]) {
    let total = children.iter().filter_map(|(_, f)| *f).sum::<f32>();
    if total > 1. {
        for (_, f) in children {
            if let Some(size) = f {
                *size /= total;
            }
        }
    }
}

/// Collapse the temporary row or column when only one visible dock remains.
fn combine(axis: Axis, mut children: Vec<Child>) -> Node {
    children.retain(|(n, _)| !matches!(n, Node::Empty));
    match children.as_mut_slice() {
        [] => Node::Empty,
        [(node, _)] => std::mem::take(node),
        _ => {
            normalize(&mut children);
            Node::Split {
                axis,
                children,
                fixed_px: None,
            }
        }
    }
}

/// Native closed docks keep their tab and extent until the user opens them.
pub(super) fn fold(dock: &mut PresetTopology) {
    if dock.engine.is_none() {
        slots::settle_strips(dock, false);
    }
    dock.engine = Some(DockEngine::Editor);
    let mut row = vec![(std::mem::take(&mut dock.center), None)];
    if let Some((n, f)) = dock.left.take_if(|_| !dock.left_closed) {
        row.insert(0, (n, Some(f)));
    }
    if let Some((n, f)) = dock.right.take_if(|_| !dock.right_closed) {
        row.push((n, Some(f)));
    }
    let mut column = vec![(combine(Axis::Horizontal, row), None)];
    if let Some((n, f)) = dock.bottom.take_if(|_| !dock.bottom_closed) {
        column.push((n, Some(f)));
    }
    dock.center = combine(Axis::Vertical, column);
}

pub(super) use slots::names;

/// Native side docks let the centre concede comfort. On the first structural
/// write preserve that visible concession when the side row itself did not move.
pub(super) fn encode_sides(
    sections: &super::super::Sections,
    before: &super::EditView,
    after: &mut Node,
    layout: super::ops::Layout<'_>,
    op: &super::EditOp,
) {
    let Some(raw) = sections.get(super::view::keys(before.mode).0) else {
        return;
    };
    let open = |key: &str, closed: &str| {
        raw.get(key).is_some_and(|v| !v.is_null())
            && !raw.get(closed).and_then(|v| v.as_bool()).unwrap_or(false)
    };
    if !open("left", "left_closed") && !open("right", "right_closed") {
        return;
    }
    let path: &[u16] = if open("bottom", "bottom_closed") {
        &[0]
    } else {
        &[]
    };
    if matches!(op,super::EditOp::Resize{path:drag,..} if drag==path) {
        return;
    }
    let (
        Some(Node::Split {
            axis: Axis::Horizontal,
            children: old,
            ..
        }),
        Some(Node::Split {
            axis: Axis::Horizontal,
            children,
            ..
        }),
    ) = (at(&before.dock.center, path), at_mut(after, path))
    else {
        return;
    };
    if old.len() != children.len()
        || !old
            .iter()
            .zip(children.iter())
            .all(|((n, f), (m, g))| f == g && names(n).iter().any(|name| contains(m, name)))
    {
        return;
    }
    let slots = layout.slots(&before.dock.center);
    let Some(parent) = slots.iter().find(|s| s.path == path) else {
        return;
    };
    let sizes: Vec<_> = super::ops::direct(&slots, path)
        .map(|s| s.rect[2])
        .collect();
    super::super::allocate::set_lengths(children, 0, parent.rect[2], layout.area.gap, &sizes);
}

/// Find a leaf, including an inactive tab.
pub(super) fn contains(node: &Node, name: &str) -> bool {
    match node {
        Node::Panel { name: own, .. } => own == name,
        Node::Tabs { panels, .. } => panels.iter().any(|p| p == name),
        Node::Split { children, .. } => children.iter().any(|(n, _)| contains(n, name)),
        Node::Empty => false,
    }
}

/// Descend only while all surviving anchors still belong to the same child.
pub(super) fn enclosing(node: &Node, anchors: &[String]) -> Vec<u16> {
    let mut path = vec![];
    let mut cursor = node;
    while let Node::Split { children, .. } = cursor {
        let Some((index, (child, _))) = children
            .iter()
            .enumerate()
            .find(|(_, (n, _))| anchors.iter().all(|p| contains(n, p)))
        else {
            break;
        };
        path.push(index as u16);
        cursor = child;
    }
    path
}

/// Resolve a path supplied by the editor against the current tree.
pub(super) fn at<'a>(mut node: &'a Node, path: &[u16]) -> Option<&'a Node> {
    for &index in path {
        let Node::Split { children, .. } = node else {
            return None;
        };
        node = &children.get(index as usize)?.0;
    }
    Some(node)
}

/// Resolve a checked path for a simulated edit.
pub(super) fn at_mut<'a>(mut node: &'a mut Node, path: &[u16]) -> Option<&'a mut Node> {
    for &index in path {
        let Node::Split { children, .. } = node else {
            return None;
        };
        node = &mut children.get_mut(index as usize)?.0;
    }
    Some(node)
}

/// Move a fixed dimension to the new parent when a slot is subdivided.
pub(super) fn take_fixed(node: &mut Node) -> Option<f32> {
    match node {
        Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } => fixed_px.take(),
        _ => None,
    }
}

/// Reclaim the space of a removed panel or detached window in one pass so reopening
/// the saved topology never exposes a wrapper that the editable projection dropped.
pub(super) fn prune(node: &mut Node, removed: &[String], parent: Option<Axis>) {
    match node {
        Node::Panel { name, .. } if removed.contains(name) => *node = Node::Empty,
        Node::Tabs { panels, active } => {
            panels.retain(|p| !removed.contains(p));
            match panels.as_slice() {
                [] => *node = Node::Empty,
                [only] => *node = panel(only, parent),
                _ if active.as_ref().is_some_and(|p| removed.contains(p)) => {
                    *active = panels.first().cloned()
                }
                _ => {}
            }
        }
        Node::Split {
            children,
            axis,
            fixed_px,
        } => {
            children.retain_mut(|(n, _)| {
                prune(n, removed, Some(*axis));
                !matches!(n, Node::Empty)
            });
            match children.as_mut_slice() {
                [] => *node = Node::Empty,
                [(Node::Tabs { .. }, size)] if fixed_px.is_some() => *size = None,
                [(only, _)] => {
                    // A fixed extent is the only reason to wrap tabs in a split.
                    // Promotion replaces that extent with the parent's, which may be absent.
                    if let (None, Node::Split { children, .. }) = (*fixed_px, &mut *only) {
                        if let [(tabs @ Node::Tabs { .. }, _)] = children.as_mut_slice() {
                            *node = std::mem::take(tabs);
                            return;
                        }
                    }
                    let mut child = std::mem::take(only);
                    match &mut child {
                        Node::Panel { name, .. }
                            if fixed_px.is_none()
                                && kind_of(name) == Some(BlockKind::DetectsStrip) =>
                        {
                            child = panel(name, parent)
                        }
                        Node::Split { fixed_px: px, .. } | Node::Panel { fixed_px: px, .. } => {
                            *px = *fixed_px
                        }
                        _ => {}
                    }
                    *node = child;
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// Park an unlocated window next to the first chart, or next to the whole workspace.
fn park(root: &mut Node, name: &str) {
    let chart = names(root)
        .into_iter()
        .find(|p| kind_of(p) == Some(BlockKind::Chart));
    let path = chart
        .map(|name| enclosing(root, &[name]))
        .unwrap_or_default();
    if let Some(slot) = at_mut(root, &path) {
        let fixed_px = take_fixed(slot);
        *slot = combine(
            Axis::Horizontal,
            vec![(std::mem::take(slot), None), (panel(name, None), None)],
        );
        if let Node::Split {
            fixed_px: saved, ..
        } = slot
        {
            *saved = fixed_px;
        }
    }
}

/// Restore only reservations. A resize merges with the old tree so that a collapsed
/// ancestor or a borrowed share cannot move the returning panel.
pub(super) fn restore_detached(
    dock: &mut PresetTopology,
    original: &PresetTopology,
    detached: &[String],
    resize: Option<super::Area>,
) {
    if detached.is_empty() {
        return;
    }
    let mut before = original.center.clone();
    prune(&mut before, detached, None);
    if before == dock.center {
        dock.center = original.center.clone();
    } else if let Some(area) = resize {
        let mut full = original.center.clone();
        slots::merge_sizes(&mut full, &dock.center, None, detached, area.size, area.gap);
        dock.center = full;
    } else {
        slots::restore_at(&original.center, detached, dock, true);
        slots::normalize(&mut dock.center, true);
    }
    let present = dock.panel_names();
    for name in detached {
        if !present.contains(name) {
            park(&mut dock.center, name);
        }
    }
}

#[cfg(test)]
mod tests;
