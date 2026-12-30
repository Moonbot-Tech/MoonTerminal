//! Pure editor layout. Legacy docks continue to use their existing fitting rules.

use super::ids::{BlockKind, kind_of};
use super::{Axis, PresetNode};

/// The editor draws the strip inside the allocated leaf.
pub const TAB_HEIGHT: f32 = 30.;

/// Hard and comfortable sizes plus optional natural dimensions in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub min: [f32; 2],
    pub comfort: [f32; 2],
    pub preferred: [Option<f32>; 2],
}

/// Only the chart asks for extra room before flexible neighbours grow. A button
/// panel's preferred size is an initial wish, never a constraint on its divider.
pub const fn need(kind: BlockKind) -> Need {
    let min = match kind {
        BlockKind::Chart => [320., 180.],
        BlockKind::Books => [254., 150.],
        BlockKind::DetectsStrip => [220., 26.],
        BlockKind::Buttons => [110., 34.],
        BlockKind::Tile => [120., 60.],
        BlockKind::Button => [90., 36.],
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
            BlockKind::Buttons => [Some(180.), Some(44.)],
            BlockKind::Tile => [Some(210.), Some(92.)],
            BlockKind::Button => [Some(170.), Some(52.)],
            _ => [None, None],
        },
    }
}

/// Only a one-line strip recovers a fixed extent when its saved length is absent.
pub(super) fn strip_extent(name: &str, axis: usize) -> Option<f32> {
    let kind = kind_of(name)?;
    if kind == BlockKind::DetectsStrip {
        need(kind).preferred[axis]
    } else {
        None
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
            let mut item = panel(name);
            if panels.len() > 1 && kind_of(name).is_some_and(BlockKind::is_own) {
                item[1] += TAB_HEIGHT;
            }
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
            PresetNode::Panel { name, .. } => strip_extent(name, d),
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

/// Geometry shared by allocation and capture. A flexible child takes the remainder.
/// Once all shares are specified, one slot pays the gaps or fixed rows are set aside.
struct SplitBudget {
    room: f32,
    extra: f32,
    payer: usize,
    charge: f32,
}

/// A horizontal chart can absorb the gaps and fixed columns when its rest becomes explicit.
fn chart_column(node: &PresetNode, d: usize, gap: f32) -> bool {
    d == 0 && required(node, gap)[d] > minimum(node, gap)[d]
}

impl SplitBudget {
    /// Distribute any unclaimed fraction before applying minimums at every host size.
    fn new(children: &[(PresetNode, Option<f32>)], d: usize, extent: f32, gap: f32) -> Self {
        let mut budget = Self {
            room: extent,
            extra: 0.,
            payer: 0,
            charge: 0.,
        };
        let mut claimed = 0.;
        let mut count = 0;
        let mut fixed = 0.;
        let mut chart = None;
        for (i, (node, fraction)) in children.iter().enumerate() {
            if let Some(px) = wish(node, None, d, extent) {
                if fraction.is_some_and(|f| f > 0.) {
                    return budget;
                }
                fixed += px.max(minimum(node, gap)[d]);
            } else if let Some(f) = fraction {
                claimed += f;
                count += 1;
                if chart.is_none() && chart_column(node, d, gap) {
                    chart = Some(i);
                }
            } else {
                return budget;
            }
        }
        if count == 0 {
            return budget;
        }
        if claimed < 1. - 1e-6 {
            budget.extra = (1. - claimed) / count as f32;
        }
        let charge = fixed + gap * children.len().saturating_sub(1) as f32;
        if fixed > 0. && chart.is_none() {
            budget.room = (extent - charge).max(0.);
        } else {
            budget.payer = chart.unwrap_or(0);
            budget.charge = charge;
        }
        budget
    }

    /// Convert an effective fraction, charging the designated slot before the floor.
    fn pixels(&self, index: usize, fraction: f32) -> f32 {
        fraction * self.room - if index == self.payer { self.charge } else { 0. }
    }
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
    let budget = SplitBudget::new(children, d, extent, gap);
    let mut flexible = Vec::new();
    let mut scalable = Vec::new();
    let mut comfort = Vec::with_capacity(children.len());
    let mut wants = Vec::with_capacity(children.len());
    for (i, (node, fraction)) in children.iter().enumerate() {
        let target = required(node, gap)[d];
        let natural = wish(node, None, d, extent);
        let want = if let Some(fixed) = natural {
            wish(node, *fraction, d, extent).unwrap_or(fixed)
        } else {
            scalable.push(i);
            match fraction {
                Some(f) => budget.pixels(i, f + budget.extra),
                None => {
                    flexible.push(i);
                    target
                }
            }
        }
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
    // Each set of targets grows by at most the added room. Interpolating from
    // minimums to comfort and then to wishes keeps every length nondecreasing.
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

/// Save the whole split when a fixed edge changes the space behind explicit shares.
/// Otherwise preserve the unmoved slots' wishes.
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
    let budget = SplitBudget::new(children, d, extent, gap);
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
                fixed += after[i];
                free -= fraction.unwrap_or_default();
                continue;
            }
        }
        if budget.extra > 0. {
            *fraction = fraction.map(|f| f + budget.extra);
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
        // With two charts the remaining one already concedes to its sized peer.
        // Otherwise an implicit chart would reclaim comfort on the next projection.
        let mut charge = None;
        if let Some(rest) = remainder.filter(|_| !other_rest) {
            let comfort = required(&children[rest].0, gap)[d];
            if after[rest] < comfort
                && chart_column(&children[rest].0, d, gap)
                && !children
                    .iter()
                    .enumerate()
                    .any(|(i, (node, _))| i != rest && chart_column(node, d, gap))
            {
                charge = Some(rest);
            } else {
                moving.retain(|&i| i != rest);
            }
        }
        let charge_px = fixed + gap * children.len().saturating_sub(1) as f32;
        let pixels = |i: usize| {
            if Some(i) == charge {
                after[i] + charge_px
            } else {
                after[i]
            }
        };
        let total = moving.iter().map(|&i| pixels(i)).sum::<f32>();
        let scale = (1. / extent).min(free.max(0.) / total.max(1.));
        for i in moving {
            children[i].1 = Some((pixels(i) * scale).clamp(0., 1.));
        }
        return;
    }
    // At this point no child takes the remainder. Even a stationary slot needs
    // a new fraction if its room or the charge on the paying chart changed.
    if fixed_changed {
        set_lengths(children, d, extent, gap, after);
        return;
    }
    if moving.len() == 1 {
        return;
    }
    let sum = moving.iter().filter_map(|&i| children[i].1).sum::<f32>();
    let squeezed = budget.room <= 0.
        || children.iter().enumerate().any(|(i, (child, fraction))| {
            if wish(child, None, d, extent).is_some() {
                return false;
            }
            let target = fraction.map_or_else(|| required(child, gap)[d], |f| budget.pixels(i, f));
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
            children[i].1.unwrap_or_default() + (after[i] - before[i]) / budget.room
        };
        let size = size.clamp(0., left.min(1.));
        children[i].1 = Some(size);
        left -= size;
    }
}

/// Encode an entire newly divided run in the same units that allocation consumes.
/// A flexible slot absorbs rounding and gaps unless it would reclaim chart comfort.
pub(super) fn set_lengths(
    children: &mut [(PresetNode, Option<f32>)],
    d: usize,
    extent: f32,
    gap: f32,
    sizes: &[f32],
) {
    let rest = children.iter().zip(sizes).position(|((n, f), px)| {
        f.is_none() && wish(n, None, d, extent).is_none() && *px >= required(n, gap)[d]
    });
    for (i, (n, f)) in children.iter_mut().enumerate() {
        if wish(n, None, d, extent).is_none() {
            *f = (Some(i) != rest).then_some(0.);
        }
    }
    let budget = SplitBudget::new(children, d, extent, gap);
    for (i, ((n, f), px)) in children.iter_mut().zip(sizes).enumerate() {
        if f.is_some() && wish(n, None, d, extent).is_none() {
            *f = Some(((*px - budget.pixels(i, 0.)) / budget.room.max(f32::EPSILON)).clamp(0., 1.));
        }
    }
}

/// Window-local lengths keyed by the visible split path, never a portable preference.
pub(super) type Held = std::collections::BTreeMap<Vec<u16>, Vec<f32>>;

/// Project the last edge directly onto the parent to avoid accumulated rounding drift.
fn place(
    node: &PresetNode,
    rect: [f32; 4],
    gap: f32,
    path: &mut Vec<u16>,
    out: &mut Vec<Slot>,
    outer: usize,
    held: &Held,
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
    let (mut sizes, spacing) = lengths(children, d, rect[d + 2], gap, outer > 0);
    if let Some(local) = held.get(path).filter(|local| {
        local.len() == sizes.len()
            && local.iter().all(|n| n.is_finite() && *n >= 0.)
            && (rect[d + 2] < minimum(node, gap)[d]
                || local
                    .iter()
                    .zip(children)
                    .all(|(px, (child, _))| *px + 0.001 >= minimum(child, gap)[d]))
            && (local.iter().sum::<f32>() - sizes.iter().sum::<f32>()).abs() < 0.5
    }) {
        sizes.clone_from(local);
    }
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
            held,
        );
        path.pop();
        cursor = (edge + spacing).min(end);
    }
}

/// Produce preorder slots, including the root and every intermediate split.
pub fn allocate(node: &PresetNode, area: [f32; 2], gap: f32) -> Vec<Slot> {
    project(node, area, gap, 0, &Held::new())
}

/// The native dock has two synthetic splits: the bottom edge and the row above it.
pub fn allocate_dock(node: &PresetNode, area: [f32; 2], gap: f32) -> Vec<Slot> {
    project(node, area, gap, 2, &Held::new())
}

/// Use the same tiling rules inside the dock and in an isolated subtree.
pub(super) fn project(
    node: &PresetNode,
    area: [f32; 2],
    gap: f32,
    outer: usize,
    held: &Held,
) -> Vec<Slot> {
    let mut slots = Vec::new();
    place(
        node,
        [0., 0., area[0].max(0.), area[1].max(0.)],
        gap.max(0.),
        &mut Vec::new(),
        &mut slots,
        outer,
        held,
    );
    slots
}

#[cfg(test)]
mod tests;
