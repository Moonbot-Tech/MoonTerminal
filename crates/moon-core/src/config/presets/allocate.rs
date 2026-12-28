//! Pure editor layout. Legacy docks continue to use their existing fitting rules.

use super::ids::{BlockKind, kind_of};
use super::{Axis, PresetNode};

/// Hard and comfortable sizes plus optional natural dimensions in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub min: [f32; 2],
    pub comfort: [f32; 2],
    pub preferred: [Option<f32>; 2],
}

/// Only the chart asks for extra room before flexible neighbours grow.
pub const fn need(kind: BlockKind) -> Need {
    let min = match kind {
        BlockKind::Chart => [320., 180.],
        BlockKind::Books => [254., 150.],
        BlockKind::DetectsStrip => [220., 26.],
        _ => [220., 112.],
    };
    Need {
        min,
        comfort: if matches!(kind, BlockKind::Chart) {
            [640., 180.]
        } else {
            min
        },
        preferred: match kind {
            BlockKind::DetectsStrip => [None, Some(26.)],
            _ => [None, None],
        },
    }
}

/// A split or leaf addressed by its child indexes from the root.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub path: Vec<u16>,
    pub rect: [f32; 4],
}

/// Combine split children along one axis and tab occupants by their maximum.
fn measure(node: &PresetNode, gap: f32, comfortable: bool) -> [f32; 2] {
    let panel = |name: &str| {
        let n = need(kind_of(name).unwrap_or(BlockKind::Log));
        if comfortable { n.comfort } else { n.min }
    };
    match node {
        PresetNode::Empty => [0.; 2],
        PresetNode::Panel { name, .. } => panel(name),
        PresetNode::Tabs { panels, .. } => panels.iter().fold([0_f32; 2], |size, name| {
            let item = panel(name);
            [size[0].max(item[0]), size[1].max(item[1])]
        }),
        PresetNode::Split { axis, children, .. } => {
            let d = usize::from(*axis == Axis::Vertical);
            let mut size = [0_f32; 2];
            size[d] = gap * children.len().saturating_sub(1) as f32;
            for (child, _) in children {
                let item = measure(child, gap, comfortable);
                size[d] += item[d];
                size[1 - d] = size[1 - d].max(item[1 - d]);
            }
            size
        }
    }
}

/// Space below which even a deliberate drag must stop.
pub fn minimum(node: &PresetNode, gap: f32) -> [f32; 2] {
    measure(node, gap.max(0.), false)
}

/// Minimum host that accommodates every chart at comfort and all other panels at minimum.
pub fn required(node: &PresetNode, gap: f32) -> [f32; 2] {
    measure(node, gap.max(0.), true)
}

/// Resolve the child's explicit wish before falling back to its natural size.
fn wish(node: &PresetNode, fraction: Option<f32>, d: usize, room: f32) -> Option<f32> {
    let fixed = match node {
        PresetNode::Panel { fixed_px, .. } | PresetNode::Split { fixed_px, .. } => *fixed_px,
        _ => None,
    };
    fixed
        .or_else(|| fraction.map(|f| f * room))
        .or_else(|| match node {
            PresetNode::Panel { name, .. } => need(kind_of(name)?).preferred[d],
            _ => None,
        })
}

/// A full visible split borrows the detached slots' space equally. Return as much
/// of that loan as the smallest visible fraction can afford without going negative.
pub fn reservation_share(children: &[(PresetNode, Option<f32>)], axis: Axis, reserved: f32) -> f32 {
    let d = usize::from(axis == Axis::Vertical);
    let mut count = 0;
    let mut smallest = 1_f32;
    let mut total = 0_f32;
    for (node, fraction) in children {
        if wish(node, None, d, 0.).is_some() {
            continue;
        }
        let Some(f) = fraction else { return 0. };
        count += 1;
        smallest = smallest.min(*f);
        total += f;
    }
    if count == 0 || (total - 1.).abs() > 1e-6 {
        return 0.;
    }
    smallest.min(reserved / count as f32)
}

/// Equal share of unclaimed space in an entirely sized split. Use full-split gap
/// accounting even before a drag so claiming the space never moves a peer's edges.
fn unused_share(children: &[(PresetNode, Option<f32>)], d: usize, extent: f32, gap: f32) -> f32 {
    let mut claimed = 0_f32;
    let mut count = 0;
    let mut fixed = 0.;
    for (node, fraction) in children {
        if let Some(px) = wish(node, None, d, extent) {
            if fraction.is_some_and(|f| f > 0.) {
                return 0.;
            }
            fixed += px.max(minimum(node, gap)[d]);
        } else if let Some(f) = fraction {
            claimed += f;
            count += 1;
        } else {
            return 0.;
        }
    }
    let free = 1. - claimed;
    if free <= 1e-6 || count == 0 {
        return 0.;
    }
    let share = free / count as f32;
    let gaps = gap * children.len().saturating_sub(1) as f32;
    let room = if fixed > 0. {
        extent - fixed - gaps
    } else {
        extent
    };
    for (i, (node, fraction)) in children.iter().enumerate() {
        if wish(node, None, d, extent).is_some() {
            continue;
        }
        let charge = if fixed == 0. && i == 0 { gaps } else { 0. };
        if (fraction.unwrap_or_default() + share) * room - charge + 0.001 < minimum(node, gap)[d] {
            // A squeezed split still needs its original wishes when it grows.
            return 0.;
        }
    }
    share
}

/// Fit one split. The last resort scales dividers and all minimums together.
fn lengths(
    children: &[(PresetNode, Option<f32>)],
    d: usize,
    extent: f32,
    gap: f32,
    outer: bool,
) -> (Vec<f32>, f32) {
    let dividers = gap * children.len().saturating_sub(1) as f32;
    let mut sizes: Vec<_> = children
        .iter()
        .map(|(node, _)| measure(node, gap, false)[d])
        .collect();
    let floor = sizes.iter().sum::<f32>() + dividers;
    if extent < floor {
        let scale = extent / floor;
        sizes.iter_mut().for_each(|n| *n *= scale);
        return (sizes, gap * scale);
    }
    let room = extent - dividers;
    let extra = unused_share(children, d, extent, gap);
    let mut flexible = Vec::new();
    let mut scalable = Vec::new();
    let mut comfort = Vec::with_capacity(children.len());
    let mut wants = Vec::with_capacity(children.len());
    for (i, (node, fraction)) in children.iter().enumerate() {
        let target = required(node, gap)[d];
        let natural = wish(node, None, d, extent);
        let mut fraction = *fraction;
        if natural.is_none() {
            scalable.push(i);
            fraction = fraction.map(|f| f + extra);
        }
        let want = wish(node, fraction, d, extent)
            .unwrap_or_else(|| {
                flexible.push(i);
                target
            })
            .max(sizes[i]);
        // An explicit choice below chart comfort is already a concession.
        comfort.push(target.min(want));
        wants.push(want);
    }
    // Side docks have explicit sizes. The centre alone takes the remainder,
    // including the concession down to its hard minimum.
    if let [rest] = flexible.as_slice() {
        let chart_pair = comfort[*rest] > sizes[*rest]
            && children.iter().enumerate().any(|(i, (node, fraction))| {
                fraction.is_some() && required(node, gap)[d] > sizes[i]
            });
        if outer || chart_pair {
            comfort[*rest] = sizes[*rest];
            wants[*rest] = sizes[*rest];
        }
    }
    let full = extra > 0.
        || (flexible.is_empty()
            && (children.iter().filter_map(|(_, f)| *f).sum::<f32>() - 1.).abs() < 1e-6);
    if full && scalable.len() < children.len() {
        let available = room
            - children
                .iter()
                .enumerate()
                .filter_map(|(i, (node, _))| wish(node, None, d, extent).map(|_| wants[i]))
                .sum::<f32>();
        for &i in &scalable {
            wants[i] = ((children[i].1.unwrap_or_default() + extra) * available).max(sizes[i]);
            comfort[i] = comfort[i].min(wants[i]);
        }
    }
    // Full fractions describe the whole split. Its first slot pays for the dividers,
    // matching the implicit flexible child in a native fully specified row.
    if scalable.len() == children.len() && full && !wants.is_empty() {
        let rest = room - wants[1..].iter().sum::<f32>();
        if rest + 0.001 >= sizes[0] {
            wants[0] = rest;
            return (wants, gap);
        }
    }
    // When every chart is below comfort, respect an explicit concession before
    // redistributing the shortage. The remaining chart takes the free pixels.
    if flexible.len() == 1
        && wants
            .iter()
            .zip(&comfort)
            .all(|(want, target)| want == target)
    {
        let rest = flexible[0];
        let available = room - wants.iter().sum::<f32>() + wants[rest];
        if available >= sizes[rest] {
            wants[rest] = available;
            return (wants, gap);
        }
    }
    let comfortable = comfort.iter().sum::<f32>();
    if room < comfortable {
        let scale = (extent - floor) / (comfortable + dividers - floor).max(f32::EPSILON);
        for (size, target) in sizes.iter_mut().zip(comfort) {
            *size += (target - *size) * scale;
        }
        return (sizes, gap);
    }
    let total = wants.iter().sum::<f32>();
    if total > room {
        let scale = (room - comfortable) / (total - comfortable);
        for (size, target) in wants.iter_mut().zip(comfort) {
            *size = target + (*size - target) * scale;
        }
    } else {
        if flexible.is_empty() {
            flexible = scalable;
        }
        if flexible.is_empty() {
            flexible.extend(0..children.len());
        }
        let extra = (room - total) / flexible.len() as f32;
        for i in flexible {
            wants[i] += extra;
        }
    }
    (wants, gap)
}

/// Actual lengths in a native split. MoonUI ignores the first basis when every slot has one.
pub fn native_lengths(bases: &[Option<f32>], extent: f32, gap: f32) -> Vec<f32> {
    let room = (extent - gap * bases.len().saturating_sub(1) as f32).max(0.);
    let all = bases.iter().all(Option::is_some);
    let known = bases.iter().skip(usize::from(all)).flatten().sum::<f32>();
    let count = bases.iter().filter(|v| v.is_none()).count().max(1);
    let rest = (room - known).max(0.) / count as f32;
    let scale = if known > room { room / known } else { 1. };
    bases
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if i == 0 && all {
                rest
            } else {
                b.map_or(rest, |n| n * scale)
            }
        })
        .collect()
}

/// Translate MoonUI's one written basis into a boundary move. Interior handles write
/// the pointer's position in the whole split, so remove all preceding slots and gaps.
pub fn resize_split(
    children: &mut [(PresetNode, Option<f32>)],
    axis: Axis,
    extent: f32,
    gap: f32,
    index: usize,
    basis: f32,
    lengths: &mut [f32],
) {
    if lengths.len() != children.len()
        || children.len() < 2
        || index >= children.len()
        || extent <= 0.
    {
        return;
    }
    let d = usize::from(axis == Axis::Vertical);
    let before = lengths.to_vec();
    let last = index + 1 == children.len();
    let prefix = if last {
        0.
    } else {
        before[..index].iter().sum::<f32>() + gap * index as f32
    };
    let delta = basis - prefix - before[index];
    if delta.abs() <= 0.5 {
        return;
    }
    let boundary = if last { index } else { index + 1 };
    let towards_end = (delta > 0.) != last;
    let grow = if towards_end { boundary - 1 } else { boundary };
    let after = lengths;
    let mut debt = delta.abs();
    for offset in 0..children.len() {
        let donor = if towards_end {
            boundary + offset
        } else {
            let Some(i) = boundary.checked_sub(offset + 1) else {
                break;
            };
            i
        };
        let Some((child, _)) = children.get(donor) else {
            break;
        };
        let spare = before[donor] - minimum(child, gap)[d];
        if spare <= 0.5 {
            continue;
        }
        let paid = debt.min(spare);
        after[donor] -= paid;
        after[grow] += paid;
        debt -= paid;
        if debt <= 0.5 {
            break;
        }
    }
    save_lengths(children, d, extent, gap, &before, after, index);
}

/// Claim spare space once, then preserve the changed slots' own sum.
/// A fixed strip stores pixels and its sized donor pays before a flexible sibling.
fn save_lengths(
    children: &mut [(PresetNode, Option<f32>)],
    d: usize,
    extent: f32,
    gap: f32,
    before: &[f32],
    after: &[f32],
    dragged: usize,
) {
    let changed = |i: usize| (after[i] - before[i]).abs() > 0.5;
    if !(0..children.len()).any(changed) {
        return;
    }
    let extra = unused_share(children, d, extent, gap);
    let mut moving = Vec::new();
    let mut other_rest = false;
    let mut fixed_changed = false;
    let mut fixed = 0.;
    let mut free = 1.;
    for (i, (node, fraction)) in children.iter_mut().enumerate() {
        if wish(node, None, d, extent).is_some() {
            if let (true, PresetNode::Panel { fixed_px, .. } | PresetNode::Split { fixed_px, .. }) =
                (changed(i), &mut *node)
            {
                *fixed_px = (after[i] <= PresetNode::MAX_FIXED_PX).then_some(after[i]);
                fixed_changed = true;
            }
            if wish(node, None, d, extent).is_some() {
                fixed += before[i];
                free -= fraction.unwrap_or_default();
                continue;
            }
        }
        if extra > 0. {
            *fraction = fraction.map(|f| f + extra);
        }
        if changed(i) {
            moving.push(i);
        } else {
            other_rest |= fraction.is_none();
            free -= fraction.unwrap_or_default();
        }
    }
    if moving.is_empty() {
        return;
    }
    let rest = moving.iter().copied().filter(|&i| children[i].1.is_none());
    let remainder =
        rest.max_by_key(|&i| (after[i] >= required(&children[i].0, gap)[d], i != dragged));
    if remainder.is_some() || (fixed_changed && other_rest) {
        // Keep a moving remainder implicit. With an untouched remainder the
        // changed flexible slots must both state their new lengths.
        if let Some(rest) = remainder.filter(|_| !other_rest) {
            moving.retain(|&i| i != rest);
        }
        let total = moving.iter().map(|&i| after[i]).sum::<f32>();
        let scale = (1. / extent).min(free.max(0.) / total.max(1.));
        for i in moving {
            children[i].1 = Some((after[i] * scale).clamp(0., 1.));
        }
        return;
    }
    if moving.len() == 1 {
        return;
    }
    let sum = moving.iter().filter_map(|&i| children[i].1).sum::<f32>();
    let full = !other_rest && (free - sum).abs() < 1e-6;
    let gaps = gap * children.len().saturating_sub(1) as f32;
    let room = if full && fixed > 0. {
        extent - fixed - gaps
    } else {
        extent
    };
    let squeezed = room <= 0.
        || children.iter().enumerate().any(|(i, (child, fraction))| {
            if wish(child, None, d, extent).is_some() {
                return false;
            }
            let target = fraction.map_or_else(|| required(child, gap)[d], |f| f * room)
                - if full && fixed == 0. && i == 0 {
                    gaps
                } else {
                    0.
                };
            target + 0.5 < minimum(child, gap)[d]
                || (other_rest && before[i] + 0.5 < target)
                || (changed(i) && target + after[i] - before[i] < 0.)
        });
    let total = moving.iter().map(|&i| after[i]).sum::<f32>();
    let mut left = sum;
    for (at, &i) in moving.iter().enumerate() {
        let size = if at + 1 == moving.len() {
            left
        } else if squeezed {
            sum * (after[i] / total)
        } else {
            children[i].1.unwrap_or_default() + (after[i] - before[i]) / room
        };
        let size = size.clamp(0., left.min(1.));
        children[i].1 = Some(size);
        left -= size;
    }
}

/// Project the last edge directly onto the parent to avoid accumulated rounding drift.
fn place(
    node: &PresetNode,
    rect: [f32; 4],
    gap: f32,
    path: &mut Vec<u16>,
    out: &mut Vec<Slot>,
    outer: usize,
) {
    out.push(Slot {
        path: path.clone(),
        rect,
    });
    let PresetNode::Split { axis, children, .. } = node else {
        return;
    };
    if children.is_empty() {
        return;
    }
    let d = usize::from(*axis == Axis::Vertical);
    let (sizes, spacing) = lengths(children, d, rect[d + 2], gap, outer > 0);
    let end = rect[d] + rect[d + 2];
    let mut cursor = rect[d];
    for (i, ((child, _), size)) in children.iter().zip(sizes).enumerate() {
        let mut inner = rect;
        inner[d] = cursor;
        let edge = if i + 1 == children.len() {
            end
        } else {
            (cursor + size).min(end)
        };
        inner[d + 2] = (edge - cursor).max(0.);
        path.push(i as u16);
        place(
            child,
            inner,
            gap,
            path,
            out,
            if i == 0 { outer.saturating_sub(1) } else { 0 },
        );
        path.pop();
        cursor = (edge + spacing).min(end);
    }
}

/// Produce preorder slots, including the root and every intermediate split.
pub fn allocate(node: &PresetNode, area: [f32; 2], gap: f32) -> Vec<Slot> {
    project(node, area, gap, 0)
}

/// The native dock has two synthetic splits: the bottom edge and the row above it.
pub fn allocate_dock(node: &PresetNode, area: [f32; 2], gap: f32) -> Vec<Slot> {
    project(node, area, gap, 2)
}

/// Use the same tiling rules inside the dock and in an isolated subtree.
fn project(node: &PresetNode, area: [f32; 2], gap: f32, outer: usize) -> Vec<Slot> {
    let mut slots = Vec::new();
    place(
        node,
        [0., 0., area[0].max(0.), area[1].max(0.)],
        gap.max(0.),
        &mut Vec::new(),
        &mut slots,
        outer,
    );
    slots
}

#[cfg(test)]
mod tests;
