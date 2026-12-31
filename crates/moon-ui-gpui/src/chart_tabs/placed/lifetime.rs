//! The lifetime of one painted trigger. Neither the chart nor a deferred menu owns the mount.
//! Covering the tab or dropping a folded list releases that mount and settles its inline editor.

use std::cell::{Cell, RefCell};

use gpui::*;
use moon_core::config::ChartBucket;
use moon_ui::{MoonInput, MoonInputState};
use rust_i18n::t;

use super::{CoinPopupHost, Face, GraphicsPopupHost, LiteControl, Trigger};
use crate::{
    chart_tabs::{
        common::{CoinSearch, LayoutPopupHost},
        popup_slot::ChartPopup,
    },
    chrome::controls::{PopupAnchor, chart_target},
    controls::coin_search::{self, FieldSpot},
    design,
    panels::instance::PanelSubscription as _,
    shell::editor::gate,
};

/// GPUI holds this entity only across consecutive frames of the same element id path.
struct Mount {
    anchor: RefCell<PopupAnchor>,
    painted: Cell<Option<Bounds<Pixels>>>,
    spot: FieldSpot,
    input: Option<Entity<MoonInputState>>,
    /// A focused search may outlive its list. Only that copy keeps the original strip.
    focused: bool,
}

/// A delayed callback must still belong to the same button, window, strip and exact stack.
#[derive(Clone)]
pub(in crate::chart_tabs) struct Placement {
    mount: WeakEntity<Mount>,
    /// The group that owns the data and the edit lock can be in another OS window.
    target_window: AnyWindowHandle,
    /// A menu and its keyboard focus stay with the mounted button.
    surface: AnyWindowHandle,
    key: (u32, ChartBucket),
    foreign: Option<String>,
}

impl Placement {
    /// Dock coverage precedes the removal of its view from the frame. Settle the old tab while
    /// its address is still available, even when the button itself lives in a different row.
    pub(in crate::chart_tabs) fn cover<H: GraphicsPopupHost + CoinPopupHost>(
        host: &mut H,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        if let Some(place) = host.placement() {
            let same = place.key == host.spec_key();
            retire(host, same, window, cx);
        }
    }

    /// Scope uncontrolled child menus to this tab, including a new incarnation of the same key.
    pub(super) fn id(&self) -> EntityId {
        self.mount.entity_id()
    }

    /// Distinguish copies in the placement path and successive owners within that path.
    pub(super) fn mount<H: GraphicsPopupHost + CoinPopupHost>(
        trigger: &Trigger,
        owner: &Entity<H>,
        key: &(u32, ChartBucket),
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let surface = window.window_handle();
        let target_window = trigger.target_window;
        let id = SharedString::from(format!(
            "{}:{:?}:{}:{key:?}",
            trigger.anchor.key,
            trigger.face,
            owner.entity_id()
        ));
        let mounted = window.use_keyed_state(id, cx, |window, cx| {
            let weak = owner.downgrade();
            let id = cx.entity_id();
            if owner.entity_id() != window.current_view() {
                cx.observe(owner, |_, _, cx| cx.notify()).until_release(cx);
            }
            cx.on_release(move |_: &mut Mount, app| {
                app.defer(move |app| {
                    let Some(owner) = weak.upgrade() else { return };
                    if owner
                        .read(app)
                        .placement()
                        .is_none_or(|place| place.mount.entity_id() != id)
                    {
                        return;
                    }
                    let valid = owner
                        .read(app)
                        .placement()
                        .is_some_and(|place| place.still_target(&owner, app));
                    let settle = |_: AnyView, window: &mut Window, cx: &mut App| {
                        owner.update(cx, |host, cx| retire(host, valid, window, cx));
                    };
                    // A detached panel may already be gone. The chart still needs to
                    // release its slot even when there is no remaining input to blur.
                    if surface.update(app, settle).is_err() && surface != target_window {
                        let _ = target_window.update(app, settle);
                    }
                });
            })
            .detach();
            let input =
                matches!(trigger.face, Face::Control(LiteControl::ChartCoinSearch)).then(|| {
                    owner.update(cx, |host, cx| {
                        if trigger.primary_search {
                            host.coin_search().original.clone()
                        } else {
                            CoinSearch::new(window, cx).input
                        }
                    })
                });
            Mount {
                focused: false,
                anchor: RefCell::new(trigger.anchor.clone()),
                painted: Cell::new(None),
                spot: FieldSpot::default(),
                input,
            }
        });
        // A foreign row may lay out before the owner that paints the floating list. Its
        // new anchor is still empty here, so retain the last actual paint across that boundary.
        let state = mounted.read(cx);
        if let Some(bounds) = state.anchor.replace(trigger.anchor.clone()).bounds.get() {
            state.painted.set(Some(bounds));
        }
        // The field can own the keyboard even if the input emitted no Focus event.
        // On blur, invalidate the visiting row once so it can take the most recent rest.
        if trigger.foreign.is_some()
            && let Some(field) = &state.input
        {
            let focused = field.read(cx).focus_handle(cx).is_focused(window);
            if state.focused != focused {
                mounted.update(cx, |state, cx| {
                    state.focused = focused;
                    if !focused {
                        cx.notify();
                    }
                });
            }
        }
        Self {
            mount: mounted.downgrade(),
            target_window,
            surface,
            key: key.clone(),
            foreign: trigger.foreign.clone(),
        }
    }

    /// Only the painting window can use this placement's window-local coordinates.
    pub(in crate::chart_tabs) fn paints_in(&self, window: &Window) -> bool {
        self.surface == window.window_handle()
    }

    /// A pointer rest is a default for an idle button. An open editor owns its original
    /// address until it has closed or its actual tab or placement is gone.
    fn engaged(&self, host: &impl LayoutPopupHost, cx: &App) -> bool {
        host.placement().is_some_and(|p| p.id() == self.id())
            && (host.popup_slot().current().is_some()
                || self.mount.upgrade().is_some_and(|m| m.read(cx).focused))
    }

    /// The placement key includes the window, row instance and copy. Its siblings stay free
    /// to follow a different strip, even if they display the same kind of control.
    pub(in crate::chart_tabs) fn held_key(
        &self,
        host: &impl LayoutPopupHost,
        cx: &App,
    ) -> Option<SharedString> {
        if !self.remote() || self.key != host.spec_key() || !self.engaged(host, cx) {
            return None;
        }
        let mount = self.mount.upgrade()?;
        Some(mount.read(cx).anchor.borrow().key.clone())
    }

    /// Check before leasing the host. The live target lookup reads all strips in the window.
    pub(in crate::chart_tabs) fn accepts<H: LayoutPopupHost>(
        &self,
        owner: &Entity<H>,
        cx: &App,
    ) -> bool {
        self.mount.upgrade().is_some() && self.still_target(owner, cx)
    }

    /// Settlement after unmount can still address the old stack but must never edit its successor.
    fn still_target<H: LayoutPopupHost>(&self, owner: &Entity<H>, cx: &App) -> bool {
        let host = owner.read(cx);
        if self.key != host.spec_key() {
            return false;
        }
        let b = host.backend().read(cx);
        if gate::is_edited(b, self.target_window) {
            return false;
        }
        let Some(expected) = &self.foreign else {
            return true;
        };
        let group = host.spec_group();
        if b.group_window_id(group) != Some(self.target_window.window_id()) {
            return false;
        }
        if self.engaged(host, cx) {
            return crate::chart_tabs::active::strips(b, group, cx)
                .any(|(_, name, strip)| name == expected && strip.id() == owner.entity_id());
        }
        chart_target(b, group, self.target_window, cx).is_some_and(|target| {
            target.tab == self.key
                && target.host == *expected
                && target.strip.id() == owner.entity_id()
        })
    }

    /// A remote button survives hiding the native strip.
    pub(in crate::chart_tabs) fn remote(&self) -> bool {
        self.foreign.is_some()
    }

    /// When a popup has a real trigger no sibling can display its content.
    pub(in crate::chart_tabs) fn owns(&self, host: &impl LayoutPopupHost) -> bool {
        host.placement()
            .is_none_or(|other| other.mount.entity_id() == self.mount.entity_id())
    }

    /// Accept a close only from the copy that last opened. A stale report cannot dismiss its twin.
    pub(in crate::chart_tabs) fn report<H: LayoutPopupHost>(
        &self,
        view: &Entity<H>,
        open: bool,
        app: &mut App,
        change: impl FnOnce(&mut H, &mut Context<H>),
    ) {
        if !self.accepts(view, app) || (!open && !self.owns(view.read(app))) {
            return;
        }
        view.update(app, |host, cx| {
            change(host, cx);
            if open {
                host.set_placement(Some(self.clone()));
            }
        });
    }

    /// Use the same probe for the field and the overlaid list, including repeats inside More.
    pub(in crate::chart_tabs) fn spot(&self, cx: &App) -> Option<FieldSpot> {
        Some(self.mount.upgrade()?.read(cx).spot.clone())
    }

    /// The row may have moved since its last layout. Never infer the anchor from the chart width.
    pub(in crate::chart_tabs) fn bounds(&self, cx: &App) -> Option<Bounds<Pixels>> {
        let mount = self.mount.upgrade()?;
        let state = mount.read(cx);
        state.anchor.borrow().bounds.get().or(state.painted.get())
    }

    /// Reopen on a press even if the field was already focused. Each repeat owns its own input.
    pub(super) fn field<H: CoinPopupHost>(
        &self,
        host: &mut H,
        id: &'static str,
        cx: &mut Context<H>,
    ) -> AnyElement {
        let Some(mount) = self.mount.upgrade() else {
            return div().into_any_element();
        };
        let Some(input) = mount.read(cx).input.clone() else {
            return div().into_any_element();
        };
        if host.placement().is_none()
            && host.coin_field() == &input
            && (host.popup_shows(ChartPopup::Coin)
                || (host.popup_slot().current().is_none() && mount.read(cx).focused))
        {
            host.set_placement(Some(self.clone()));
        }
        let place = self.clone();
        let view = cx.entity();
        let pressed = input.clone();
        let spot = mount.read(cx).spot.clone();
        div()
            .relative()
            .w(design::font_w_px(cx, 80.))
            .on_mouse_down(MouseButton::Left, move |_, _, app| {
                place.report(&view, true, app, |host, cx| {
                    host.coin_search_mut().input = pressed.clone();
                    host.open_coin_popup(cx);
                    cx.stop_propagation();
                });
            })
            .child(crate::problem_report::covers::covered_input(
                &input,
                MoonInput::new(id)
                    .state(&input)
                    .placeholder(t!("chart.coin.search").to_string())
                    .cleanable(true)
                    .size(design::INPUT_SIZE),
            ))
            .child(spot.probe())
            .into_any_element()
    }
}

/// A dialog that steps its popup aside must confirm both the destination and the trigger
/// before resuming the popup or committing an asynchronous result.
#[derive(Clone)]
pub(in crate::chart_tabs) struct Pending {
    pub(in crate::chart_tabs) key: (u32, ChartBucket),
    place: Option<Placement>,
}

impl Pending {
    /// Capture while the controller is leased, without reading the owner through its entity.
    pub(in crate::chart_tabs) fn new(host: &impl LayoutPopupHost) -> Self {
        Self {
            key: host.spec_key(),
            place: host.placement().cloned(),
        }
    }

    /// Resolve outside the host update, while the pane lookup can read the entire group.
    pub(in crate::chart_tabs) fn accepts<H: LayoutPopupHost>(
        &self,
        owner: &Entity<H>,
        cx: &App,
    ) -> bool {
        let host = owner.read(cx);
        host.spec_key() == self.key
            && self
                .place
                .as_ref()
                .is_none_or(|place| place.owns(host) && place.accepts(owner, cx))
    }
}

/// A covered or folded editor commits only while it can still address the stack it showed.
/// A tab change outside the ordinary switch path must never commit old text into the new stack.
fn retire<H: GraphicsPopupHost + CoinPopupHost>(
    host: &mut H,
    same: bool,
    window: &mut Window,
    cx: &mut Context<H>,
) {
    host.set_placement(None);
    if let Some(popup) = host.popup_slot().current() {
        match popup {
            ChartPopup::Layout if same => host.close_layout_popup(window, cx),
            ChartPopup::Graphics if same => host.close_graphics_popup(window, cx),
            _ => {
                host.popup_slot_mut().hide(popup);
                host.apply_press_mut().open = false;
                host.release_layout_field_focus(window, cx);
                crate::hotkeys::release_field_focus(host.book_width_input(), window, cx);
            }
        }
    }
    coin_search::release_focus(host.coin_field(), window, cx);
    let search = host.coin_search_mut();
    search.input = search.original.clone();
    cx.notify();
}
