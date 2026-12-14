//! Where the scheme puts its plaques: a pure function of plaque sizes, links and the width the
//! pane has, so it is cached with the scheme model and tested without a window.
//!
//! Each core is a lane. Inside it every bundle is a block: plaques in layers by the longest chain
//! of start links reaching them, setters left of their listeners, each setter's listeners beside
//! it (a blacklist link does not move a plaque — the caller passes start links only). A block whose layers do not fit the
//! width stacks its layers top to bottom instead — the pane never scrolls sideways. Strategies in
//! no bundle share one last block, laid out as a grid. Blocks are packed into rows across the
//! lane.

use std::collections::{BTreeMap, HashMap, HashSet};

/// Horizontal gap between layers of a block, wide enough for a link to curve through.
pub(super) const LAYER_GAP: f32 = 52.0;
/// Vertical gap between plaques of a layer, and between rows of blocks.
pub(super) const ROW_GAP: f32 = 14.0;
/// Gap between blocks packed side by side.
pub(super) const BLOCK_GAP: f32 = 28.0;
/// Room above a block's plaques for its title.
pub(super) const BLOCK_HEAD: f32 = 24.0;
/// Room above a lane's blocks for its header.
pub(super) const LANE_HEAD: f32 = 30.0;
/// Padding inside a block's frame.
pub(super) const BLOCK_PAD: f32 = 10.0;

/// A plaque to place: its strategy and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Node {
    pub(super) id: u64,
    pub(super) w: f32,
    pub(super) h: f32,
}

/// A rectangle in scheme coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Rect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

/// One block's contents relative to its own top-left corner.
#[derive(Debug, Default, PartialEq)]
struct Placed {
    at: Vec<(u64, Rect)>,
    w: f32,
    h: f32,
}

/// A block to lay out in a lane: a bundle (with its links) or the loose strategies (no links).
#[derive(Clone, Debug, Default)]
pub(super) struct BlockInput {
    pub(super) nodes: Vec<Node>,
    /// Links that set the columns, as `(setter, listener)`; self-links are ignored. Without one the
    /// block is laid out as a grid.
    pub(super) links: Vec<(u64, u64)>,
}

/// One core's blocks, in the order they are drawn.
#[derive(Clone, Debug)]
pub(super) struct LaneInput<K> {
    pub(super) key: K,
    pub(super) blocks: Vec<BlockInput>,
}

/// The laid-out scheme.
#[derive(Debug, PartialEq)]
pub(super) struct Layout<K> {
    /// Each lane's key and frame, top to bottom.
    pub(super) lanes: Vec<(K, Rect)>,
    /// Each block's lane index, block index within the lane, and frame.
    pub(super) blocks: Vec<(usize, usize, Rect)>,
    /// Each plaque's lane index, strategy and frame.
    pub(super) plaques: Vec<(usize, u64, Rect)>,
    pub(super) w: f32,
    pub(super) h: f32,
}

/// Lay out every lane within `width`.
pub(super) fn layout<K: Clone>(lanes: &[LaneInput<K>], width: f32) -> Layout<K> {
    let width = width.max(1.0);
    let mut out = Layout {
        lanes: Vec::new(),
        blocks: Vec::new(),
        plaques: Vec::new(),
        w: 0.0,
        h: 0.0,
    };
    let mut y = 0.0;
    for (li, lane) in lanes.iter().enumerate() {
        let top = y;
        y += LANE_HEAD;
        let (mut x, mut row_h) = (0.0f32, 0.0f32);
        for (bi, block) in lane.blocks.iter().enumerate() {
            let inner = (width - 2.0 * BLOCK_PAD).max(1.0);
            let placed = match block.links.iter().any(|(a, b)| a != b) {
                true => place_bundle(&block.nodes, &block.links, inner),
                false => place_grid(&block.nodes, inner),
            };
            let bw = placed.w + 2.0 * BLOCK_PAD;
            let bh = placed.h + BLOCK_HEAD + BLOCK_PAD;
            if x > 0.0 && x + bw > width {
                y += row_h + ROW_GAP;
                x = 0.0;
                row_h = 0.0;
            }
            let frame = Rect { x, y, w: bw, h: bh };
            out.blocks.push((li, bi, frame));
            for (id, r) in placed.at {
                out.plaques.push((
                    li,
                    id,
                    Rect {
                        x: x + BLOCK_PAD + r.x,
                        y: y + BLOCK_HEAD + r.y,
                        ..r
                    },
                ));
            }
            out.w = out.w.max(x + bw);
            x += bw + BLOCK_GAP;
            row_h = row_h.max(bh);
        }
        y += row_h + ROW_GAP;
        out.lanes.push((
            lane.key.clone(),
            Rect {
                x: 0.0,
                y: top,
                w: width,
                h: y - top,
            },
        ));
    }
    out.w = out.w.max(width);
    out.h = y;
    out
}

/// Layers by the longest chain of links reaching each plaque; a cycle is cut where it closes.
fn layers(nodes: &[Node], links: &[(u64, u64)]) -> HashMap<u64, usize> {
    let ids: HashSet<u64> = nodes.iter().map(|n| n.id).collect();
    let incoming: HashMap<u64, Vec<u64>> = links
        .iter()
        .filter(|(a, b)| a != b && ids.contains(a) && ids.contains(b))
        .fold(HashMap::new(), |mut m, (a, b)| {
            m.entry(*b).or_insert_with(Vec::new).push(*a);
            m
        });
    fn depth(
        id: u64,
        incoming: &HashMap<u64, Vec<u64>>,
        memo: &mut HashMap<u64, usize>,
        stack: &mut HashSet<u64>,
    ) -> usize {
        if let Some(d) = memo.get(&id) {
            return *d;
        }
        if !stack.insert(id) {
            return 0;
        }
        let d = incoming
            .get(&id)
            .map(|from| {
                from.iter()
                    .map(|f| depth(*f, incoming, memo, stack) + 1)
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        stack.remove(&id);
        memo.insert(id, d);
        d
    }
    let mut memo = HashMap::new();
    for n in nodes {
        let mut stack = HashSet::new();
        depth(n.id, &incoming, &mut memo, &mut stack);
    }
    memo
}

/// Plaques grouped by layer, left to right. A layer nothing landed in is dropped: cutting a cycle
/// can start the depths at one, and an empty first column is only a gap. Every column after the
/// first is ordered by the topmost setter linking into each plaque, so the listeners of one setter
/// sit beside it and each branch reads as its own band; plaques no earlier setter reaches keep
/// their order, last.
fn columns<'a>(nodes: &'a [Node], links: &[(u64, u64)]) -> Vec<Vec<&'a Node>> {
    let layer = layers(nodes, links);
    let mut by_layer: BTreeMap<usize, Vec<&Node>> = BTreeMap::new();
    for n in nodes {
        by_layer
            .entry(layer.get(&n.id).copied().unwrap_or(0))
            .or_default()
            .push(n);
    }
    let mut row: HashMap<u64, usize> = HashMap::new();
    let mut cols = Vec::with_capacity(by_layer.len());
    for mut col in by_layer.into_values() {
        col.sort_by_key(|n| {
            links
                .iter()
                .filter(|(a, b)| *b == n.id && *a != n.id)
                .filter_map(|(a, _)| row.get(a).copied())
                .min()
                .unwrap_or(usize::MAX)
        });
        row.extend(col.iter().enumerate().map(|(i, n)| (n.id, i)));
        cols.push(col);
    }
    cols
}

/// A bundle: layers left to right when they fit `width`, otherwise top to bottom.
fn place_bundle(nodes: &[Node], links: &[(u64, u64)], width: f32) -> Placed {
    let cols = columns(nodes, links);
    let col_w: Vec<f32> = cols
        .iter()
        .map(|c| c.iter().map(|n| n.w).fold(0.0, f32::max))
        .collect();
    let across = col_w.iter().sum::<f32>() + LAYER_GAP * (cols.len().saturating_sub(1)) as f32;
    let mut out = Placed::default();
    if across <= width {
        let mut x = 0.0;
        for (col, cw) in cols.iter().zip(&col_w) {
            let mut y = 0.0;
            for n in col {
                out.at.push((
                    n.id,
                    Rect {
                        x,
                        y,
                        w: n.w,
                        h: n.h,
                    },
                ));
                y += n.h + ROW_GAP;
            }
            out.h = out.h.max(y - ROW_GAP);
            x += cw + LAYER_GAP;
        }
        out.w = across;
        return out;
    }
    // Too wide: each layer is a wrapped row, the next layer below it.
    let mut y = 0.0;
    for col in &cols {
        let placed = place_grid_owned(col, width);
        for (id, r) in placed.at {
            out.at.push((id, Rect { y: y + r.y, ..r }));
        }
        out.w = out.w.max(placed.w);
        y += placed.h + LAYER_GAP / 2.0;
    }
    out.h = (y - LAYER_GAP / 2.0).max(0.0);
    out
}

/// Plaques in rows, wrapping at `width`.
fn place_grid(nodes: &[Node], width: f32) -> Placed {
    let refs: Vec<&Node> = nodes.iter().collect();
    place_grid_owned(&refs, width)
}

fn place_grid_owned(nodes: &[&Node], width: f32) -> Placed {
    let mut out = Placed::default();
    let (mut x, mut y, mut row_h) = (0.0f32, 0.0f32, 0.0f32);
    for n in nodes {
        if x > 0.0 && x + n.w > width {
            y += row_h + ROW_GAP;
            x = 0.0;
            row_h = 0.0;
        }
        out.at.push((
            n.id,
            Rect {
                x,
                y,
                w: n.w,
                h: n.h,
            },
        ));
        out.w = out.w.max(x + n.w);
        x += n.w + ROW_GAP;
        row_h = row_h.max(n.h);
    }
    out.h = y + row_h;
    out
}

#[cfg(test)]
mod tests;
