//! Strip dimensions and detached reservations shared by capture and the editor.

use super::{
    Axis, PresetNode as Node, PresetTopology,
    allocate::need,
    ids::{BlockKind, kind_of},
};

/// Shared readable minimum for a flexible strip or a fractional vertical allocation.
pub const MIN_SLOT_PX: f32 = need(BlockKind::Orders).min[1];

/// Height of a one-line panel in a vertical split, `None` for every other panel.
/// MoonUI stops a divider at [`MIN_SLOT_PX`], so the slightest drag leaves a strip on that
/// floor. Only a height beyond it is one the user chose.
pub fn settled_strip(name: &str, px: Option<f32>) -> Option<f32> {
    let own = need(kind_of(name)?).preferred[1]?;
    Some(
        px.filter(|px| (px - MIN_SLOT_PX).abs() > 0.5)
            .unwrap_or(own),
    )
}

/// Give every strip its fixed height wherever it stands, so it is never saved or installed
/// as a flexible slot. `live` sizes are still pixels, saved ones are already fractions.
pub fn settle_strips(tree: &mut PresetTopology, live: bool) {
    /// Side docks and the center share the same split rules.
    fn settle(node: &mut Node, live: bool) {
        let Node::Split { axis, children, .. } = node else {
            return;
        };
        let stacked = *axis == Axis::Vertical && children.len() > 1;
        for (child, size) in children {
            if let Node::Panel {
                name,
                fixed_px,
                bare,
            } = child
            {
                if !stacked {
                    continue;
                }
                let Some(height) =
                    settled_strip(name, fixed_px.or(if live { *size } else { None }))
                else {
                    continue;
                };
                *fixed_px = Some(height);
                *bare = true;
                size.get_or_insert(0.);
            }
            settle(child, live);
        }
    }
    settle(&mut tree.center, live);
    for (node, _) in [&mut tree.left, &mut tree.right, &mut tree.bottom]
        .into_iter()
        .flatten()
    {
        settle(node, live);
    }
}

/// Copy a release through temporarily collapsed parents. Only a previously
/// fully sized split borrowed hidden space equally from all its visible slots.
pub fn merge_sizes(
    original: &mut Node,
    live: &Node,
    pixels: Option<&Node>,
    missing: &[String],
    area: [f32; 2],
    gap: f32,
) {
    use super::allocate::{allocate, minimum, native_lengths, required, reservation_share};
    let Node::Split { axis, children, .. } = original else {
        return;
    };
    let visible: Vec<_> = children
        .iter()
        .enumerate()
        .filter_map(|(i, (node, _))| (!all_in(node, missing)).then_some(i))
        .collect();
    if let [only] = visible.as_slice() {
        merge_sizes(&mut children[*only].0, live, pixels, missing, area, gap);
        return;
    }
    let Node::Split { children: next, .. } = live else {
        return;
    };
    let d = usize::from(*axis == Axis::Vertical);
    let bases = match pixels {
        Some(Node::Split { children, .. }) => Some(children),
        Some(_) => return,
        None => None,
    };
    let lengths = if let Some(bases) = bases {
        native_lengths(
            &bases.iter().map(|(_, size)| *size).collect::<Vec<_>>(),
            area[d],
            gap,
        )
    } else {
        allocate(live, area, gap)
            .into_iter()
            .filter(|s| s.path.len() == 1)
            .map(|s| s.rect[d + 2])
            .collect()
    };
    let reserved = children
        .iter()
        .enumerate()
        .filter(|(i, _)| !visible.contains(i))
        .filter_map(|(_, (_, f))| *f)
        .sum::<f32>();
    // A chart below comfort can fill the last share on release. With a hidden
    // sibling it must still take the remainder when that sibling returns.
    let implicit = if d == 0
        && visible.len() < children.len()
        && next
            .iter()
            .all(|(node, f)| f.is_some() || fixed_px(node).is_some())
    {
        visible.iter().zip(next).find_map(|(&i, (node, f))| {
            (children[i].1.is_none()
                && f.is_some()
                && required(node, gap)[d] > minimum(node, gap)[d])
                .then_some(i)
        })
    } else {
        None
    };
    let offset = if implicit.is_some() {
        0.
    } else {
        reservation_share(next, *axis, reserved)
    };
    let mut increases = Vec::new();
    for (at, ((&i, (child, f)), length)) in visible.iter().zip(next).zip(lengths).enumerate() {
        let (node, size) = &mut children[i];
        let mut adjusted = if implicit == Some(i) { None } else { *f };
        if let Some(value) = adjusted.as_mut().filter(|v| offset > 0. && **v > 0.) {
            *value -= offset;
            if size.is_some_and(|old| (old - *value).abs() <= 1e-6) {
                adjusted = *size;
            }
        }
        let increase = adjusted.unwrap_or_default() - size.unwrap_or_default();
        if increase > 0. {
            increases.push((i, increase));
        }
        *size = adjusted;
        if let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = node {
            *fixed_px = self::fixed_px(child);
        }
        let mut inner = area;
        inner[d] = length;
        merge_sizes(
            node,
            child,
            bases.and_then(|b| b.get(at)).map(|(px, _)| px),
            missing,
            inner,
            gap,
        );
    }
    let mut excess = children.iter().filter_map(|(_, size)| *size).sum::<f32>() - 1.;
    if excess <= 1e-6 || area[d] <= 0. {
        return;
    }
    for (i, (child, size)) in children.iter_mut().enumerate() {
        if let Some(size) = size.as_mut().filter(|_| !visible.contains(&i)) {
            let paid = excess.min((*size - minimum(child, gap)[d] / area[d]).max(0.));
            *size -= paid;
            excess -= paid;
        }
    }
    for (i, increase) in increases {
        if excess <= 1e-6 {
            break;
        }
        if let Some(size) = &mut children[i].1 {
            let cap = excess.min(increase);
            *size -= cap;
            excess -= cap;
        }
    }
}

/// The center and every occupied side.
pub fn roots(tree: &mut PresetTopology) -> impl Iterator<Item = &mut Node> {
    let sides = [&mut tree.left, &mut tree.right, &mut tree.bottom];
    std::iter::once(&mut tree.center).chain(sides.into_iter().flatten().map(|(node, _)| node))
}

/// Every panel below this node.
pub fn names(node: &Node) -> Vec<String> {
    match node {
        Node::Empty => Vec::new(),
        Node::Panel { name, .. } => vec![name.clone()],
        Node::Tabs { panels, .. } => panels.clone(),
        Node::Split { children, .. } => children.iter().flat_map(|(node, _)| names(node)).collect(),
    }
}

/// Whether the node holds nothing but these panels.
pub fn all_in(node: &Node, panels: &[String]) -> bool {
    names(node).iter().all(|name| panels.contains(name))
}

/// Walk one root of the reference layout and give each missing part its slot in `live`. A part
/// whose every panel is missing returns whole, with the splits inside it.
pub fn restore(node: &Node, missing: &[String], live: &mut PresetTopology) {
    restore_at(node, missing, live, false);
}

/// A draft can subdivide either neighbour while a panel is out. Find the gap
/// in their common run before falling back to a single surviving neighbour.
fn restore_gap(
    root: &mut Node,
    axis: Axis,
    original: &[(Node, Option<f32>)],
    index: usize,
) -> bool {
    let Node::Split {
        axis: current,
        children,
        ..
    } = root
    else {
        return false;
    };
    let position = |n: &Node| {
        let own = names(n);
        children
            .iter()
            .position(|(c, _)| names(c).iter().any(|p| own.contains(p)))
    };
    let Some(left) = original[..index]
        .iter()
        .rev()
        .find_map(|(n, _)| position(n))
    else {
        return false;
    };
    let Some(right) = original[index + 1..].iter().find_map(|(n, _)| position(n)) else {
        return false;
    };
    if left == right {
        return restore_gap(&mut children[left].0, axis, original, index);
    }
    if left > right || *current != axis {
        return false;
    }
    children.insert(right, original[index].clone());
    true
}

/// Live capture uses the nearest panel. A simulated split still knows its original gap.
pub(super) fn restore_at(
    node: &Node,
    missing: &[String],
    live: &mut PresetTopology,
    keep_gap: bool,
) {
    match node {
        Node::Tabs { panels, active } => {
            for (index, name) in panels.iter().enumerate() {
                if !missing.contains(name) {
                    continue;
                }
                let left = panels[..index].iter().rev().map(|n| (n.as_str(), false));
                let right = panels[index + 1..].iter().map(|n| (n.as_str(), true));
                let neighbours: Vec<_> = left.chain(right).collect();
                if !join_strip(live, &neighbours, name, active.as_ref() == Some(name)) {
                    let tab = Node::Panel {
                        name: name.clone(),
                        fixed_px: None,
                        bare: false,
                    };
                    add_row(live, tab, None);
                }
            }
        }
        Node::Split { axis, children, .. } => {
            for (index, (child, size)) in children.iter().enumerate() {
                if !all_in(child, missing) {
                    restore_at(child, missing, live, keep_gap);
                    continue;
                }
                if keep_gap && restore_gap(&mut live.center, *axis, children, index) {
                    continue;
                }
                let mut order: Vec<_> = (0..children.len()).filter(|i| *i != index).collect();
                order.sort_by_key(|other| other.abs_diff(index));
                let placed = order.into_iter().any(|other| {
                    let (neighbour, size_beside) = &children[other];
                    let around = Around {
                        axis: *axis,
                        before: index < other,
                        size: *size_beside,
                        fixed_px: fixed_px(neighbour),
                    };
                    beside(live, &names(neighbour), &around, (child.clone(), *size))
                });
                if !placed {
                    add_row(live, child.clone(), *size);
                }
            }
        }
        Node::Panel { .. } | Node::Empty => {}
    }
}

/// Add the tab `name` next to the first neighbour that is still in `tree`. Each neighbour says
/// whether the tab stands before it.
pub fn join_strip(
    tree: &mut PresetTopology,
    neighbours: &[(&str, bool)],
    name: &str,
    front: bool,
) -> bool {
    /// Find the neighbour below this node. A panel on its own becomes a strip of two.
    fn join(node: &mut Node, (neighbour, before): (&str, bool), name: &str, front: bool) -> bool {
        match node {
            Node::Tabs { panels, active } => {
                let Some(at) = panels.iter().position(|panel| panel == neighbour) else {
                    return false;
                };
                panels.insert(at + usize::from(!before), name.to_owned());
                if front {
                    *active = Some(name.to_owned());
                }
                true
            }
            Node::Panel {
                name: only,
                fixed_px,
                ..
            } if only == neighbour => {
                let fixed_px = *fixed_px;
                let mut panels = vec![neighbour.to_owned()];
                panels.insert(usize::from(!before), name.to_owned());
                let active = Some(if front { name } else { neighbour }.to_owned());
                let strip = Node::Tabs { panels, active };
                // A strip has no size of its own, so a wrapper carries the slot's.
                *node = match fixed_px {
                    Some(_) => Node::Split {
                        axis: Axis::Vertical,
                        fixed_px,
                        children: vec![(strip, None)],
                    },
                    None => strip,
                };
                true
            }
            Node::Split { children, .. } => children
                .iter_mut()
                .any(|(child, _)| join(child, (neighbour, before), name, front)),
            Node::Panel { .. } | Node::Empty => false,
        }
    }
    neighbours
        .iter()
        .any(|neighbour| roots(tree).any(|root| join(root, *neighbour, name, front)))
}

/// How a returning part stands to the slot next to it.
pub struct Around {
    pub axis: Axis,
    /// The part comes first.
    pub before: bool,
    /// Size of the neighbour, used when the two make a split of their own again.
    pub size: Option<f32>,
    pub fixed_px: Option<f32>,
}

/// Insert `part` next to the smallest subtree holding every one of `panels` that `tree` still has.
pub fn beside(
    tree: &mut PresetTopology,
    panels: &[String],
    around: &Around,
    part: (Node, Option<f32>),
) -> bool {
    /// Whether the node holds all of these panels.
    fn holds(node: &Node, panels: &[&String]) -> bool {
        let own = names(node);
        panels.iter().all(|panel| own.contains(panel))
    }
    /// Descend to that subtree. A surviving split of the same direction takes the part in, and
    /// any other slot is divided in two.
    fn insert(node: &mut Node, panels: &[&String], around: &Around, part: (Node, Option<f32>)) {
        let at = match node {
            Node::Split { children, .. } => {
                children.iter().position(|(child, _)| holds(child, panels))
            }
            _ => None,
        };
        if let (Node::Split { axis, children, .. }, Some(at)) = (&mut *node, at) {
            let deeper = matches!(&children[at].0, Node::Split { children, .. }
                if children.iter().any(|(child, _)| holds(child, panels)));
            // The direction of a wrapper around a single strip means nothing.
            if !deeper && (*axis == around.axis || children.len() == 1) {
                *axis = around.axis;
                children.insert(at + usize::from(!around.before), part);
            } else {
                insert(&mut children[at].0, panels, around, part);
            }
            return;
        }
        let mut neighbour = std::mem::take(node);
        let mut outer = None;
        if let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = &mut neighbour {
            outer = std::mem::replace(fixed_px, around.fixed_px);
        }
        // A zero size is only the placeholder of a fixed one.
        let size = around
            .size
            .filter(|size| *size > 0. || fixed_px(&neighbour).is_some());
        let mut children = vec![(neighbour, size)];
        children.insert(usize::from(!around.before), part);
        *node = Node::Split {
            axis: around.axis,
            fixed_px: outer,
            children,
        };
    }
    for root in roots(tree) {
        let own = names(root);
        let present: Vec<_> = panels.iter().filter(|name| own.contains(name)).collect();
        if !present.is_empty() {
            insert(root, &present, around, part);
            return true;
        }
    }
    false
}

/// Nothing the part stood next to is left, so it gets a row below the center.
pub fn add_row(tree: &mut PresetTopology, part: Node, size: Option<f32>) {
    tree.center = match std::mem::take(&mut tree.center) {
        Node::Empty => part,
        center => Node::Split {
            axis: Axis::Vertical,
            fixed_px: None,
            children: vec![(center, None), (part, size)],
        },
    };
}

/// The size a slot keeps in every window.
pub fn fixed_px(node: &Node) -> Option<f32> {
    match node {
        Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } => *fixed_px,
        Node::Tabs { .. } | Node::Empty => None,
    }
}

/// A returning slot can take a split past its whole extent, which the format rejects.
pub fn normalize(node: &mut Node, marked: bool) {
    let Node::Split { children, .. } = node else {
        return;
    };
    let total = children.iter().filter_map(|(_, size)| *size).sum::<f32>();
    for (child, size) in children {
        if total > 1. + if marked { 1e-6 } else { 0. } {
            size.iter_mut().for_each(|size| *size /= total);
        }
        normalize(child, marked);
    }
}
