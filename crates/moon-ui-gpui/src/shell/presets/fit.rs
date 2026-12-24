//! Fit nested dock splits to one host without changing the saved layout.

use moon_core::config::presets::{
    Axis, PresetNode as Node, PresetTopology, frac_from_px, px_from_frac,
};
use moon_ui::{DockAreaState, DockTopologyByName, DockTopologyNode as Live, PanelInfo, PanelState};
use std::collections::HashMap;

use super::topology::{Extent, MIN_SLOT_PX, node, raw_node, settled_strip};
use crate::persistence::{dock_persist::SlotShare, panel_meta};

/// Leave about 400px of plot beside the default depth and price axis.
const CHART_WIDTH: f32 = 640.;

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
        Live::Panel { name } if name == "ChartTabs" => CHART_WIDTH,
        Live::Panel { name } => panel_meta::min_extent(name),
        Live::Tabs { names } | Live::Tiles { names, .. } => names
            .iter()
            .map(|name| {
                if name == "ChartTabs" {
                    if names.iter().any(|name| name == "ExchangeBooks") {
                        CHART_WIDTH + dividers(2) + crate::panels::ExchangeBooksPanel::MIN_WIDTH
                    } else {
                        CHART_WIDTH
                    }
                } else {
                    panel_meta::min_extent(name)
                }
            })
            .fold(MIN_SLOT_PX, f32::max),
        Live::Empty => MIN_SLOT_PX,
    }
}

/// Height reserved for a chart paired with a book, including the dock header,
/// venue identity, scrollbar and three price rows.
const BOOK_HEIGHT: f32 = 156.;

/// The first slot may be a short strip when every pane has an explicit basis.
fn vertical_reserve(item: &Live, basis: Option<f32>) -> f32 {
    let names = slot_names(item);
    if names.iter().any(|name| name == "ExchangeBooks") {
        BOOK_HEIGHT
    } else if names.iter().any(|name| name == "ChartTabs") {
        MIN_SLOT_PX
    } else {
        basis.unwrap_or(MIN_SLOT_PX).min(MIN_SLOT_PX)
    }
}

/// Split orientation and the panels within that slot.
type Slot = (bool, Vec<String>);

/// Keep the installed pixels for persistence and the portable ratio for resizing.
#[derive(Clone, Copy)]
struct Basis {
    pixels: f32,
    fraction: f32,
    relative_height: bool,
    /// The fraction belongs to a preset or to the dock's own extent. A fraction of the window
    /// that stood in for an unmeasured dock is replaced by the next fit and never saved.
    measured: bool,
}

/// A temporary fitted basis belongs to this window only. Match on the contents of the
/// slot and its axis so that a tab activation is harmless and a divider drag wins.
#[derive(Clone, Default)]
pub(crate) struct DockFit {
    /// Only one chart/book pair exists. A narrow tab strip is a projection
    /// of its original split and must never leak into a saved layout.
    tabbed_pair: Option<Live>,
    sizes: HashMap<Slot, (f32, f32)>,
    /// Preferred pixel basis and its portable fraction before the host was resized.
    fractions: HashMap<Slot, Basis>,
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
    /// Keep every remembered size of the strip that now ends with `name`, and of the slots around
    /// it. `strip` lists all its tabs.
    pub(in crate::shell) fn tab_added(&mut self, strip: &[String], name: &str) {
        self.rename_slots(|names| {
            let others = || strip.iter().filter(|tab| *tab != name);
            if names.iter().any(|tab| tab == name) || !others().all(|tab| names.contains(tab)) {
                return;
            }
            if let Some(last) = names.iter().rposition(|tab| others().any(|t| t == tab)) {
                names.insert(last + 1, name.to_owned());
            }
        });
    }

    /// Keep every remembered size of the slots that lost the panel `name`, removed or detached.
    pub(in crate::shell) fn tab_removed(&mut self, name: &str) {
        self.rename_slots(|names| names.retain(|tab| tab != name));
    }

    /// Leave the sizes the user dragged while `name` was away in pixels. The layout that brings
    /// the panel back is portable, so its rows would all follow the window height.
    pub(in crate::shell) fn panel_returned(&mut self, before: &Self, name: &str) {
        for ((horizontal, names), basis) in &mut self.fractions {
            let mut old = names.clone();
            old.retain(|panel| panel != name);
            if let Some(known) = before.fractions.get(&(*horizontal, old))
                && (known.pixels - basis.pixels).abs() < 0.01
            {
                basis.relative_height = known.relative_height;
            }
        }
    }

    /// Slots are remembered by their panels, so a new set of tabs moves the memory along.
    fn rename_slots(&mut self, rename: impl Fn(&mut Vec<String>)) {
        fn moved<T>(
            slots: &mut HashMap<Slot, T>,
            rename: &impl Fn(&mut Vec<String>),
        ) -> HashMap<Slot, T> {
            std::mem::take(slots)
                .into_iter()
                .map(|((horizontal, mut names), value)| {
                    rename(&mut names);
                    ((horizontal, names), value)
                })
                // The slot of a panel that stood alone is gone with it.
                .filter(|((_, names), _)| !names.is_empty())
                .collect()
        }
        self.sizes = moved(&mut self.sizes, &rename);
        self.fractions = moved(&mut self.fractions, &rename);
    }

    /// Start from a saved layout's shares, so its first fit continues the last session's.
    pub(crate) fn restored(shares: &[SlotShare]) -> Self {
        let mut fit = Self::default();
        fit.adopt(shares);
        fit
    }

    /// Take over saved shares. Another window may have changed the shared Auto layout while
    /// this one was in Classic, so its own memory of the same slots is stale.
    pub(in crate::shell) fn adopt(&mut self, shares: &[SlotShare]) {
        self.fractions.extend(shares.iter().map(|share| {
            (
                (share.horizontal, share.panels.clone()),
                Basis {
                    pixels: share.pixels,
                    fraction: share.fraction,
                    relative_height: share.relative_height,
                    measured: true,
                },
            )
        }));
    }

    /// Shares to save beside the preferred pixels, in a stable order. A one-line strip has a
    /// fixed height instead of a share, and [`Self::settle_strips`] reads a remembered strip as
    /// one this window has already fitted.
    pub(crate) fn shares(&self) -> Vec<SlotShare> {
        let mut shares: Vec<_> = self
            .fractions
            .iter()
            .filter(|((_, panels), basis)| {
                basis.measured && !matches!(panels.as_slice(), [name] if panel_meta::strip_height(name).is_some())
            })
            .map(|((horizontal, panels), basis)| SlotShare {
                horizontal: *horizontal,
                panels: panels.clone(),
                pixels: basis.pixels,
                fraction: basis.fraction,
                relative_height: basis.relative_height,
            })
            .collect();
        shares.sort_by(|a, b| (a.horizontal, &a.panels).cmp(&(b.horizontal, &b.panels)));
        shares
    }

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
        if !self.sizes.is_empty() || self.tabbed_pair.is_some() {
            self.restore_node(&mut dump.center);
            for (horizontal, side) in [
                (true, &mut dump.left_dock),
                (true, &mut dump.right_dock),
                (false, &mut dump.bottom_dock),
            ] {
                if let Some(side) = side {
                    side.size = self.preferred(horizontal, &node(raw_node(&side.panel)), side.size);
                    self.restore_node(&mut side.panel);
                }
            }
        }
    }

    /// A dump carries panel payloads. Change only the affected split bases.
    fn restore_node(&self, state: &mut PanelState) {
        if let Some(Live::Split { items, sizes, .. }) = &self.tabbed_pair
            && matches!(state.info, PanelInfo::Tabs { .. })
            && state
                .children
                .iter()
                .map(|p| p.panel_name.as_str())
                .eq(["ChartTabs", "ExchangeBooks"])
        {
            if matches!(items.first(), Some(Live::Panel { name }) if name == "ExchangeBooks") {
                state.children.swap(0, 1);
            }
            state.panel_name = "stack".into();
            state.info =
                PanelInfo::stack(sizes.iter().map(|s| s.unwrap_or_default()).collect(), true);
            return;
        }
        if let PanelInfo::Stack { sizes, axis } = &mut state.info {
            for (item, size) in state.children.iter_mut().zip(sizes) {
                if *size > 0. {
                    *size = self.preferred(*axis == 0, &node(raw_node(item)), *size);
                }
                self.restore_node(item);
            }
        }
    }

    /// A shared Auto authority must never publish another window's fitted bases.
    pub(in crate::shell) fn preferred_topology(
        &self,
        mut tree: DockTopologyByName,
    ) -> DockTopologyByName {
        self.restore_live(&mut tree.center);
        for (horizontal, side) in [
            (true, &mut tree.left),
            (true, &mut tree.right),
            (false, &mut tree.bottom),
        ] {
            if let Some(side) = side {
                side.size = self.preferred(horizontal, &side.item, side.size);
                self.restore_live(&mut side.item);
            }
        }
        tree
    }

    /// Undo temporary sizing without altering panel identities or active tabs.
    fn restore_live(&self, node: &mut Live) {
        if self.expand_pair(node) {
            return;
        }
        if let Live::Split {
            horizontal,
            items,
            sizes,
        } = node
        {
            for (item, size) in items.iter_mut().zip(sizes) {
                if let Some(px) = size {
                    *px = self.preferred(*horizontal, item, *px);
                }
                self.restore_live(item);
            }
        }
    }

    /// Expand only a temporary strip that still has its original membership and order.
    fn expand_pair(&self, node: &mut Live) -> bool {
        if let Some(pair) = &self.tabbed_pair
            && let Live::Tabs { names } = node
            && names == &["ChartTabs", "ExchangeBooks"]
        {
            *node = pair.clone();
            return true;
        }
        false
    }

    /// An installed minimum may exceed the requested fraction, especially in short windows.
    pub(in crate::shell) fn remember_preset(&mut self, tree: &PresetTopology) {
        self.remember_node(&tree.center);
        for (horizontal, side) in [
            (true, &tree.left),
            (true, &tree.right),
            (false, &tree.bottom),
        ] {
            if let Some((item, fraction)) = side {
                if let Some(value) = self
                    .fractions
                    .get_mut(&(horizontal, slot_names(&node(item.clone()))))
                {
                    value.fraction = *fraction;
                    value.measured = true;
                }
                self.remember_node(item);
            }
        }
    }

    /// Record the portable fraction before the first resize.
    fn remember_node(&mut self, tree: &Node) {
        if let Node::Split { axis, children, .. } = tree {
            for (child, fraction) in children {
                if let Some(fraction) = fraction
                    && !matches!(
                        child,
                        Node::Panel {
                            fixed_px: Some(_),
                            ..
                        } | Node::Split {
                            fixed_px: Some(_),
                            ..
                        }
                    )
                    && let Some(value) = self
                        .fractions
                        .get_mut(&(*axis == Axis::Horizontal, slot_names(&node(child.clone()))))
                {
                    value.fraction = *fraction;
                    value.relative_height = *axis == Axis::Vertical;
                    value.measured = true;
                }
                self.remember_node(child);
            }
        }
    }

    /// Keep a fraction until a user actually moves that divider. The restored dump
    /// still carries pixels, whereas the portable tree already uses the new host size.
    pub(super) fn restore_fractions(&self, tree: &mut PresetTopology, dump: &DockAreaState) {
        self.restore_node_fractions(&mut tree.center, &dump.center);
        for (horizontal, side, raw) in [
            (true, &mut tree.left, &dump.left_dock),
            (true, &mut tree.right, &dump.right_dock),
            (false, &mut tree.bottom, &dump.bottom_dock),
        ] {
            if let (Some((item, size)), Some(raw)) = (side, raw) {
                if let Some(basis) = self
                    .fractions
                    .get(&(horizontal, slot_names(&node(raw_node(&raw.panel)))))
                    && basis.measured
                    && basis.pixels == raw.size
                {
                    *size = basis.fraction;
                }
                self.restore_node_fractions(item, &raw.panel);
            }
        }
    }

    /// Restore a split as a unit. A divider drag may leave the old and new
    /// preferences oversubscribed, so normalize after combining them.
    fn restore_node_fractions(&self, portable: &mut Node, dump: &PanelState) {
        let Node::Split { axis, children, .. } = portable else {
            return;
        };
        let PanelInfo::Stack { sizes, .. } = &dump.info else {
            return;
        };
        for (((child, size), raw), basis) in children.iter_mut().zip(&dump.children).zip(sizes) {
            if let Some(value) = size
                && !matches!(
                    child,
                    Node::Panel {
                        fixed_px: Some(_),
                        ..
                    } | Node::Split {
                        fixed_px: Some(_),
                        ..
                    }
                )
                && let Some(expected) = self
                    .fractions
                    .get(&(*axis == Axis::Horizontal, slot_names(&node(raw_node(raw)))))
                && expected.measured
                && *basis == expected.pixels
            {
                *value = expected.fraction;
            }
            self.restore_node_fractions(child, raw);
        }
        let total = children.iter().filter_map(|(_, size)| *size).sum::<f32>();
        if total > 1. {
            for value in children.iter_mut().filter_map(|(_, size)| size.as_mut()) {
                *value /= total;
            }
        }
    }

    /// Shared inputs are already preferred pixels, even if a sibling's drag
    /// happens to coincide with this window's last fitted size.
    pub(in crate::shell) fn fit_shared(&mut self, tree: &mut DockTopologyByName, extent: Extent) {
        self.sizes.clear();
        self.tabbed_pair = None;
        self.fit(tree, extent);
    }

    /// Fit a shared layout to its dock, or to the whole window while the dock has no size yet.
    pub(in crate::shell) fn fit_host(
        &mut self,
        tree: &mut DockTopologyByName,
        dock: Extent,
        window: Extent,
    ) {
        if dock.iter().all(|side| *side > 0.) {
            self.fit_shared(tree, dock);
            return;
        }
        let known = self.fractions.clone();
        self.fit_shared(tree, window);
        for (slot, basis) in &mut self.fractions {
            basis.measured = known
                .get(slot)
                .is_some_and(|old| old.measured && old.pixels == basis.pixels);
        }
    }

    /// Keep a preferred pixel size paired with the denominator of its last edit.
    fn basis(
        &mut self,
        previous: &Self,
        horizontal: bool,
        item: &Live,
        size: f32,
        extent: f32,
    ) -> f32 {
        let px = previous.preferred(horizontal, item, size);
        let key = (horizontal, slot_names(item));
        let basis = previous
            .fractions
            .get(&key)
            .filter(|basis| basis.measured && basis.pixels == px)
            .copied()
            .unwrap_or_else(|| Basis {
                pixels: px,
                fraction: frac_from_px(px, extent),
                relative_height: false,
                measured: true,
            });
        self.fractions.insert(key, basis);
        px
    }

    /// The bottom spans the window. Both side columns share the remaining row.
    pub(in crate::shell) fn fit(&mut self, tree: &mut DockTopologyByName, mut extent: Extent) {
        let previous = std::mem::take(self);
        let mut portable = extent;
        self.fit_sides(
            &previous,
            [&mut tree.bottom],
            false,
            &mut extent,
            &mut portable,
            MIN_SLOT_PX,
        );
        self.fit_sides(
            &previous,
            [&mut tree.left, &mut tree.right],
            true,
            &mut extent,
            &mut portable,
            flexible_width(&tree.center),
        );
        self.fit_node(&previous, &mut tree.center, extent, portable);
    }

    /// Fit each side subtree at its own extent, reserving room for the center
    /// and the handles before allocating excess space to the open sides.
    fn fit_sides<const N: usize>(
        &mut self,
        previous: &Self,
        mut sides: [&mut Option<moon_ui::DockTopologySide>; N],
        horizontal: bool,
        extent: &mut Extent,
        portable: &mut Extent,
        center_min: f32,
    ) {
        let axis = usize::from(!horizontal);
        let count = sides
            .iter()
            .filter(|s| s.as_ref().is_some_and(|s| s.open))
            .count();
        let mut extra = 0.;
        let mut reserved = center_min;
        let minimum = |item: &Live| {
            if !horizontal {
                104.
            } else if slot_names(item).iter().any(|name| name == "ChartTabs") {
                let limit = extent[axis] - dividers(count + 1) - count as f32 * MIN_SLOT_PX;
                flexible_width(item).min(limit.max(MIN_SLOT_PX))
            } else {
                MIN_SLOT_PX
            }
        };
        let mut preferred = portable[axis];
        for side in sides.iter_mut().filter_map(|s| s.as_mut()) {
            side.size = self.basis(previous, horizontal, &side.item, side.size, extent[axis]);
            if side.open {
                preferred -= side.size;
                let min = minimum(&side.item);
                reserved += min;
                extra += (side.size - min).max(0.);
            }
        }
        let mut available = extent[axis] - dividers(count + 1);
        let room = (available - reserved).max(0.);
        for side in sides.into_iter().flatten() {
            let mut reference = *portable;
            reference[axis] = side.size;
            if side.open {
                let min = minimum(&side.item);
                let fitted = if extra > room {
                    min + (side.size - min).max(0.) * (room / extra)
                } else {
                    side.size.max(min)
                };
                if fitted != side.size {
                    self.sizes
                        .insert((horizontal, slot_names(&side.item)), (side.size, fitted));
                    side.size = fitted;
                }
                available -= side.size;
            }
            let mut slot = *extent;
            slot[axis] = side.size;
            self.fit_node(previous, &mut side.item, slot, reference);
        }
        extent[axis] = available.max(0.);
        // The portable codec subtracts preferred side sizes, without handles.
        portable[axis] = preferred.max(0.);
    }

    /// Undo a divider drag that only pushed a one-line strip to MoonUI's divider floor.
    fn settle_strips(&self, items: &[Live], sizes: &mut [Option<f32>], available: f32) {
        let is_strip = |item: &Live| matches!(item, Live::Panel { name } if panel_meta::strip_height(name).is_some());
        let leads = items.first().is_some_and(is_strip);
        // Dragging the divider over a lone chart sizes the chart, and MoonUI then paints the
        // strip at what is left. A fit always frees the chart again, so only a dock fitted
        // before can hold such a drag. A saved layout keeps the strip's own basis.
        let dragged = items
            .first()
            .is_some_and(|item| self.fractions.contains_key(&(false, slot_names(item))));
        if leads && dragged && sizes.iter().all(Option::is_some) {
            let rest = sizes[1..].iter().flatten().sum::<f32>();
            sizes[0] = Some((available - rest).max(MIN_SLOT_PX));
        }
        for (item, size) in items.iter().zip(sizes.iter_mut()) {
            if let Live::Panel { name } = item {
                let wanted = size.map(|px| self.preferred(false, item, px));
                if let Some(height) = settled_strip(name, wanted)
                    && wanted != Some(height)
                {
                    *size = Some(height);
                }
            }
        }
        // The chart, not the strip, takes the free height.
        if leads && sizes.iter().all(Option::is_some) {
            let chart = items
                .iter()
                .position(|item| slot_names(item).iter().any(|name| name == "ChartTabs"))
                .unwrap_or(1);
            sizes[chart] = None;
        }
    }

    /// Budget each split independently so an inner venue never steals the entire chart.
    fn fit_node(&mut self, previous: &Self, node: &mut Live, extent: Extent, portable: Extent) {
        previous.expand_pair(node);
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
        if !*horizontal && items.len() > 1 && sizes.len() == items.len() {
            previous.settle_strips(items, sizes, available);
        }
        for (item, size) in items.iter().zip(sizes.iter_mut()) {
            if let Some(px) = size {
                *px = self.basis(previous, *horizontal, item, *px, portable[axis]);
            }
        }
        let pair = *horizontal
            && matches!(items.as_slice(),
            [Live::Panel {name: a}, Live::Panel {name: b}] if matches!((a.as_str(),b.as_str()),
                ("ChartTabs","ExchangeBooks") | ("ExchangeBooks","ChartTabs")));
        if pair && available < CHART_WIDTH + crate::panels::ExchangeBooksPanel::MIN_WIDTH {
            // Lead with the chart in the temporary strip, but restore either
            // user-selected split order together with its original sizes.
            self.tabbed_pair = Some(node.clone());
            *node = Live::Tabs {
                names: vec!["ChartTabs".into(), "ExchangeBooks".into()],
            };
            return;
        }
        let preferred = sizes.clone();
        // A preset's fractional row follows the host. A fixed strip or a user
        // drag still owns its pixel basis. Record only the temporary projection.
        if !*horizontal {
            for (item, size) in items.iter().zip(sizes.iter_mut()) {
                let Some(px) = size else { continue };
                let key = (false, slot_names(item));
                if let Some(basis) = self.fractions.get(&key)
                    && basis.relative_height
                {
                    let fitted = px_from_frac(basis.fraction, extent[1], MIN_SLOT_PX);
                    if fitted != *px {
                        self.sizes.insert(key, (*px, fitted));
                        *px = fitted;
                    }
                }
            }
        }
        let portable_free =
            (portable[axis] - dividers(items.len()) - preferred.iter().flatten().sum::<f32>())
                .max(0.)
                / preferred.iter().filter(|s| s.is_none()).count().max(1) as f32;
        // MoonUI flexes the first pane once a drag has assigned every basis.
        // Leave that saved number intact but recurse with the pane's actual width.
        let first = if items.len() > 1 && sizes.iter().all(Option::is_some) {
            sizes.first_mut().and_then(Option::take)
        } else {
            None
        };
        // A dragged outer split can give the chart/book pair MoonUI's single-panel
        // minimum. Preserve the drag for capture but leave room for both live panes.
        if *horizontal && items.len() == 2 {
            for (item, size) in items.iter().zip(sizes.iter_mut()) {
                let Some(basis) = size else { continue };
                let names = slot_names(item);
                if names.iter().any(|name| name == "ExchangeBooks") {
                    let chart = names.iter().any(|name| name == "ChartTabs");
                    let minimum = crate::panels::ExchangeBooksPanel::MIN_WIDTH
                        + if chart { dividers(2) + CHART_WIDTH } else { 0. };
                    let minimum = minimum.min(available * if chart { 0.82 } else { 0.75 });
                    if *basis < minimum {
                        self.sizes.insert((true, names), (*basis, minimum));
                        *basis = minimum;
                    }
                }
            }
        }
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
                items
                    .iter()
                    .zip(sizes.iter())
                    .filter(|(_, s)| s.is_none())
                    .map(|(item, _)| vertical_reserve(item, first))
                    .fold(0., f32::max)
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
            } else if *horizontal
                && (first.is_some()
                    || items.iter().zip(sizes.iter()).any(|(item, size)| {
                        size.is_some() && slot_names(item).iter().any(|name| name == "ChartTabs")
                    }))
            {
                // A user dragging the outer divider can make the chart/book subtree
                // the fixed side. It still needs space for both panes.
                let required = items
                    .iter()
                    .zip(sizes.iter())
                    .filter(|(_, size)| size.is_some())
                    .map(|(item, _)| flexible_width(item))
                    .sum::<f32>();
                required.min(available * 0.82)
            } else if *horizontal {
                (available * 0.18).min(MIN_SLOT_PX)
            } else {
                available * 0.18
            };
            let budget = (available - reserve * flexible as f32).max(floor);
            // A fully sized split can also put the chart in a fixed middle
            // slot. Scale only the space above its usable minimum.
            let protected =
                items
                    .iter()
                    .zip(sizes.iter())
                    .enumerate()
                    .find_map(|(i, (item, size))| {
                        if size.is_none()
                            || !slot_names(item).iter().any(|name| name == "ChartTabs")
                        {
                            return None;
                        }
                        let min = if pair {
                            CHART_WIDTH
                        } else if *horizontal {
                            MIN_SLOT_PX.min(available * 0.5)
                        } else {
                            vertical_reserve(item, None)
                        };
                        Some((i, min.min(budget)))
                    });
            let minimum = |index| {
                protected
                    .filter(|(i, _)| *i == index)
                    .map_or(0., |(_, min)| min)
            };
            let extra = sizes
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.map(|px| (px - minimum(i)).max(0.)))
                .sum::<f32>();
            let room = budget - protected.map_or(0., |(_, min)| min);
            for (i, (item, size)) in items.iter().zip(sizes.iter_mut()).enumerate() {
                if let Some(px) = size {
                    let min = minimum(i);
                    let fitted = if extra > room {
                        min + room * ((*px - min).max(0.) / extra)
                    } else {
                        (*px).max(min)
                    };
                    if fitted != *px {
                        // A venue floor may already have changed this basis above.
                        // Keep the original preference through both adjustments.
                        self.sizes
                            .entry((*horizontal, slot_names(item)))
                            .and_modify(|pair| pair.1 = fitted)
                            .or_insert((*px, fitted));
                        *px = fitted;
                    }
                }
            }
        }
        let free =
            (available - sizes.iter().flatten().sum::<f32>()).max(0.) / flexible.max(1) as f32;
        for ((item, size), requested) in items.iter_mut().zip(sizes.iter()).zip(preferred) {
            let mut slot = extent;
            slot[axis] = size.unwrap_or(free);
            let mut reference = portable;
            reference[axis] = requested.unwrap_or(portable_free);
            self.fit_node(previous, item, slot, reference);
        }
        if first.is_some() {
            sizes[0] = first;
        }
    }
}

/// MoonUI reserves a six-pixel drag handle between adjacent panes.
pub(super) fn dividers(count: usize) -> f32 {
    6. * count.saturating_sub(1) as f32
}
