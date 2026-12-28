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
