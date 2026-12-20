//! Routes between trigger ports. A shared start key connects every setter to every
//! listener. Draw that relation once in the gap between columns, with a branch at
//! each port, so a busy key does not turn the entire gap green.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{Bounds, IntoElement, PathBuilder, Styled, canvas, fill, point, px, size};
use moon_core::feed::trigger_keys::EdgeRole;
use moon_ui::MoonPalette;

use super::{SchemeModel, Viewport, design, layout, moon_alpha};

/// A forward start shares wiring only with the same key in the same bundle.
pub(super) enum Channel {
    Direct,
    Between {
        block: usize,
        key: u16,
        gap: layout::Gap,
    },
    Across {
        block: usize,
        key: u16,
        from: f32,
        to: f32,
    },
}

/// Use the clear space between adjacent columns, above a wide bundle or
/// between folded bands. Back edges keep their individual curves.
pub(super) fn channel(
    key: u16,
    a: Option<&(usize, layout::Layer)>,
    b: Option<&(usize, layout::Layer)>,
) -> Channel {
    use layout::Layer::{Band, Column};
    let (Some(&(block, from)), Some(&(other, to))) = (a, b) else {
        return Channel::Direct;
    };
    if block != other {
        return Channel::Direct;
    }
    match (from, to) {
        (Column(i, gap), Column(j, _)) if j == i + 1 => Channel::Between { block, key, gap },
        (Column(i, _), Column(j, _)) if j > i + 1 => Channel::Across {
            block,
            key,
            from: 0.0,
            to: 0.0,
        },
        (Band { after, .. }, Band { before, .. }) if after <= before => Channel::Across {
            block,
            key,
            from: after,
            to: before,
        },
        _ => Channel::Direct,
    }
}

/// A direct link keeps its role and stroke. Shared starts use a vertical spine
/// and horizontal branches with a junction at the spine end.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Stroke {
    Link(EdgeRole),
    /// Horizontal segment in the reserved space above or between layers.
    Bridge,
    Spine,
    Branch,
}

/// A piece of the diagram in unscaled coordinates, cached with the plaques.
#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub(super) from: (f32, f32),
    pub(super) to: (f32, f32),
    pub(super) stroke: Stroke,
    pub(super) live: bool,
}

/// The port leading to a horizontal bridge, before assigning the key a track.
struct Arm {
    port: (f32, f32),
    source: bool,
    live: bool,
}

/// Bundle, key and vertical position of the gap receiving each horizontal run.
type Bridges = BTreeMap<usize, BTreeMap<u16, BTreeMap<u32, Vec<Arm>>>>;

/// Route only forward starts together. A blacklist, a sell or a return
/// link remains individually traceable. Column edges are exact copies
/// of layout coordinates, so identical bit patterns identify the same gap.
pub(super) fn route(
    blocks: &[(usize, usize, layout::Rect, layout::Wiring)],
    edges: impl Iterator<Item = (Channel, Line)>,
) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut gaps = BTreeMap::<_, BTreeMap<u16, Vec<Line>>>::new();
    let mut bridges = Bridges::new();
    for (channel, line) in edges {
        if line.stroke != Stroke::Link(EdgeRole::Start) {
            lines.push(line);
            continue;
        }
        match channel {
            Channel::Direct => lines.push(line),
            Channel::Between { block, key, gap } => gaps
                .entry((
                    block,
                    (line.from.0 + gap.left).to_bits(),
                    (line.to.0 - gap.right).to_bits(),
                ))
                .or_default()
                .entry(key)
                .or_default()
                .push(line),
            Channel::Across {
                block,
                key,
                from,
                to,
            } => {
                let runs = bridges.entry(block).or_default().entry(key).or_default();
                for (y, port, source) in [(from, line.from, true), (to, line.to, false)] {
                    runs.entry(y.to_bits()).or_default().push(Arm {
                        port,
                        source,
                        live: line.live,
                    });
                }
            }
        }
    }
    for (block, keys) in bridges {
        let (_, _, frame, layout::Wiring { first_x, extra }) = blocks[block];
        let gutter = layout::BLOCK_PAD + extra;
        let count = keys.len();
        for (i, runs) in keys.into_values().enumerate() {
            let fraction = (i + 1) as f32 / (count + 1) as f32;
            let top = frame.y + layout::BLOCK_HEAD + (layout::BRIDGE_SPACE + extra) * fraction;
            let inset = gutter * (1.0 - fraction);
            // A key spanning multiple folded bands bypasses the intermediate
            // cards in the frame's left padding, even when the rows wrap.
            let side = (runs.len() > 1).then_some(first_x - inset);
            if let Some(x) = side {
                let ports = runs
                    .iter()
                    .map(|(&y, arms)| ((x, top + f32::from_bits(y)), arms.iter().any(|a| a.live)));
                shared_start(&mut lines, x, ports, &[], None);
            }
            for (gap, arms) in runs {
                bridge(&mut lines, top + f32::from_bits(gap), inset, arms, side);
            }
        }
    }
    for ((_, left, right), keys) in gaps {
        let count = keys.len();
        let start = f32::from_bits(left);
        let end = f32::from_bits(right);
        // Use the usual inset when there is room. At high density yield
        // empty space to the keys before compressing the tracks.
        let padding = ((end - start - count as f32 * layout::TRACK_PITCH) * 0.5)
            .clamp(0.0, layout::LAYER_GAP * 0.25);
        let mut sources: Vec<_> = keys.values().flatten().map(|line| line.from.1).collect();
        sources.sort_by(f32::total_cmp);
        sources.dedup();
        for (i, group) in keys.into_values().enumerate() {
            if group.len() == 1 {
                lines.push(group[0]);
                continue;
            }
            let x = start
                + padding
                + (end - start - 2.0 * padding) * (i + 1) as f32 / (count + 1) as f32;
            let ports = group
                .into_iter()
                .flat_map(|l| [(l.from, l.live), (l.to, l.live)]);
            shared_start(&mut lines, x, ports, &sources, None);
        }
    }
    lines
}

/// One horizontal run per key, with independent branches for each bank of
/// ports. Splitting at the bends also lets the painter cull each leg separately.
fn bridge(lines: &mut Vec<Line>, y: f32, inset: f32, arms: Vec<Arm>, side: Option<f32>) {
    let mut banks = BTreeMap::new();
    let mut live = false;
    for arm in arms {
        live |= arm.live;
        let dx = if arm.source { inset } else { -inset };
        banks
            .entry((arm.port.0 + dx).to_bits())
            .or_insert_with(Vec::new)
            .push((arm.port, arm.live));
    }
    if let (Some(left), Some(right)) = (banks.keys().next(), banks.keys().next_back()) {
        lines.push(Line {
            from: (side.unwrap_or(f32::from_bits(*left)), y),
            to: (f32::from_bits(*right), y),
            stroke: Stroke::Bridge,
            live,
        });
    }
    for (x, ports) in banks {
        shared_start(lines, f32::from_bits(x), ports.into_iter(), &[], Some(y));
    }
}

/// Combine repeated endpoints without hiding a disabled setter or listener.
/// Dim the spine beyond the outermost live ports as well as the disabled branches.
fn shared_start(
    lines: &mut Vec<Line>,
    x: f32,
    endpoints: impl Iterator<Item = ((f32, f32), bool)>,
    sources: &[f32],
    bridge: Option<f32>,
) {
    let mut ports = BTreeMap::new();
    for ((edge, y), live) in endpoints {
        // Bends at the listener bank keep aligned ports of unrelated keys
        // from drawing one uninterrupted line across two different spines.
        let mut join = y;
        if edge > x {
            let next = sources.partition_point(|&source| source < y - 6.0);
            if let Some(&source) = sources.get(next)
                && (source - y).abs() < 6.0
            {
                join += if source < y { 7.0 } else { -7.0 };
            }
        }
        *ports
            .entry((join.to_bits(), edge.to_bits(), y.to_bits()))
            .or_insert(false) |= live;
    }
    let first = ports.keys().next().map(|p| f32::from_bits(p.0));
    let last = ports.keys().next_back().map(|p| f32::from_bits(p.0));
    let mut live = ports
        .iter()
        .filter_map(|(&(y, _, _), &on)| on.then_some(f32::from_bits(y)));
    let first_live = live.next();
    let last_live = live.next_back().or(first_live);
    let mut spine = |top: f32, bottom: f32, live| {
        if bottom > top {
            lines.push(Line {
                from: (x, top),
                to: (x, bottom),
                stroke: Stroke::Spine,
                live,
            });
        }
    };
    // On a folded grid the source reaches down and the receiver reaches up.
    let span = |a: f32, b: f32| bridge.map_or((a, b), |y| (a.min(y), b.max(y)));
    if let (Some(first), Some(last)) = (first, last) {
        let (top, bottom) = span(first, last);
        if let (Some(start), Some(end)) = (first_live, last_live) {
            let (start, end) = span(start, end);
            spine(top, start, false);
            spine(start, end, true);
            spine(end, bottom, false);
        } else {
            spine(top, bottom, false);
        }
    }
    for ((join, edge, y), live) in ports {
        lines.push(Line {
            from: (f32::from_bits(edge), f32::from_bits(y)),
            to: (x, f32::from_bits(join)),
            stroke: Stroke::Branch,
            live,
        });
    }
}

/// Paint only the paths intersecting the actual scroller clip, including long through-links.
/// The common straight segments use quads, avoiding per-frame curve tessellation.
pub(super) fn lines_canvas(model: Rc<SchemeModel>, p: MoonPalette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let origin = bounds.origin;
            let clip = window.content_mask().bounds;
            let scale = design::ui_value(cx, 1.0);
            let viewport = Viewport {
                top: f32::from(clip.top() - origin.y) / scale - 3.0,
                bottom: f32::from(clip.bottom() - origin.y) / scale + 3.0,
            };
            let units = |v| px(v * scale);
            let at = |(x, y)| point(origin.x + units(x), origin.y + units(y));
            for line in &model.lines {
                if !viewport.intersects(line.from.1, line.to.1) {
                    continue;
                }
                let a = at(line.from);
                let b = at(line.to);
                let alpha = if line.live { 0.9 } else { 0.3 };
                let green = moon_alpha(p.green, alpha);
                match line.stroke {
                    Stroke::Spine => {
                        window.paint_quad(fill(
                            Bounds::from_corners(
                                point(a.x - units(1.0), a.y),
                                point(b.x + units(1.0), b.y),
                            ),
                            green,
                        ));
                    }
                    Stroke::Bridge => {
                        window.paint_quad(fill(
                            Bounds::from_corners(
                                point(a.x, a.y - units(0.75)),
                                point(b.x, b.y + units(0.75)),
                            ),
                            green,
                        ));
                    }
                    Stroke::Branch => {
                        let mut start = a;
                        if a.y != b.y {
                            start = point((a.x - units(8.0)).max(b.x), b.y);
                            let mut pb = PathBuilder::stroke(units(1.5));
                            pb.move_to(a);
                            pb.line_to(start);
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, green);
                            }
                        }
                        window.paint_quad(fill(
                            Bounds::from_corners(
                                point(start.x.min(b.x), b.y - units(0.75)),
                                point(start.x.max(b.x), b.y + units(0.75)),
                            ),
                            green,
                        ));
                        // A junction distinguishes a connection from a crossing.
                        let radius = units(2.5);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(b.x - radius, b.y - radius),
                                    size(radius * 2.0, radius * 2.0),
                                ),
                                green,
                            )
                            .corner_radii(radius),
                        );
                    }
                    Stroke::Link(role) => {
                        let color = match role {
                            EdgeRole::Start => green,
                            EdgeRole::Block | EdgeRole::Sell => moon_alpha(p.red, alpha),
                        };
                        let mut pb = PathBuilder::stroke(units(if role == EdgeRole::Sell {
                            2.2
                        } else {
                            1.5
                        }));
                        if role == EdgeRole::Block {
                            pb = pb.dash_array(&[units(5.0), units(4.0)]);
                        }
                        let dx = if b.x >= a.x {
                            ((b.x - a.x) * 0.5).max(units(36.0))
                        } else {
                            units(40.0)
                        };
                        pb.move_to(a);
                        pb.cubic_bezier_to(b, point(a.x + dx, a.y), point(b.x - dx, b.y));
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, color);
                        }
                    }
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
