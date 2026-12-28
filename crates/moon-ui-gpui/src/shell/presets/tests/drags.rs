//! Native divider edits must survive both the preset codec and a second projection.

use super::super::{bridge, topology::named_pixels};
use super::{panel, strip::Stage};
use moon_core::config::presets::{
    Axis, DockEngine, PresetMode, PresetNode as Node, PresetTopology, codec,
};
use moon_ui::DockTopologyNode as Live;

/// Build a portable row, leaving unspecified preferences flexible.
fn row(names: &[&str], fractions: &[Option<f32>]) -> PresetTopology {
    PresetTopology {
        engine: Some(DockEngine::Editor),
        center: Node::Split {
            axis: Axis::Horizontal,
            fixed_px: None,
            children: names
                .iter()
                .zip(fractions)
                .map(|(n, f)| (panel(n), *f))
                .collect(),
        },
        ..Default::default()
    }
}

/// Exercise repeated edits against the previous release, including a compressed chart pair,
/// fixed strips and side docks. The large peer has space for each untouched explicit wish.
#[test]
fn mixed_drag_sequences_keep_window_local_lengths() {
    let mut seed = 7463_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for trial in 0..180 {
        let vertical = trial % 3 == 0;
        let both = trial % 3 == 1;
        let mut tree = if vertical {
            row(
                &["Orders", "Log", "DetectsStrip"],
                &[Some(0.35), Some(0.65), Some(0.)],
            )
        } else {
            row(
                &["ChartTabs", "ChartTabs~copy", "Orders"],
                &[None, (next(2) == 0).then_some(0.25), Some(0.3)],
            )
        };
        if let Node::Split { axis, .. } = &mut tree.center
            && vertical
        {
            *axis = Axis::Vertical;
        }
        let length = if vertical { 720. } else { 1100. } + next(300) as f32;
        let side = if both {
            Some((panel("Assets"), 0.1))
        } else {
            None
        };
        tree.left = side;
        tree.right = Some((panel("News"), 0.1));
        let host = [
            if vertical {
                1600.
            } else {
                length + if both { 452. } else { 226. }
            },
            length,
        ];
        let peer_host = [6400., 3000.];
        let mut local = bridge::Projection::new(tree.clone(), host);
        for step in 0..6 {
            let mut live = local.layout.clone();
            let peer_before = bridge::project(&tree, peer_host);
            if step == 5 {
                let left = both && next(2) == 0;
                let side = if left {
                    &mut live.left
                } else {
                    &mut live.right
                };
                let end = 240. + next(120) as f32;
                side.as_mut().expect("side").size = end;
                let saved = round_trip(&local.capture(named_pixels(&live)));
                assert_eq!(saved.center, tree.center);
                let actual = if left {
                    &local.layout.left
                } else {
                    &local.layout.right
                };
                assert!((actual.as_ref().expect("side").size - end).abs() <= 1.);
                let peer = bridge::project(&saved, peer_host);
                assert_eq!(
                    if left { peer.right } else { peer.left },
                    if left {
                        peer_before.right
                    } else {
                        peer_before.left
                    }
                );
                break;
            }
            let mut expected = drawn(&live.center, length);
            let floor = if vertical { 112. } else { 320. };
            let pool = expected[0] + expected[1];
            let end = floor + (pool - 2. * floor) * next(101) as f32 / 100.;
            if (end - expected[0]).abs() <= 0.5 {
                continue;
            }
            expected[0] = end;
            expected[1] = pool - end;
            let Live::Split { sizes, .. } = &mut live.center else {
                panic!("split")
            };
            sizes[0] = Some(end);
            let saved = round_trip(&local.capture(named_pixels(&live)));
            let Node::Split { children: old, .. } = &tree.center else {
                panic!("split")
            };
            let Node::Split { children, .. } = &saved.center else {
                panic!("split")
            };
            assert_eq!(children[2], old[2]);
            assert_eq!((&saved.left, &saved.right), (&tree.left, &tree.right));
            let actual = drawn(&local.layout.center, length);
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| (a - b).abs() <= 1.),
                "{actual:?} vs {expected:?}"
            );
            let peer = bridge::project(&saved, peer_host);
            let peer_length = if vertical {
                peer_host[1]
            } else if both {
                5108.
            } else {
                5754.
            };
            let far = |layout: &moon_ui::DockTopologyByName| drawn(&layout.center, peer_length)[2];
            assert!((far(&peer) - far(&peer_before)).abs() <= 1., "{saved:?}");
            assert_eq!(local.capture(named_pixels(&local.layout)), saved);
            tree = saved;
        }
    }
}

/// Roundoff alone must never make an opened layout look edited.
#[test]
fn harmless_fraction_roundoff() {
    let tree = row(&THREE, &[Some(0.27), Some(0.66), Some(0.07)]);
    let area = [1600., 900.];
    assert_eq!(
        bridge::capture(named_pixels(&bridge::project(&tree, area)), &tree, area),
        tree
    );
}

/// A side is a user-sized neighbour of the centre, even below chart comfort.
#[test]
fn both_sides_survive_release_and_restart() {
    for left in [true, false] {
        for width in [1094., 1600.] {
            let host = [width, 900.];
            let mut tree = PresetTopology {
                engine: Some(DockEngine::Editor),
                center: panel("ChartTabs"),
                ..Default::default()
            };
            let side = if left {
                &mut tree.left
            } else {
                &mut tree.right
            };
            *side = Some((panel("Orders"), 0.25));
            let mut live = bridge::project(&tree, host);
            let side = if left {
                &mut live.left
            } else {
                &mut live.right
            };
            let released = width - 494.;
            side.as_mut().expect("side").size = released;
            let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
            let restored = bridge::project(&saved, host);
            let actual = if left { restored.left } else { restored.right }
                .expect("side")
                .size;
            assert!((actual - released).abs() <= 1., "{actual} vs {released}");
        }
    }
}

/// A squeezed third wish still owns its full fraction outside the dragging window.
#[test]
fn narrow_drag_keeps_orders_on_wide_peer() {
    let tree = row(
        &["ChartTabs", "ChartTabs~copy", "Orders"],
        &[None, None, Some(0.3)],
    );
    let host = [1300., 900.];
    let mut live = bridge::project(&tree, host);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    sizes[0] = Some(620.);
    let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
    let Node::Split { children, .. } = &saved.center else {
        panic!("split")
    };
    assert_eq!(children[2].1, Some(0.3));
    let peer = bridge::project(&saved, [2560., 1200.]);
    assert!((drawn(&peer.center, 2560.)[2] - 768.).abs() < 1.);
}

/// A fixed strip leaves only the remaining height for fully sized neighbours.
#[test]
fn fixed_strip_release_survives_restart() {
    let mut tree = row(
        &["DetectsStrip", "Orders", "Log"],
        &[Some(0.), Some(0.5), Some(0.5)],
    );
    let Node::Split { axis, .. } = &mut tree.center else {
        panic!("column")
    };
    *axis = Axis::Vertical;
    let host = [1600., 900.];
    let mut live = bridge::project(&tree, host);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("column")
    };
    sizes[2] = Some(350.);
    let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
    let after = drawn(&bridge::project(&saved, host).center, 900.);
    assert!(
        (after[2] - 350.).abs() < 1. && (after[0] - 26.).abs() < 1.,
        "{after:?}"
    );
}

/// Joining, leaving or moving a tab must not turn a slot or its ancestors into local pixels.
#[test]
fn surviving_strips_keep_preferences() {
    let host = [1094., 606.];
    let mut tree = row(&["ChartTabs", "Orders"], &[None, Some(0.42)]);
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("outer")
    };
    let tabs = |names: &[&str], chosen: &str| Node::Tabs {
        panels: names.iter().map(|n| n.to_string()).collect(),
        active: Some(chosen.into()),
    };
    children[1].0 = Node::Split {
        axis: Axis::Vertical,
        fixed_px: Some(380.),
        children: vec![
            (tabs(&["Orders", "Log", "Report"], "Log"), Some(0.4)),
            (tabs(&["Assets", "News"], "Assets"), None),
        ],
    };
    let mut live = named_pixels(&bridge::project(&tree, host));
    let Node::Split { children, .. } = &mut live.center else {
        panic!("outer")
    };
    let Node::Split { children, .. } = &mut children[1].0 else {
        panic!("inner")
    };
    children[0].0 = tabs(&["Orders", "Log"], "Orders");
    children[1].0 = tabs(&["Report", "Assets", "News"], "Report");
    let captured = round_trip(&bridge::capture(live, &tree, host));
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("outer")
    };
    let Node::Split { children, .. } = &mut children[1].0 else {
        panic!("inner")
    };
    children[0].0 = tabs(&["Orders", "Log"], "Log");
    children[1].0 = tabs(&["Report", "Assets", "News"], "Assets");
    assert_eq!(captured, tree);
}

/// A fresh selection in the first docked book beats its older preset value.
#[test]
fn live_books_style_wins() {
    use moon_core::config::BookKind;
    let mut saved = row(&["Orders", "ExchangeBooks"], &[None, Some(0.4)]);
    saved.exchange_books = Some(BookKind::Bars);
    let mut live = named_pixels(&bridge::project(&saved, [1200., 900.]));
    live.exchange_books = Some(BookKind::Ladder);
    assert_eq!(
        bridge::capture(live, &saved, [1200., 900.]).exchange_books,
        Some(BookKind::Ladder)
    );
}

/// Neither a light touch nor a fresh drop at MoonUI's floor stretches a natural strip.
#[test]
fn natural_strip_is_fixed_at_the_floor() {
    let mut tree = row(&["Orders", "DetectsStrip"], &[None, None]);
    let Node::Split { axis, .. } = &mut tree.center else {
        panic!("row")
    };
    *axis = Axis::Vertical;
    let host = [1200., 900.];
    let mut live = named_pixels(&bridge::project(&tree, host));
    let Node::Split { children, .. } = &mut live.center else {
        panic!("row")
    };
    children[1].1 = Some(112.);
    assert_eq!(bridge::capture(live.clone(), &tree, host), tree);
    tree.center = panel("Orders");
    let dropped = bridge::capture(live, &tree, host);
    let Live::Split { sizes, .. } = bridge::project(&dropped, host).center else {
        panic!("row")
    };
    assert_eq!(sizes[1], Some(26.));
}

/// Read the rendered lengths independently of the allocator, including implicit flex.
fn drawn(node: &Live, extent: f32) -> Vec<f32> {
    let Live::Split { sizes, .. } = node else {
        panic!("split")
    };
    let mut result = sizes.clone();
    if result.iter().all(Option::is_some) {
        result[0] = None;
    }
    let rest = extent - 6. * (sizes.len() - 1) as f32 - result.iter().flatten().sum::<f32>();
    result
        .into_iter()
        .map(|size| size.unwrap_or(rest))
        .collect()
}

/// Save As must accept the captured layout, and opening it must reproduce the release.
fn round_trip(tree: &PresetTopology) -> PresetTopology {
    let value = serde_json::json!(tree);
    codec("manual_dock")
        .expect("codec")
        .validate(&value, PresetMode::Manual)
        .expect("valid dock");
    serde_json::from_value(value).expect("readable preset")
}

/// Check the native write against independently calculated post-drag edges.
fn drag(
    tree: &PresetTopology,
    width: f32,
    index: usize,
    px: f32,
    expected: &[f32],
) -> PresetTopology {
    let host = [width, 900.];
    let mut live = bridge::project(tree, host);
    assert_eq!(bridge::capture(named_pixels(&live), tree, host), *tree);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    sizes[index] = Some(px);
    let saved = round_trip(&bridge::capture(named_pixels(&live), tree, host));
    let after = drawn(&bridge::project(&saved, host).center, width);
    println!("release {expected:?} refit {after:?}");
    assert!(
        after.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 1.),
        "{after:?} vs {expected:?}: {saved:?}"
    );
    let Node::Split { children, .. } = &saved.center else {
        panic!("split")
    };
    let sum = children.iter().filter_map(|(_, s)| *s).sum::<f32>();
    assert!(sum <= 1.000001);
    if let Node::Split { children: old, .. } = &tree.center {
        if old.iter().all(|(_, s)| s.is_some()) {
            assert!(children.iter().all(|(_, s)| s.is_some()) && (sum - 1.).abs() < 0.000001);
        } else {
            assert!(children.iter().any(|(_, s)| s.is_none()));
        }
    }
    saved
}

/// A single basis edit must neither overflow the codec nor leave spare pixels to redistribute.
#[test]
fn full_fractions_follow_both_directions() {
    let tree = row(&["Orders", "Log"], &[Some(0.5), Some(0.5)]);
    for last in [300., 700.] {
        drag(&tree, 1000., 1, last, &[994. - last, last]);
    }
}

/// A chart explicitly shrunk below comfort must keep the released edge.
#[test]
fn chart_concessions_survive_refitting() {
    let tree = row(&["ChartTabs", "ChartTabs~copy"], &[Some(0.3), Some(0.7)]);
    for last in [800., 1200.] {
        drag(&tree, 1600., 1, last, &[1594. - last, last]);
    }
}

const THREE: [&str; 3] = ["ChartTabs", "Orders", "ExchangeBooks"];

/// Only the adjacent slot pays until it hits its minimum.
#[test]
fn chart_and_neighbour_exchange_space() {
    for (f, width, middle) in [(0.25, 888., 300.), (0.2, 800., 468.)] {
        let tree = row(&THREE, &[None, Some(f), Some(f)]);
        let saved = drag(&tree, 1600., 0, width, &[width, middle, 1600. * f]);
        let Node::Split { children, .. } = saved.center else {
            panic!("split")
        };
        assert_eq!(children[2].1, Some(f));
    }
}

/// Once Orders has no spare space, the chart must pay for a wider book.
#[test]
fn push_past_a_minimum() {
    drag(
        &row(&THREE, &[None; 3]),
        1094.,
        2,
        400.,
        &[462., 220., 400.],
    );
}

/// The second drag must not undo the first or pin an untouched slot.
#[test]
fn successive_drags_keep_the_far_edge() {
    let tree = row(&["Orders", "Log", "Assets"], &[None; 3]);
    let third = 1588. / 3.;
    let saved = drag(&tree, 1600., 0, 600., &[600., 988. - third, third]);
    drag(&saved, 1600., 2, 460., &[600., 528., 460.]);
}

/// A pointer past the adjacent slot must push onward in both directions and
/// stop where the remaining slots all reach their minima.
#[test]
fn push_stops_at_minimums() {
    let tree = row(&["Orders", "Assets", "Log"], &[None; 3]);
    drag(&tree, 1400., 0, 1200., &[948., 220., 220.]);
    drag(&tree, 1400., 2, 1200., &[220., 220., 948.]);
    let charts = row(&["ChartTabs", "ChartTabs~copy"], &[None; 2]);
    drag(&charts, 1000., 1, 400., &[594., 400.]);
}

/// The middle handle of a four-slot split writes the whole prefix in MoonUI.
#[test]
fn inner_handle_is_relative_to_the_neighbours() {
    let tree = row(&["Orders", "Assets", "Log", "News"], &[None; 4]);
    drag(&tree, 1618., 1, 856., &[400., 450., 350., 400.]);
}

/// Repeated edits inside random rows and columns exercise local denominators and codec limits.
#[test]
fn nested_drag_sequences_round_trip() {
    let mut seed = 9847_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for _ in 0..120 {
        let vertical = next(2) == 0;
        let width = 1000. + next(1800) as f32;
        let host = if vertical {
            [1400., width]
        } else {
            [width, 900.]
        };
        let count = 2 + next(2) as usize;
        let mut tree = row(&["Orders", "Assets", "Log"][..count], &[None; 3]);
        let Node::Split { axis, children, .. } = &mut tree.center else {
            panic!("split")
        };
        if vertical {
            *axis = Axis::Vertical;
        }
        if next(2) == 0 {
            for (_, f) in children.iter_mut() {
                *f = Some(1. / count as f32);
            }
        }
        let nested = Node::Split {
            axis: if vertical {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            children: vec![(panel("News"), None), (panel("Report"), Some(0.35))],
            fixed_px: None,
        };
        children[next(count as u32) as usize].0 = nested;
        // A parent whose axis is perpendicular leaves the entire test length to the inner split.
        tree.center = Node::Split {
            axis: if vertical {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            children: vec![(tree.center, None), (panel("CoreStatus"), Some(0.25))],
            fixed_px: None,
        };
        for _ in 0..6 {
            let mut live = bridge::project(&tree, host);
            assert_eq!(bridge::capture(named_pixels(&live), &tree, host), tree);
            let Live::Split { items, .. } = &mut live.center else {
                panic!("parent")
            };
            let mut expected = drawn(&items[0], width);
            let i = if next(2) == 0 { 0 } else { count - 1 };
            let neighbour = if i == 0 { 1 } else { i - 1 };
            let floor = if vertical { 112. } else { 220. };
            let pool = expected[i] + expected[neighbour];
            let end = floor + (pool - 2. * floor) * (next(101) as f32 / 100.);
            if (end - expected[i]).abs() <= 0.5 {
                continue;
            }
            expected[i] = end;
            expected[neighbour] = pool - end;
            let Live::Split { sizes, .. } = &mut items[0] else {
                panic!("inner")
            };
            sizes[i] = Some(end);
            tree = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
            let Live::Split { items, .. } = bridge::project(&tree, host).center else {
                panic!("parent")
            };
            let actual = drawn(&items[0], width);
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| (a - b).abs() <= 1.),
                "{actual:?} vs {expected:?} {tree:?}"
            );
        }
    }
}

/// Both handles must actually move when held, and the painted slots must survive release.
#[gpui::test]
fn real_row_and_column(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let names = ["Orders", "Log", "Assets"];
    for vertical in [false, true] {
        let mut tree = row(&names, &[None; 3]);
        if vertical && let Node::Split { axis, .. } = &mut tree.center {
            *axis = Axis::Vertical;
        }
        let host = [1600., 900.];
        let mut stage = Stage::open(cx, &tree, host);
        let lengths = |stage: &mut Stage| {
            names.map(|name| {
                let b = stage.visual.debug_bounds(name).expect(name);
                f32::from(if vertical {
                    b.size.height
                } else {
                    b.size.width
                })
            })
        };
        for i in [0, 1] {
            let before = lengths(&mut stage);
            let b = stage.visual.debug_bounds(names[i]).expect("slot");
            let (start, end) = if vertical {
                let p = point(b.center().x, b.bottom() + px(4.));
                (p, p + point(px(0.), px(35.)))
            } else {
                let p = point(b.right() + px(4.), b.center().y);
                (p, p + point(px(35.), px(0.)))
            };
            let (button, keys) = (MouseButton::Left, Modifiers::none());
            stage.visual.simulate_mouse_down(start, button, keys);
            stage.visual.simulate_frame();
            stage.visual.simulate_mouse_move(end, button, keys);
            stage.visual.simulate_frame();
            stage.visual.simulate_mouse_up(end, button, keys);
            stage.visual.simulate_frame();
            let released = lengths(&mut stage);
            assert!(released[i] > before[i] + 25., "{before:?} -> {released:?}");
            assert!((released[2 - 2 * i] - before[2 - 2 * i]).abs() <= 1.);
            tree = round_trip(&bridge::capture(
                named_pixels(&stage.topology()),
                &tree,
                host,
            ));
            stage.install(&tree);
            let after = lengths(&mut stage);
            assert!(
                after.iter().zip(released).all(|(a, b)| (a - b).abs() <= 1.),
                "{after:?} vs {released:?}"
            );
        }
    }
}
