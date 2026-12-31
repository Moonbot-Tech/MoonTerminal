//! Dock, detached and draft hosts of a placed row. Actions stay with the control's owner.

mod layout;
#[cfg(test)]
pub(crate) mod tests;

use gpui::{
    AnyWindowHandle, App, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled,
    Subscription, WeakEntity, Window, canvas, div, rgb,
};
use moon_core::config::presets::{
    ids::BlockKind,
    sections::bars::{BarId, Item},
};
use moon_ui::{DockArea, MoonPalette, Panel, PanelEvent, PanelState, Root};

use super::instance::{BlockCx, PanelSubscription, live};
use crate::{
    Backend,
    chrome::{
        controls::{ControlHost, RowControls, refresh},
        lite::{LiteBus, LiteControl, LiteHost, LiteView},
    },
    persistence::{dock_persist, panel_meta},
    problem_report::covers,
    shell::{
        Shell,
        editor::{drawing_lite, gate},
    },
    window::detached,
};

/// Do not let a stale request for one panel attach a popup to another instance.
pub(crate) fn accepts(host: &ControlHost<'_>, _attached: bool) -> bool {
    if !matches!(host.row, BarId::Panel(name) if name == host.host) {
        return false;
    }
    #[cfg(test)]
    tests::PAINTER.with(|last| last.set(Some((host.window.window_id(), _attached))));
    true
}

/// A panel gets popup coordinates from its own window, and trading context from its Shell.
#[derive(Clone, Copy)]
struct Host {
    source: AnyWindowHandle,
    owner: AnyWindowHandle,
}

impl Host {
    /// Block a stale face before either native window has had time to redraw.
    fn locked(self, b: &Backend) -> bool {
        gate::is_edited(b, self.owner)
            || (self.source != self.owner && gate::is_edited(b, self.source))
    }
}

/// One view per dock key. Neither a copied row nor a preview shares scrolling or focus.
pub(crate) struct ButtonsPanel {
    backend: Entity<Backend>,
    block: BlockCx,
    detached: bool,
    refresh: refresh::Refresh,
    focus: FocusHandle,
    scroll: ScrollHandle,
    host: Option<Host>,
    updates: Option<(EntityId, Subscription)>,
    lite: LiteHost,
}

impl ButtonsPanel {
    /// Resolve the group window at paint time because the dock can precede its registration.
    pub(crate) fn new(
        backend: Entity<Backend>,
        block: BlockCx,
        detached: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        if !block.is_preview() {
            refresh::Refresh::observe(
                &backend,
                cx,
                |this| (&this.block.group, &this.refresh),
                Self::tick,
            );
            cx.observe_global::<LiteBus>(|this, cx| {
                let Some(Host { owner, .. }) = this.host else {
                    return;
                };
                let backend = this.backend.clone();
                let keys = LiteHost::controls(
                    backend.read(cx),
                    &this.block.group,
                    &BarId::Panel(this.block.name.clone()),
                    Vec::new(),
                );
                LiteHost::on_bus(
                    this,
                    cx,
                    &backend,
                    |this| &this.block.group,
                    owner,
                    &keys,
                    |this| &mut this.lite,
                );
            })
            .until_release(cx);
            gate::on_begin_in(
                &backend,
                cx,
                |this: &Self| this.host.map(|host| host.owner),
                |this, _| {
                    this.updates = None;
                    this.refresh.clear();
                },
            );
        }
        Self {
            backend,
            block,
            detached,
            refresh: Default::default(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            host: None,
            updates: None,
            lite: LiteHost::default(),
        }
    }

    /// Reconcile presentation changes without replacing this generation's scroll position.
    pub(super) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        self.block = block;
        cx.notify();
    }

    /// Tab strings go straight to MoonUI. Never place a private label in an armed frame.
    fn caption(&self, cx: &App) -> SharedString {
        if covers::active() {
            return panel_meta::panel_title(&self.block.name);
        }
        panel_meta::instance_title(
            &self.block.name,
            self.block.settings_source(self.backend.read(cx)),
        )
    }

    /// A secondary dock has its own root. Never downcast it to the trading Shell or
    /// read the Shell entity during a render of its own dock.
    fn target(&self, window: &Window, cx: &App) -> Option<(Host, Entity<Shell>)> {
        let b = self.backend.read(cx);
        let source = window.window_handle();
        let group = &self.block.group;
        let owner = if self.detached {
            let key = (group.clone(), self.block.name.clone());
            if !detached::owns_panel(b, &key, source.window_id()) {
                return None;
            }
            *b.group_windows.get(group)?
        } else if let Some(host) = b.preset_windows.live.get(&source.window_id()) {
            if !host.current(b)
                || &host.binding.group != group
                || !host
                    .item
                    .window
                    .dock
                    .panel_names()
                    .contains(&self.block.name)
            {
                return None;
            }
            host.binding.owner
        } else {
            let root = window.root::<Root>().flatten()?;
            let view = root.read(cx).view().clone();
            return Some((
                Host {
                    source,
                    owner: source,
                },
                view.downcast::<Shell>().ok()?,
            ));
        };
        let view = owner.read(cx).ok()?.view().clone();
        Some((
            Host {
                source,
                owner: owner.into(),
            },
            view.downcast::<Shell>().ok()?,
        ))
    }

    /// Only a visible clock needs the group's idle tick. A shell pulse can also mean unrelated work.
    fn follow(&mut self, shell: Option<&Entity<Shell>>, cx: &mut Context<Self>) {
        if self.updates.as_ref().map(|(id, _)| *id) != shell.map(Entity::entity_id) {
            self.updates = shell.map(|shell| {
                (
                    shell.entity_id(),
                    cx.observe(shell, |this, _, cx| this.tick(cx)),
                )
            });
        }
    }

    /// Editor transitions must remove the input shield immediately, even in a quiet market.
    /// Trade selections also update at once. Ordinary quotes keep the shared clock.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host else { return };
        let b = self.backend.read(cx);
        let owner = host.owner;
        if host.locked(b) != self.refresh.painted.is_none()
            || (host.source != owner
                && (b.group_window_id(&self.block.group) != Some(owner.window_id())
                    || (!self.detached
                        && b.terminal_group(host.source.window_id())
                            != Some(self.block.group.as_str()))))
        {
            cx.notify();
            return;
        }
        if !self.refresh.ready(b.order_size_rev, Self::tick, cx) {
            return;
        }
        let Some(last) = &self.refresh.painted else {
            return;
        };
        let rows = self.backend.read(cx).bars(&self.block.group);
        let row = BarId::Panel(self.block.name.clone());
        let items = rows.row(&row);
        let unchanged = last.unchanged(
            items.is_empty(),
            self.placements(owner, &row, items),
            &self.backend,
            cx,
        );
        if !unchanged {
            cx.notify();
        }
    }

    /// Give the painter and its redraw check the same owner, instance, placement and count.
    fn placements<'a>(
        &'a self,
        owner: AnyWindowHandle,
        row: &'a BarId,
        items: &'a [Item],
    ) -> impl Iterator<Item = (&'a Item, ControlHost<'a>)> {
        items.iter().filter(|item| item.shown()).map(move |item| {
            (
                item,
                ControlHost {
                    window: owner,
                    group: &self.block.group,
                    row,
                    host: &self.block.name,
                    place: item.place().as_str(),
                    count: item.count(),
                    tab: None,
                },
            )
        })
    }

    /// Capture the visible faces and their selection revision, including in secondary hosts.
    fn controls(
        &mut self,
        target: Host,
        shell: &Entity<Shell>,
        blocked: bool,
        palette: MoonPalette,
        cx: &mut Context<Self>,
    ) -> Option<layout::Row> {
        let owner = target.owner;
        let row = BarId::Panel(self.block.name.clone());
        let view = if self.block.is_preview() {
            drawing_lite(owner, cx)
        } else {
            Some(LiteView::resolve(
                self.backend.read(cx),
                &self.block.group,
                owner,
                cx,
            ))
        };
        let items = view.as_ref().map(|view| view.row(&row)).unwrap_or_default();
        let mut clock = false;
        let mut controls = Vec::new();
        let mut edit = view
            .as_ref()
            .filter(|v| v.editor.is_some())
            .map(|v| (v.clone(), Vec::new()));
        let mut marks = view
            .as_ref()
            .filter(|v| !blocked && v.marking())
            .map(|v| (v.clone(), Vec::new()));
        let mut painted = refresh::Inputs::new(items.is_empty());
        let visitors = view.as_ref().map(RowControls::for_rows).unwrap_or_default();
        for (item, host) in self.placements(owner, &row, items) {
            let facts = if blocked {
                None
            } else {
                visitors.facts(item.key(), &host, &self.backend, cx)
            };
            let face = visitors.draw(
                item.key(),
                host,
                &self.backend,
                (target.source == owner).then_some(shell),
                palette,
                cx,
            );
            if !blocked {
                painted.record(item, facts, face.is_some());
            }
            if let Some(face) = face {
                if let Some((_, targets)) = &mut marks {
                    targets.push(LiteControl::from_key(item.key()));
                }
                clock |= item.key() == LiteControl::Clock.key();
                if let Some((_, ids)) = &mut edit {
                    ids.push(item.place().clone());
                }
                controls.push(face);
            }
        }
        self.refresh.record_paint(
            (!blocked).then_some(painted),
            self.backend.read(cx).order_size_rev,
        );
        self.follow((!blocked && clock).then_some(shell), cx);
        // A temporarily hidden row must not claim that its placements have been deleted.
        (edit.is_some() || items.is_empty() || !controls.is_empty()).then(|| {
            layout::Row::new(
                &self.block.name,
                controls,
                self.scroll.clone(),
                palette,
                marks,
            )
            .editing(edit)
        })
    }
}

impl EventEmitter<PanelEvent> for ButtonsPanel {}

impl Focusable for ButtonsPanel {
    /// The panel owns focus only while one of its visible controls does.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for ButtonsPanel {
    /// Copies receive their exact persistence key from the instance wrapper.
    fn panel_name(&self) -> &'static str {
        BlockKind::Buttons.panel_name()
    }

    /// Show the same caption in the active tab and the tab picker.
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(self.caption(cx))
    }

    /// The heading is presentation only, never a row identifier.
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.caption(cx)
    }

    /// A single row normally keeps the full height of its slot.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }

    /// The detachable host can resolve the same group and placement keys.
    fn detachable(&self, _: &App) -> bool {
        true
    }

    /// Publish the live tab through the same weak registry as its siblings.
    fn on_added_to(&mut self, dock: WeakEntity<DockArea>, _: &mut Window, cx: &mut Context<Self>) {
        live::attached(&self.block.name, &dock, cx);
    }

    /// A covered tab must not keep an editor focused or invalidate the dock on each clock tick.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        live::set_active(active, cx);
        if !active {
            self.updates = None;
            self.refresh.clear();
            self.host = None;
            if self.focus.contains_focused(window, cx) {
                window.blur();
            }
        }
        if self.refresh.gate.is_active() != active {
            self.refresh.gate.set_active(active);
            cx.notify();
        }
    }

    /// The row lives in the preset, independently of this window-local dock state.
    fn dump(&self, _: &App) -> PanelState {
        dock_persist::panel_state_with_group(self.panel_name(), &self.block.group)
    }
}

impl Render for ButtonsPanel {
    /// Measure this frame's slot before choosing faces. Live edits and draft previews block input.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let root = div()
            .relative()
            .size_full()
            .debug_selector(|| "button-panel-slot".into())
            .overflow_hidden()
            .bg(rgb(p.shell_high));
        if !self.refresh.gate.is_active() || self.block.preview_covered() {
            return root;
        }
        let Some((host, shell)) = self.target(window, cx) else {
            self.follow(None, cx);
            self.refresh.clear();
            self.host = None;
            return root;
        };
        self.host = Some(host);
        let preview = self.block.is_preview();
        let blocked = preview || host.locked(self.backend.read(cx));
        let Some(layout) = self.controls(host, &shell, blocked, p, cx) else {
            return root;
        };
        // A distinct element scope retires live popup state on entry into the editor.
        let mut content = div()
            .id(if blocked {
                "button-panel-preview"
            } else {
                "button-panel-live"
            })
            .relative()
            .size_full()
            .child(
                canvas(
                    move |frame, window, cx| {
                        let mut element = layout.fit(frame.size, window, cx);
                        element.prepaint_as_root(frame.origin, frame.size.into(), window, cx);
                        element
                    },
                    |_, mut element, window, cx| element.paint(window, cx),
                )
                .absolute()
                .size_full(),
            );
        if blocked {
            content = content.child(div().absolute().inset_0().occlude());
        } else {
            content = content.track_focus(&self.focus);
        }
        root.child(content)
    }
}
