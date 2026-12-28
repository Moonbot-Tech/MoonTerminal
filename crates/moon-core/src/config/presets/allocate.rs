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

/// Fit one split. The last resort scales dividers and all minimums together.
fn lengths(
    children: &[(PresetNode, Option<f32>)],
    d: usize,
    extent: f32,
    gap: f32,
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
    let mut flexible = Vec::new();
    let mut scalable = Vec::new();
    let mut comfort = Vec::with_capacity(children.len());
    let mut wants = Vec::with_capacity(children.len());
    for (i, (node, fraction)) in children.iter().enumerate() {
        let target = required(node, gap)[d];
        let natural = wish(node, None, d, extent);
        if natural.is_none() {
            scalable.push(i);
        }
        let want = wish(node, *fraction, d, extent)
            .unwrap_or_else(|| {
                flexible.push(i);
                target
            })
            .max(sizes[i]);
        // An explicit choice below chart comfort is already a concession.
        comfort.push(target.min(want));
        wants.push(want);
    }
    // Full fractions describe the whole split. Its first slot pays for the dividers,
    // matching the implicit flexible child in a native fully specified row.
    if scalable.len() == children.len()
        && flexible.is_empty()
        && (children.iter().filter_map(|(_, f)| *f).sum::<f32>() - 1.).abs() < 1e-6
        && !wants.is_empty()
    {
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
) {
    if children.len() < 2 || index >= children.len() || extent <= 0. {
        return;
    }
    let d = usize::from(axis == Axis::Vertical);
    let (before, spacing) = lengths(children, d, extent, gap);
    let last = index + 1 == children.len();
    let prefix = if last {
        0.
    } else {
        before[..index].iter().sum::<f32>() + spacing * index as f32
    };
    let delta = basis - prefix - before[index];
    if delta.abs() <= 0.5 {
        return;
    }
    let boundary = if last { index } else { index + 1 };
    let towards_end = (delta > 0.) != last;
    let grow = if towards_end { boundary - 1 } else { boundary };
    let mut after = before.clone();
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
        let spare = (before[donor] - measure(child, gap, false)[d]).max(0.);
        let paid = debt.min(spare);
        after[donor] -= paid;
        after[grow] += paid;
        debt -= paid;
        if debt <= 0. {
            break;
        }
    }
    if before == after {
        return;
    }
    save_lengths(children, d, extent, gap, &before, &after, index);
}

/// Keep existing preferences outside the drag. A single remaining flexible slot can
/// absorb rounding and divider widths, but a chart below comfort needs an explicit size.
fn save_lengths(
    children: &mut [(PresetNode, Option<f32>)],
    d: usize,
    extent: f32,
    gap: f32,
    before: &[f32],
    after: &[f32],
    dragged: usize,
) {
    let flexible = children.iter().any(|(_, f)| f.is_none());
    let changed = |i: usize| (before[i] - after[i]).abs() > 0.001;
    let mut rest = None;
    for (i, (node, fraction)) in children.iter_mut().enumerate() {
        if !changed(i) {
            continue;
        }
        let natural = wish(node, None, d, extent).is_some();
        if natural {
            if let PresetNode::Panel { fixed_px, .. } | PresetNode::Split { fixed_px, .. } = node {
                *fixed_px = (after[i] <= PresetNode::MAX_FIXED_PX).then_some(after[i]);
                if fixed_px.is_some() {
                    *fraction = fraction.map(|_| 0.);
                    continue;
                }
            }
        }
        if i != dragged && after[i] >= required(node, gap)[d] {
            rest = Some(i);
        }
        *fraction = Some(after[i] / extent);
    }
    let fits = |slots: &[(PresetNode, Option<f32>)]| {
        slots.iter().filter_map(|(_, s)| *s).sum::<f32>() <= 1.000001
            && lengths(slots, d, extent, gap)
                .0
                .iter()
                .zip(after)
                .all(|(a, b)| (a - b).abs() < 0.5)
    };
    if flexible {
        if children.iter().any(|(_, f)| f.is_none()) && fits(children) {
            return;
        }
        for i in rest
            .into_iter()
            .chain((0..children.len()).filter(|&i| changed(i)))
        {
            let old = children[i].1.take();
            if fits(children) {
                return;
            }
            children[i].1 = old;
        }
    } else {
        balance(children);
        if fits(children) {
            return;
        }
    }

    // Clamping or sharing spare room can make old wishes incompatible with the new
    // edge. Encode the constrained lengths, leaving one non-chart to take the rest.
    let mut remainder = None;
    for (i, (node, fraction)) in children.iter_mut().enumerate() {
        if wish(node, None, d, extent).is_none() {
            *fraction = Some(after[i] / extent);
            if remainder.is_none() || after[i] >= required(node, gap)[d] {
                remainder = Some(i);
            }
        }
    }
    if flexible {
        if let Some(i) = remainder {
            children[i].1 = None;
        }
    } else {
        balance(children);
    }
}

/// A fully specified split charges the gaps to its first child, as MoonUI does.
fn balance(children: &mut [(PresetNode, Option<f32>)]) {
    if (children.iter().filter_map(|(_, s)| *s).sum::<f32>() - 1.).abs() < 1e-6 {
        return;
    }
    if let Some(((_, first), others)) = children.split_first_mut() {
        *first = Some((1. - others.iter().filter_map(|(_, s)| *s).sum::<f32>()).max(0.));
    }
}

/// Project the last edge directly onto the parent to avoid accumulated rounding drift.
fn place(node: &PresetNode, rect: [f32; 4], gap: f32, path: &mut Vec<u16>, out: &mut Vec<Slot>) {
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
    let (sizes, spacing) = lengths(children, d, rect[d + 2], gap);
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
        place(child, inner, gap, path, out);
        path.pop();
        cursor = (edge + spacing).min(end);
    }
}

/// Produce preorder slots, including the root and every intermediate split.
pub fn allocate(node: &PresetNode, area: [f32; 2], gap: f32) -> Vec<Slot> {
    let mut slots = Vec::new();
    place(
        node,
        [0., 0., area[0].max(0.), area[1].max(0.)],
        gap.max(0.),
        &mut Vec::new(),
        &mut slots,
    );
    slots
}

#[cfg(test)]
mod tests;
