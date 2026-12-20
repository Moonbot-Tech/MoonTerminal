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
pub(super) const LAYER_GAP: f32 = 72.0;
/// Vertical gap between plaques of a layer, and between rows of blocks.
pub(super) const ROW_GAP: f32 = 18.0;
/// Gap between blocks packed side by side.
pub(super) const BLOCK_GAP: f32 = 28.0;
/// Room above a block's plaques for its title.
pub(super) const BLOCK_HEAD: f32 = 30.0;
/// A separate channel for starts crossing over one or more intermediate columns.
pub(super) const BRIDGE_SPACE: f32 = 24.0;
/// Room above a lane's blocks for its header.
pub(super) const LANE_HEAD: f32 = 36.0;
/// Padding inside a block's frame.
pub(super) const BLOCK_PAD: f32 = 14.0;
/// Two pixels of stroke and two pixels of separation for parallel start keys.
pub(super) const TRACK_PITCH: f32 = 4.0;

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

/// Space beside each column edge for links that go above other cards.
/// Adjacent connections share the remaining middle of the gap.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Gap {
    pub(super) left: f32,
    pub(super) right: f32,
    width: f32,
}

/// A horizontal layout routes between columns. Each folded band has a
/// clear channel above and below it, relative to the block's content area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Layer {
    Column(usize, Gap),
    Band { before: f32, after: f32 },
}

/// One block's contents relative to its own top-left corner.
#[derive(Debug, Default, PartialEq)]
struct Placed {
    at: Vec<(u64, Rect)>,
    layers: Vec<(u64, Layer)>,
    /// Additional space for wiring above columns or beside folded cards.
    extra: f32,
    w: f32,
    h: f32,
}

/// A block to lay out in a lane: a bundle (with its links) or the loose strategies (no links).
#[derive(Clone, Debug, Default)]
pub(super) struct BlockInput {
    pub(super) nodes: Vec<Node>,
    /// Multiple links for one start key share a track.
    pub(super) start_keys: usize,
    /// Start links as `(setter, listener, key)`. Self-links do not set columns.
    pub(super) links: Vec<(u64, u64, u16)>,
}

/// One core's blocks, in the order they are drawn.
#[derive(Clone, Debug)]
pub(super) struct LaneInput<K> {
    pub(super) key: K,
    pub(super) blocks: Vec<BlockInput>,
}

/// The first column moves with the plaques as a row expands. Track spacing
/// stays in design units so the same key keeps the same offset from its port.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wiring {
    pub(super) first_x: f32,
    pub(super) extra: f32,
}

/// The laid-out scheme.
#[derive(Debug, PartialEq)]
pub(super) struct Layout<K> {
    /// Each lane's key and frame, top to bottom.
    pub(super) lanes: Vec<(K, Rect)>,
    /// Lane index, block index within the lane, frame and wiring geometry.
    pub(super) blocks: Vec<(usize, usize, Rect, Wiring)>,
    /// Each plaque's lane index, strategy and frame.
    pub(super) plaques: Vec<(usize, u64, Rect)>,
    /// Block and layer by lane and strategy, for grouping only related links.
    pub(super) layers: HashMap<(usize, u64), (usize, Layer)>,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl<K> Layout<K> {
    /// Distribute each packed row's spare width between the names and the wiring.
    /// Packing comes first so stretching a bundle never pushes its neighbour to a new row.
    /// Cap the stretch on ultra-wide screens to keep both ends of a link within sight.
    pub(super) fn fill_rows(&mut self) {
        let mut plaques = self.plaques.iter_mut().peekable();
        for row in self.blocks.chunk_by_mut(|a, b| a.2.y == b.2.y) {
            let last = row[row.len() - 1].2;
            let stretch = (self.w / (last.x + last.w)).clamp(1.0, 2.0);
            let mut bottom = last.y;
            for (_, _, block, wiring) in row {
                block.x *= stretch;
                block.w *= stretch;
                wiring.first_x *= stretch;
                bottom = bottom.max(block.y + block.h);
            }
            // Blocks and their plaques are emitted together, in row order. Within a row
            // the y coordinates can run backwards as each new column starts.
            while let Some((_, _, rect)) = plaques.next_if(|(_, _, rect)| rect.y < bottom) {
                rect.x *= stretch;
                rect.w *= stretch;
            }
        }
    }
}

/// Lay out every lane within `width`.
pub(super) fn layout<K: Clone>(lanes: &[LaneInput<K>], width: f32) -> Layout<K> {
    let width = width.max(1.0);
    let mut out = Layout {
        lanes: Vec::new(),
        blocks: Vec::new(),
        plaques: Vec::new(),
        layers: HashMap::new(),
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
            let placed = match block.links.iter().any(|(a, b, _)| a != b) {
                true => place_bundle(block, inner),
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
            let block_index = out.blocks.len();
            let wiring = Wiring {
                first_x: x + BLOCK_PAD + placed.extra,
                extra: placed.extra,
            };
            out.blocks.push((li, bi, frame, wiring));
            for (id, layer) in placed.layers {
                out.layers.insert((li, id), (block_index, layer));
            }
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
fn layers(nodes: &[Node], incoming: &HashMap<u64, Vec<u64>>) -> HashMap<u64, usize> {
    /// Memoize completed branches and cut a back edge at its first repeat.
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
    let mut stack = HashSet::new();
    for n in nodes {
        depth(n.id, incoming, &mut memo, &mut stack);
    }
    memo
}

/// Plaques grouped by layer, left to right. A layer nothing landed in is dropped: cutting a cycle
/// can start the depths at one, and an empty first column is only a gap. Every column after the
/// first is ordered by the topmost setter linking into each plaque, so the listeners of one setter
/// sit beside it and each branch reads as its own band; plaques no earlier setter reaches keep
/// their order, last.
fn columns<'a>(nodes: &'a [Node], links: &[(u64, u64, u16)]) -> Vec<Vec<&'a Node>> {
    // Reuse the parent index for sorting. A shared key can join every setter
    // to every listener, so scanning all links in each comparison is expensive.
    let ids: HashSet<u64> = nodes.iter().map(|n| n.id).collect();
    let mut parents: HashMap<u64, Vec<u64>> = HashMap::new();
    for &(from, to, _) in links {
        if from != to && ids.contains(&from) && ids.contains(&to) {
            parents.entry(to).or_default().push(from);
        }
    }
    let layer = layers(nodes, &parents);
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
        col.sort_by_cached_key(|n| {
            parents
                .get(&n.id)
                .into_iter()
                .flatten()
                .filter_map(|id| row.get(id).copied())
                .min()
                .unwrap_or(usize::MAX)
        });
        row.extend(col.iter().enumerate().map(|(i, n)| (n.id, i)));
        cols.push(col);
    }
    cols
}

/// For each gap, count adjacent keys locally and the bypasses once per
/// block. The router gives a bypass the same offset at both of its ends.
fn column_gaps(cols: &[Vec<&Node>], block: &BlockInput) -> (Vec<Gap>, f32) {
    let count = cols.len().saturating_sub(1);
    // The usual two-column layout cannot have a bypass. Avoid a second
    // index of every setter and listener when the normal gap is sufficient.
    if count <= 1 && (block.start_keys + 1) as f32 * TRACK_PITCH <= LAYER_GAP {
        let gap = Gap {
            width: LAYER_GAP,
            ..Gap::default()
        };
        return (vec![gap; count], 0.0);
    }

    /// Bypasses use only the side where they enter or leave a column.
    #[derive(Clone, Default)]
    struct Usage {
        left: bool,
        right: bool,
        adjacent: HashSet<u16>,
    }
    let column: HashMap<_, _> = cols
        .iter()
        .enumerate()
        .flat_map(|(i, col)| col.iter().map(move |n| (n.id, i)))
        .collect();
    let mut usage = vec![Usage::default(); count];
    let mut bypasses = HashSet::new();
    for &(a, b, key) in &block.links {
        let (Some(&from), Some(&to)) = (column.get(&a), column.get(&b)) else {
            continue;
        };
        if to == from + 1 {
            usage[from].adjacent.insert(key);
        } else if to > from + 1 {
            bypasses.insert(key);
            usage[from].left = true;
            usage[to - 1].right = true;
        }
    }
    let gutter = BLOCK_PAD.max((bypasses.len() + 1) as f32 * TRACK_PITCH);
    let gaps = usage
        .into_iter()
        .map(|gap| {
            let left = if gap.left { gutter } else { 0.0 };
            let right = if gap.right { gutter } else { 0.0 };
            let middle = (gap.adjacent.len() + 1) as f32 * TRACK_PITCH;
            Gap {
                left,
                right,
                width: LAYER_GAP.max(left + middle + right),
            }
        })
        .collect();
    (gaps, gutter - BLOCK_PAD)
}

/// A bundle: layers left to right when they fit `width`, otherwise top to bottom.
fn place_bundle(block: &BlockInput, width: f32) -> Placed {
    let cols = columns(&block.nodes, &block.links);
    let col_w: Vec<f32> = cols
        .iter()
        .map(|c| c.iter().map(|n| n.w).fold(0.0, f32::max))
        .collect();
    let (gaps, extra) = column_gaps(&cols, block);
    let across = col_w.iter().sum::<f32>() + gaps.iter().map(|g| g.width).sum::<f32>();
    let mut out = Placed::default();
    if across <= width {
        let mut x = 0.0;
        out.extra = extra;
        let top = if cols.len() > 2 {
            BRIDGE_SPACE + out.extra
        } else {
            0.0
        };
        for (column, (col, cw)) in cols.iter().zip(&col_w).enumerate() {
            let mut y = top;
            let gap = gaps.get(column).copied().unwrap_or_default();
            for n in col {
                out.layers.push((n.id, Layer::Column(column, gap)));
                out.at.push((
                    n.id,
                    Rect {
                        x,
                        y,
                        w: *cw,
                        h: n.h,
                    },
                ));
                y += n.h + ROW_GAP;
            }
            out.h = out.h.max(y - ROW_GAP);
            x += cw + gap.width;
        }
        out.w = across;
        return out;
    }
    // Keep distinct tracks along both edges and between bands. Even with an
    // extreme number of keys reserve at least 70% of the inner width for cards.
    let needed = (block.start_keys + 1) as f32 * TRACK_PITCH;
    out.extra = (needed - BLOCK_PAD).clamp(0.0, width * 0.15);
    let gutter = BLOCK_PAD + out.extra;
    let band_gap = LAYER_GAP * 0.5 + out.extra;
    let mut y = 0.0;
    let mut before = 0.0;
    for col in &cols {
        let placed = place_grid_owned(col, width - 2.0 * out.extra, 2.0 * gutter);
        let after = y + placed.h + (LAYER_GAP * 0.5 - BRIDGE_SPACE) * 0.5;
        for (id, r) in placed.at {
            out.layers.push((id, Layer::Band { before, after }));
            out.at.push((
                id,
                Rect {
                    x: out.extra + r.x,
                    y: y + r.y,
                    ..r
                },
            ));
        }
        before = after;
        out.w = out.w.max(placed.w + 2.0 * out.extra);
        y += placed.h + band_gap;
    }
    out.h = (y - band_gap).max(0.0);
    out
}

/// Plaques in rows, wrapping at `width`.
fn place_grid(nodes: &[Node], width: f32) -> Placed {
    let refs: Vec<&Node> = nodes.iter().collect();
    place_grid_owned(&refs, width, ROW_GAP)
}

/// Align every row to the same columns. A wider editor must not cover the
/// vertical wiring of the cards above it. The widest cells bound the number
/// of columns that fit even when all of them land on different columns.
fn place_grid_owned(nodes: &[&Node], width: f32, gap: f32) -> Placed {
    let mut out = Placed::default();
    let mut widths: Vec<_> = nodes.iter().map(|n| n.w.min(width)).collect();
    widths.sort_unstable_by(|a, b| b.total_cmp(a));
    let mut used = -gap;
    let count = widths
        .iter()
        .take_while(|&&w| {
            used += gap + w;
            used <= width
        })
        .count()
        .max(1);
    let mut columns = vec![0.0_f32; count];
    for (i, n) in nodes.iter().enumerate() {
        columns[i % count] = columns[i % count].max(n.w.min(width));
    }
    for row in nodes.chunks(count) {
        let mut x = 0.0;
        let y = if out.at.is_empty() {
            0.0
        } else {
            out.h + ROW_GAP
        };
        for (n, &w) in row.iter().zip(&columns) {
            out.at.push((n.id, Rect { x, y, w, h: n.h }));
            out.w = out.w.max(x + w);
            out.h = out.h.max(y + n.h);
            x += w + gap;
        }
    }
    out
}

#[cfg(test)]
mod tests;
