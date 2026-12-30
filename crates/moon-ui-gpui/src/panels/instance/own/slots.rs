//! Bound size and sell slots once both Lite and the incoming placements are known.
//! A panel may not even exist yet, so the incoming layout is the authority here.

use gpui::{App, Context, EntityId, Global};
use moon_core::config::presets::sections::windows::{DockPlacement, WorkspaceDocks, placed_docks};
use moon_core::config::{
    KeySlot,
    presets::{
        DockId, PresetId, PresetMode, PresetTopology, Sections,
        actions::ButtonAction,
        ids::{BlockKind, kind_of},
        library::OwnBlock,
        sections::{
            bars::BarId,
            blocks::{BlocksSection, effective},
        },
    },
};
use serde::Deserialize;
use std::collections::HashSet;

use super::super::BlockCx;
use crate::{Backend, backend::bars::RowHosts};

/// Live hit targets have a shorter lifetime than a persisted placement or its active tab.
#[derive(Default)]
struct Visible(HashSet<EntityId>);
impl Global for Visible {}

/// Check the exact clicked view again after a tab switch or a window close.
pub(crate) fn visible(id: EntityId, app: &App) -> bool {
    app.try_global::<Visible>()
        .is_some_and(|visible| visible.0.contains(&id))
}

/// Detached instances have no strip, but must retire their activation on release too.
pub(super) fn set(id: EntityId, block: &BlockCx, active: bool, app: &mut App) {
    if block.is_preview() {
        return;
    }
    let entries = &mut app.default_global::<Visible>().0;
    if active {
        entries.insert(id);
    } else {
        entries.remove(&id);
    }
}

/// Consult only the effective entry for a placement. A local AUTO override masks the shared row.
fn collect<'a>(
    b: &Backend,
    docks: impl Iterator<Item = DockPlacement<'a>>,
    local: &BlocksSection,
    shared: Option<&BlocksSection>,
    placed: &mut Placements,
) {
    // A placed button grants its slot even when another tab covers it. Only hit
    // testing depends on visibility. Tab navigation must never change order size.
    for dock in docks.filter(|d| d.enabled && d.tree.engine.is_some()) {
        for name in dock.tree.panel_names() {
            placed.hosts.closed.remove(&name);
            let kind = kind_of(&name);
            if kind == Some(BlockKind::Chart) && dock.id != DockId::Main {
                placed.hosts.secondary_charts.push(name);
            } else if kind == Some(BlockKind::Button)
                && let Some(id) =
                    effective(shared, local, &name).and_then(|entry| entry.library_id())
                && let Some(OwnBlock::Button(button)) = b.presets.library.get(id)
                && let Some(ButtonAction::Key(key)) = button.action
            {
                placed.keys.push(key);
            }
        }
    }
}

/// Real buttons and reachable rows belong to one publication. A disabled or unelected
/// secondary panel retains its configuration but grants neither shortcuts nor slots.
#[derive(Default)]
struct Placements {
    keys: Vec<KeySlot>,
    hosts: RowHosts,
}

impl Placements {
    /// Install both halves before the first selection check, including an empty desktop.
    fn publish(self, b: &mut Backend, group: &str) {
        let mode = b.workspace_mode(group).into();
        b.bar_cache.publish_hosts(group, mode, self.hosts);
        b.set_own_button_slots(group, self.keys.into_iter());
    }
}

/// Resolve the requested definition even when a mode switch keeps the retained dock and the
/// adapter supplies only its local sections. Factory layouts never contain profile-local ids.
fn resolved(
    b: &Backend,
    group: &str,
    id: &PresetId,
    incoming: &Sections,
    boot: bool,
) -> Placements {
    let mode: PresetMode = b.workspace_mode(group).into();
    let has_hosts = b.stored_bars(group, mode).is_some_and(|rows| {
        rows.items()
            .any(|(row, _)| matches!(row, BarId::Panel(_) | BarId::Chart))
    });
    if !has_hosts && b.presets.library.entries().next().is_none() {
        return Placements::default();
    }
    let dock = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    let fallback;
    let sections = if incoming.contains_key(dock) {
        incoming
    } else {
        fallback = b.presets.resolved(group, id, |_| Sections::new());
        &fallback
    };
    let Ok(layout) = WorkspaceDocks::read(sections, mode) else {
        return Placements::default();
    };
    // Incoming selections precede the election. Afterwards only the elected owner
    // can expose a secondary button, even if a peer is using the same preset.
    let live = crate::shell::presets::windows::session(&b.presets, group, mode).filter(|s| {
        boot && b.group_windows.contains_key(group)
            && s.claim.as_ref().is_some_and(|claim| &claim.preset == id)
    });
    let keys = |local: &BlocksSection, shared: Option<&BlocksSection>| {
        // A live window can have newer contents than its definition. Subtract the actual
        // placements, including returned panels on the primary, rather than matching only ids.
        let mut placed = Placements::default();
        if has_hosts && let Some(windows) = &layout.windows {
            placed.hosts.closed.extend(
                windows
                    .panel_names()
                    .filter(|name| kind_of(name) == Some(BlockKind::Buttons)),
            );
        }
        if let Some(session) = live {
            let docks = placed_docks(
                layout.main.as_ref(),
                session.open.iter().map(|item| &item.window),
            );
            collect(b, docks, local, shared, &mut placed);
        } else {
            collect(b, layout.iter(), local, shared, &mut placed);
        }
        placed
    };
    let group_state = b.presets.groups.get(group);
    let local = group_state.map(|g| match mode {
        PresetMode::Manual => &g.live_manual.blocks,
        PresetMode::Auto => &g.live_auto.blocks,
    });
    let shared = (mode == PresetMode::Auto).then_some(&b.presets.live_auto.blocks);
    // Both adapters are installed during a switch. Before the first window only the file may exist.
    if let Some(local) = local
        && b.editor_chart_layout(group)
        && (!boot
            || !(b.presets.pending_first_apply.contains(group)
                || match mode {
                    PresetMode::Manual => group_state.is_some_and(|g| g.pending_manual_apply),
                    PresetMode::Auto => b.presets.pending_auto_apply,
                }))
    {
        return keys(local, shared);
    }
    let decode = |key: &str| {
        incoming
            .get(key)
            .or_else(|| sections.get(key))
            .and_then(|v| BlocksSection::deserialize(v).ok())
    };
    let local = decode("blocks").unwrap_or_default();
    let shared = if mode == PresetMode::Auto {
        decode("auto_blocks")
    } else {
        None
    };
    keys(&local, shared.as_ref())
}

/// Bound the selection after both the new placements and Lite policy have been installed.
/// A preset may omit Lite altogether or restore settings identical to the previous preset.
pub(crate) fn incoming(
    b: &mut Backend,
    group: &str,
    id: &PresetId,
    sections: &Sections,
    cx: &mut Context<Backend>,
) {
    resolved(b, group, id, sections, false).publish(b, group);
    // Other Auto windows may still be waiting for their local sections in this switch.
    if b.bound_bar_selection(group) {
        b.mark_backend_dirty(cx);
    }
}

/// A late or renamed group has no startup publication. Read-only windows need one too.
pub(crate) fn register(b: &mut Backend, group: &str, cx: &mut Context<Backend>) {
    let id = b.presets.active(group, b.workspace_mode(group).into());
    resolved(b, group, &id, &Sections::new(), true).publish(b, group);
    bound(b, cx);
}

/// Native dock edits include covered tabs and retained detached slots. A drag of a
/// divider need not decode the other windows' presets to refresh this window.
pub(crate) fn manual_edit(
    b: &mut Backend,
    group: &str,
    tree: &PresetTopology,
    cx: &mut Context<Backend>,
) {
    if let Some(owner) = b.presets.groups.get(group) {
        let windows = owner
            .live_manual
            .window_session
            .iter()
            .flat_map(|session| &session.open)
            .map(|item| &item.window);
        let mut placed = Placements::default();
        collect(
            b,
            placed_docks(Some(tree), windows),
            &owner.live_manual.blocks,
            None,
            &mut placed,
        );
        b.set_own_button_slots(group, placed.keys.into_iter());
        bound(b, cx);
    }
}

/// The startup tick runs even for a group whose window has not been opened yet.
pub(crate) fn seed(b: &mut Backend) {
    let groups: HashSet<_> = b
        .presets
        .groups
        .keys()
        .cloned()
        .chain(b.config.groups.iter().map(|g| g.name.clone()))
        .chain(b.config.servers.iter().map(|s| s.group.clone()))
        .collect();
    for group in groups {
        let id = b.presets.active(&group, b.workspace_mode(&group).into());
        resolved(b, &group, &id, &Sections::new(), true).publish(b, &group);
    }
}

/// A shared dock or library edit can change multiple groups without a local dock notification.
pub(crate) fn republish(b: &mut Backend, cx: &mut Context<Backend>) {
    seed(b);
    bound(b, cx);
}

/// The next key must see the selection allowed by the newly published controls.
fn bound(b: &mut Backend, cx: &mut Context<Backend>) {
    if b.bound_lite_selection() {
        b.mark_backend_dirty(cx);
    }
}
