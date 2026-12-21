//! Convert dock-local pixels to portable fractions at each split's own depth.

use moon_core::config::presets::{
    Axis, PresetMode, PresetNode as Node, PresetState, PresetTopology, frac_from_px, px_from_frac,
};
use moon_ui::{
    DockAreaState, DockTopologyByName, DockTopologyNode as Live, DockTopologySide, PanelInfo,
    PanelState,
};

use crate::persistence::panel_meta;

/// Width and height after removing window chrome.
pub(super) type Extent = [f32; 2];

/// Keep active choices while projecting away private panel payloads.
fn raw_node(state: &PanelState) -> Node {
    let names = || {
        state
            .children
            .iter()
            .map(|p| p.panel_name.clone())
            .collect()
    };
    match &state.info {
        PanelInfo::Panel(_) if state.panel_name.is_empty() => Node::Empty,
        PanelInfo::Panel(_) => Node::Panel {
            name: state.panel_name.clone(),
            fixed_px: None,
            bare: false,
        },
        PanelInfo::Tabs { active_index } => Node::Tabs {
            panels: names(),
            active: state
                .children
                .get(*active_index)
                .map(|p| p.panel_name.clone()),
        },
        PanelInfo::Tiles { .. } => Node::Tabs {
            panels: names(),
            active: None,
        },
        PanelInfo::Stack { sizes, axis } => Node::Split {
            fixed_px: None,
            axis: if *axis == 0 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            children: state
                .children
                .iter()
                .enumerate()
                .map(|(i, child)| (raw_node(child), sizes.get(i).copied().filter(|s| *s > 0.0)))
                .collect(),
        },
    }
}

/// Read the raw dump even when its version would preclude reconstructing live panel instances.
pub(super) fn raw(state: &DockAreaState, extent: Extent) -> PresetTopology {
    let mut tree = raw_pixels(state);
    scale(&mut tree, extent, true);
    tree
}

/// Keep live pixel sizes until the snapshot has recovered each panel's sizing policy.
fn raw_pixels(state: &DockAreaState) -> PresetTopology {
    /// Tabs store names only, so collect the portable display option before flattening them.
    fn books(node: &PanelState) -> Option<moon_core::config::BookKind> {
        if node.panel_name == "ExchangeBooks" {
            return crate::panels::ExchangeBooksPanel::saved_kind(&node.info);
        }
        node.children.iter().find_map(books)
    }
    PresetTopology {
        exchange_books: books(&state.center).or_else(|| {
            [&state.left_dock, &state.right_dock, &state.bottom_dock]
                .into_iter()
                .flatten()
                .find_map(|s| books(&s.panel))
        }),
        center: raw_node(&state.center),
        left_closed: state.left_dock.as_ref().is_some_and(|s| !s.open),
        right_closed: state.right_dock.as_ref().is_some_and(|s| !s.open),
        bottom_closed: state.bottom_dock.as_ref().is_some_and(|s| !s.open),
        left: state
            .left_dock
            .as_ref()
            .map(|s| (raw_node(&s.panel), s.size)),
        right: state
            .right_dock
            .as_ref()
            .map(|s| (raw_node(&s.panel), s.size)),
        bottom: state
            .bottom_dock
            .as_ref()
            .map(|s| (raw_node(&s.panel), s.size)),
    }
}

/// Capture the active layout for the preset picker and Save As.
pub(in crate::shell) fn snapshot(
    dump: &DockAreaState,
    extent: Extent,
    state: &PresetState,
    group: &str,
    mode: PresetMode,
    detached: &[String],
) -> PresetTopology {
    let mut tree = raw_pixels(dump);
    let id = state.active(group, mode);
    let key = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    if let Some(value) = super::definition(state, mode, &id).and_then(|p| p.sections.get(key))
        && let Ok(mut base) = serde_json::from_value::<PresetTopology>(value.clone())
    {
        // Match against the same slots that survived installation in this window.
        super::sections::manual_dock::available(&mut base, detached, mode == PresetMode::Auto);
        // A legacy dump has no choice yet. A live selection always takes precedence.
        if tree.exchange_books.is_none()
            && tree
                .panel_names()
                .iter()
                .any(|name| name == "ExchangeBooks")
        {
            tree.exchange_books = base.exchange_books;
        }
        inherit_options(&mut tree.center, &base.center);
        for (live, saved) in [
            (&mut tree.left, &base.left),
            (&mut tree.right, &base.right),
            (&mut tree.bottom, &base.bottom),
        ] {
            if let (Some((live, _)), Some((saved, _))) = (live, saved) {
                inherit_options(live, saved);
            }
        }
    }
    scale(&mut tree, extent, true);
    tree
}

/// Only matching paths inherit the sizing policy. A dragged divider replaces the
/// preset extent with the live pixel basis so that switching presets preserves the edit.
fn inherit_options(live: &mut Node, saved: &Node) {
    match (live, saved) {
        (
            Node::Panel {
                name,
                fixed_px,
                bare,
            },
            Node::Panel {
                name: original,
                fixed_px: height,
                bare: headerless,
            },
        ) if name == original && fixed_px.is_none() && !*bare => {
            *fixed_px = *height;
            *bare = *headerless;
        }
        (
            Node::Split {
                axis,
                children,
                fixed_px,
            },
            Node::Split {
                axis: original,
                children: slots,
                fixed_px: saved_size,
            },
        ) if axis == original => {
            *fixed_px = *saved_size;
            for ((child, size), (slot, _)) in children.iter_mut().zip(slots) {
                inherit_options(child, slot);
                if let Node::Panel {
                    fixed_px: Some(height),
                    ..
                }
                | Node::Split {
                    fixed_px: Some(height),
                    ..
                } = child
                    && let Some(live) = size
                {
                    *height = *live;
                }
            }
        }
        _ => {}
    }
}

/// Compare only layout and active tabs. A fixed reference size keeps the signature
/// independent of startup geometry, filters, table widths and panel payloads.
pub(crate) fn fingerprint(state: &DockAreaState) -> u64 {
    stable_hash(&raw(state, [65536.; 2]))
}

/// Auto persists a normalized tree without the per-window active tabs.
pub(crate) fn auto_fingerprint(tree: &DockTopologyByName) -> u64 {
    stable_hash(&capture(tree, [65536.; 2]))
}

/// FNV-1a over the canonical struct bytes keeps saved signatures stable across Rust releases.
fn stable_hash(tree: &PresetTopology) -> u64 {
    serde_json::to_vec(tree)
        .expect("portable dock is JSON compatible")
        .into_iter()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
}

/// Convert the shared Auto authority, which deliberately carries no active tabs.
pub(super) fn capture(tree: &DockTopologyByName, extent: Extent) -> PresetTopology {
    /// Preserve flexible slots and stable names only.
    fn node(live: &Live) -> Node {
        match live {
            Live::Empty => Node::Empty,
            Live::Panel { name } => Node::Panel {
                name: name.clone(),
                fixed_px: None,
                bare: false,
            },
            Live::Tabs { names } | Live::Tiles { names, .. } => Node::Tabs {
                panels: names.clone(),
                active: None,
            },
            Live::Split {
                horizontal,
                items,
                sizes,
            } => Node::Split {
                fixed_px: None,
                axis: if *horizontal {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                },
                children: items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| (node(item), sizes.get(i).copied().flatten()))
                    .collect(),
            },
        }
    }
    let side = |s: &DockTopologySide| (node(&s.item), s.size);
    let mut tree = PresetTopology {
        exchange_books: None,
        center: node(&tree.center),
        left_closed: tree.left.as_ref().is_some_and(|s| !s.open),
        right_closed: tree.right.as_ref().is_some_and(|s| !s.open),
        bottom_closed: tree.bottom.as_ref().is_some_and(|s| !s.open),
        left: tree.left.as_ref().map(side),
        right: tree.right.as_ref().map(side),
        bottom: tree.bottom.as_ref().map(side),
    };
    scale(&mut tree, extent, true);
    tree
}

/// Undo the migration's window-size division before applying the measured dock denominator.
pub(super) fn remeasure(
    value: &serde_json::Value,
    window: Extent,
    host: Extent,
) -> Option<serde_json::Value> {
    let mut tree: PresetTopology = serde_json::from_value(value.clone()).ok()?;
    scale(&mut tree, window, false);
    scale(&mut tree, host, true);
    serde_json::to_value(tree).ok()
}

/// Compare the layout the window can install, preserving tab choices through the size round trip.
pub(in crate::shell) fn effective(
    value: &mut serde_json::Value,
    extent: Extent,
    detached: &[String],
    auto: bool,
) {
    if let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value.clone()) {
        super::sections::manual_dock::available(&mut tree, detached, auto);
        scale(&mut tree, extent, false);
        scale(&mut tree, extent, true);
        *value = serde_json::json!(tree);
    }
}

/// Resolve every split and side to logical pixels after omitted children have been removed.
pub(super) fn pixels(mut tree: PresetTopology, extent: Extent) -> DockTopologyByName {
    /// Transfer one resolved node to MoonUI.
    fn node(item: Node) -> Live {
        match item {
            Node::Empty => Live::Empty,
            Node::Panel { name, .. } => Live::Panel { name },
            Node::Tabs { panels, .. } => Live::Tabs { names: panels },
            Node::Split { axis, children, .. } => {
                let (items, sizes) = children
                    .into_iter()
                    .map(|(child, size)| (node(child), size))
                    .unzip();
                Live::Split {
                    horizontal: axis == Axis::Horizontal,
                    items,
                    sizes,
                }
            }
        }
    }
    scale(&mut tree, extent, false);
    let side = |(item, size), closed: bool| DockTopologySide {
        item: node(item),
        size,
        open: !closed,
    };
    DockTopologyByName {
        center: node(tree.center),
        left: tree.left.map(|s| side(s, tree.left_closed)),
        right: tree.right.map(|s| side(s, tree.right_closed)),
        bottom: tree.bottom.map(|s| side(s, tree.bottom_closed)),
    }
    .normalized()
}

/// A tab strip must accommodate its largest panel.
fn minimum(node: &Node) -> f32 {
    match node {
        Node::Panel { name, .. } => panel_meta::min_extent(name),
        Node::Tabs { panels, .. } => panels
            .iter()
            .map(|n| panel_meta::min_extent(n))
            .fold(0., f32::max),
        Node::Split { children, .. } => children
            .iter()
            .map(|(child, _)| minimum(child))
            .fold(0., f32::max),
        Node::Empty => 0.,
    }
    .max(112.)
}

/// Convert the stored size and return its actual pixel extent for recursion.
fn convert(size: &mut f32, extent: f32, node: &Node, vertical: bool, capturing: bool) -> f32 {
    if capturing {
        let px = *size;
        *size = frac_from_px(px, extent);
        px
    } else {
        *size = px_from_frac(*size, extent, if vertical { 112. } else { minimum(node) });
        *size
    }
}

/// A nested flexible column needs room for its chart plus at least one visible venue
/// in each neighboring book. Vertical stacks share the same width.
fn flexible_width(node: &Node) -> f32 {
    match node {
        Node::Split {
            axis: Axis::Horizontal,
            children,
            ..
        } => {
            children
                .iter()
                .map(|(child, _)| flexible_width(child))
                .sum::<f32>()
                + dividers(children.len())
        }
        Node::Split { children, .. } => children
            .iter()
            .map(|(child, _)| flexible_width(child))
            .fold(0., f32::max),
        Node::Panel { name, .. } if name == "ExchangeBooks" => {
            crate::panels::ExchangeBooksPanel::MIN_WIDTH
        }
        _ => minimum(node),
    }
}

/// MoonUI reserves a six-pixel drag handle between adjacent panes.
fn dividers(count: usize) -> f32 {
    6. * count.saturating_sub(1) as f32
}

/// Resolve fixed children along the split axis before dividing the remaining space.
/// MoonUI accepts a pixel basis on a split child even below the usual panel minimum.
fn split(node: &mut Node, extent: Extent, capturing: bool) {
    let Node::Split { axis, children, .. } = node else {
        return;
    };
    let i = usize::from(*axis == Axis::Vertical);
    let length = if capturing {
        let fixed = children.iter().filter_map(|(_, s)| *s).sum::<f32>();
        extent[i].max(fixed)
    } else {
        extent[i]
    };
    let mut sizes: Vec<_> = children
        .iter_mut()
        .map(|(child, size)| {
            if !capturing
                && let Node::Panel {
                    fixed_px: Some(height),
                    ..
                }
                | Node::Split {
                    fixed_px: Some(height),
                    ..
                } = child
            {
                *size = Some(*height);
                return *size;
            }
            size.as_mut()
                .map(|value| convert(value, length, child, i == 1, capturing))
        })
        .collect();
    let flexible = sizes.iter().filter(|s| s.is_none()).count().max(1);
    let available = (length - dividers(children.len())).max(0.);
    if !capturing && sizes.iter().any(Option::is_none) {
        let reserve = if i == 0 {
            children
                .iter()
                .filter(|(_, s)| s.is_none())
                .map(|(child, _)| flexible_width(child))
                .fold(0., f32::max)
        } else {
            112.
        };
        let fixed = sizes.iter().flatten().sum::<f32>();
        // If even the minimum cannot fit, share the space instead of starving a slot.
        let budget = (available - reserve * flexible as f32).max(available * 0.25);
        if fixed > budget {
            for ((child, size), resolved) in children.iter_mut().zip(&mut sizes) {
                if let Some(px) = resolved {
                    *px *= budget / fixed;
                    *size = Some(*px);
                    if let Node::Panel {
                        fixed_px: Some(base),
                        ..
                    }
                    | Node::Split {
                        fixed_px: Some(base),
                        ..
                    } = child
                    {
                        *base = *px;
                    }
                }
            }
        }
    }
    let remaining = (available - sizes.iter().flatten().sum::<f32>()).max(0.) / flexible as f32;
    for ((child, _), size) in children.iter_mut().zip(sizes) {
        let mut slot = extent;
        slot[i] = size.unwrap_or(remaining);
        split(child, slot, capturing);
    }
}

/// The bottom dock spans the window. Left and right share the remaining row.
fn scale(tree: &mut PresetTopology, extent: Extent, capturing: bool) {
    let mut center = extent;
    if let Some((node, size)) = &mut tree.bottom {
        let height = convert(size, extent[1], node, true, capturing);
        split(node, [extent[0], height], capturing);
        if !tree.bottom_closed {
            center[1] = (center[1] - height).max(0.);
        }
    }
    for (side, closed) in [
        (&mut tree.left, tree.left_closed),
        (&mut tree.right, tree.right_closed),
    ] {
        let Some((node, size)) = side else { continue };
        let width = convert(size, extent[0], node, false, capturing);
        split(node, [width, center[1]], capturing);
        if !closed {
            center[0] = (center[0] - width).max(0.);
        }
    }
    split(&mut tree.center, center, capturing);
}
