//! Borrow dock views without taking panels out of the dock or running their lifecycle hooks.

use std::collections::HashMap;

use gpui::{AnyView, AnyWeakView, App, Context, EntityId, Global, Render, WeakEntity};
use moon_ui::DockArea;

/// A dock can be leased during attachment, so index its children by handle only.
#[derive(Default)]
struct DockViews {
    by_dock: HashMap<EntityId, HashMap<String, AnyWeakView>>,
    activity: HashMap<EntityId, (EntityId, bool)>,
}

impl Global for DockViews {}

/// Both bare panels and named copies receive the dock callback on their concrete view.
/// Ignore unattached readers, including the scene's own activity transitions.
pub(crate) fn set_active<T: 'static>(active: bool, cx: &mut Context<T>) {
    let id = cx.entity_id();
    let app: &mut App = cx;
    if let Some((_, state)) = app.default_global::<DockViews>().activity.get_mut(&id) {
        *state = active;
    }
}

/// Remember the concrete entity before the dock erases it behind PanelView.
pub(crate) fn attached<T: Render + 'static>(
    name: &str,
    dock: &WeakEntity<DockArea>,
    cx: &mut Context<T>,
) {
    let Some(owner) = dock.upgrade() else { return };
    let id = owner.entity_id();
    let panel = cx.entity_id();
    let view = AnyWeakView::from(cx.weak_entity());
    let app: &mut App = cx;
    if !app.default_global::<DockViews>().by_dock.contains_key(&id) {
        app.observe_release(&owner, move |_, app| {
            app.default_global::<DockViews>().by_dock.remove(&id);
        })
        .detach();
    }
    let index = app.default_global::<DockViews>();
    // A reattached entity can outlive its old dock entry. Only its present owner can lend it.
    if index
        .activity
        .get(&panel)
        .is_none_or(|(owner, _)| *owner != id)
    {
        index.activity.insert(panel, (id, false));
    }
    let views = index.by_dock.entry(id).or_default();
    if views.get(name) == Some(&view) {
        return;
    }
    let key = name.to_owned();
    views.insert(key.clone(), view);
    let expected = AnyWeakView::from(cx.weak_entity());
    // A replacement may attach before its predecessor's deferred release.
    cx.on_release(move |_, app| {
        let index = app.default_global::<DockViews>();
        index.activity.remove(&panel);
        if let Some(views) = index.by_dock.get_mut(&id)
            && views.get(&key) == Some(&expected)
        {
            views.remove(&key);
        }
    })
    .detach();
}

/// Return a strong handle for this lookup only. The scene keeps a weak view between frames.
pub(crate) fn view(dock: EntityId, name: &str, cx: &App) -> Option<AnyView> {
    cx.try_global::<DockViews>()?
        .by_dock
        .get(&dock)?
        .get(name)?
        .upgrade()
}

/// A covered panel has stopped reading. Painting it could also wake a live chart consumer.
pub(crate) fn active_view(dock: EntityId, name: &str, cx: &App) -> Option<AnyView> {
    let view = view(dock, name, cx)?;
    let &(owner, active) = cx
        .try_global::<DockViews>()?
        .activity
        .get(&view.entity_id())?;
    (active && owner == dock).then_some(view)
}
