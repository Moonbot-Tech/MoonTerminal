//! Track MoonUI-owned layers without retaining their widgets or interfering with focus.

use gpui::{App, EntityId, Global, WeakEntity, Window, WindowId};
use gpui_component::{popover::PopoverState, tooltip::TooltipOverlay};
use std::collections::HashMap;

use super::{Refusal, map};

/// Entities belong to the App that created them, even when two test apps share a thread.
#[derive(Default)]
struct Layers(HashMap<WindowId, WindowLayers>);

/// Key popovers by entity so creating a row of dropdowns takes linear time.
#[derive(Default)]
struct WindowLayers {
    popovers: HashMap<EntityId, WeakEntity<PopoverState>>,
    tooltip: Option<WeakEntity<TooltipOverlay>>,
}

impl Global for Layers {}

/// Install before the first Root creates its private tooltip overlay.
pub(crate) fn observe_layers(cx: &mut App) {
    cx.set_global(Layers::default());
    cx.on_window_closed(|cx, id| {
        cx.global_mut::<Layers>().0.remove(&id);
    })
    .detach();
    cx.observe_new::<PopoverState>(|popover, window, cx| {
        let Some(window) = window else { return };
        let id = window.window_handle().window_id();
        let handle = cx.weak_entity();
        let key = handle.entity_id();
        cx.global_mut::<Layers>()
            .0
            .entry(id)
            .or_default()
            .popovers
            .insert(key, handle);
        cx.on_release(move |_, cx| {
            if let Some(window) = cx.global_mut::<Layers>().0.get_mut(&id) {
                window.popovers.remove(&key);
            }
        })
        .detach();
        // Creation effects can run after the first stamp that painted this popover.
        if popover.is_open() {
            map::refuse(id, Refusal::UnwrappedLayer);
        }
    })
    .detach();
    cx.observe_new::<TooltipOverlay>(|_, window, cx| {
        let Some(window) = window else { return };
        let id = window.window_handle().window_id();
        let handle = cx.weak_entity();
        cx.global_mut::<Layers>().0.entry(id).or_default().tooltip = Some(handle);
        cx.observe_self(move |_, _| map::refuse(id, Refusal::UnwrappedLayer))
            .detach();
    })
    .detach();
}

/// Drop pending hover timers as well as visible button tips. The arming refresh redraws
/// the entire window, so do not enqueue a notification that would invalidate this capture.
pub(super) fn reset_tooltips(window: &Window, cx: &mut App) {
    let Some(layers) = cx.try_global::<Layers>() else {
        return;
    };
    let id = window.window_handle().window_id();
    if let Some(overlay) = layers
        .0
        .get(&id)
        .and_then(|window| window.tooltip.as_ref())
        .and_then(WeakEntity::upgrade)
    {
        overlay.update(cx, |state, _| *state = TooltipOverlay::new());
    }
}

/// Controlled popovers can change their open flag without notifying their observers.
pub(super) fn check_popovers(window: &Window, cx: &App) {
    let Some(layers) = cx.try_global::<Layers>() else {
        return;
    };
    let id = window.window_handle().window_id();
    if let Some(layers) = layers.0.get(&id)
        && layers
            .popovers
            .values()
            .filter_map(WeakEntity::upgrade)
            .any(|popover| popover.read(cx).is_open())
    {
        map::refuse(id, Refusal::UnwrappedLayer);
    }
}
