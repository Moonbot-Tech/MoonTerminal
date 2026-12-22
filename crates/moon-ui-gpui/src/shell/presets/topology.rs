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

/// Shared readable minimum for a flexible strip or a fractional vertical allocation.
const MIN_SLOT_PX: f32 = 112.;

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

/// The flexible side of a nested split needs both a chart and one complete venue.
fn flexible_width(node: &Live) -> f32 {
    match node {
        Live::Split {
            horizontal: true,
            items,
            ..
        } => items.iter().map(flexible_width).sum::<f32>() + dividers(items.len()),
        Live::Split { items, .. } => items.iter().map(flexible_width).fold(0., f32::max),
        Live::Panel { name } if name == "ExchangeBooks" => {
            crate::panels::ExchangeBooksPanel::MIN_WIDTH
        }
        Live::Panel { name } => panel_meta::min_extent(name),
        Live::Tabs { names } | Live::Tiles { names, .. } => names
            .iter()
            .map(|name| panel_meta::min_extent(name))
            .fold(MIN_SLOT_PX, f32::max),
        Live::Empty => MIN_SLOT_PX,
    }
}

/// A temporary fitted basis belongs to this window only. Match on the contents of the
/// slot and its axis so that a tab activation is harmless and a divider drag wins.
#[derive(Clone, Default)]
pub(crate) struct DockFit {
    sizes: std::collections::HashMap<(bool, Vec<String>), (f32, f32)>,
}

/// Collect the panel identities of a slot independently of its active tab or dimensions.
fn slot_names(node: &Live) -> Vec<String> {
    match node {
        Live::Empty => Vec::new(),
        Live::Panel { name } => vec![name.clone()],
        Live::Tabs { names } | Live::Tiles { names, .. } => names.clone(),
        Live::Split { items, .. } => items.iter().flat_map(slot_names).collect(),
    }
}

impl DockFit {
    /// Undo only sizes still equal to what the last fit actually installed.
    fn preferred(&self, horizontal: bool, slot: &Live, size: f32) -> f32 {
        if self.sizes.is_empty() {
            return size;
        }
        let names = slot_names(slot);
        if let Some(&(preferred, fitted)) = self.sizes.get(&(horizontal, names.clone())) {
            return if size == fitted { preferred } else { size };
        }
        // Closing or moving a panel can change the subtree without moving its divider.
        // Require an unchanged basis and an unambiguous surviving panel on this axis.
        let mut matches = self
            .sizes
            .iter()
            .filter_map(|((axis, old), &(preferred, fitted))| {
                (*axis == horizontal
                    && fitted == size
                    && old.iter().any(|name| names.contains(name)))
                .then_some(preferred)
            });
        let Some(preferred) = matches.next() else {
            return size;
        };
        if matches.all(|other| other == preferred) {
            preferred
        } else {
            size
        }
    }

    /// Keep window geometry out of both docks.json and the preset capture.
    pub(crate) fn restore(&self, dump: &mut DockAreaState) {
        if !self.sizes.is_empty() {
            self.restore_node(&mut dump.center);
        }
    }

    /// A dump carries panel payloads. Change only the affected split bases.
    fn restore_node(&self, state: &mut PanelState) {
        if let PanelInfo::Stack { sizes, axis } = &mut state.info {
            for (item, size) in state.children.iter_mut().zip(sizes) {
                if *size > 0. {
                    *size = self.preferred(*axis == 0, &node(raw_node(item)), *size);
                }
                self.restore_node(item);
            }
        }
    }

    /// Fit a Classic dock on installation and every time its host changes size.
    pub(in crate::shell) fn fit(&mut self, tree: &mut DockTopologyByName, mut extent: Extent) {
        for side in [&tree.left, &tree.right]
            .into_iter()
            .flatten()
            .filter(|s| s.open)
        {
            extent[0] -= side.size;
        }
        if let Some(side) = &tree.bottom
            && side.open
        {
            extent[1] -= side.size;
        }
        let previous = std::mem::take(self);
        self.fit_node(&previous, &mut tree.center, extent);
    }

    /// Budget each split independently so an inner venue never steals the entire chart.
    fn fit_node(&mut self, previous: &Self, node: &mut Live, extent: Extent) {
        let Live::Split {
            horizontal,
            items,
            sizes,
        } = node
        else {
            return;
        };
        let axis = usize::from(!*horizontal);
        let available = (extent[axis] - dividers(items.len())).max(0.);
        for (item, size) in items.iter().zip(sizes.iter_mut()) {
            if let Some(px) = size {
                *px = previous.preferred(*horizontal, item, *px);
            }
        }
        // MoonUI flexes the first pane once a drag has assigned every basis.
        // Leave that saved number intact but recurse with the pane's actual width.
        let first = if items.len() > 1 && sizes.iter().all(Option::is_some) {
            sizes.first_mut().and_then(Option::take)
        } else {
            None
        };
        let flexible = sizes.iter().filter(|s| s.is_none()).count();
        let fixed = sizes.iter().flatten().sum::<f32>();
        if flexible > 0 && fixed > 0. {
            let reserve = if *horizontal {
                items
                    .iter()
                    .zip(sizes.iter())
                    .filter(|(_, s)| s.is_none())
                    .map(|(item, _)| flexible_width(item))
                    .fold(0., f32::max)
            } else {
                MIN_SLOT_PX
            };
            // At maximum zoom even the normal minima cannot coexist. Let the outer
            // column yield first, then protect one fully actionable venue beside the chart.
            let venue = *horizontal
                && items.iter().zip(sizes.iter()).any(|(item, size)| {
                    size.is_some()
                        && matches!(item, Live::Panel { name } if name == "ExchangeBooks")
                });
            let floor = if venue {
                crate::panels::ExchangeBooksPanel::MIN_WIDTH.min(available * 0.75)
            } else if *horizontal && first.is_some() {
                // A user dragging the outer divider can make the chart/book subtree
                // the fixed side. It still needs space for both panes.
                let required = items.iter().skip(1).map(flexible_width).sum::<f32>();
                required.min(available * 0.82)
            } else {
                available * 0.18
            };
            let budget = (available - reserve * flexible as f32).max(floor);
            if fixed > budget {
                for (item, size) in items.iter().zip(sizes.iter_mut()) {
                    if let Some(px) = size {
                        let fitted = budget * (*px / fixed);
                        self.sizes
                            .insert((*horizontal, slot_names(item)), (*px, fitted));
                        *px = fitted;
                    }
                }
            }
        }
        let free =
            (available - sizes.iter().flatten().sum::<f32>()).max(0.) / flexible.max(1) as f32;
        for (item, size) in items.iter_mut().zip(sizes.iter()) {
            let mut slot = extent;
            slot[axis] = size.unwrap_or(free);
            self.fit_node(previous, item, slot);
        }
        if first.is_some() {
            sizes[0] = first;
        }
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
