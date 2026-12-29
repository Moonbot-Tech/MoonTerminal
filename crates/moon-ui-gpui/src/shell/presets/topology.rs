//! Convert dock-local pixels to portable fractions at each split's own depth.

use moon_core::config::presets::{
    Axis, PresetMode, PresetNode as Node, PresetState, PresetTopology, frac_from_px, px_from_frac,
};
use moon_ui::{
    DockAreaState, DockTopologyByName, DockTopologyNode as Live, DockTopologySide, PanelInfo,
    PanelState,
};

use super::fit::{DockFit, dividers};
use crate::persistence::panel_meta;

/// Width and height after removing window chrome.
pub(super) type Extent = [f32; 2];

/// Shared readable minimum for a flexible strip or a fractional vertical allocation.
pub(super) const MIN_SLOT_PX: f32 = 112.;

/// Height of a one-line panel in a vertical split, `None` for every other panel.
/// MoonUI stops a divider at [`MIN_SLOT_PX`], so the slightest drag leaves a strip on that
/// floor. Only a height beyond it is one the user chose.
pub(super) fn settled_strip(name: &str, px: Option<f32>) -> Option<f32> {
    let own = panel_meta::strip_height(name)?;
    Some(
        px.filter(|px| (px - MIN_SLOT_PX).abs() > 0.5)
            .unwrap_or(own),
    )
}

/// Give every strip its fixed height wherever it stands, so it is never saved or installed
/// as a flexible slot. `live` sizes are still pixels, saved ones are already fractions.
pub(super) fn settle_strips(tree: &mut PresetTopology, live: bool) {
    /// Side docks and the center share the same split rules.
    fn settle(node: &mut Node, live: bool) {
        let Node::Split { axis, children, .. } = node else {
            return;
        };
        let stacked = *axis == Axis::Vertical && children.len() > 1;
        for (child, size) in children {
            if stacked
                && let Node::Panel {
                    name,
                    fixed_px,
                    bare,
                } = child
                && let Some(height) =
                    settled_strip(name, fixed_px.or(if live { *size } else { None }))
            {
                *fixed_px = Some(height);
                *bare = true;
                size.get_or_insert(0.);
            }
            settle(child, live);
        }
    }
    settle(&mut tree.center, live);
    for (node, _) in [&mut tree.left, &mut tree.right, &mut tree.bottom]
        .into_iter()
        .flatten()
    {
        settle(node, live);
    }
}

/// Keep active choices while projecting away private panel payloads.
pub(super) fn raw_node(state: &PanelState) -> Node {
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
pub(super) fn raw_pixels(state: &DockAreaState) -> PresetTopology {
    /// Tabs store names only, so collect the portable display option before flattening them.
    fn books(node: &PanelState) -> Option<moon_core::config::BookKind> {
        if node.panel_name == "ExchangeBooks" {
            return crate::panels::ExchangeBooksPanel::saved_kind(&node.info);
        }
        node.children.iter().find_map(books)
    }
    PresetTopology {
        engine: None,
        rail_width: None,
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
    fit: Option<&DockFit>,
) -> PresetTopology {
    let mut tree = raw_pixels(dump);
    if let Some(mut wish) = super::bridge::wish(state, group, mode) {
        super::sections::manual_dock::available(&mut wish, detached, mode == PresetMode::Auto);
        return super::bridge::capture(tree, &wish, extent);
    }
    let id = state.active(group, mode);
    let key = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    // "Mine" has no file. Its first snapshot is the definition.
    let sections = super::definition(state, mode, &id)
        .map(|preset| &preset.sections)
        .or_else(|| state.baselines.get(group)?.get(&id));
    if let Some(value) = sections.and_then(|sections| sections.get(key))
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
    settle_strips(&mut tree, true);
    scale(&mut tree, extent, true);
    if let Some(fit) = fit {
        fit.restore_fractions(&mut tree, dump);
    }
    tree
}

/// Only matching paths inherit the sizing policy. A dragged divider replaces the
/// preset extent with the live pixel basis so that switching presets preserves the edit.
fn inherit_options(live: &mut Node, saved: &Node) {
    // MoonUI normalizes a one-child split to its surviving tab strip. Tabs have
    // no fixed_px of their own, so restore the portable wrapper on this path only.
    if let Node::Split {
        axis,
        children,
        fixed_px: Some(width),
    } = saved
        && let [(Node::Tabs { panels, .. }, _)] = children.as_slice()
        && match live {
            Node::Tabs { panels: names, .. } => names == panels,
            Node::Panel { name, .. } => matches!(panels.as_slice(), [only] if only == name),
            _ => false,
        }
    {
        // A single tab also lost its strip. Recover the portable shape so
        // comparing with the equally pruned preset cannot mark it edited.
        if matches!(live, Node::Panel { .. }) {
            *live = children[0].0.clone();
        }
        *live = Node::Split {
            axis: *axis,
            children: vec![(std::mem::replace(live, Node::Empty), None)],
            fixed_px: Some(*width),
        };
        return;
    }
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
                if let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = child
                    && fixed_px.is_some()
                    && let Some(live) = size
                {
                    // Above the format limit keep the dragged basis as a fraction.
                    *fixed_px = (*live <= Node::MAX_FIXED_PX).then_some(*live);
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
    let mut tree = named_pixels(tree);
    scale(&mut tree, extent, true);
    tree
}

/// Take fractions of a saved dock before its host is measured. The saved window can be
/// smaller than the dock, as a maximized window saves its restored size, so the returned
/// rectangle grows until no saved size is cut.
pub(super) fn personal(mut tree: PresetTopology, window: [u32; 2]) -> (PresetTopology, [u32; 2]) {
    /// Add up every size below this node, whatever its axis.
    fn total(node: &Node) -> f32 {
        let Node::Split { children, .. } = node else {
            return 0.;
        };
        let sizes = |(child, size): &(Node, Option<f32>)| size.unwrap_or(0.) + total(child);
        children.iter().map(sizes).sum::<f32>() + dividers(children.len())
    }
    let sides = [&tree.left, &tree.right, &tree.bottom];
    let sides = sides.into_iter().flatten();
    let needed = total(&tree.center) + sides.map(|(node, size)| size + total(node)).sum::<f32>();
    let basis = window.map(|px| px.max(needed.ceil() as u32));
    scale(&mut tree, basis.map(|px| px as f32), true);
    (tree, basis)
}

/// Rewrite a named layout in the portable form, still in pixels.
pub(in crate::shell) fn named_pixels(tree: &DockTopologyByName) -> PresetTopology {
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
    PresetTopology {
        engine: None,
        rail_width: None,
        exchange_books: None,
        center: node(&tree.center),
        left_closed: tree.left.as_ref().is_some_and(|s| !s.open),
        right_closed: tree.right.as_ref().is_some_and(|s| !s.open),
        bottom_closed: tree.bottom.as_ref().is_some_and(|s| !s.open),
        left: tree.left.as_ref().map(side),
        right: tree.right.as_ref().map(side),
        bottom: tree.bottom.as_ref().map(side),
    }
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

/// Drop what a pixel size gains or loses on its way through the fractions of two extents, so
/// that an unmoved divider compares equal. A hundredth of a pixel is not a choice.
fn settle_rounding(tree: &mut PresetTopology) {
    let round = |size: &mut f32| *size = (*size * 100.).round() / 100.;
    /// Visit every size below this node.
    fn visit(node: &mut Node, round: &impl Fn(&mut f32)) {
        if let Node::Split { children, .. } = node {
            for (child, size) in children {
                size.iter_mut().for_each(round);
                visit(child, round);
            }
        }
    }
    visit(&mut tree.center, &round);
    for (node, size) in [&mut tree.left, &mut tree.right, &mut tree.bottom]
        .into_iter()
        .flatten()
    {
        round(size);
        visit(node, &round);
    }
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
        if auto && tree.rail_width == Some(moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT) {
            tree.rail_width = None;
        }
        settle(&mut tree, extent);
        *value = serde_json::json!(tree);
    }
}

/// Bring every size to what this window installs, as the same fractions for the same pixels.
pub(super) fn settle(tree: &mut PresetTopology, extent: Extent) {
    if tree.engine.is_some() {
        return;
    }
    scale(tree, extent, false);
    settle_rounding(tree);
    scale(tree, extent, true);
}

/// Transfer one resolved node to MoonUI.
pub(super) fn node(item: Node) -> Live {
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

/// Resolve every split and side to logical pixels after omitted children have been removed.
pub(super) fn pixels(mut tree: PresetTopology, extent: Extent) -> DockTopologyByName {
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
    .max(MIN_SLOT_PX)
}

/// Convert the stored size and return its actual pixel extent for recursion.
fn convert(size: &mut f32, extent: f32, node: &Node, vertical: bool, capturing: bool) -> f32 {
    if capturing {
        let px = *size;
        *size = frac_from_px(px, extent);
        px
    } else {
        *size = px_from_frac(
            *size,
            extent,
            if vertical { MIN_SLOT_PX } else { minimum(node) },
        );
        *size
    }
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
    let sizes: Vec<_> = children
        .iter_mut()
        .map(|(child, size)| {
            if capturing
                && matches!(
                    child,
                    Node::Panel {
                        fixed_px: Some(_),
                        ..
                    } | Node::Split {
                        fixed_px: Some(_),
                        ..
                    }
                )
            {
                // A fixed slot has no fractional preference. Keep its portable placeholder
                // stable across viewport sizes while using the live basis for recursion.
                return size.replace(0.);
            }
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
    let remaining = (available - sizes.iter().flatten().sum::<f32>()).max(0.) / flexible as f32;
    for ((child, _), size) in children.iter_mut().zip(sizes) {
        let mut slot = extent;
        slot[i] = size.unwrap_or(remaining);
        split(child, slot, capturing);
    }
}

/// The bottom dock spans the window. Left and right share the remaining row.
pub(super) fn scale(tree: &mut PresetTopology, extent: Extent, capturing: bool) {
    let mut center = extent;
    let gap = if tree.engine.is_some() {
        dividers(2)
    } else {
        0.
    };
    if let Some((node, size)) = &mut tree.bottom {
        let height = convert(size, extent[1], node, true, capturing);
        split(node, [extent[0], height], capturing);
        if !tree.bottom_closed {
            center[1] = (center[1] - height - gap).max(0.);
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
            center[0] = (center[0] - width - gap).max(0.);
        }
    }
    split(&mut tree.center, center, capturing);
}
