//! Type-erased dock identity for additional copies of a panel.

use std::{cell::Cell, rc::Rc};

pub(crate) mod live;
pub(crate) mod own;
pub(crate) mod twin_label;
use gpui::{AnyElement, App, SharedString, WeakEntity, Window};
use moon_core::config::presets::ids::{BlockKind, is_copy, kind_of};
use moon_core::config::presets::library::OwnBlock;
use moon_core::config::presets::sections::blocks::BlockEntry;
use moon_ui::{DockArea, MoonBackgroundPolicy, PanelState, PanelView};

/// A feed outlives its panels. A detached weak callback otherwise remains on the feed until
/// its next event, which may never come for a particular workspace or column change.
pub(crate) trait PanelSubscription {
    /// Cancel with the receiving panel, even when the feed is silent.
    fn until_release<T: 'static>(self, cx: &gpui::Context<T>);
}

impl PanelSubscription for gpui::Subscription {
    /// Let GPUI release the observer at the same boundary as its view.
    fn until_release<T: 'static>(self, cx: &gpui::Context<T>) {
        #[cfg(test)]
        let owned = tests::track(self);
        #[cfg(not(test))]
        let owned = self;
        cx.on_release(move |_, _| drop(owned)).detach();
    }
}

/// A scene cancels its own timers on cover or release. Live timers keep their existing
/// detached lifetime and stop when their weak panel handle no longer upgrades.
pub(crate) fn keep_preview_task(preview: bool, task: gpui::Task<()>) -> Option<gpui::Task<()>> {
    if preview {
        Some(task)
    } else {
        task.detach();
        None
    }
}

/// A scene owns the settings and activity of one generation, including covered tabs.
#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub entry: Rc<BlockEntry>,
    pub own: Option<Rc<OwnBlock>>,
    pub visible: Rc<Cell<bool>>,
}

/// A live block resolves against the group. A scene copy reads only its editor's snapshot.
#[derive(Clone, Debug)]
pub(crate) struct BlockCx {
    pub name: String,
    pub group: String,
    /// Even an empty entry masks the live journal when a name has been reused.
    pub preview: Option<Snapshot>,
}

/// A group always has tabs. A lone block follows the same policy in the scene and in its dock.
pub(crate) fn editor_header(name: &str, bare: bool, choice: Option<bool>) -> bool {
    match kind_of(name) {
        Some(BlockKind::Chart | BlockKind::DetectsStrip) => false,
        Some(BlockKind::Buttons) => choice.unwrap_or(false),
        kind => choice.unwrap_or(
            !bare
                && !matches!(
                    kind,
                    Some(BlockKind::BtcMini | BlockKind::Tile | BlockKind::Button)
                ),
        ),
    }
}

/// Ignore saved block preferences in a legacy dock, including the mini chart's old title.
pub(crate) fn live_header(b: &crate::Backend, group: &str, name: &str) -> bool {
    if b.editor_chart_layout(group) {
        editor_header(
            name,
            false,
            b.block(group, name).and_then(|entry| entry.header),
        )
    } else {
        kind_of(name) != Some(BlockKind::DetectsStrip)
    }
}

impl BlockCx {
    /// Resolve a live link at use time. A draft can mask a live definition by deleting it.
    pub(crate) fn own<'a>(&'a self, b: &'a crate::Backend) -> Option<&'a OwnBlock> {
        let expected = kind_of(&self.name)?;
        let own = if let Some(snapshot) = &self.preview {
            snapshot.own.as_deref()?
        } else {
            if !b.editor_chart_layout(&self.group) {
                return None;
            }
            b.presets
                .library
                .get(b.block(&self.group, &self.name)?.library_id()?)?
        };
        (own.kind() == expected).then_some(own)
    }

    /// A title-only entry is meaningful even without table or chart settings.
    pub(crate) fn dock_header(&self, b: &crate::Backend) -> bool {
        if let Some(snapshot) = &self.preview {
            editor_header(&self.name, false, snapshot.entry.header)
        } else {
            live_header(b, &self.group, &self.name)
        }
    }

    /// Preserve the original storage identity for the first instance.
    pub(crate) fn first(kind: BlockKind, group: &str) -> Self {
        Self {
            name: kind.panel_name().into(),
            group: group.into(),
            preview: None,
        }
    }

    /// The scene can refresh a panel, but a panel cannot write back into the draft.
    pub(crate) fn is_preview(&self) -> bool {
        self.preview.is_some()
    }

    /// Covered readers can defer work even before the first dock activation callback.
    pub(crate) fn preview_covered(&self) -> bool {
        self.preview.as_ref().is_some_and(|s| !s.visible.get())
    }

    /// Never fall through to a same-named live block on an empty draft entry.
    pub(crate) fn settings_source<'a>(&'a self, b: &'a crate::Backend) -> Option<&'a BlockEntry> {
        self.preview
            .as_ref()
            .map(|s| s.entry.as_ref())
            .or_else(|| b.block(&self.group, &self.name))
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

#[cfg(test)]
pub(crate) use tests::subscriptions;
