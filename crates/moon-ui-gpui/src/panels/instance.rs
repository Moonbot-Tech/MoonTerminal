//! Type-erased dock identity for additional copies of a panel.

use std::rc::Rc;

use crate::persistence::twin_label;
use gpui::{AnyElement, App, SharedString, WeakEntity, Window};
use moon_core::config::presets::ids::{BlockKind, is_copy};
use moon_ui::{DockArea, MoonBackgroundPolicy, PanelState, PanelView};

/// An instance stays in its group when it leaves the dock.
#[derive(Clone, Debug)]
pub(crate) struct BlockCx {
    pub name: String,
    pub group: String,
}

impl BlockCx {
    /// Preserve the original storage identity for the first instance.
    pub(crate) fn first(kind: BlockKind, group: &str) -> Self {
        Self {
            name: kind.panel_name().into(),
            group: group.into(),
        }
    }

    /// Keep the context suffix last so the existing table store can recover the base.
    pub(crate) fn table_id(&self, base: &str, detached: bool) -> String {
        use crate::persistence::table_persist::ctx_id;
        if is_copy(&self.name) {
            ctx_id(&format!("{base}:{}", self.name), detached)
        } else {
            ctx_id(base, detached)
        }
    }
}

/// A copy has a distinct docking identity but retains the original panel's lifecycle.
pub(crate) struct InstancePanel {
    cx: BlockCx,
    inner: Rc<dyn PanelView>,
}

impl InstancePanel {
    /// Pass bare panels through unchanged, including their original Rc identity.
    pub(crate) fn wrap(cx: BlockCx, inner: Rc<dyn PanelView>) -> Rc<dyn PanelView> {
        if is_copy(&cx.name) {
            Rc::new(Self { cx, inner })
        } else {
            inner
        }
    }
}

impl PanelView for InstancePanel {
    /// Use the instance identity for all dock operations.
    fn panel_name(&self, _cx: &App) -> SharedString {
        self.cx.name.clone().into()
    }

    /// Distinguish twins in one strip without changing the persistent name.
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        twin_label::title(&self.cx.group, &self.cx.name, cx).or_else(|| self.inner.tab_name(cx))
    }

    /// Keep a twin identifiable in the overflow menu too.
    fn overflow_label(&self, cx: &App) -> Option<SharedString> {
        twin_label::title(&self.cx.group, &self.cx.name, cx)
            .or_else(|| self.inner.overflow_label(cx))
    }

    /// Match the visible strip while preserving custom titles for untwinned panels.
    fn title(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        use gpui::IntoElement;
        if let Some(title) = twin_label::title(&self.cx.group, &self.cx.name, cx) {
            return title.into_any_element();
        }
        self.inner.title(window, cx)
    }

    /// Delegate title suffix to the underlying view.
    fn title_suffix(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.inner.title_suffix(window, cx)
    }

    /// Delegate render panel to the underlying view.
    fn render_panel(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        self.inner.render_panel(window, cx)
    }

    /// Keep panel metadata and replace only the serialized dock key.
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = self.inner.dump(cx);
        state.panel_name.clone_from(&self.cx.name);
        state
    }

    /// Delegate background policy to the underlying view.
    fn background_policy(&self, cx: &App) -> MoonBackgroundPolicy {
        self.inner.background_policy(cx)
    }

    /// Delegate closable to the underlying view.
    fn closable(&self, cx: &App) -> bool {
        self.inner.closable(cx)
    }

    /// Delegate zoomable to the underlying view.
    fn zoomable(&self, cx: &App) -> bool {
        self.inner.zoomable(cx)
    }

    /// Delegate detachable to the underlying view.
    fn detachable(&self, cx: &App) -> bool {
        self.inner.detachable(cx)
    }

    /// Delegate show dock header to the underlying view.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.inner.show_dock_header(cx)
    }

    /// Delegate visible to the underlying view.
    fn visible(&self, cx: &App) -> bool {
        self.inner.visible(cx)
    }

    /// Delegate set active to the underlying view.
    fn set_active(&self, active: bool, window: &mut Window, cx: &mut App) {
        self.inner.set_active(active, window, cx)
    }

    /// Delegate set zoomed to the underlying view.
    fn set_zoomed(&self, zoomed: bool, window: &mut Window, cx: &mut App) {
        self.inner.set_zoomed(zoomed, window, cx)
    }

    /// Pass dock attachment to the underlying view.
    fn on_added_to(&self, dock_area: WeakEntity<DockArea>, window: &mut Window, cx: &mut App) {
        self.inner.on_added_to(dock_area, window, cx)
    }

    /// Detach the underlying view from the dock.
    fn on_removed(&self, window: &mut Window, cx: &mut App) {
        self.inner.on_removed(window, cx)
    }

    /// Delegate toolbar buttons to the underlying view.
    fn toolbar_buttons(&self, window: &mut Window, cx: &mut App) -> Option<Vec<AnyElement>> {
        self.inner.toolbar_buttons(window, cx)
    }
}

#[cfg(test)]
mod tests;
