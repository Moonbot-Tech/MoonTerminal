//! Where the pointer rests on this panel at the moment a trading key is pressed.
//!
//! Nothing here is remembered between frames: a key asks the painted frame itself. A panel that
//! is hidden, closed or covered has no hitbox under the pointer, so an old hover cannot aim an
//! order.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::*;
use moon_core::config::{HotkeysConfig, Placement};
use rust_i18n::t;

use super::adapter::RowBinding;
use super::{ExchangeBooksPanel, view};
use crate::Backend;
use crate::hotkeys::HotkeyAction;

/// One painted area. A frame that no longer draws it leaves its hitbox out of the hit test.
#[derive(Clone, Default)]
pub(super) struct Spot(Rc<RefCell<Option<(AnyWindowHandle, Hitbox)>>>);

impl Spot {
    /// Register the box of the current prepaint.
    pub(super) fn set(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        *self.0.borrow_mut() = Some((window.window_handle(), hitbox));
    }

    /// An unpainted child that covers its parent.
    pub(super) fn mark(&self) -> Canvas<()> {
        self.mark_around(px(0.))
    }

    /// The same with a frame that belongs to the parent's own chrome.
    pub(super) fn mark_around(&self, frame: Pixels) -> Canvas<()> {
        let spot = self.clone();
        canvas(
            move |bounds, window, _| spot.set(bounds, window),
            |_, _, _, _| (),
        )
        .absolute()
        .inset(-frame)
    }

    /// Cover the whole dock slot from one of the panel's own header items. The dock draws the rest
    /// of the header and clips everything it draws to the slot, so the clip is the slot's box. On
    /// the root of a window the clip is the window.
    pub(super) fn mark_slot(&self) -> Canvas<()> {
        let spot = self.clone();
        canvas(
            move |_, window, _| spot.set(window.content_mask().bounds, window),
            |_, _, _, _| (),
        )
        .absolute()
        .size_0()
    }

    /// A panel leaving its window takes no key before it is drawn again.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().take();
    }

    /// Use the actual panel rectangle even when the book has no rows to scroll.
    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        self.0
            .borrow()
            .as_ref()
            .map(|(_, hit)| hit.bounds)
            .unwrap_or_default()
    }

    /// The window that drew this area last.
    pub(super) fn window(&self) -> Option<AnyWindowHandle> {
        self.0.borrow().as_ref().map(|(window, _)| *window)
    }

    /// Whether the pointer is on this area with nothing over it. `Hitbox::is_hovered` answers
    /// `false` for every key press, so the scroll test stands in. It also looks through a cover
    /// made with `block_mouse_except_scroll`: whatever is drawn over the books must use `occlude`.
    pub(super) fn hit(&self, window: &Window) -> bool {
        self.0.borrow().as_ref().is_some_and(|(owner, hitbox)| {
            *owner == window.window_handle() && hitbox.should_handle_scroll(window)
        })
    }
}

/// Everything the panel draws outside its core picker.
#[derive(Clone, Default)]
pub(super) struct Areas {
    /// Keep a fixed row's refusal even if the preset changed before the next paint.
    pub(super) fixed: bool,
    pub(super) body: Spot,
    /// The dock slot or the panel's own window, header or title included.
    pub(super) slot: Spot,
    pub(super) chooser: Spot,
}

impl Areas {
    /// The panel's header and its exchange menu.
    fn chrome_hit(&self, window: &Window) -> bool {
        self.slot.hit(window) || self.chooser.hit(window)
    }
}

/// Resolve a window position and scale to the row a click there would press.
type RowAt = Box<dyn Fn(Point<Pixels>, f32) -> Option<RowBinding>>;

/// The rows of every drawn book, replaced by each render.
#[derive(Clone, Default)]
pub(super) struct Rows(Rc<RefCell<Vec<RowAt>>>);

impl Rows {
    /// A render starts without the books of the previous one.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// Add one drawn book.
    pub(super) fn push(&self, row: impl Fn(Point<Pixels>, f32) -> Option<RowBinding> + 'static) {
        self.0.borrow_mut().push(Box::new(row));
    }

    /// The row under `position`, or `None` where a click would press none.
    pub(super) fn at(&self, position: Point<Pixels>, scale: f32) -> Option<RowBinding> {
        self.0.borrow().iter().find_map(|row| row(position, scale))
    }
}

/// What a key pressed over the panel acts on.
enum Aim {
    Row(RowBinding, (f32, f32)),
    /// No order can go from here, for the stated reason.
    Nowhere(String),
}

/// Whether the platform reports the pointer over this window. The position a window keeps after
/// the pointer has left it is not a hover.
#[cfg(not(test))]
fn pointer_in(window: &Window) -> bool {
    window.is_window_hovered()
}

/// The headless platform never reports a hover, so a test names the window itself.
#[cfg(test)]
fn pointer_in(window: &Window) -> bool {
    HOVERED.get() == Some(window.window_handle().window_id())
}

#[cfg(test)]
pub(super) use crate::test_support::HOVERED;

impl ExchangeBooksPanel {
    /// Following books retain the window's usual chart-key routing.
    pub(super) fn is_fixed(&self, b: &Backend) -> bool {
        use moon_core::config::presets::sections::blocks::CoinRef;
        matches!(self.settings(b).map(|s| &s.coin), Some(CoinRef::Fixed(_)))
    }

    /// Check the painted panel before offering Split to an old chart hover.
    pub(crate) fn over_fixed_book(
        backend: &Entity<Backend>,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        fixed_aim(backend, window, cx).is_some()
    }

    /// A fixed panel owns market keys on its entire surface. Only a current row
    /// on a core authorised by the panel and the keyboard group has an address.
    pub(crate) fn fixed_market(
        backend: &Entity<Backend>,
        group: &str,
        window: &Window,
        cx: &mut App,
    ) -> Option<Result<(moon_core::session::CoreId, String), String>> {
        let (panel, aim) = fixed_aim(backend, window, cx)?;
        Some(panel.update(cx, |panel, cx| {
            let binding = match aim {
                Aim::Nowhere(reason) => return Err(reason),
                Aim::Row(binding, _) => binding,
            };
            let b = backend.read(cx);
            let target = &binding.target;
            if !panel.installed(b) || !panel.areas.fixed || !panel.is_fixed(b) {
                return Err(t!("exchange_books.price_moved").to_string());
            }
            if !b.core_belongs_to_group(group, target.core)
                || !b.workspace_action_allows_core(Some(&panel.group), target.core)
            {
                return Err(t!("errors.order_scope", market = &target.market).to_string());
            }
            let source = panel.source(cx);
            let current = panel.live_target(b, &source, panel.current_band(&source), &binding);
            if binding.stale_target(current.as_ref()) {
                return Err(t!("exchange_books.price_moved").to_string());
            }
            Ok((target.core, target.market.clone()))
        }))
    }

    /// A consumed key turns a pending modifier tap into a chord even before capture.
    pub(crate) fn interrupt_modifier(&mut self) {
        self.modifier_watch.interrupt();
    }

    /// Answer from the frame on screen, or `None` while the pointer is not on this panel.
    fn aim(&self, window: &Window) -> Option<Aim> {
        if !self.gate.is_active() || !pointer_in(window) {
            return None;
        }
        let picker = self.picker.as_ref().filter(|picker| picker.is_open());
        let body = self.areas.body.hit(window);
        if !body
            && !self.areas.chrome_hit(window)
            && !picker.is_some_and(|picker| picker.covers(window))
        {
            return None;
        }
        let position = window.mouse_position();
        // An open core picker takes the click on a row too.
        if body && picker.is_none() {
            if let Some(row) = self.rows.at(position, window.scale_factor()) {
                let at = (f32::from(position.x), f32::from(position.y));
                return Some(Aim::Row(row, at));
            }
            return Some(Aim::Nowhere(view::refusal(
                &self.model,
                &self.scroll,
                position,
            )));
        }
        Some(Aim::Nowhere(t!("exchange_books.no_row").to_string()))
    }

    /// New Long / New Short on this panel: the order a click on the row places, or the reason
    /// for sending nothing.
    fn press_key(&mut self, short: bool, aim: Aim, cx: &mut Context<Self>) {
        let reason = match aim {
            Aim::Nowhere(reason) => reason,
            Aim::Row(binding, pos) => {
                let intent = Placement::AtPrice {
                    short,
                    pending: false,
                };
                match self.submit(&binding, pos, |_, _| Some(intent), cx) {
                    Some(sent) if sent.placed || sent.refusal.is_some() => return,
                    Some(_) => t!("core_expert.svc_not_sent").to_string(),
                    None => view::refusal(&self.model, &self.scroll, point(px(pos.0), px(pos.1))),
                }
            }
        };
        log::debug!(
            target: moon_core::diagnostics::CHART_INPUT_TARGET,
            "new-{} key over the exchange books sent nothing: {reason}",
            if short { "short" } else { "long" }
        );
        crate::hotkeys::warn_in_active_window(cx, reason);
    }

    /// Listen for New Long / New Short on the root of the panel's own window, which routes no
    /// other hotkey. The root and not the panel: a click on the title moves the focus off the panel.
    /// The listeners hold no lease on the panel: the press reads it again through the backend.
    pub(crate) fn own_window_keys(panel: &Entity<Self>, root: Div, cx: &App) -> Div {
        let ExchangeBooksPanel { backend, areas, .. } = panel.read(cx);
        let (backend, panel) = (backend.clone(), panel.downgrade());
        let keys = backend.clone();
        let on_key = move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let typing = window.is_text_input_active();
            let resolve = |hk: &HotkeysConfig| crate::hotkeys::resolve(event, hk, typing);
            own_window_press(&keys, resolve, event.is_held, window, cx);
        };
        let watch = panel.clone();
        let on_modifier =
            move |event: &ModifiersChangedEvent, window: &mut Window, cx: &mut App| {
                let typing = window.is_text_input_active();
                let Ok(mut state) = watch.read_with(cx, |this, _| this.modifier_watch) else {
                    return;
                };
                if backend.upgrade().is_some_and(|b| {
                    crate::shell::editor::gate::is_edited(b.read(cx), window.window_handle())
                }) {
                    state.prime(event.modifiers, event.capslock);
                    let _ = watch.update(cx, |this, _| this.modifier_watch = state);
                    cx.stop_propagation();
                    return;
                }
                let resolve = |hk: &HotkeysConfig| {
                    crate::hotkeys::resolve_modifiers(&mut state, event, hk, typing)
                };
                own_window_press(&backend, resolve, false, window, cx);
                let _ = watch.update(cx, |this, _| this.modifier_watch = state);
            };
        // A modifier held for a chord or a mouse gesture is not a binding of its own.
        let interrupt = move |cx: &mut App| {
            let _ = panel.update(cx, |this, _| this.interrupt_modifier());
        };
        let on_mouse = interrupt.clone();
        let slot = areas.slot.mark_slot();
        root.child(slot)
            .on_key_down(on_key)
            .on_modifiers_changed(on_modifier)
            .capture_key_down(move |event, _, cx| {
                crate::hotkeys::trace_key_arrived(event);
                interrupt(cx);
            })
            .child(crate::window::input_hook::window_mouse_hook(
                move |_: &MouseDownEvent, phase, _: &mut Window, cx| {
                    if phase == DispatchPhase::Capture {
                        on_mouse(cx);
                    }
                },
            ))
    }
}

/// Spend a press that reached a detached panel window. Only the two keys the panel answers act
/// there, and only while the pointer is on a books panel.
fn own_window_press(
    backend: &WeakEntity<Backend>,
    resolve: impl FnOnce(&HotkeysConfig) -> Option<HotkeyAction>,
    is_held: bool,
    window: &Window,
    cx: &mut App,
) {
    let Some(backend) = backend.upgrade() else {
        return;
    };
    let action = {
        let b = backend.read(cx);
        resolve(&b.preview.as_ref().unwrap_or(&b.config).hotkeys)
    };
    let (action, short) = match action {
        Some(action @ HotkeyAction::NewLong) => (action, false),
        Some(action @ HotkeyAction::NewShort) => (action, true),
        _ => return,
    };
    if crate::shell::editor::gate::blocked(&backend, window, cx)
        || crate::hotkeys::pre_dispatch(action, is_held, &backend, window, cx)
        || place_in_hovered_book(&backend, short, window, cx)
    {
        cx.stop_propagation();
    }
}

/// Give New Long / New Short to the books panel under the pointer, in whichever window it is.
///
/// Returns:
///     Whether a panel owned the press. An owned press is spent even when nothing is sent, so it
///     never reaches the Main chart.
pub(crate) fn place_in_hovered_book(
    backend: &Entity<Backend>,
    short: bool,
    window: &Window,
    cx: &mut App,
) -> bool {
    if crate::shell::editor::gate::blocked(backend, window, cx) {
        return true;
    }
    let Some((panel, aim)) = hovered_book(backend, window, cx) else {
        return false;
    };
    panel.update(cx, |panel, cx| panel.press_key(short, aim, cx));
    true
}

/// Ownership belongs to the painted frame until a fresh one replaces it.
fn fixed_aim(
    backend: &Entity<Backend>,
    window: &Window,
    cx: &mut App,
) -> Option<(Entity<ExchangeBooksPanel>, Aim)> {
    hovered_book(backend, window, cx).filter(|(panel, _)| {
        let panel = panel.read(cx);
        panel.areas.fixed || panel.is_fixed(backend.read(cx))
    })
}

/// Resolve the same hitboxes for entry and exit, even with focus in another window.
fn hovered_book(
    backend: &Entity<Backend>,
    window: &Window,
    cx: &mut App,
) -> Option<(Entity<ExchangeBooksPanel>, Aim)> {
    let panels = backend.read(cx).book_panels.clone();
    for panel in panels.iter().filter_map(WeakEntity::upgrade) {
        let Some(owner) = panel.read(cx).areas.body.window() else {
            continue;
        };
        let aim = if owner == window.window_handle() {
            panel.read(cx).aim(window)
        } else {
            owner
                .update(cx, |_, window, cx| panel.read(cx).aim(window))
                .ok()
                .flatten()
        };
        if let Some(aim) = aim {
            return Some((panel, aim));
        }
    }
    None
}
