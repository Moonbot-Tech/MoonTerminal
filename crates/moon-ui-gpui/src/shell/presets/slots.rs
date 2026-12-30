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

pub(in crate::shell) use moon_core::config::presets::slots::join_strip;
use moon_core::config::presets::slots::{
    Around, add_row, all_in, beside, merge_sizes, restore, roots,
};
pub(super) use moon_core::config::presets::slots::{fixed_px, names, normalize};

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
pub(in crate::shell) fn keep(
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
                Some(&pixels.center),
                &missing,
                areas[0],
                dividers(2),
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
                    merge_sizes(node, child, Some(px), &missing, areas[i], dividers(2));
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
    if matches!(&reference.center, Node::Panel { name, .. } if missing.contains(name)) {
        add_row(&mut live, reference.center, None);
    } else {
        restore(&reference.center, &missing, &mut live);
    }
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
