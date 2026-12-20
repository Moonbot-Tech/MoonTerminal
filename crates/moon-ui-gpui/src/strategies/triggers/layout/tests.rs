use super::{BlockInput, LAYER_GAP, LaneInput, Layout, Node, Rect, layout};

/// The frame of strategy `id` in lane `lane`.
fn plaque<K>(l: &Layout<K>, lane: usize, id: u64) -> Option<Rect> {
    l.plaques
        .iter()
        .find(|(ln, i, _)| *ln == lane && *i == id)
        .map(|(_, _, r)| *r)
}

fn node(id: u64) -> Node {
    Node {
        id,
        w: 200.0,
        h: 60.0,
    }
}

/// Three successive layers joined by distinct start keys.
fn chain() -> BlockInput {
    BlockInput {
        nodes: vec![node(3), node(1), node(2)],
        start_keys: 2,
        links: vec![(1, 2, 1), (2, 3, 2)],
    }
}

#[test]
fn a_chain_lays_setters_left_of_their_listeners() {
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![chain()],
        }],
        2000.0,
    );
    let x = |id| plaque(&l, 0, id).expect("placed").x;
    assert!(x(1) < x(2) && x(2) < x(3));
    assert_eq!(x(2) - x(1), 200.0 + LAYER_GAP);
    assert!(l.w >= 2000.0);
}

#[test]
fn a_bundle_too_wide_for_the_pane_stacks_its_layers_and_never_overflows() {
    let width = 450.0;
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![chain()],
        }],
        width,
    );
    let r = |id| plaque(&l, 0, id).expect("placed");
    assert!(r(1).y < r(2).y && r(2).y < r(3).y);
    assert!(l.plaques.iter().all(|(_, _, p)| p.x + p.w <= width));
    assert_eq!(l.w, width);
}

/// Mutual starts cannot cause unbounded recursion.
#[test]
fn a_cycle_is_laid_out_without_looping() {
    let block = BlockInput {
        nodes: vec![node(1), node(2)],
        start_keys: 2,
        links: vec![(1, 2, 1), (2, 1, 2)],
    };
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![block],
        }],
        2000.0,
    );
    assert_eq!(l.plaques.len(), 2);
}

/// A cycle can start at depth one, which must still align to the frame.
#[test]
fn a_cycle_leaves_no_empty_first_column() {
    let block = BlockInput {
        nodes: vec![node(1), node(2), node(3)],
        start_keys: 2,
        links: vec![(1, 2, 1), (2, 1, 2), (2, 3, 2)],
    };
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![block],
        }],
        2000.0,
    );
    let left = l
        .plaques
        .iter()
        .map(|(_, _, r)| r.x)
        .fold(f32::MAX, f32::min);
    let frame = l.blocks[0].2;
    assert_eq!(left, frame.x + super::BLOCK_PAD);
}

/// Listener order follows the setters even when input order is reversed.
#[test]
fn each_setters_listeners_sit_beside_it() {
    // Two branches given crossed: 1 feeds 4, 2 feeds 3, so 4 belongs on 1's row band.
    let block = BlockInput {
        nodes: vec![node(1), node(2), node(3), node(4)],
        start_keys: 2,
        links: vec![(2, 3, 2), (1, 4, 1)],
    };
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![block],
        }],
        2000.0,
    );
    let r = |id| plaque(&l, 0, id).expect("placed");
    assert_eq!(r(3).x, r(4).x);
    assert_eq!(r(4).y, r(1).y);
    assert_eq!(r(3).y, r(2).y);
}

#[test]
fn loose_strategies_wrap_as_a_grid_and_lanes_stack() {
    let loose = BlockInput {
        nodes: (1..=5).map(node).collect(),
        start_keys: 0,
        links: Vec::new(),
    };
    let l = layout(
        &[
            LaneInput {
                key: 'a',
                blocks: vec![loose],
            },
            LaneInput {
                key: 'b',
                blocks: vec![chain()],
            },
        ],
        700.0,
    );
    assert_eq!(l.lanes.len(), 2);
    let (_, first) = l.lanes[0];
    let (_, second) = l.lanes[1];
    assert_eq!(second.y, first.y + first.h);
    let rows: std::collections::BTreeSet<i32> = l
        .plaques
        .iter()
        .filter(|(lane, _, _)| *lane == 0)
        .map(|(_, _, r)| r.y as i32)
        .collect();
    assert!(rows.len() > 1, "five 200-wide plaques wrap in 700");
    assert!(l.plaques.iter().all(|(_, _, p)| p.x + p.w <= 700.0));
}

/// A self-link cannot move the node to a separate layer.
#[test]
fn a_self_link_alone_is_not_a_bundle() {
    let block = BlockInput {
        nodes: vec![node(1)],
        start_keys: 1,
        links: vec![(1, 1, 1)],
    };
    let l = layout(
        &[LaneInput {
            key: 'a',
            blocks: vec![block],
        }],
        500.0,
    );
    assert_eq!(l.plaques.len(), 1);
}

/// Pack independent bundles before distributing spare width. The second row
/// starts afresh even though the previous row's columns have different heights.
#[test]
fn stretching_rows_preserves_side_by_side_bundles_and_wrapped_rows() {
    let pair = |id| BlockInput {
        nodes: vec![node(id), node(id + 1), node(id + 2)],
        start_keys: 1,
        links: vec![(id, id + 1, 1), (id, id + 2, 1)],
    };
    let mut l = layout(
        &[LaneInput {
            key: (),
            blocks: vec![pair(1), pair(4), pair(7)],
        }],
        1260.0,
    );
    l.fill_rows();
    let [a, b, c] = [0, 1, 2].map(|i| l.blocks[i].2);
    assert_eq!(a.y, b.y);
    assert!(a.x + a.w < b.x && b.y + b.h < c.y);
    assert!((b.x + b.w - 1260.0).abs() < 0.01);
    for (_, id, card) in &l.plaques {
        let frame = l.blocks[(*id as usize - 1) / 3].2;
        assert!(card.x > frame.x && card.x + card.w < frame.x + frame.w);
        assert!(card.y > frame.y && card.y + card.h < frame.y + frame.h);
    }
}
