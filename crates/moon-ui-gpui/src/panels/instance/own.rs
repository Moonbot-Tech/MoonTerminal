//! Dock and detached lifetime for one linked tile or button. A scene instance has an
//! immutable snapshot and cannot register a trading control.

pub(crate) mod caption;
pub(crate) mod slots;
#[cfg(test)]
mod tests;

use gpui::*;
use moon_core::config::presets::{
    ids::BlockKind,
    library::{OwnBlock, Tile},
};
use moon_ui::{DockArea, MoonPalette, Panel, PanelEvent, PanelState};

use super::{BlockCx, PanelSubscription, live};
use crate::{
    Backend,
    chart_tabs::active::ActiveChartChanged,
    panels::{own_button_block, tile},
    persistence::{dock_persist, panel_meta},
    problem_report::covers,
    shell::own_button::ButtonState,
};

/// The dock, scene and overflow menu use the same caption and live target.
pub(crate) fn label(block: &OwnBlock, group: &str, b: &Backend) -> String {
    match block {
        OwnBlock::Tile(tile) => tile::labels::title(tile),
        OwnBlock::Button(button) => ButtonState::resolve(button, group, b).text(),
    }
}

/// The only persistent state in the panel is its address. Definitions belong to the library.
pub(crate) struct OwnPanel {
    backend: Entity<Backend>,
    block: BlockCx,
    kind: BlockKind,
    focus: FocusHandle,
    input: own_button_block::Input,
    active: bool,
    last_button: Option<ButtonState>,
    last_tile: Option<Tile>,
    library: std::sync::Weak<moon_core::config::presets::library::Library>,
}

impl OwnPanel {
    /// The first instance has the same lifecycle and link rules as a named copy.
    pub(crate) fn first(
        backend: &Entity<Backend>,
        group: &str,
        kind: BlockKind,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self::new(backend.clone(), BlockCx::first(kind, group), kind, cx))
    }

    /// The initial active state also covers detached panels, which have no owning strip.
    pub(crate) fn new(
        backend: Entity<Backend>,
        block: BlockCx,
        kind: BlockKind,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = !block.preview_covered();
        if kind == BlockKind::Button && !block.is_preview() {
            let id = cx.entity_id();
            slots::set(id, &block, active, cx);
            cx.on_release(move |this, app| slots::set(id, &this.block, false, app))
                .detach();
            // A mark can move between two fixed charts without a backend-wide notification.
            cx.subscribe(&backend, |this, backend, event: &ActiveChartChanged, cx| {
                let b = backend.read(cx);
                if event.0 == this.block.group && this.button_changed(b) {
                    cx.notify();
                }
            })
            .until_release(cx);
        }
        // Every backend notification can change the addressed order, panic toggle, connection
        // or action availability. Compare the full capability too, even with an unchanged label.
        cx.observe(&backend, |this, backend, cx| {
            let b = backend.read(cx);
            let next = std::sync::Arc::downgrade(&b.presets.library);
            if this.kind == BlockKind::Button {
                if !this.button_changed(b) && this.library.ptr_eq(&next) {
                    return;
                }
                this.library = next;
            } else {
                // The tile reader compares the data on its shared clock. Here only a
                // definition replacement can change what that reader should be showing.
                if this.library.ptr_eq(&next) {
                    return;
                }
                this.library = next;
                let tile = match this.block.own(b) {
                    Some(OwnBlock::Tile(tile)) => Some(tile),
                    _ => None,
                };
                if this.last_tile.as_ref() == tile {
                    return;
                }
            }
            cx.notify();
        })
        .until_release(cx);
        if kind == BlockKind::Button {
            cx.observe(&backend.read(cx).workspace_revision(), |_, _, cx| {
                cx.notify();
            })
            .until_release(cx);
        }
        let focus = cx.focus_handle();
        Self {
            library: std::sync::Arc::downgrade(&backend.read(cx).presets.library),
            backend,
            block,
            kind,
            input: own_button_block::Input::new(focus.clone(), cx),
            focus,
            active,
            last_button: None,
            last_tile: None,
        }
    }

    /// Covered faces have no render pass to update their snapshot. Only a change of
    /// caption, command or reach needs to wake the strip, never a change of price or size.
    fn button_changed(&mut self, b: &Backend) -> bool {
        let next = self.button_state(b);
        if self.active {
            return self.last_button != next;
        }
        let changed = match (&self.last_button, &next) {
            (Some(old), Some(new)) => {
                old.caption != new.caption || old.command != new.command || old.reach != new.reach
            }
            _ => self.last_button.is_some() != next.is_some(),
        };
        self.last_button = next;
        changed
    }

    /// Compare the complete command address even when two panes show the same coin.
    fn button_state(&self, b: &Backend) -> Option<ButtonState> {
        match self.block.own(b) {
            Some(OwnBlock::Button(button)) => Some(ButtonState::at(
                button,
                &self.block.group,
                &self.block.name,
                b,
            )),
            _ => None,
        }
    }

    /// Rebind in place. The pending report read is reused only for an equal selection.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        self.input.cancel();
        self.block = block;
        self.last_button = None;
        self.last_tile = None;
        cx.notify();
    }

    /// MoonUI draws tab and overflow strings outside the panel's redaction element.
    fn label(&self, cx: &App) -> SharedString {
        let b = self.backend.read(cx);
        if !covers::active()
            && let Some(block) = self.block.own(b)
        {
            return label(block, &self.block.group, b).into();
        }
        panel_meta::panel_title(&self.block.name)
    }
}

impl EventEmitter<PanelEvent> for OwnPanel {}

impl Focusable for OwnPanel {
    /// A dock target can take keyboard focus even when its button is disabled.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for OwnPanel {
    /// The wrapper retains the full placement key of a copy.
    fn panel_name(&self) -> &'static str {
        self.kind.panel_name()
    }

    /// A user-defined caption is the useful name in a shared strip.
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(self.label(cx))
    }

    /// Match the strip even for an item outside its visible range.
    fn overflow_label(&self, cx: &App) -> Option<SharedString> {
        Some(self.label(cx))
    }

    /// A lone own block defaults to no header.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }

    /// A detached window also gets a safe title during a capture.
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.label(cx)
    }

    /// Closing a place never changes its definition.
    fn closable(&self, _: &App) -> bool {
        true
    }

    /// The independent host uses the owner's group for data and commands.
    fn detachable(&self, _: &App) -> bool {
        true
    }

    /// The live view registry needs no reference to the editor.
    fn on_added_to(&mut self, dock: WeakEntity<DockArea>, _: &mut Window, cx: &mut Context<Self>) {
        live::attached(&self.block.name, &dock, cx);
    }

    /// Hidden panels are parked, so dropping the entity is not a sufficient lifecycle hook.
    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_active(false, window, cx);
    }

    /// Retire the hit target when a button moves behind another tab. The slot stays placed.
    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        live::set_active(active, cx);
        if self.active != active {
            self.active = active;
            if self.kind == BlockKind::Button {
                self.input.cancel();
                slots::set(cx.entity_id(), &self.block, active, cx);
            }
            cx.notify();
        }
    }

    /// No label or trading action travels in the dock dump.
    fn dump(&self, _: &App) -> PanelState {
        dock_persist::panel_state_with_group(self.panel_name(), &self.block.group)
    }
}

impl Render for OwnPanel {
    /// A missing definition is inert while a guarded workspace waits for reconciliation.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let b = self.backend.read(cx);
        let id = self.block.element_id("own-panel");
        let body = match self.block.own(b) {
            Some(OwnBlock::Tile(tile)) => {
                self.last_tile = Some(tile.clone());
                tile::Face {
                    id,
                    backend: self.backend.clone(),
                    group: self.block.group.clone(),
                    tile: tile.clone(),
                    card: None,
                }
                .into_any_element()
            }
            Some(OwnBlock::Button(button)) => {
                let state = ButtonState::at(button, &self.block.group, &self.block.name, b);
                self.last_button = Some(state.clone());
                let target = (!self.block.is_preview() && self.active)
                    .then(|| b.block(&self.block.group, &self.block.name)?.library_id())
                    .flatten()
                    .map(|link| own_button_block::Target {
                        backend: self.backend.clone(),
                        placement: own_button_block::Placement::Panel {
                            block: self.block.clone(),
                            panel: cx.entity_id(),
                        },
                        link,
                        input: self.input.clone(),
                    });
                own_button_block::face(id, button, state, target, cx)
            }
            None => {
                self.last_button = None;
                self.last_tile = None;
                div()
                    .id("own-unavailable")
                    .debug_selector(|| "own-unavailable".into())
                    .size_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::design::t_caption(cx))
                    .text_color(rgb(MoonPalette::active(cx).text_muted))
                    .tooltip(crate::panels::common::text_tooltip(
                        rust_i18n::t!("editor.own_unavailable").to_string(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .truncate()
                            .child(rust_i18n::t!("editor.own_unavailable").to_string()),
                    )
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .overflow_hidden()
            .debug_selector(|| format!("own-block-{}", self.block.name))
            .track_focus(&self.focus)
            .child(body)
    }
}
