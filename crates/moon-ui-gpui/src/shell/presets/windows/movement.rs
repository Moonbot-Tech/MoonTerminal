//! Coalesce native drag samples. Reading a display list and publishing a preset both
//! belong to the release, never to the platform's stream of movement callbacks.

use super::{changed, schedule};
use crate::{Backend, window::preset_window::geometry};
use gpui::{AnyWindowHandle, App, Context, Entity, Task, WindowId};
use moon_core::config::layout::GeomRect;
use std::time::Duration;

/// An intervening map edit supersedes an unfinished native drag.
pub(crate) struct PendingBounds {
    raw: GeomRect,
    before: GeomRect,
    _quiet: Task<()>,
}

/// GPUI reports changes of display via bounds and activation. Retry a sleeping desktop
/// only when it was actually waiting, without enumerating displays during a move.
pub(crate) fn display_event(backend: &Entity<Backend>, cx: &mut App) {
    if backend.read(cx).preset_windows.waiting_for_display {
        backend.update(cx, schedule);
    }
}

/// Some compositors restore a display without a move or activation. Reuse the slow backend
/// tick and leave the desktop parked until a usable work area actually returns.
pub(crate) fn display_tick(b: &mut Backend, cx: &mut Context<Backend>) {
    if b.preset_windows.waiting_for_display && !b.quitting && !geometry::monitors(cx).is_empty() {
        schedule(b, cx);
    }
}

/// One cancellable timer per physical surface. Any number of callbacks keeps one sample.
pub(crate) fn move_sample(
    b: &mut Backend,
    handle: AnyWindowHandle,
    raw: GeomRect,
    cx: &mut Context<Backend>,
) {
    let id = handle.window_id();
    let Some(live) = b.preset_windows.live.get(&id) else {
        return;
    };
    let before = live.item.window.rect;
    b.preset_windows.screens = None;
    let timer = cx.background_executor().timer(Duration::from_millis(300));
    let quiet = cx.spawn(async move |backend, cx| {
        timer.await;
        let _ = backend.update(cx, |b, c| flush_move(b, id, c));
    });
    b.preset_windows.pending_bounds.insert(
        id,
        PendingBounds {
            raw,
            before,
            _quiet: quiet,
        },
    );
}

/// A switch, tray hide or quit cannot wait for the quiet period. The last callback
/// already holds the rectangle even if the native surface is being destroyed.
pub(crate) fn flush_moves(b: &mut Backend, cx: &mut Context<Backend>) {
    let ids = b
        .preset_windows
        .pending_bounds
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for id in ids {
        flush_move(b, id, cx);
    }
}

/// Share one monitor snapshot across simultaneous releases. A disconnected target
/// remains stored until it comes back, even if the OS has moved the fallback window.
pub(crate) fn flush_move(b: &mut Backend, id: WindowId, cx: &mut Context<Backend>) {
    let Some(sample) = b.preset_windows.pending_bounds.remove(&id) else {
        return;
    };
    let Some(host) = b.preset_windows.live.get(&id) else {
        return;
    };
    if host.item.window.rect != sample.before || !host.current(b) {
        return;
    }
    let handle = host.handle;
    let screens = b
        .preset_windows
        .screens
        .get_or_insert_with(|| geometry::monitors(cx));
    if sample
        .before
        .display_uuid
        .is_some_and(|id| !screens.iter().any(|m| m.id == id))
    {
        return;
    }
    // A native display can disambiguate overlapping logical rectangles at different DPIs.
    let actual = handle
        .update(cx, |_, w, c| w.display(c).and_then(|d| d.uuid().ok()))
        .ok()
        .flatten();
    let Some(rect) = geometry::relative(sample.raw, actual, screens) else {
        return;
    };
    changed(b, handle.into(), None, Some(rect), cx);
}
