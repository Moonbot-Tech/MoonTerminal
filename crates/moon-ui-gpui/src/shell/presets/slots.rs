//! The place a panel in its own window keeps in the saved Manual layout.
//!
//! A detached panel leaves the live dock, so its slot survives only in the layout it was taken
//! from. [`keep`] puts it back into every capture, and [`from_layout`] recovers it for a panel
//! detached before the presets existed.

use gpui::{Context, Window};
use moon_core::config::WindowLayout;
use moon_core::config::presets::{
    Axis, PresetMode, PresetNode as Node, PresetState, PresetTopology, Sections, codec,
};

use super::sections::manual_dock::{self, available};
use super::topology::{Extent, settle};
use super::{bridge, factory, fit::dividers, topology};
use crate::panels::registry::home_ordered_names;
use crate::shell::Shell;
use crate::shell::docks::CLASSIC_PANEL_EXTENT;

impl Shell {
    /// Record the dock while the panel about to be detached still stands in it.
    pub(in crate::shell) fn remember_before_detach(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.manual_preset(cx) {
            return;
        }
        let mode = PresetMode::Manual;
        let Some(dock) = self.lease(mode, window, cx).capture_live_dock(mode) else {
            return;
        };
        self.backend.update(cx, |b, _| {
            // A detach is the user's edit: it supersedes a boot dump that did not match the preset.
            b.presets.group_mut(&self.group).skip_manual_capture = false;
            remember_dock(&mut b.presets, &self.group, dock);
            b.presets_dirty = true;
        });
    }

    /// Return a detached panel to its slot in the active preset.
    ///
    /// Returns:
    ///     `false`, leaving the dock alone, when the preset has no place for the panel.
    pub(in crate::shell) fn redock_in_preset(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.manual_preset(cx) {
            return false;
        }
        let mode = PresetMode::Manual;
        let detached = self.preset_detached(cx);
        let ctx = self.lease(mode, window, cx);
        let extent = ctx.extent();
        let Some(mut tree) = ctx
            .capture_live_dock(mode)
            .and_then(|dock| serde_json::from_value::<PresetTopology>(dock).ok())
            .filter(|tree| tree.panel_names().iter().any(|own| own == name))
        else {
            return false;
        };
        let group = self.group.clone();
        let Some(panel) =
            crate::window::detached::build_panel(name, &group, &self.backend, window, cx)
        else {
            return false;
        };
        let before = self.backend.read(cx).manual_fits.get(&group).cloned();
        let book = tree.clone();
        let marked = tree.engine.is_some();
        if marked {
            if let Some(group) = self.backend.read(cx).presets.groups.get(&group) {
                for shown in &group.live_manual.blocks.shown {
                    tree.select_tab(shown);
                }
            }
            super::bridge::register(&self.backend, &tree, cx);
        }
        let guard = marked.then(|| self.begin_auto_topology_application());
        let hidden = &mut self.preset_hidden;
        let fit = self.dock.update(cx, |dock, app| {
            manual_dock::redock(
                dock,
                app,
                window,
                tree,
                panel,
                &detached,
                extent,
                hidden,
                &before.unwrap_or_default(),
                |name| crate::persistence::dock_persist::panel_state_with_group(name, &group),
            )
        });
        if let Some(guard) = guard {
            self.finish_auto_topology_application(guard, cx);
        }
        let Some(fit) = fit else { return false };
        // The window may carry the style of the preset it was detached under.
        if name == "ExchangeBooks"
            && let Some(style) = self.backend.read(cx).preset_books.get(&group)
            && let Some(style) = style.upgrade()
        {
            manual_dock::apply_book(&book, &style, cx);
        }
        if marked {
            let state = self.dock.read(cx).dump(cx);
            self.backend
                .update(cx, |b, _| b.store_manual_edit(group, state));
        } else {
            self.backend.update(cx, |b, _| {
                b.manual_fits.insert(group, fit);
            });
        }
        true
    }
}

/// The Manual layout this group's preset was last remembered with, or its definition.
pub(super) fn manual_reference(state: &PresetState, group: &str) -> Option<PresetTopology> {
    let mode = PresetMode::Manual;
    let id = state.active(group, mode);
    let mut sections = state.resolved(group, &id, |id| factory(mode, id));
    serde_json::from_value(sections.remove("manual_dock")?).ok()
}

/// Remember the dock just before a panel leaves it for a window of its own. Every later capture
/// reads the panel's slot from here, after a restart too.
pub(in crate::shell) fn remember_dock(
    state: &mut PresetState,
    group: &str,
    dock: serde_json::Value,
) {
    let id = state.active(group, PresetMode::Manual);
    state.remember(group, &id, Sections::from([("manual_dock".into(), dock)]));
    state.invalidate_rows();
}

/// Record the book style picked in the panel's own window as an edit of the active preset, as
/// the same pick in the dock is. Returns whether anything changed.
pub(crate) fn remember_book(
    state: &mut PresetState,
    group: &str,
    kind: Option<moon_core::config::BookKind>,
) -> bool {
    let Some(mut tree) = manual_reference(state, group) else {
        return false;
    };
    if tree.exchange_books == kind || !tree.panel_names().iter().any(|n| n == "ExchangeBooks") {
        return false;
    }
    tree.exchange_books = kind;
    remember_dock(state, group, serde_json::json!(tree));
    true
}

/// Return `live` with every detached panel in the slot it has in `reference`, the last layout of
/// the preset that still held it. A layout the user has not touched since is `reference` itself,
/// so neither a size nor a selected tab is lost.
pub(super) fn keep(
    mut live: PresetTopology,
    mut reference: PresetTopology,
    detached: &[String],
    extent: Extent,
) -> PresetTopology {
    available(&mut reference, &[], false);
    let shown = live.panel_names();
    let mut missing = reference.panel_names();
    missing.retain(|name| detached.contains(name) && !shown.contains(name));
    if missing.is_empty() {
        return live;
    }
    let mut rest = reference.clone();
    available(&mut rest, &missing, false);
    if live.engine.is_some() && bridge::same_structure(&rest, &live) {
        if rest != live {
            let pixels = topology::named_pixels(&bridge::project(&rest, extent));
            let areas = bridge::areas(&pixels, extent);
            merge_sizes(
                &mut reference.center,
                &live.center,
                &pixels.center,
                &missing,
                areas[0],
            );
            for (i, original, next, bases) in [
                (1, &mut reference.left, &live.left, &pixels.left),
                (2, &mut reference.right, &live.right, &pixels.right),
                (3, &mut reference.bottom, &live.bottom, &pixels.bottom),
            ] {
                if let (Some((node, size)), Some((child, f)), Some((px, _))) =
                    (original, next, bases)
                {
                    *size = *f;
                    if let Node::Panel { fixed_px, .. } = node {
                        *fixed_px = self::fixed_px(child);
                    }
                    merge_sizes(node, child, px, &missing, areas[i]);
                }
            }
            reference.exchange_books = live.exchange_books.or(reference.exchange_books);
        }
        return reference;
    }
    if same(rest, live.clone(), extent) {
        reference.exchange_books = live.exchange_books.or(reference.exchange_books);
        return reference;
    }
    if missing.iter().any(|name| name == "ExchangeBooks") {
        live.exchange_books = reference.exchange_books;
    }
    restore(&reference.center, &missing, &mut live);
    let PresetTopology {
        left,
        right,
        bottom,
        left_closed,
        right_closed,
        bottom_closed,
        ..
    } = reference;
    for (index, (side, closed)) in [
        (left, left_closed),
        (right, right_closed),
        (bottom, bottom_closed),
    ]
    .into_iter()
    .enumerate()
    {
        let Some((node, size)) = side else { continue };
        if !all_in(&node, &missing) {
            restore(&node, &missing, &mut live);
            continue;
        }
        let (own, own_closed) = match index {
            0 => (&mut live.left, &mut live.left_closed),
            1 => (&mut live.right, &mut live.right_closed),
            _ => (&mut live.bottom, &mut live.bottom_closed),
        };
        if own.is_none() {
            (*own, *own_closed) = (Some((node, size)), closed);
        } else {
            add_row(&mut live, node, Some(size));
        }
    }
    let marked = live.engine.is_some();
    roots(&mut live).for_each(|root| normalize(root, marked));
    live
}

/// Copy a release through temporarily collapsed parents. Only a previously
/// fully sized split borrowed hidden space equally from all its visible slots.
fn merge_sizes(original: &mut Node, live: &Node, pixels: &Node, missing: &[String], area: Extent) {
    use moon_core::config::presets::allocate::{
        minimum, native_lengths, required, reservation_share,
    };
    let Node::Split { axis, children, .. } = original else {
        return;
    };
    let visible: Vec<_> = children
        .iter()
        .enumerate()
        .filter_map(|(i, (node, _))| (!all_in(node, missing)).then_some(i))
        .collect();
    if let [only] = visible.as_slice() {
        merge_sizes(&mut children[*only].0, live, pixels, missing, area);
        return;
    }
    let (
        Node::Split { children: next, .. },
        Node::Split {
            children: bases, ..
        },
    ) = (live, pixels)
    else {
        return;
    };
    let d = usize::from(*axis == Axis::Vertical);
    let gap = dividers(2);
    let lengths = native_lengths(
        &bases.iter().map(|(_, size)| *size).collect::<Vec<_>>(),
        area[d],
        gap,
    );
    let reserved = children
        .iter()
        .enumerate()
        .filter(|(i, _)| !visible.contains(i))
        .filter_map(|(_, (_, f))| *f)
        .sum::<f32>();
    // A chart below comfort can fill the last share on release. With a hidden
    // sibling it must still take the remainder when that sibling returns.
    let implicit = if d == 0
        && visible.len() < children.len()
        && next
            .iter()
            .all(|(node, f)| f.is_some() || fixed_px(node).is_some())
    {
        visible.iter().zip(next).find_map(|(&i, (node, f))| {
            (children[i].1.is_none()
                && f.is_some()
                && required(node, gap)[d] > minimum(node, gap)[d])
                .then_some(i)
        })
    } else {
        None
    };
    let offset = if implicit.is_some() {
        0.
    } else {
        reservation_share(next, *axis, reserved)
    };
    let mut increases = Vec::new();
    for ((&i, (child, f)), ((px, _), length)) in
        visible.iter().zip(next).zip(bases.iter().zip(lengths))
    {
        let (node, size) = &mut children[i];
        let mut adjusted = if implicit == Some(i) { None } else { *f };
        if offset > 0.
            && let Some(value) = &mut adjusted
            && *value > 0.
        {
            *value -= offset;
            if size.is_some_and(|old| (old - *value).abs() <= 1e-6) {
                adjusted = *size;
            }
        }
        let increase = adjusted.unwrap_or_default() - size.unwrap_or_default();
        if increase > 0. {
            increases.push((i, increase));
        }
        *size = adjusted;
        if let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = node {
            *fixed_px = self::fixed_px(child);
        }
        let mut inner = area;
        inner[d] = length;
        merge_sizes(node, child, px, missing, inner);
    }
    let mut excess = children.iter().filter_map(|(_, size)| *size).sum::<f32>() - 1.;
    if excess <= 1e-6 || area[d] <= 0. {
        return;
    }
    for (i, (child, size)) in children.iter_mut().enumerate() {
        if !visible.contains(&i)
            && let Some(size) = size
        {
            let paid = excess.min((*size - minimum(child, gap)[d] / area[d]).max(0.));
            *size -= paid;
            excess -= paid;
        }
    }
    for (i, increase) in increases {
        if excess <= 1e-6 {
            break;
        }
        if let Some(size) = &mut children[i].1 {
            let cap = excess.min(increase);
            *size -= cap;
            excess -= cap;
        }
    }
}

/// Put `name` back into a snapshot that was taken while the panel stood in its own window, at the
/// slot the detach recorded in the window layout. Sizes are the recorded pixels, since the
/// snapshot's own fractions belong to a window that may be gone.
pub(super) fn from_layout(
    tree: &mut PresetTopology,
    group: &str,
    name: &str,
    layout: &WindowLayout,
) {
    let key = format!("{group}:{name}");
    let fixed = |px: f32| (px > 0.).then_some(px.min(Node::MAX_FIXED_PX));
    let panel = |fixed_px| Node::Panel {
        name: name.to_owned(),
        fixed_px,
        bare: false,
    };
    if let Some(slot) = layout.dock_split_slot.get(&key) {
        let size = fixed(slot.size);
        let around = Around {
            axis: if slot.placement <= 1 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            before: matches!(slot.placement, 0 | 2),
            size: size.is_none().then_some(0.),
            fixed_px: fixed(slot.sibling_size).filter(|_| size.is_none()),
        };
        for names in [&slot.slot_panels, &slot.siblings] {
            if beside(tree, names, &around, (panel(size), size.map(|_| 0.))) {
                return;
            }
        }
    }
    let left = layout
        .dock_tab_left
        .get(&key)
        .filter(|left| !left.is_empty());
    let home = home_ordered_names();
    let at = home
        .iter()
        .position(|n| *n == crate::persistence::panel_meta::base(name))
        .unwrap_or(home.len());
    let before = home[..at].iter().rev().map(|name| (*name, false));
    let after = home.iter().skip(at + 1).map(|name| (*name, true));
    let neighbours: Vec<_> = left
        .map(|left| (left.as_str(), false))
        .into_iter()
        .chain(before)
        .chain(after)
        .collect();
    if !join_strip(tree, &neighbours, name, false) {
        add_row(tree, panel(Some(CLASSIC_PANEL_EXTENT)), Some(0.));
    }
}

/// Compare two layouts as the picker does, at the size they have in this window.
fn same(mut base: PresetTopology, mut live: PresetTopology, extent: Extent) -> bool {
    settle(&mut base, extent);
    settle(&mut live, extent);
    codec("manual_dock").is_some_and(|section| {
        section.equivalent(&serde_json::json!(base), &serde_json::json!(live))
    })
}

/// The center and every occupied side.
fn roots(tree: &mut PresetTopology) -> impl Iterator<Item = &mut Node> {
    let sides = [&mut tree.left, &mut tree.right, &mut tree.bottom];
    std::iter::once(&mut tree.center).chain(sides.into_iter().flatten().map(|(node, _)| node))
}

/// Every panel below this node.
pub(super) fn names(node: &Node) -> Vec<String> {
    match node {
        Node::Empty => Vec::new(),
        Node::Panel { name, .. } => vec![name.clone()],
        Node::Tabs { panels, .. } => panels.clone(),
        Node::Split { children, .. } => children.iter().flat_map(|(node, _)| names(node)).collect(),
    }
}

/// Whether the node holds nothing but these panels.
fn all_in(node: &Node, panels: &[String]) -> bool {
    names(node).iter().all(|name| panels.contains(name))
}

/// Walk one root of the reference layout and give each missing part its slot in `live`. A part
/// whose every panel is missing returns whole, with the splits inside it.
fn restore(node: &Node, missing: &[String], live: &mut PresetTopology) {
    match node {
        Node::Tabs { panels, active } => {
            for (index, name) in panels.iter().enumerate() {
                if !missing.contains(name) {
                    continue;
                }
                let left = panels[..index].iter().rev().map(|n| (n.as_str(), false));
                let right = panels[index + 1..].iter().map(|n| (n.as_str(), true));
                let neighbours: Vec<_> = left.chain(right).collect();
                if !join_strip(live, &neighbours, name, active.as_ref() == Some(name)) {
                    let tab = Node::Panel {
                        name: name.clone(),
                        fixed_px: None,
                        bare: false,
                    };
                    add_row(live, tab, None);
                }
            }
        }
        Node::Split { axis, children, .. } => {
            for (index, (child, size)) in children.iter().enumerate() {
                if !all_in(child, missing) {
                    restore(child, missing, live);
                    continue;
                }
                let mut order: Vec<_> = (0..children.len()).filter(|i| *i != index).collect();
                order.sort_by_key(|other| other.abs_diff(index));
                let placed = order.into_iter().any(|other| {
                    let (neighbour, size_beside) = &children[other];
                    let around = Around {
                        axis: *axis,
                        before: index < other,
                        size: *size_beside,
                        fixed_px: fixed_px(neighbour),
                    };
                    beside(live, &names(neighbour), &around, (child.clone(), *size))
                });
                if !placed {
                    add_row(live, child.clone(), *size);
                }
            }
        }
        Node::Panel { .. } | Node::Empty => {}
    }
}

/// Add the tab `name` next to the first neighbour that is still in `tree`. Each neighbour says
/// whether the tab stands before it.
pub(in crate::shell) fn join_strip(
    tree: &mut PresetTopology,
    neighbours: &[(&str, bool)],
    name: &str,
    front: bool,
) -> bool {
    /// Find the neighbour below this node. A panel on its own becomes a strip of two.
    fn join(node: &mut Node, (neighbour, before): (&str, bool), name: &str, front: bool) -> bool {
        match node {
            Node::Tabs { panels, active } => {
                let Some(at) = panels.iter().position(|panel| panel == neighbour) else {
                    return false;
                };
                panels.insert(at + usize::from(!before), name.to_owned());
                if front {
                    *active = Some(name.to_owned());
                }
                true
            }
            Node::Panel {
                name: only,
                fixed_px,
                ..
            } if only == neighbour => {
                let fixed_px = *fixed_px;
                let mut panels = vec![neighbour.to_owned()];
                panels.insert(usize::from(!before), name.to_owned());
                let active = Some(if front { name } else { neighbour }.to_owned());
                let strip = Node::Tabs { panels, active };
                // A strip has no size of its own, so a wrapper carries the slot's.
                *node = match fixed_px {
                    Some(_) => Node::Split {
                        axis: Axis::Vertical,
                        fixed_px,
                        children: vec![(strip, None)],
                    },
                    None => strip,
                };
                true
            }
            Node::Split { children, .. } => children
                .iter_mut()
                .any(|(child, _)| join(child, (neighbour, before), name, front)),
            Node::Panel { .. } | Node::Empty => false,
        }
    }
    neighbours
        .iter()
        .any(|neighbour| roots(tree).any(|root| join(root, *neighbour, name, front)))
}

/// How a returning part stands to the slot next to it.
struct Around {
    axis: Axis,
    /// The part comes first.
    before: bool,
    /// Size of the neighbour, used when the two make a split of their own again.
    size: Option<f32>,
    fixed_px: Option<f32>,
}

/// Insert `part` next to the smallest subtree holding every one of `panels` that `tree` still has.
fn beside(
    tree: &mut PresetTopology,
    panels: &[String],
    around: &Around,
    part: (Node, Option<f32>),
) -> bool {
    /// Whether the node holds all of these panels.
    fn holds(node: &Node, panels: &[&String]) -> bool {
        let own = names(node);
        panels.iter().all(|panel| own.contains(panel))
    }
    /// Descend to that subtree. A surviving split of the same direction takes the part in, and
    /// any other slot is divided in two.
    fn insert(node: &mut Node, panels: &[&String], around: &Around, part: (Node, Option<f32>)) {
        if let Node::Split { axis, children, .. } = node
            && let Some(at) = children.iter().position(|(child, _)| holds(child, panels))
        {
            let deeper = matches!(&children[at].0, Node::Split { children, .. }
                if children.iter().any(|(child, _)| holds(child, panels)));
            // The direction of a wrapper around a single strip means nothing.
            if !deeper && (*axis == around.axis || children.len() == 1) {
                *axis = around.axis;
                children.insert(at + usize::from(!around.before), part);
            } else {
                insert(&mut children[at].0, panels, around, part);
            }
            return;
        }
        let mut neighbour = std::mem::take(node);
        let mut outer = None;
        if let Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } = &mut neighbour {
            outer = std::mem::replace(fixed_px, around.fixed_px);
        }
        // A zero size is only the placeholder of a fixed one.
        let size = around
            .size
            .filter(|size| *size > 0. || fixed_px(&neighbour).is_some());
        let mut children = vec![(neighbour, size)];
        children.insert(usize::from(!around.before), part);
        *node = Node::Split {
            axis: around.axis,
            fixed_px: outer,
            children,
        };
    }
    for root in roots(tree) {
        let own = names(root);
        let present: Vec<_> = panels.iter().filter(|name| own.contains(name)).collect();
        if !present.is_empty() {
            insert(root, &present, around, part);
            return true;
        }
    }
    false
}

/// Nothing the part stood next to is left, so it gets a row below the center.
fn add_row(tree: &mut PresetTopology, part: Node, size: Option<f32>) {
    tree.center = match std::mem::take(&mut tree.center) {
        Node::Empty => part,
        center => Node::Split {
            axis: Axis::Vertical,
            fixed_px: None,
            children: vec![(center, None), (part, size)],
        },
    };
}

/// The size a slot keeps in every window.
pub(super) fn fixed_px(node: &Node) -> Option<f32> {
    match node {
        Node::Panel { fixed_px, .. } | Node::Split { fixed_px, .. } => *fixed_px,
        Node::Tabs { .. } | Node::Empty => None,
    }
}

/// A returning slot can take a split past its whole extent, which the format rejects.
pub(super) fn normalize(node: &mut Node, marked: bool) {
    let Node::Split { children, .. } = node else {
        return;
    };
    let total = children.iter().filter_map(|(_, size)| *size).sum::<f32>();
    for (child, size) in children {
        if total > 1. + if marked { 1e-6 } else { 0. } {
            size.iter_mut().for_each(|size| *size /= total);
        }
        normalize(child, marked);
    }
}
