//! Translate the native legacy files at the two boundaries of a run of windowed presets.

use super::{effective, local, session};
use crate::{
    Backend,
    window::{
        detached::{self, DetachedSpec},
        preset_window::geometry,
        windowing,
    },
};
use gpui::{App, Context, WindowId};
use moon_core::config::{
    layout::GeomRect,
    presets::{
        DockEngine, PresetMode, PresetNode, PresetState, PresetTopology, PresetWindow,
        drafts::{CapturedWindow, KeptDraft},
        sections::{
            blocks::BlocksSection,
            windows::session::{NativeWindow, OpenWindow, PanelSlot, WindowSession},
        },
    },
};
use uuid::Uuid;

/// A window represented in a draft and later adopted at Done must carry the same id.
pub(super) fn identity(b: &Backend, handle: Option<WindowId>) -> anyhow::Result<Uuid> {
    let mut keys = b.preset_windows.identities.borrow_mut();
    if let Some(id) = handle.and_then(|key| keys.get(&key)) {
        return Ok(*id);
    }
    let id = PresetWindow::new_id().map_err(|error| anyhow::anyhow!("{error}"))?;
    if let Some(key) = handle {
        keys.insert(key, id);
    }
    Ok(id)
}

/// A stand-alone panel occupies the whole new dock. Its old slot is deliberately local.
pub(super) fn panel(id: Uuid, name: String, rect: GeomRect) -> PresetWindow {
    PresetWindow {
        id,
        name: None,
        enabled: true,
        rect,
        dock: PresetTopology {
            engine: Some(DockEngine::Editor),
            center: PresetNode::Panel {
                name,
                fixed_px: None,
                bare: false,
            },
            ..Default::default()
        },
    }
}

/// The legacy files use desktop coordinates even when the map uses work-area offsets.
pub(super) fn absolute(spec: &DetachedSpec) -> GeomRect {
    GeomRect {
        x: spec.x,
        y: spec.y,
        w: spec.w,
        h: spec.h,
        display_uuid: spec.display_uuid,
        maximized: spec.maximized,
        fullscreen: spec.fullscreen,
    }
}

/// Read the legacy window list without touching a native handle during its owner's update.
/// Pending windows are retained at a switch but only actually open hosts appear in a new draft.
pub(super) fn capture(
    b: &Backend,
    group: &str,
    mode: PresetMode,
    pending: bool,
    cx: &App,
) -> anyhow::Result<(WindowSession, BlocksSection)> {
    let mut snapshot = WindowSession::default();
    let mut blocks = BlocksSection::default();
    let monitors = geometry::monitors(cx);
    let home = b.presets.active(group, mode);
    for spec in b
        .detached
        .iter()
        .filter(|s| s.group == group && mode == PresetMode::Manual)
    {
        let handle = b
            .detached_panel_windows
            .get(&spec.key())
            .map(|w| w.window_id());
        if (!pending && handle.is_none()) || b.repin_request.contains(&spec.key()) {
            continue;
        }
        let id = identity(b, handle)?;
        let rect = absolute(spec);
        let relative = geometry::relative(rect, rect.display_uuid, &monitors)
            .ok_or_else(|| anyhow::anyhow!("no usable display for detached panel"))?;
        let mut window = panel(id, spec.panel.clone(), relative);
        window.dock.exchange_books = spec.book_kind;
        snapshot
            .origins
            .insert(id, NativeWindow { rect, chart: None });
        snapshot.open.push(OpenWindow {
            window,
            slot: Some(PanelSlot {
                preset: home.clone(),
                panel: spec.panel.clone(),
            }),
        });
        if let Some(entry) = b.block_for_mode(group, &spec.panel, mode) {
            blocks.entries.insert(spec.panel.clone(), entry.clone());
        }
    }
    super::charts::capture(b, group, pending, &mut snapshot, &mut blocks, cx)?;
    Ok((snapshot, blocks))
}

/// Remember only physical hosts actually taken by this draft. Leave previously
/// captured addresses intact across disable, undo, and a process restart.
pub(in crate::shell) fn remember_sources(b: &Backend, group: &str, item: &mut KeptDraft) {
    let Some(set) = &item.record.draft.view().windows else {
        return;
    };
    let ids = b.preset_windows.identities.borrow();
    if ids.is_empty() {
        return;
    }
    for ((owner, panel), handle) in &b.detached_panel_windows {
        if owner == group
            && let Some(&id) = ids.get(&handle.window_id())
            && set.get(id).is_some()
        {
            item.captured
                .entry(id)
                .or_insert_with(|| CapturedWindow::Panel {
                    group: owner.clone(),
                    panel: panel.clone(),
                });
        }
    }
    for (owner, handle) in &b.detached_chart_windows {
        let key = handle.window_id();
        if owner == group
            && let Some(&id) = ids.get(&key)
            && set.get(id).is_some()
            && let Some(chart) = b.preset_windows.charts.get(&key)
        {
            item.captured
                .entry(id)
                .or_insert_with(|| CapturedWindow::Chart {
                    group: owner.clone(),
                    address: chart.address.clone(),
                });
        }
    }
}

/// Match by local file address when the native handle no longer identifies the first capture.
/// Keep the latest live rectangle and slot, even if the native host is still pending at startup.
pub(in crate::shell) fn restore_sources(state: &mut PresetState, group: &str, draft: &KeptDraft) {
    if draft.captured.is_empty() {
        return;
    }
    let Some(set) = &draft.record.draft.view().windows else {
        return;
    };
    let Some(image) = local(state, group, draft.preset().mode) else {
        return;
    };
    let Some(kept) = &mut image.kept_windows else {
        return;
    };
    for (&id, source) in &draft.captured {
        if set.get(id).is_none() || image.origins.contains_key(&id) {
            continue;
        }
        let Some(host) = kept.iter_mut().find(|host| match source {
            CapturedWindow::Panel {
                group: owner,
                panel,
            } => owner == group && host.slot.as_ref().is_some_and(|s| &s.panel == panel),
            CapturedWindow::Chart {
                group: owner,
                address,
            } => {
                owner == group
                    && image
                        .origins
                        .get(&host.window.id)
                        .and_then(|o| o.chart.as_ref())
                        == Some(address)
            }
        }) else {
            continue;
        };
        if let Some(origin) = image.origins.remove(&host.window.id) {
            host.window.id = id;
            image.origins.insert(id, origin);
        }
    }
}

/// Refresh only the pre-installation snapshot. A guard can leave the old desktop
/// live after Done, while a first managed detachment may already occupy `open`.
/// Retain the first return address for a physical window that has not gone away.
pub(super) fn stage(
    b: &Backend,
    group: &str,
    mode: PresetMode,
    image: &mut WindowSession,
    cx: &App,
) -> anyhow::Result<()> {
    #[cfg(test)]
    if cx.has_global::<crate::window::preset_window::tests::FailCapture>() {
        anyhow::bail!("native capture refused");
    }
    let (mut snapshot, _) = capture(b, group, mode, true, cx)?;
    for old in image.kept_windows.take().into_iter().flatten() {
        let Some(origin) = image.origins.remove(&old.window.id) else {
            continue;
        };
        // A pending restore has no native handle yet. In that case the owning strip
        // or panel identifies the same address across the journal and legacy files.
        if let Some(item) = snapshot.open.iter_mut().find(|item| {
            item.window.id == old.window.id
                || snapshot.origins.get(&item.window.id).is_some_and(|new| {
                    new.chart == origin.chart
                        && (new.chart.is_some()
                            || old
                                .slot
                                .as_ref()
                                .zip(item.slot.as_ref())
                                .is_some_and(|(a, b)| a.panel == b.panel))
                })
        }) && let Some(current) = snapshot.origins.remove(&item.window.id)
        {
            item.window.id = old.window.id;
            item.slot = old.slot;
            snapshot.origins.insert(item.window.id, current);
        }
    }
    image.origins.extend(snapshot.origins);
    image.kept_windows = Some(snapshot.open);
    Ok(())
}

/// Retain the old dock's return addresses before the selection is replaced. An intermediate
/// windowed preset never overwrites the first desktop, even when it opens an empty set.
pub(in crate::shell) fn retain_desktop(
    b: &Backend,
    next: &mut PresetState,
    cx: &App,
) -> anyhow::Result<()> {
    for group in b.group_windows.keys() {
        let mode = b.workspace_mode(group).into();
        if super::held_by_draft(next, group, mode)
            || session(next, group, mode).is_some_and(|s| s.claim.is_some())
            || effective(next, group, mode).is_none()
            || !super::replaces_desktop(next, group, mode)
        {
            continue;
        }
        let image = local(next, group, mode).get_or_insert_with(WindowSession::default);
        stage(b, group, mode, image, cx)?;
    }
    Ok(())
}

/// Unregister before closing to silence native release callbacks. Leave unrelated specs alone.
pub(super) fn park(
    b: &mut Backend,
    group: &str,
    prior: &WindowSession,
    target: Option<&super::WindowsSection>,
    cx: &mut Context<Backend>,
) {
    super::charts::park(b, group, prior, target, cx);
    if b.workspace_mode(group) != moon_core::config::WorkspaceMode::Classic {
        return;
    }
    let names = prior
        .kept_windows
        .iter()
        .flatten()
        .filter(|item| {
            prior
                .origins
                .get(&item.window.id)
                .is_some_and(|o| o.chart.is_none())
        })
        .filter_map(|item| item.slot.as_ref().map(|slot| &slot.panel))
        .collect::<Vec<_>>();
    if names.is_empty() {
        return;
    }
    let mut close = Vec::new();
    b.detached_panel_windows.retain(|(owner, name), handle| {
        if owner == group && names.contains(&name) {
            close.push(*handle);
            false
        } else {
            true
        }
    });
    b.detached
        .retain(|spec| spec.group != group || !names.contains(&&spec.panel));
    for handle in &close {
        b.preset_windows
            .identities
            .get_mut()
            .remove(&handle.window_id());
    }
    b.detached_dirty = true;
    cx.defer(move |app| windowing::close_all(close, app));
}

/// A local AUTO detachment can replace another preset's claim without owning the
/// native desktop itself. Release its parked entries without removing the new panel.
pub(super) fn release_kept(
    b: &mut Backend,
    group: &str,
    image: &mut WindowSession,
    cx: &mut Context<Backend>,
) {
    if let Some(kept) = image.kept_windows.take() {
        let current = std::mem::replace(&mut image.open, kept);
        restore(b, group, image, cx);
        image.open = current;
    }
}

/// On exit hand ownership back to detached.json and its ordinary startup listener. None of the
/// portable placement adjustments can overwrite the original monitor or the restore bounds.
pub(super) fn restore(
    b: &mut Backend,
    group: &str,
    image: &mut WindowSession,
    cx: &mut Context<Backend>,
) {
    let mut panels = false;
    let mut charts = false;
    for item in image.open.drain(..) {
        let Some(origin) = image.origins.remove(&item.window.id) else {
            continue;
        };
        if let Some(chart) = origin.chart {
            super::charts::restore(b, group, &chart, origin.rect);
            charts = true;
            continue;
        }
        let Some(slot) = item.slot else { continue };
        if !detached::supports_panel(&slot.panel)
            || b.detached
                .iter()
                .any(|d| d.group == group && d.panel == slot.panel)
        {
            continue;
        }
        let geom = origin.rect;
        b.detached.push(DetachedSpec {
            group: group.to_owned(),
            panel: slot.panel,
            book_kind: item.window.dock.exchange_books,
            x: geom.x,
            y: geom.y,
            w: geom.w,
            h: geom.h,
            display_uuid: geom.display_uuid,
            maximized: geom.maximized,
            fullscreen: geom.fullscreen,
            cascade_origin: false,
        });
        panels = true;
    }
    if charts {
        super::charts::resume(group, cx);
    }
    if panels {
        b.detached_dirty = true;
        let backend = cx.entity();
        cx.defer(move |app| detached::respawn_all(&backend, app));
    }
}
