//! Enter the owning group's command path without borrowing a view that may be handling the click.

use gpui::{App, Entity, Window};

use super::{Activation, Origin, action::Route};
use crate::{
    Backend, hotkeys,
    shell::{Shell, editor::gate},
};

/// A detached panel uses its owner's chart and window. A retired or reassigned panel has no vote.
pub(super) fn dispatch(
    activation: &Activation,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let source = window.window_handle();
    let b = backend.read(cx);
    if gate::is_edited(b, source)
        || gate::is_edited(b, activation.owner)
        || b.group_windows
            .get(&activation.group)
            .map(|w| w.window_id())
            != Some(activation.owner.window_id())
    {
        return false;
    }
    if source == activation.owner {
        return in_owner(activation, backend, window, cx);
    }
    if !b.detached_panel_windows.iter().any(|((group, _), handle)| {
        group == &activation.group && handle.window_id() == source.window_id()
    }) && !b.detached_chart_windows.iter().any(|(group, handle)| {
        group == &activation.group && handle.window_id() == source.window_id()
    }) {
        return false;
    }
    activation
        .owner
        .update(cx, |_, owner, cx| {
            let handled = in_owner(activation, backend, owner, cx);
            owner.refresh();
            handled
        })
        .unwrap_or(false)
}

/// Window launches follow the toolbar. Trading routes check the snapshot inside their send borrow.
fn in_owner(
    activation: &Activation,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    match activation.route {
        Route::Window { window: target, .. } => {
            if !activation.current(backend.read(cx), cx) {
                return false;
            }
            crate::controls::toolbar::launch_button(target, &activation.group, backend, window, cx);
            true
        }
        Route::Key(action) => {
            if hotkeys::pre_dispatch(action, Origin::Button(activation), backend, window, cx) {
                return false;
            }
            Shell::route(
                backend,
                &activation.group,
                action,
                Origin::Button(activation),
                window,
                cx,
            )
        }
    }
}
