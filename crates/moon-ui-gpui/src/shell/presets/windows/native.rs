//! Native mutations run after GPUI releases the triggering Shell and window.

use gpui::{App, Context, Entity, WindowHandle, WindowId};
use moon_core::config::presets::{DockId, WindowsSection, sections::windows::session::OpenWindow};
use moon_ui::Root;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::{Binding, divider, planning, session};
use crate::{
    Backend,
    shell::{Shell, editor::gate},
    window::{
        preset_window::{self, PresetHost, geometry},
        windowing,
    },
};

/// Revoke input, pointer targets and ownership before asking the platform to close a window.
fn retire(b: &mut Backend, id: WindowId, cx: &mut Context<Backend>) -> Option<WindowHandle<Root>> {
    let handle = b.preset_windows.take(id)?;
    gate::closed(b, id, cx);
    Some(handle)
}

/// Tray and Settings leave the selected preset and the journal untouched.
pub(crate) fn retire_groups(
    b: &mut Backend,
    gone: impl Fn(&str) -> bool,
    cx: &mut Context<Backend>,
) -> Vec<WindowHandle<Root>> {
    super::flush_moves(b, cx);
    let registry = &mut b.preset_windows;
    registry.forget_titles(&gone);
    registry.owners.retain(|group, _| !gone(group));
    registry.reserved.retain(|group, _| !gone(group));
    let ids = registry
        .live
        .iter()
        .filter_map(|(&id, host)| gone(&host.binding.group).then_some(id))
        .collect::<Vec<_>>();
    ids.into_iter().filter_map(|id| retire(b, id, cx)).collect()
}

/// Re-evaluate the whole live group list once. A batch rebuild never opens an intermediate owner.
pub(crate) fn schedule(b: &mut Backend, cx: &mut Context<Backend>) {
    if b.quitting {
        return;
    }
    // A delayed pass holds input authority but has no deferred callback in the queue.
    let delayed = b.preset_windows.retry.take().is_some();
    let sleeping = std::mem::take(&mut b.preset_windows.waiting_for_display);
    if sleeping {
        b.preset_windows.screens = None;
    }
    let queued = std::mem::replace(&mut b.preset_windows.scheduled, true);
    let retiring = b
        .preset_windows
        .live
        .values()
        .filter(|h| !h.current(b))
        .map(|h| h.handle)
        .collect::<Vec<_>>();
    for handle in retiring {
        gate::revoke(b, handle.into(), cx);
        cx.defer(move |app| {
            let _ = handle.update(app, |_, w, _| w.refresh());
        });
    }
    if queued && !delayed && !sleeping {
        return;
    }
    let backend = cx.entity().downgrade();
    cx.defer(move |app| {
        if let Some(backend) = backend.upgrade() {
            reconcile(&backend, app);
        }
    });
}

/// Retry on the foreground thread without keeping a closing backend alive.
pub(crate) fn after_drag(
    backend: &Entity<Backend>,
    cx: &mut App,
    retry: impl FnOnce(&Entity<Backend>, &mut App) + 'static,
) {
    let backend = backend.downgrade();
    let timer = cx
        .background_executor()
        .timer(std::time::Duration::from_millis(100));
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(|app| {
            if let Some(backend) = backend.upgrade() {
                retry(&backend, app);
            }
        });
    })
    .detach();
}

/// A transient failure gets a quick second attempt. Persistent failures wait progressively
/// longer without retaining a stale journal, and a new publication can retry immediately.
fn retry_desktop(b: &mut Backend, first: bool, cx: &mut Context<Backend>) {
    let registry = &mut b.preset_windows;
    registry.retry_delay = if first || registry.retry_delay.is_zero() {
        Duration::from_millis(100)
    } else {
        (registry.retry_delay * 2).clamp(Duration::from_secs(2), Duration::from_secs(60))
    };
    let timer = cx.background_executor().timer(registry.retry_delay);
    registry.retry = Some(cx.spawn(async move |backend, cx| {
        timer.await;
        let _ = backend.update(cx, schedule);
    }));
}

/// Do not change the native window set under an order drag, even on a delayed handoff.
fn reconcile(backend: &Entity<Backend>, cx: &mut App) {
    let b = backend.read(cx);
    if !b.quitting
        && (cx.has_active_drag() || b.group_windows.keys().any(|g| b.preset_guards.blocked(g)))
    {
        after_drag(backend, cx, reconcile);
        return;
    }
    let owners = backend.update(cx, |b, c| {
        if b.quitting {
            b.preset_windows.scheduled = false;
            return None;
        }
        super::flush_moves(b, c);
        let first = b.preset_windows.failed_capture.is_none();
        let Some(owners) = planning::prepare(b, None, c) else {
            // Until the replacement is known, the old host cannot regain its command keys.
            if !b.preset_windows.waiting_for_display {
                retry_desktop(b, first, c);
            }
            return None;
        };
        b.preset_windows.scheduled = false;
        Some(owners)
    });
    let Some(owners) = owners else { return };
    let close = backend.update(cx, |b, c| {
        let old = b
            .preset_windows
            .live
            .iter()
            .filter(|(_, host)| {
                !owners
                    .get(&host.binding.group)
                    .is_some_and(|owner| owner.same(&host.binding))
            })
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        old.into_iter()
            .filter_map(|id| retire(b, id, c))
            .collect::<Vec<_>>()
    });
    windowing::close_all(close, cx);
    let monitors = if owners.is_empty() && backend.read(cx).preset_windows.place_main.is_empty() {
        Vec::new()
    } else {
        geometry::monitors(cx)
    };
    if monitors.is_empty()
        && (!owners.is_empty() || !backend.read(cx).preset_windows.place_main.is_empty())
    {
        backend.update(cx, |b, _| b.preset_windows.waiting_for_display = true);
        return;
    }
    place_edited(backend, &monitors, cx);
    let mut failed = HashSet::new();
    for binding in owners.values() {
        update_set(backend, binding, &monitors, &mut failed, cx);
    }
    let groups = backend.update(cx, |b, c| {
        if !failed.is_empty() {
            // Recompute from the current journal on the next pass. Successful siblings
            // remain installed, and a switch or shutdown cancels the obsolete request.
            let first = failed
                .iter()
                .any(|key| !b.preset_windows.failed_opens.contains(key));
            retry_desktop(b, first, c);
        } else {
            b.preset_windows.retry_delay = Duration::ZERO;
        }
        b.preset_windows.failed_opens = failed;
        b.preset_windows.waiting_for_display = false;
        b.preset_windows.screens = Some(monitors);
        b.preset_windows.owners = owners;
        b.group_windows
            .iter()
            .map(|(group, handle)| (*handle, super::can_detach(b, group)))
            .collect::<Vec<_>>()
    });
    // The dock may predate the election, including on a standby terminal that never opened a host.
    for (handle, allowed) in groups {
        let _ = handle.update(cx, |root, _, c| {
            if let Ok(shell) = root.view().clone().downcast::<Shell>() {
                let dock = shell.read(c).dock.clone();
                dock.update(c, |d, c| d.set_detach_allowed(allowed, c));
            }
        });
    }
}

/// A pending AUTO installation may finish on any peer. The map belongs to the original handle.
fn place_edited(
    backend: &Entity<Backend>,
    monitors: &[moon_core::config::presets::sections::windows::placement::Monitor],
    cx: &mut App,
) {
    if backend.read(cx).preset_windows.place_main.is_empty() {
        return;
    }
    let requests = backend.update(cx, |b, _| std::mem::take(&mut b.preset_windows.place_main));
    for (window, (mode, id)) in requests {
        let b = backend.read(cx);
        let Some((group, &owner)) = b
            .group_windows
            .iter()
            .find(|(_, h)| h.window_id() == window)
        else {
            continue;
        };
        if b.presets.active(group, mode) != id
            || moon_core::config::presets::PresetMode::from(b.workspace_mode(group)) != mode
        {
            continue;
        }
        let Some(set) = super::effective(&b.presets, group, mode).filter(|s| s.main.is_some())
        else {
            continue;
        };
        let Ok(placements) =
            geometry::arrange(&set, monitors, b.workspace_look(group).zoom(cx), divider())
        else {
            continue;
        };
        if let Some(place) = placements.into_iter().find(|p| p.target == DockId::Main) {
            let _ = owner.update(cx, |_, w, c| {
                preset_window::main_placement::apply(place, w, c)
            });
        }
    }
}

/// Preserve the native dock, its chart stacks and text inputs across geometry-only edits.
fn update_set(
    backend: &Entity<Backend>,
    owner: &Binding,
    monitors: &[moon_core::config::presets::sections::windows::placement::Monitor],
    failed: &mut HashSet<(WindowId, uuid::Uuid)>,
    cx: &mut App,
) {
    let b = backend.read(cx);
    if !owner.current(b) {
        return;
    }
    let Some(image) = session(&b.presets, &owner.group, owner.mode) else {
        return;
    };
    let handles = b
        .preset_windows
        .live
        .values()
        .filter(|h| owner.same(&h.binding))
        .map(|h| (h.item.window.id, h.handle))
        .collect::<HashMap<_, _>>();
    let actual = b
        .preset_windows
        .live
        .values()
        .filter(|h| owner.same(&h.binding))
        .map(|h| h.item.clone())
        .collect::<Vec<_>>();
    let changes = image.reconcile(&actual);
    let set = WindowsSection {
        main: super::effective(&b.presets, &owner.group, owner.mode).and_then(|s| s.main),
        windows: image.open.iter().map(|w| w.window.clone()).collect(),
    };
    let close = backend.update(cx, |b, c| {
        changes
            .close
            .iter()
            .filter_map(|id| retire(b, handles.get(id)?.window_id(), c))
            .collect::<Vec<_>>()
    });
    windowing::close_all(close, cx);
    for item in changes.update {
        if !changes.close.contains(&item.window.id)
            && let Some(&handle) = handles.get(&item.window.id)
        {
            select(backend, handle, item, cx);
        }
    }
    sync_charts(backend, owner, cx);
    if changes.open.is_empty() && changes.moves.is_empty() {
        return;
    }
    let places = match geometry::arrange(
        &set,
        monitors,
        backend.read(cx).workspace_look(&owner.group).zoom(cx),
        divider(),
    ) {
        Ok(places) => places,
        Err(error) => {
            log::warn!("cannot place preset windows: {error:?}");
            return;
        }
    };
    let mut changed = !changes.close.is_empty();
    for (id, rect) in changes.moves {
        let Some(&handle) = handles.get(&id) else {
            continue;
        };
        let Some(&place) = places.iter().find(|p| p.target == DockId::Window(id)) else {
            continue;
        };
        changed = true;
        backend.update(cx, |b, _| {
            if let Some(host) = b.preset_windows.live.get_mut(&handle.window_id()) {
                host.item.window.rect = rect;
            }
        });
        let _ = handle.update(cx, |_, w, c| {
            w.set_min_size(Some(place.minimum_size()), c);
            preset_window::main_placement::apply(place, w, c)
        });
    }
    for item in changes.open {
        let key = (owner.owner.window_id(), item.window.id);
        let result = places
            .iter()
            .find(|p| p.target == DockId::Window(item.window.id))
            .ok_or_else(|| anyhow::anyhow!("missing window placement"))
            .and_then(|place| preset_window::spawn(backend, owner.clone(), item, *place, cx));
        if let Err(error) = result {
            failed.insert(key);
            if !backend.read(cx).preset_windows.failed_opens.contains(&key) {
                log::warn!("cannot open preset window: {error:#}");
                backend.update(cx, |b, c| super::notice(b, &owner.group, None, c));
            }
        } else {
            changed = true;
        }
    }
    if changed {
        backend.update(cx, |b, c| {
            b.refresh_chart_window(&owner.group, true);
            c.notify();
        });
    }
}

/// Publish the intended strip order before deferred chart restoration can run.
fn sync_charts(backend: &Entity<Backend>, owner: &Binding, cx: &mut App) {
    if !owner.current(backend.read(cx)) {
        return;
    }
    let _ = owner.owner.update(cx, |root, _, app| {
        if let Ok(shell) = root.view().clone().downcast::<Shell>() {
            shell.update(app, |s, c| {
                let reserved = s.backend.read(c).preset_windows.reserved.get(&s.group);
                s.preset_hidden.retain(|p| {
                    !reserved.is_some_and(|names| names.contains(p.panel_name(c).as_ref()))
                });
                s.sync_chart_hosts(c);
            });
        }
    });
}

/// The host suppresses projection events so the selection is recorded only once.
fn select(backend: &Entity<Backend>, handle: WindowHandle<Root>, item: OpenWindow, cx: &mut App) {
    let _ = handle.update(cx, |root, window, app| {
        if let Ok(host) = root.view().clone().downcast::<PresetHost>() {
            host.update(app, |h, c| h.select(&item.window.dock, window, c));
        }
    });
    backend.update(cx, |b, _| {
        if let Some(host) = b.preset_windows.live.get_mut(&handle.window_id()) {
            host.item = item;
        }
    });
}
