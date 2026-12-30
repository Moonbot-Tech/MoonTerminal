//! Manual chart trading: order placement from configured mouse gestures or cursor hotkeys,
//! order-line hit testing and cancellation, hover/drag visuals, command routing, and native cursor
//! synchronization. Buy/Sell drags use `move_order`; stop and take-profit drags use
//! `move_order_stop_price`. This module was extracted from `chart.rs`.

use gpui::*;
use std::time::{Duration, Instant};

use moon_core::config::{MouseGestureBinding, Placement};
use moon_core::feed::{OrderLinePriceKind, OrderRow, OrderTarget};
use moon_core::session::CoreId;
use moon_core::session::order_lines::LineKind;

use super::ChartPanel;
use crate::Backend;
use crate::hotkeys::cancel_hold::{self, CancelRefusal, PressKind};

mod pick;
use pick::{OrderCandidate, OrderHitMode};

const ORDER_DRAG_PREVIEW_HOLD: Duration = Duration::from_millis(3_000);

/// Cursor movement thresholds for repeating order-line hit testing.
///
/// The Delphi reference scans only after movement of at least one X pixel or half a Y pixel. Raw
/// mouse-move events arrive more often with subpixel jitter, for which rescanning is wasted work.
const ORDER_HOVER_MOVE_X: f32 = 1.0;
const ORDER_HOVER_MOVE_Y: f32 = 0.5;

/// Return whether the cursor moved far enough since the previous probe to recompute line hover.
///
/// A missing previous point, on first entry or return to the chart, always requires a probe.
pub(super) fn hover_probe_due(prev: Option<(f32, f32)>, pos: (f32, f32)) -> bool {
    match prev {
        Some((px, py)) => {
            (pos.0 - px).abs() >= ORDER_HOVER_MOVE_X || (pos.1 - py).abs() >= ORDER_HOVER_MOVE_Y
        }
        None => true,
    }
}

/// Physical mouse button used to resolve trading gestures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TradeMouseButton {
    Left,
    Middle,
    Right,
    /// The first side (thumb) button, GPUI's `Navigate(Back)`.
    Back,
    /// The second side button, GPUI's `Navigate(Forward)`.
    Forward,
}

/// The order's current row in the core's open orders.
fn order_row(b: &Backend, core: CoreId, uid: u64) -> Option<&OrderRow> {
    b.session
        .store()
        .core(core)?
        .orders
        .iter()
        .find(|order| order.uid == uid)
}

/// Held line and the lifetime of its workspace switch guard.
pub(super) struct OrderDrag {
    _preset_guard: std::rc::Rc<()>,
    core: CoreId,
    uid: u64,
    /// The leg whose line was grabbed: a Buy or Sell drag moves that one or nothing.
    order: OrderTarget,
    kind: LineKind,
    pane: usize,
    /// Button that started the drag, so only ITS release commits the move. Every button has its
    /// own release handler, and a right or middle click during a left-button drag would otherwise
    /// send `move_order` at whatever intermediate price the line had reached.
    button: TradeMouseButton,
    start_price: f64,
    current_price: f64,
    start_y: f32,
    /// A pinned line starts at the edge, potentially far from its actual price.
    pinned: bool,
}

/// Re-evaluate the distance from the press on every move and on release. Dragging back
/// to the starting point cancels the move even after crossing the threshold.
fn drag_price(kind: LineKind, pinned: bool, dy: f32, start: f64, price: f64) -> f64 {
    let moved = if pinned {
        dy.abs() >= 4.0
    } else if matches!(kind, LineKind::Buy | LineKind::Sell) {
        dy.abs() > 2.0
    } else {
        dy != 0.0
    };
    if moved { price } else { start }
}

#[derive(Clone, Copy)]
pub(super) struct PendingOrderDrag {
    core: CoreId,
    uid: u64,
    kind: LineKind,
    price: f32,
    started: Instant,
    /// `CoreData::stop_moves_failed` at the release. Once it moves, the core refused a stop move or
    /// never confirmed one, and a stop line previewed at its drop price would show a stop that is
    /// not there.
    stop_moves_failed: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct OrderHoverKey {
    core: CoreId,
    uid: u64,
    /// Whether the cursor is over the click-to-cancel start cross, selecting a pointer cursor
    /// instead of the vertical drag cursor.
    pub(super) cancel: bool,
}

struct OrderHit {
    core: CoreId,
    uid: u64,
    /// The leg the hit line shows.
    order: OrderTarget,
    kind: LineKind,
    pane: usize,
    price: f32,
    /// Order market used by MoonProto's per-market join and split actions.
    market: String,
    /// Order position direction used by the join-sells action.
    short: bool,
    /// Whether the grabbed line was actually MOVED to the plot's edge by the clamp, which decides
    /// whether the drag has to be armed before it may reprice anything. An exit still on screen is
    /// grabbed exactly as before — arming it would put a dead zone on an ordinary drag.
    pinned: bool,
    /// Whether the cursor is on the start cross of an unfilled Buy line.
    ///
    /// Clicking this target cancels the order, as in Moonbot, instead of starting a drag.
    on_start_cross: bool,
}

/// Offer this panel's own click sequence to the shared book placement resolver.
pub(crate) fn placement_intent(
    hotkeys: &moon_core::config::HotkeysConfig,
    button: TradeMouseButton,
    modifiers: Modifiers,
    click_count: usize,
) -> Option<Placement> {
    crate::hotkeys::book_placement(hotkeys, modifiers, |binding| {
        ChartPanel::gesture_matches(binding, button, modifiers, click_count)
    })
}

impl ChartPanel {
    /// A cancelled drag must not re-submit a moved figure's alert. Keep the drawing
    /// itself and the first point of an unfinished figure in the live scene.
    pub(super) fn cancel_input_for_edit(&mut self, cx: &mut Context<Self>) {
        self.resume_hover = self.use_track.pointer_over;
        let had_drag = self.fig_drag.take().is_some();
        self.fig_settings = None;
        self.click_series.reset();
        self.suppress_rmb_up = false;
        self.input.pending_to_main = None;
        self.pointer_rest.cancel();
        super::render_input::hide(self, cx);
        if had_drag {
            self.sync_fig_visual(cx);
        }
    }

    /// Match a configured gesture against the button, modifiers and local click count.
    pub(crate) fn gesture_matches(
        binding: MouseGestureBinding,
        button: TradeMouseButton,
        modifiers: Modifiers,
        click_count: usize,
    ) -> bool {
        let dbl = click_count >= 2;
        let clear = !modifiers.modified();
        // Ctrl+Left needs no macOS special case HERE, but it did need one in the fork: Zed's mac
        // backend rewrote a Control+left press into a right click and erased the Control flag, so
        // the default Ctrl+Left move gesture could not fire on a Mac at all and the press fell
        // through to the fullscreen toggle instead. MoonUI now passes it through unless an
        // application opts into that convention (`gpui::set_macos_control_click_as_secondary`,
        // which `startup::run` explicitly leaves off), and the press arrives as Left carrying
        // Control exactly as on Windows.
        //
        // Matching a Ctrl+RIGHT press against a Ctrl+Left binding was tried as a workaround and
        // removed: this same matcher decides order PLACEMENT, where it would let one press satisfy
        // both the buy-set and short-set bindings and open the wrong side.
        match binding {
            MouseGestureBinding::None => false,
            MouseGestureBinding::LeftDouble => button == TradeMouseButton::Left && dbl && clear,
            MouseGestureBinding::LeftCtrl => button == TradeMouseButton::Left && modifiers.control,
            MouseGestureBinding::LeftShift => button == TradeMouseButton::Left && modifiers.shift,
            MouseGestureBinding::LeftAlt => button == TradeMouseButton::Left && modifiers.alt,
            MouseGestureBinding::Middle => button == TradeMouseButton::Middle && clear,
            MouseGestureBinding::MiddleCtrl => {
                button == TradeMouseButton::Middle && modifiers.control
            }
            MouseGestureBinding::MiddleShift => {
                button == TradeMouseButton::Middle && modifiers.shift
            }
            MouseGestureBinding::MiddleAlt => button == TradeMouseButton::Middle && modifiers.alt,
            MouseGestureBinding::RightDouble => button == TradeMouseButton::Right && dbl && clear,
            MouseGestureBinding::RightCtrl => {
                button == TradeMouseButton::Right && modifiers.control
            }
            MouseGestureBinding::RightShift => button == TradeMouseButton::Right && modifiers.shift,
            MouseGestureBinding::RightAlt => button == TradeMouseButton::Right && modifiers.alt,
            MouseGestureBinding::LeftCtrlDouble => {
                button == TradeMouseButton::Left && dbl && modifiers.control
            }
            MouseGestureBinding::LeftShiftDouble => {
                button == TradeMouseButton::Left && dbl && modifiers.shift
            }
            MouseGestureBinding::LeftAltDouble => {
                button == TradeMouseButton::Left && dbl && modifiers.alt
            }
            // Unmodified, like `Middle`: the side buttons carry no modifier variants, so a
            // Ctrl+side press is nobody's and must not fire the bare binding.
            MouseGestureBinding::Mouse4 => button == TradeMouseButton::Back && clear,
            MouseGestureBinding::Mouse5 => button == TradeMouseButton::Forward && clear,
        }
    }

    /// Resolve the configured placement and pass the press through the common book gate.
    ///
    /// `click_count` must be the count from this panel's own [`super::ClickSeries`], never the
    /// window's native one: the native count pairs presses by time and distance across the whole
    /// window, so a press arriving here right after a chart closed elsewhere carries a two.
    pub(super) fn try_place_order_click(
        &mut self,
        button: TradeMouseButton,
        modifiers: Modifiers,
        click_count: usize,
        pos: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        // A HISTORICAL VIEWER places no orders, and this is the FIRST of the nine order entry
        // points that says so. The trade-detail window draws a market that already happened, so a
        // gesture here would send a LIVE command at a price read off an old chart.
        //
        // Refused at the entry point rather than deeper down, and by returning "I did not claim
        // this press" rather than by swallowing it: pan, zoom and the crosshair go on working
        // normally in that window, which is what the user wants there. The other eight guards
        // carry a one-line reference to this explanation instead of a ninth copy of it.
        if self.historical {
            return false;
        }
        let Some(intent) = ({
            let b = self.backend.read(cx);
            let cfg = b.preview.as_ref().unwrap_or(&b.config);
            placement_intent(&cfg.hotkeys, button, modifiers, click_count)
        }) else {
            return false;
        };
        self.place_order_at_pos(pos, intent, cx)
    }

    /// Offer a press to the click halves of the keyboard slots — the chart's ACTION layer.
    ///
    /// One layer for every bindable action rather than a branch per action: the press resolves to
    /// a slot through the table, the slot to its action through `hotkeys::action_of`, and the
    /// action runs through `hotkeys::dispatch_from_chart`, which is the road a key press takes.
    /// The chart under the pointer is this one, so "the hovered chart" every cursor-addressed
    /// action reads is exactly what the user clicked; the pane the press landed on travels along
    /// for the routing that does not read the hover (a detached window's).
    ///
    /// Deferred, not inline: see `dispatch_from_chart` for why the handler's own lease forbids it.
    /// The press is consumed either way — a bound press is spoken for whether or not the action
    /// then finds something to act on, which is also how a key press behaves.
    ///
    /// Args:
    ///     button: Physical button of the press.
    ///     modifiers: Modifier state of the press.
    ///     click_count: This panel's own click count, never the window's.
    ///     window: The window the chart is drawn in, whose root routes the action.
    ///     cx: Panel context, used to read the bindings.
    ///
    /// Returns:
    ///     Whether a click half claimed the press.
    pub(super) fn try_action_click(
        &mut self,
        button: TradeMouseButton,
        modifiers: Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if crate::shell::editor::gate::is_edited(self.backend.read(cx), window.window_handle()) {
            return true;
        }
        // A historical viewer acts on nothing live; see `try_place_order_click`.
        if self.historical {
            return false;
        }
        let action = {
            let b = self.backend.read(cx);
            let hk = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
            let slot = hk.action_for_gesture(|binding| {
                Self::gesture_matches(binding, button, modifiers, click_count)
            });
            match slot {
                Some(slot) => crate::hotkeys::action_of(slot, hk),
                None => return false,
            }
        };
        // A click on the plot never sends an order. New Long's click half places in the book and
        // nowhere else; the market entry the KEY falls back to outside the book is not a click's.
        // Claimed all the same, as before the two were one action: the press was bound.
        if matches!(
            action,
            crate::hotkeys::HotkeyAction::NewLong | crate::hotkeys::HotkeyAction::NewShort
        ) && !self.cursor_owns_new_long()
        {
            log::debug!("manual order refused: a New Long click outside the order-book zone");
            return true;
        }
        let backend = self.backend.clone();
        let clicked = self.target_at_cursor();
        window.defer(cx, move |window, cx| {
            crate::hotkeys::dispatch_from_chart(action, clicked, &backend, window, cx);
        });
        true
    }

    /// Send Moonbot's Move Open / Move TP for a press that matches one of the four move gestures.
    ///
    /// In Moonbot these gestures are a CLICK, not a drag: the press names a destination price and
    /// the core moves the addressed orders onto it, laid out by the slot's "Move kind" — parallel
    /// to the nearest line, all onto one price, top volume first, and so on. Nothing is computed
    /// here and no line has to be under the pointer, which is the whole difference from the plain
    /// left drag that grabs one line and keeps working exactly as before.
    ///
    /// The price and the market come from the pane under the pointer, exactly as a placement click
    /// takes them, restricted to the order book on the same terms.
    ///
    /// Args:
    ///     button: Physical button of the press.
    ///     modifiers: Modifier state of the press.
    ///     click_count: This panel's own click count, never the window's.
    ///     pos: Chart-local pointer position.
    ///     cx: Panel context, used to read the bindings and to send the command.
    ///
    /// One gesture may sit on several move rows — Moonbot's own "additional commands" put Move
    /// Order and Move TP both on the middle button. Every claiming row goes to the feed in
    /// dispatch order and the first whose leg holds an order answers, so such a click moves the
    /// take profit while one stands and the entry orders while none does.
    ///
    /// Returns:
    ///     Whether a gesture claimed the press. A claimed press sends nothing further, including
    ///     when the market or the price could not be resolved or no claimed leg holds an order:
    ///     the user asked for a bulk move, and falling through to pan or zoom would answer a
    ///     trading gesture with a chart movement.
    pub(super) fn try_move_orders_click(
        &mut self,
        button: TradeMouseButton,
        modifiers: Modifiers,
        click_count: usize,
        pos: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        let claimed = {
            let b = self.backend.read(cx);
            let cfg = b.preview.as_ref().unwrap_or(&b.config);
            cfg.hotkeys.resolve_move_gesture(|binding| {
                Self::gesture_matches(binding, button, modifiers, click_count)
            })
        };
        if claimed.is_empty() {
            return false;
        }
        // The book is the trading surface, as it is for placement.
        let pane = self.glass_pane_at(pos);
        let Some(pane) = pane else {
            return false;
        };
        let Some(price) = self.price_at_pane_y(pane, pos.1) else {
            return true;
        };
        let Some((core, market)) = self
            .chart
            .with_container(|container| container.target(pane))
        else {
            return true;
        };
        let workspace_group = self.workspace_group.clone();
        self.backend.update(cx, |b, cx| {
            if !b.workspace_action_allows_core(workspace_group.as_deref(), core) {
                log::warn!(
                    "move orders to price: {} market={market} is outside this window's \
                     workspace, nothing sent",
                    moon_core::feed::core_label(core)
                );
                crate::hotkeys::warn_in_active_window(
                    cx,
                    rust_i18n::t!("errors.order_scope", market = market).to_string(),
                );
                return;
            }
            // A press that claimed both sides says nothing about which one was meant — the shipped
            // `same_hotkeys_for_move` puts one gesture on both. The feed settles it per row against
            // the live orders: the side that holds the row's leg, and this reading of the market's
            // position only when both sides do, so a hedged market never has the other position's
            // orders repriced by a click aimed at this one.
            let hedge_short = b.market_position_short(core, &market);
            // Which of the rows answers is the feed's line to log: it is chosen there, against the
            // live orders. This one records what the press asked for.
            match b.session.move_orders_to_price(
                core,
                market.clone(),
                price,
                claimed.clone(),
                hedge_short,
            ) {
                Ok(()) => log::info!(
                    "move orders to price: {} market={market} -> {price:.8} \
                     rows={claimed:?} hedge_short={hedge_short}",
                    moon_core::feed::core_label(core),
                ),
                Err(error) => log::warn!(
                    "move orders to price failed: {} market={market} {error}",
                    moon_core::feed::core_label(core)
                ),
            }
        });
        true
    }

    /// Return the core and market under this panel's cursor for non-price hotkeys.
    ///
    /// Returns:
    ///     The hovered pane's target, or `None` after the pointer leaves the chart.
    pub(crate) fn target_at_cursor(&self) -> Option<(CoreId, String)> {
        let pane = self.input.hovered_pane?;
        self.chart
            .with_container(|container| container.target(pane))
    }

    /// Whether a New Long / New Short press belongs to this chart rather than to a market entry:
    /// the pointer is inside an order-book zone, where the key places at the pointer's price
    /// (`hotkeys::new_long`).
    ///
    /// A historical viewer claims the press wherever the pointer is. It places nothing, and a
    /// trader pointing at a replay is not aiming at the live market: handing the key on would buy
    /// it through the spread. The press sends nothing there, as it always has.
    pub(crate) fn cursor_owns_new_long(&self) -> bool {
        self.historical
            || self
                .input
                .cursor
                .is_some_and(|pos| self.glass_pane_at(pos).is_some())
    }

    /// Only Main follows the Auto selection. Existing independent chart windows
    /// keep their own market for exit commands after the group switches modes.
    pub(crate) fn main_workspace(&self) -> Option<&str> {
        self.workspace_group
            .as_deref()
            .filter(|_| self.num.is_none())
    }

    /// The market a New Long press outside the book buys from this chart, with the workspace group
    /// that authorises it: the pane under the pointer and the group this chart trades for. `None`
    /// when the pointer rests on no pane that names a market.
    pub(crate) fn market_entry_aim(&self) -> Option<((CoreId, String), Option<String>)> {
        self.target_at_cursor()
            .map(|target| (target, self.workspace_group.clone()))
    }

    /// Place a manual order at the price under the chart cursor for the new-long/new-short hotkey.
    ///
    /// The chart owns pane-Y-to-price conversion, so placement remains here rather than in the
    /// shared hotkey dispatcher. Returns `false` when the cursor is not over a pane.
    pub(crate) fn place_order_at_cursor(&mut self, short: bool, cx: &mut Context<Self>) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            log::debug!("manual order refused: historical viewer places no orders");
            return false;
        }
        match self.input.cursor {
            // The new-long/new-short KEYS place an immediate order; a pending has no key of its
            // own, only the two gesture slots.
            Some(pos) => self.place_order_at_pos(
                pos,
                Placement::AtPrice {
                    short,
                    pending: false,
                },
                cx,
            ),
            None => {
                log::debug!(
                    "manual order refused: this chart holds no cursor position, so the hotkey has \
                     no price to place at"
                );
                false
            }
        }
    }

    /// Place a manual order at slot-pixel position `pos`, as `intent` asks for it.
    ///
    /// Every placement uses the clicked pane and the toolbar size. Market entries take only
    /// the binding's side and the pane target, so even a spread row works without a price.
    ///
    /// A pending placement sends the price as a TRIGGER CONDITION instead of an entry: the core holds
    /// the order until the market reaches it and prices the order itself then, applying its own
    /// pending spread. Every absolute PRICE the terminal would derive from an entry is therefore
    /// withheld on that path — see the branch below — and the core supplies the exits from the
    /// generation this order waits behind, or from the strategy named with it. The SIZE is the one
    /// figure that cannot be withheld, since the order needs one: on a Contracts market it is
    /// divided by the trigger and so carries the spread's error, which `manual_order_size_base`
    /// states at the division and the slot's hint states to the trader.
    ///
    /// The two flags travel as one [`Placement`] rather than as adjacent `bool` arguments:
    /// transposing them compiles silently and opens the wrong side with the wrong command.
    /// A quote refusal is displayed once in the window receiving the gesture or hotkey.
    fn place_order_at_pos(
        &mut self,
        pos: (f32, f32),
        intent: Placement,
        cx: &mut Context<Self>,
    ) -> bool {
        // Place only from the order-book zone; a click on the plot never sends an order.
        let pane = self.glass_pane_at(pos);
        let Some(pane) = pane else {
            // The likeliest refusal of the lot, and the one a user cannot see: the pointer has to
            // sit inside the order-book strip on the right, which a HOTKEY gives no reason to
            // expect — nothing was clicked. The zone's own bounds go in the line, or the reader
            // is left holding a coordinate and no idea how far off it was.
            let zone = self
                .input
                .pane_at(pos.0, pos.1)
                .and_then(|pane| self.control_zone_rect(pane));
            log::debug!(
                "manual order refused: ({:.1}, {:.1}) is outside {}",
                pos.0,
                pos.1,
                match zone {
                    // The zone `order_zone_in` parks at the right edge with no width: the book is
                    // hidden and the reserved-strip toggle is off, so this pane takes no order.
                    Some(z) if z.w <= 0.0 =>
                        "any order zone: the book is hidden and the zone toggle is off, so this \
                         pane is chart edge to edge"
                            .to_string(),
                    Some(z) => format!(
                        "the order-book zone x={:.0}..{:.0}, y={:.0}..{:.0}",
                        z.x,
                        z.x + z.w,
                        z.y,
                        z.y + z.h
                    ),
                    // Either no pane holds the pointer, or the one that does reports no control
                    // zone at all — a book enabled but measured to zero width. Stated as the one
                    // fact both share: there was no zone to be inside of.
                    None => "the order-book zone, which resolved to nothing here".to_string(),
                }
            );
            return false;
        };
        let Some((core, market)) = self.chart.pane_target(pane) else {
            log::debug!("manual order refused: pane {pane} carries no core and market");
            return false;
        };

        let workspace_group = self.workspace_group.as_deref();
        if let Placement::Market { short } = intent {
            self.backend.update(cx, |b, bcx| {
                crate::hotkeys::market_entry(b, bcx, Some((core, market)), workspace_group, short);
            });
            return true;
        }
        let Some(price) = self.price_at_pane_y(pane, pos.1) else {
            log::debug!(
                "manual order refused: pane {pane} maps y={:.1} to no finite positive price",
                pos.1
            );
            return false;
        };
        let sent = self.backend.update(cx, |b, _| {
            send_book_order(b, workspace_group, core, &market, price, intent, pos)
        });
        if let Some(reason) = sent.refusal {
            crate::hotkeys::warn_in_active_window(cx, reason);
        }
        // Per-window/tab auto-pin keeps a chart that accepted an order from expiring through TTL
        // or inactivity.
        if sent.placed
            && self.auto_pin
            && self.chart.pane_is_pinnable(pane)
            && !self.chart.pane_pinned(pane)
            && self.chart.toggle_pane_pin(pane)
        {
            self.view_dirty = true;
            self.arm_ttl_timer(cx);
        }
        sent.placed
    }

    /// Hit-test interactive order lines under the cursor.
    ///
    /// `OrderHitMode::Drag` is the pointer's own grab. With `cross_only` it applies on the plot,
    /// where the only target is an unfilled Buy line's click-to-cancel start cross: it scans only
    /// Buy lines and gates on the cross's X range before computing unnecessary distances for all
    /// draggable kinds, as in Delphi. Without `cross_only` it scans every draggable kind.
    /// `OrderHitMode::EntryCancel` is the Tab/Del route: the whole ENTRY line, in any zone, at
    /// any fill.
    ///
    /// On a pane with NO order zone — book hidden, zone toggle off — nothing is a hit in any mode:
    /// the pane is chart edge to edge, and a line drawn across it is a picture, not a control.
    /// Every line interaction reaches this one function, so the gate here retires the drag, the
    /// cancel cross, the hover cursor, the order menu and the keyboard cancel at once.
    fn hit_order_line(
        &self,
        pos: (f32, f32),
        mode: OrderHitMode,
        cx: &mut Context<Self>,
    ) -> Option<OrderHit> {
        if !self.order_gestures_allowed(cx) {
            return None;
        }
        let pane = self.input.pane_at(pos.0, pos.1)?;
        // No line lives in the horizontal-volume zone — lines run from their start to the plot's
        // right edge and on into the book, never left of the plot — so nothing there is a hit. Said
        // HERE rather than at each caller: a press in the zone is neither a grab nor a cancel,
        // whatever the caller's zone mode, and without this a line whose start scrolled off
        // screen would answer to a press well left of the plot.
        if self.hvol_pane_at(pos).is_some() {
            return None;
        }
        let (core, market) = self
            .chart
            .with_container(|container| container.target(pane))?;
        let plot = self.local_plot_rect(pane)?;
        let (center, range, epoch_ms, left_rel, window_ms) =
            self.chart.with_container(|container| {
                container.pane(pane).map(|pane| {
                    let (left, window) = pane.view.visible_x(plot.w);
                    (
                        pane.view.render_center,
                        pane.view.render_range,
                        pane.view.epoch_ms,
                        left,
                        window,
                    )
                })
            })?;
        if plot.h <= 1.0 || !(range > 0.0) || !(window_ms > 0.0) {
            return None;
        }
        // Map the line's first step to its starting X with the same transform as rendering.
        let x_of_time =
            |t_ms: f64| plot.x + ((t_ms - epoch_ms) as f32 - left_rel) / window_ms * plot.w;
        let threshold = (6.0 * self.last_ppp).max(6.0);
        let mut best: Option<OrderCandidate> = None;
        // The order-line settings can hide the take-profit line on every chart (#1409); a line
        // that is not drawn must not be grabbed either. Read from the engine, so the answer is the
        // one the picture on screen was drawn under.
        let draw_take_profit = self.chart.draws_take_profit();
        if let Some(core_data) = self.backend.read(cx).session.store().core(core) {
            // Iterated, not collected: this runs on every mouse-move past the probe threshold, and
            // the ranking below ends on a unique `seq`, so the winner does not depend on the order
            // the store hands them over in. What the arbitrary `HashMap` order DOES decide is which
            // pinned line is painted on top, and that is settled where the painting happens, in
            // `build_order_geometry`.
            for order in core_data
                .order_lines
                .iter_market(&market)
                .filter(|order| order.closed_ms.is_none())
            {
                let kinds = mode.kinds();
                for &kind in kinds {
                    // A Buy entry, including a short entry, is draggable only while unfilled: its
                    // live limit can be replaced through `move_order`. After any fill, the Buy line
                    // is historical; manage the position through its Sell exit and stops instead.
                    // The keyboard route admits a filled entry because it is still cancellable on
                    // the exchange.
                    if !mode.admits(kind, order.fill_pct, draw_take_profit) {
                        continue;
                    }
                    let line = &order.lines[kind as usize];
                    let Some(price) = line.current_price().filter(|p| p.is_finite() && *p > 0.0)
                    else {
                        continue;
                    };
                    // A line exists only from its first step to the right edge. Reject points left
                    // of that start so dragging cannot latch onto an unrendered extension.
                    let start_x = line.steps.first().map(|&(t, _)| x_of_time(t));
                    if let Some(start_x) = start_x {
                        if pos.0 + threshold < start_x {
                            continue;
                        }
                        // In `cross_only` mode, accept only the X band around the start cross.
                        if mode.cross_band_only() && (pos.0 - start_x).abs() > threshold {
                            continue;
                        }
                    } else if mode.cross_band_only() {
                        continue;
                    }
                    let rel_y = 0.5 - (price - center) / range;
                    let mut y = plot.y + rel_y * plot.h;
                    // A pinned exit is drawn on the plot's nearer edge, so that is where the pointer
                    // must find it. Eligibility is `line_is_pinned`'s to say — the geometry that drew
                    // it and the labels that caption it ask the same function about the same order —
                    // while whether it actually MOVED is the pin's own answer: an exit whose price is
                    // on screen is an ordinary line and keeps every ordinary behaviour.
                    let pin = moon_chart::order_geometry::line_is_pinned(order, kind)
                        .then(|| moon_chart::order_geometry::pin_line_y(y, plot.y, plot.h))
                        .flatten();
                    if let Some(pin) = pin {
                        y = pin.y;
                        // The tolerance below reaches PAST the plot, and under its bottom edge lies
                        // the time axis. Without this a press meant for the axis would grab an exit
                        // whose price is nowhere near the pointer — and a pinned grab reprices to
                        // wherever it is dropped, so a stray one is not a cosmetic mistake.
                        if pos.1 < plot.y || pos.1 > plot.y + plot.h {
                            continue;
                        }
                    }
                    let dist = (y - pos.1).abs();
                    if dist > threshold {
                        continue;
                    }
                    let candidate = OrderCandidate {
                        order: order.target,
                        kind,
                        price,
                        short: order.is_short,
                        dist,
                        start_x: start_x.unwrap_or(f32::NEG_INFINITY),
                        fill_pct: order.fill_pct,
                        // How far past the plot the line's own Y sat — zero while it is on screen.
                        // The same measure the label column ranks pinned captions by, taken from the
                        // same call, rather than a second derivation in price units to keep in sync.
                        overshoot: pin.map_or(0.0, |pin| pin.overshoot),
                        size: order.exit_size(),
                        seq: order.seq,
                        pinned: pin.is_some(),
                    };
                    if best.as_ref().is_none_or(|best| candidate.beats(best)) {
                        best = Some(candidate);
                    }
                }
            }
        }
        let OrderCandidate {
            order,
            kind,
            price,
            short,
            dist,
            start_x,
            fill_pct,
            pinned,
            ..
        } = best?;
        // The unfilled entry's start cross is a cancel target using the same roughly seven-pixel
        // threshold. Only an unfilled Buy entry, including short, can be cancelled; a filled entry's
        // cross is historical.
        let on_start_cross = kind == LineKind::Buy
            && fill_pct <= 0.0
            && start_x.is_finite()
            && (pos.0 - start_x).abs() <= threshold
            && dist <= threshold;
        Some(OrderHit {
            core,
            uid: order.uid(),
            order,
            kind,
            pane,
            price,
            market,
            short,
            pinned,
            on_start_cross,
        })
    }

    /// The ENTRY order the Tab/Del route addresses at `pos`, if any.
    ///
    /// The keyboard route's own target, deliberately not `order_hover`: that one is recomputed only
    /// on mouse motion past a pixel threshold and it carries the DRAG restrictions, which is why a
    /// partially filled entry and a whole line under split zones answer the pointer but not the key.
    /// `OrderHitMode::EntryCancel` scans buy lines only, so a sell, stop, trailing or take-profit
    /// line can never be returned here — Moonbot's `CheckDeletePressed` touches only `O_BUY`.
    fn cancel_target_at(&self, pos: (f32, f32), cx: &mut Context<Self>) -> Option<(CoreId, u64)> {
        self.hit_order_line(pos, OrderHitMode::EntryCancel, cx)
            .map(|hit| (hit.core, hit.uid))
    }

    /// Cancel an unfilled entry by left-clicking its start cross, matching Moonbot.
    ///
    /// The precise cross target remains active in the chart area, unlike dragging, which is
    /// restricted to the order book — as long as the pane HAS an order zone; `hit_order_line`
    /// answers nothing on one that has none. Returns whether the click was consumed.
    pub(super) fn try_cancel_order_click(
        &mut self,
        pos: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        // On the plot only the start cross competes: a nearer Sell line must not shadow a cross
        // that was presented with the pointer cursor. Full line hits belong to the book zone.
        let cross_only = self.chart_gesture_pane_at(pos).is_some();
        let Some(hit) = self.hit_order_line(pos, OrderHitMode::Drag { cross_only }, cx) else {
            return false;
        };
        if !hit.on_start_cross {
            return false;
        }
        let (core, uid, order) = (hit.core, hit.uid, hit.order);
        let workspace_group = self.workspace_group.clone();
        self.backend.update(cx, |b, cx| {
            if !b.workspace_action_allows_core(workspace_group.as_deref(), core) {
                crate::hotkeys::warn_in_active_window(
                    cx,
                    rust_i18n::t!("shell.engine_action.cancel_unavailable").to_string(),
                );
                return;
            }
            match b.session.cancel_order(core, order) {
                Ok(()) => log::info!(
                    "chart start-cross cancel: {} uid={uid}",
                    moon_core::feed::core_label(core)
                ),
                Err(error) => {
                    log::warn!(
                        "chart start-cross cancel failed: {} uid={uid}: {error}",
                        moon_core::feed::core_label(core)
                    )
                }
            }
        });
        true
    }

    /// Open the shared coin/order context menu for a right-clicked Buy or Sell line.
    ///
    /// The context supplies order UID, position direction, strategy, core, and market so the shared
    /// menu can expose its side-specific edit/cancel or join/split actions. Other line kinds have no
    /// coin menu.
    ///
    /// Args:
    ///     local_pos: Chart-local hit-test position.
    ///     menu_pos: Window-coordinate popup position.
    ///     window: Chart window that owns the context menu.
    ///     cx: Panel context used to resolve the live row and its report-only pane identity.
    ///
    /// Returns:
    ///     Whether a menu opened, allowing the caller to suppress further right-click handling.
    pub(super) fn try_open_order_menu(
        &mut self,
        local_pos: (f32, f32),
        menu_pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        // Open a menu only while order hover already marks an interactive line and has changed the
        // cursor. Elsewhere right-click retains its normal zoom or fullscreen-exit behavior.
        if self.order_hover.is_none() {
            return false;
        }
        let Some(hit) =
            self.hit_order_line(local_pos, OrderHitMode::Drag { cross_only: false }, cx)
        else {
            return false;
        };
        let (core, uid, market, short) = (hit.core, hit.uid, hit.market, hit.short);
        let side = match hit.kind {
            LineKind::Buy => crate::controls::OrderSide::Buy,
            LineKind::Sell => crate::controls::OrderSide::Sell,
            // Stops, trailing lines, and other kinds do not expose the coin/order menu.
            _ => return false,
        };
        // Read the strategy ID and the coin token from the core's open-order row; a zero strategy
        // denotes manual/join orders. The row's `coin` was resolved with this core's exchange
        // rules and is what the menu writes into the coin blacklists.
        let b = self.backend.read(cx);
        if !self.workspace_action_allowed(b, core) {
            return false;
        }
        let order = order_row(b, core, uid);
        let strat_id = order.map(|o| o.strat_id).filter(|id| *id != 0);
        let coin = order.map(|o| o.coin.clone());
        let strat_name = strat_id.and_then(|sid| {
            b.session
                .store()
                .core(core)
                .and_then(|cd| cd.strategies.iter().find(|s| s.id == sid))
                .map(|s| s.name.clone())
        });
        let core_name = b
            .session
            .sessions()
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        // A line whose order has already left the store asks the catalog directly: this token is
        // written into the core's coin blacklists, which it matches by exact text.
        let coin =
            coin.unwrap_or_else(|| b.session.market_source().market_label(core, &market).coin);
        let ctx = crate::controls::CoinMenuCtx {
            core,
            core_name,
            market,
            coin,
            selected_cores: vec![core],
            strat_id,
            strat_name,
            order: Some(hit.order),
            workspace_group: self.workspace_group.clone(),
            side: Some(side),
            short,
            origin: crate::controls::CoinMenuOrigin::ChartLine,
            history: None,
            report: None,
            screener_copy: Vec::new(),
        };
        let copy = self.workspace_group.as_deref().and_then(|group| {
            b.preset_charts
                .get(group)?
                .report_copy(cx.entity_id())
                .map(moon_core::problem_report::input::PanelCopy::Chart)
        });
        ctx.open_order(None, copy, &self.backend, menu_pos, window, cx);
        cx.notify();
        true
    }

    /// One evaluation of the cancel key against the entry line under this panel's cursor.
    ///
    /// The single decision point for the Tab/Del route: it asks whether the hold is live, finds the
    /// entry order under the pointer, deduplicates against this hold, classifies, logs exactly one
    /// line, and only then sends. Both the press route and the sweep route come through here so the
    /// two can never drift apart.
    fn evaluate_cancel_hold(&mut self, press: PressKind, cx: &mut Context<Self>) -> bool {
        if self.historical {
            return false;
        }
        let b = self.backend.read(cx);
        if self
            .input_host
            .is_some_and(|host| crate::shell::editor::gate::is_edited(b, host))
            || b.cancel_hold
                .armed_window()
                .is_some_and(|owner| crate::shell::editor::gate::is_edited(b, owner))
        {
            return false;
        }
        let live = self.backend.update(cx, |b, bcx| {
            let active = b.cancel_hold_window_active(bcx);
            let probe = b
                .cancel_hold
                .armed_key()
                .and_then(cancel_hold::physical_key_down);
            b.cancel_hold.poll(Instant::now(), active, probe)
        });
        if !live && press == PressKind::Repeat {
            return false;
        }
        if press == PressKind::Repeat && !self.backend.read(cx).cancel_hold_owns_hovered_chart(cx) {
            return false;
        }
        let target = self
            .input
            .cursor
            .and_then(|pos| self.cancel_target_at(pos, cx));
        let workspace_group = self.workspace_group.clone();
        let classified = {
            let b = self.backend.read(cx);
            match target {
                Some((core, uid)) => {
                    let core_allowed =
                        b.workspace_action_allows_core(workspace_group.as_deref(), core);
                    let row = order_row(b, core, uid).map(|o| (o.status.as_str(), o.target));
                    cancel_hold::classify_cancel(target, core_allowed, row)
                }
                None => cancel_hold::classify_cancel(None, true, None),
            }
        };
        match classified {
            Ok((core, order)) => {
                let uid = order.uid();
                if !self
                    .backend
                    .update(cx, |b, _| b.cancel_hold.address((core, uid)))
                {
                    return true;
                }
                self.backend
                    .update(cx, |b, _| match b.session.cancel_order(core, order) {
                        Ok(()) => log::info!(
                            "hotkey cancel entry order: {} uid={uid}",
                            moon_core::feed::core_label(core)
                        ),
                        Err(error) => log::warn!("hotkey cancel hovered order failed: {error}"),
                    });
            }
            Err(refusal) => {
                match &refusal {
                    CancelRefusal::CoreNotAllowed { core, uid }
                    | CancelRefusal::NotCancellable { core, uid, .. } => {
                        if !self
                            .backend
                            .update(cx, |b, _| b.cancel_hold.address((*core, *uid)))
                        {
                            return true;
                        }
                    }
                    CancelRefusal::NoTarget | CancelRefusal::NoOrderRow { .. } => {}
                }
                if cancel_hold::reports(&refusal, press) {
                    match refusal {
                        CancelRefusal::NoTarget => {
                            log::debug!(
                                target: moon_core::diagnostics::CHART_INPUT_TARGET,
                                "hotkey cancel refused: no entry order under the cursor"
                            );
                        }
                        CancelRefusal::CoreNotAllowed { core, uid } => {
                            log::warn!(
                                "hotkey cancel refused: {} uid={uid} is not authorized for this workspace group, nothing sent",
                                moon_core::feed::core_label(core)
                            );
                        }
                        CancelRefusal::NoOrderRow { core, uid } => {
                            log::warn!(
                                "hotkey cancel refused: {} uid={uid} has no order row in the store, nothing sent",
                                moon_core::feed::core_label(core)
                            );
                        }
                        CancelRefusal::NotCancellable { core, uid, status } => {
                            log::info!(
                                "hotkey cancel refused: {} uid={uid} status={status} is not cancellable, nothing sent",
                                moon_core::feed::core_label(core)
                            );
                        }
                    }
                }
            }
        }
        target.is_some()
    }

    /// Re-evaluate the cancel key against whatever the pointer is over now, while the key is held.
    ///
    /// Moonbot's gesture: hold, sweep, every entry line crossed is cancelled. Window ownership is
    /// checked inside `evaluate_cancel_hold` for every `Repeat`, including OS auto-repeat that never
    /// comes through this function. A fresh press is deliberately not gated.
    pub(super) fn sweep_cancel_hold(&mut self, cx: &mut Context<Self>) -> bool {
        if self.historical {
            return false;
        }
        if !self.backend.read(cx).cancel_hold.is_armed() {
            return false;
        }
        self.evaluate_cancel_hold(PressKind::Repeat, cx)
    }

    /// Cancel the entry order under this panel's cursor for the built-in Tab/Delete route.
    ///
    /// Returns `false` when no entry is under the pointer so the key can continue propagating, for
    /// example to Tab focus navigation. A held key's per-order dedupe lives on the hold.
    pub fn cancel_hovered_order(&mut self, press: PressKind, cx: &mut Context<Self>) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        self.evaluate_cancel_hold(press, cx)
    }

    /// Spread this chart's sells across a band named on it, for both ways of naming one: the
    /// band drawn in Ctrl+S mode and the right-click entry on a Zone or Rect.
    ///
    /// `a` and `z` are the band's two prices. The authority check is the one its trading siblings
    /// make — this panel may be showing a core the group's Auto rail no longer trades, and this is a
    /// live bulk move. Every way this can end without a command is logged, because by the time it
    /// runs the band the user drew is already gone from the screen.
    pub(super) fn send_sells_to_zone(
        &mut self,
        core: CoreId,
        market: &str,
        a: f64,
        z: f64,
        cx: &mut Context<Self>,
    ) {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return;
        }
        if !self.workspace_action_allowed(self.backend.read(cx), core) {
            log::warn!(
                "sells to zone: {} market={market} is not authorized for this workspace group, nothing sent",
                moon_core::feed::core_label(core)
            );
            return;
        }
        self.backend.update(cx, |b, _| {
            crate::hotkeys::sells_to_zone(b, core, market, a, z)
        });
    }

    /// Split the order under this panel's cursor into `parts` for the Split Order hotkeys.
    ///
    /// The hotkey has no click of its own, so it addresses what the pointer addresses, exactly as
    /// the built-in Tab/Delete cancellation does. Only an order that HAS a live sell leg qualifies:
    /// the core splits the sell, and the pointer can equally rest on an entry, stop or trailing line
    /// of an order that has none. Anything else returns `false`, leaving the caller its market-level
    /// fallback rather than sending a command the core would discard.
    pub fn split_hovered_order(&mut self, parts: i32, cx: &mut Context<Self>) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        let Some(hover) = self.order_hover else {
            return false;
        };
        let (core, uid) = (hover.core, hover.uid);
        {
            let b = self.backend.read(cx);
            let Some(lines) = b.session.store().core(core).map(|data| &data.order_lines) else {
                return false;
            };
            let active = lines.order_state(uid).is_some_and(|state| state.active);
            let has_sell = lines
                .current_line_price(uid, LineKind::Sell)
                .is_some_and(|price| price.is_finite() && price > 0.0);
            if !(active && has_sell) {
                return false;
            }
        }
        let workspace_group = self.workspace_group.clone();
        self.backend.update(cx, |b, _| {
            if b.workspace_action_allows_core(workspace_group.as_deref(), core)
                && let Err(error) = b.session.split_order(core, uid, parts)
            {
                log::warn!("hotkey split hovered order failed: {error}");
            }
        });
        // Handled either way once a target was found. A refusal or a failed send must NOT report
        // "nothing hovered": the caller's fallback would then split a different order — the one on
        // its Main chart — which is the opposite of doing nothing.
        true
    }

    /// Record the interactive order line under the pointer and refresh its visual.
    ///
    /// Does not clear cancel-hold bookkeeping: the old per-hover `hotkey_cancelled` slot became a
    /// per-hold `addressed` set whose lifetime is the key, not this hover.
    pub(super) fn set_order_interaction(
        &mut self,
        next: Option<OrderHoverKey>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.order_hover == next {
            return false;
        }
        self.order_hover = next;
        self.apply_order_visual(cx)
    }

    pub(super) fn apply_order_visual(&mut self, cx: &mut Context<Self>) -> bool {
        let highlight = self.order_hover.map(|hover| (hover.core, hover.uid));
        let drag_preview = self
            .order_drag
            .as_ref()
            .map(|drag| (drag.core, drag.uid, drag.kind, drag.current_price as f32))
            .or_else(|| {
                self.pending_order_drag
                    .map(|pending| (pending.core, pending.uid, pending.kind, pending.price))
            });
        if self.chart.set_order_visual(highlight, drag_preview) {
            self.sync_orders_if_visible(cx, true);
            true
        } else {
            false
        }
    }

    pub(super) fn clear_settled_order_drag_preview(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pending) = self.pending_order_drag else {
            return false;
        };
        if pending.started.elapsed() >= ORDER_DRAG_PREVIEW_HOLD {
            self.pending_order_drag = None;
            return true;
        }

        let mut settled = false;
        {
            let b = self.backend.read(cx);
            if let Some(core_st) = b.session.store().core(pending.core) {
                let stop_failed = pending.kind == LineKind::Stop
                    && core_st.stop_moves_failed != pending.stop_moves_failed;
                match core_st.order_lines.order_state(pending.uid) {
                    Some(state) if state.active && !stop_failed => {
                        if let Some(price) = core_st
                            .order_lines
                            .current_line_price(pending.uid, pending.kind)
                        {
                            let eps = pending.price.abs() * 1e-5;
                            settled = (price - pending.price).abs() <= eps;
                        }
                    }
                    Some(_) | None => settled = true,
                }
            }
        }
        if settled {
            self.pending_order_drag = None;
        }
        settled
    }

    fn arm_order_drag_preview_timeout(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(ORDER_DRAG_PREVIEW_HOLD).await;
            let _ = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.clear_settled_order_drag_preview(cx) && this.apply_order_visual(cx) {
                        cx.notify();
                    }
                })
                .is_ok()
            });
        })
        .detach();
    }

    /// Hit-test order lines under `pos` once the cursor has moved past the Delphi pixel threshold.
    ///
    /// Separate-zone chart space uses the start-cross-only drag mode; the keyboard cancel route
    /// does not go through this — it asks `cancel_target_at` on every pixel.
    pub(super) fn sync_order_hover(&mut self, pos: (f32, f32), cx: &mut Context<Self>) -> bool {
        // Apply the Delphi threshold instead of hit-testing every raw mouse-move event.
        if !hover_probe_due(self.order_hover_probe, pos) {
            return false;
        }
        self.order_hover_probe = Some(pos);
        // Full line interaction belongs to the order book. In chart space, use the reduced hit
        // test for the click-to-cancel start cross only.
        let cross_only = self.chart_gesture_pane_at(pos).is_some();
        let next = self
            .hit_order_line(pos, OrderHitMode::Drag { cross_only }, cx)
            .map(|hit| OrderHoverKey {
                core: hit.core,
                uid: hit.uid,
                cancel: hit.on_start_cross,
            });
        self.set_order_interaction(next, cx)
    }

    /// Start dragging an order line when the press is allowed to grab it.
    ///
    /// Two ways in, and the configured gestures only ADD to what already worked:
    /// - the built-in single LEFT press, whatever modifiers it carries, exactly as before this
    ///   became configurable — a config with no usable move gesture never leaves a line immovable;
    /// - a configured Moonbot move gesture for that line's own side and direction, which is the
    ///   only route for the middle and right buttons and for the double-click bindings.
    ///
    /// `native_single` is the window's own "this is not the second press of a pair" answer, kept
    /// separate from `click_count`: the built-in grab requires both, while a double-click gesture
    /// deliberately wants the pair-second press this panel counted.
    pub(super) fn try_start_order_drag(
        &mut self,
        button: TradeMouseButton,
        click_count: usize,
        native_single: bool,
        pos: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        // Historical viewer: no orders. Rationale at `try_place_order_click`.
        if self.historical {
            return false;
        }
        // A live drag owns the line until ITS button is released. A second button pressed mid-drag
        // would otherwise replace the drag, and the first button's release would then find a drag
        // it does not own, drop the move on the floor and spring the line back.
        if self.order_drag.is_some() {
            return false;
        }
        // Dragging is the plain single left press and nothing else. The configured gestures are
        // Moonbot's bulk move-to-price (`try_move_orders_click`) and are answered before this: one
        // press that grabbed a line when it landed on one and moved the whole side when it did not
        // would be two different trades behind the same hand movement.
        if button != TradeMouseButton::Left || click_count > 1 || !native_single {
            return false;
        }
        // Order-line dragging belongs to the order book; a press on the plot never grabs a line.
        if self.chart_gesture_pane_at(pos).is_some() {
            return false;
        }
        let Some(hit) = self.hit_order_line(pos, OrderHitMode::Drag { cross_only: false }, cx)
        else {
            return false;
        };
        // The start cross is handled as click-to-cancel before dragging in `mouse_down_left`. Never
        // start a drag there, or a timing miss could move the order instead of cancelling it.
        if hit.on_start_cross {
            return false;
        }
        if !self.workspace_action_allowed(self.backend.read(cx), hit.core) {
            return false;
        }
        let price = hit.price as f64;
        let guard = self.backend.update(cx, |b, _| {
            b.preset_guards.hold(self.workspace_group.clone())
        });
        self.order_drag = Some(OrderDrag {
            _preset_guard: guard,
            core: hit.core,
            uid: hit.uid,
            order: hit.order,
            kind: hit.kind,
            pane: hit.pane,
            button,
            start_price: price,
            current_price: price,
            start_y: pos.1,
            pinned: hit.pinned,
        });
        let visual_changed = self.set_order_interaction(
            Some(OrderHoverKey {
                core: hit.core,
                uid: hit.uid,
                cancel: false,
            }),
            cx,
        );
        if !visual_changed {
            self.apply_order_visual(cx);
        }
        true
    }

    /// Preview and release resolve the same pointer position against the current scale.
    fn price_for_drag(&self, drag: &OrderDrag, y: f32) -> Option<f64> {
        let price = self.price_at_pane_y(drag.pane, y)?;
        let dy = (y - drag.start_y) / self.last_ppp.max(1.0);
        Some(drag_price(
            drag.kind,
            drag.pinned,
            dy,
            drag.start_price,
            price,
        ))
    }

    pub(super) fn update_order_drag(&mut self, pos: (f32, f32), cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.order_drag.as_ref() else {
            return false;
        };
        let Some(next) = self.price_for_drag(drag, pos.1) else {
            return false;
        };
        let pane = drag.pane;
        let price_changed = drag.current_price != next;
        if price_changed {
            if let Some(drag) = &mut self.order_drag {
                drag.current_price = next;
            }
            self.apply_order_visual(cx);
        }
        self.input.cursor = Some(pos);
        self.input.hovered_pane = Some(pane);
        self.sync_native_cursor(cx)
    }

    /// Finish a drag on the release of the button that started it.
    ///
    /// A release from any OTHER button leaves the drag live and returns `false`, so its handler
    /// keeps its normal behavior instead of committing someone else's gesture.
    pub(super) fn finish_order_drag(
        &mut self,
        button: TradeMouseButton,
        release_y: Option<f32>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.order_drag.as_ref().is_some_and(|d| d.button != button) {
            return false;
        }
        let Some(mut drag) = self.order_drag.take() else {
            return false;
        };
        drag.current_price = release_y
            .and_then(|y| self.price_for_drag(&drag, y))
            .unwrap_or(drag.start_price);
        if drag.current_price == drag.start_price {
            self.apply_order_visual(cx);
            return true;
        }
        // Match Moonbot drag routing:
        // - Buy/Sell replaces that order leg through `move_order`. The core performs cancel-and-new;
        //   a new crossing Sell limit in the order book executes at market. This avoids leaving the
        //   reserve-limit orphan that a separate `DoSellOrder` path would create.
        // - Stop/TakeProfit uses `move_order_stop_price` with an absolute price.
        let workspace_group = self.workspace_group.clone();
        // Live lines can report a partial fill before the slower table changes phase.
        let b = self.backend.read(cx);
        let entry_gone = drag.kind == LineKind::Buy
            && (order_row(b, drag.core, drag.uid)
                .is_some_and(|row| !cancel_hold::is_cancellable_status(&row.status))
                || !b
                    .session
                    .store()
                    .core(drag.core)
                    .and_then(|data| data.order_lines.order_state(drag.uid))
                    .is_some_and(|line| line.active && line.fill_pct <= 0.0));
        if entry_gone {
            log::warn!(
                "chart entry drag dropped: core={} uid={} is no longer an open entry, nothing sent",
                drag.core,
                drag.uid
            );
        }
        let sent = !entry_gone && self.backend.update(cx, |b, _| {
            if !b.workspace_action_allows_core(workspace_group.as_deref(), drag.core) {
                return false;
            }
            let price = drag.current_price;
            // Before moving a Sell line under panic sell, clear the panic flag for this order.
            // Otherwise the core's panic worker holds the price at the AllowedDrop floor and moves
            // it back. This matches Moonbot's manual "Stop Panic Sell" then line-drag sequence. Both
            // commands share the core queue, preserving order, while neighboring market orders stay
            // in panic mode because the flag is per-order.
            if drag.kind == LineKind::Sell
                && b.session
                    .store()
                    .core(drag.core)
                    .is_some_and(|d| d.order_lines.order_panic_sell(drag.uid))
            {
                match b.session.turn_order_panic_sell(drag.core, drag.uid, false) {
                    Ok(()) => log::info!(
                        "chart move sell line: dropping panic sell first, core={} uid={}",
                        drag.core,
                        drag.uid,
                    ),
                    Err(err) => log::warn!(
                        "chart move sell line: turn panic sell off failed, core={} uid={}: {err:#}",
                        drag.core,
                        drag.uid,
                    ),
                }
            }
            let result = match drag.kind {
                LineKind::Stop => b.session.move_order_stop_price(
                    drag.core,
                    drag.uid,
                    OrderLinePriceKind::StopLoss,
                    price,
                ),
                LineKind::TakeProfit => b.session.move_order_stop_price(
                    drag.core,
                    drag.uid,
                    OrderLinePriceKind::TakeProfit,
                    price,
                ),

                LineKind::Buy | LineKind::Sell => b.session.move_order(drag.core, drag.order, price),
                _ => return false,
            };
            match result {
                Ok(()) => {
                    log::info!(
                        "manual chart move line: core={} uid={} kind={:?} price={price:.8}",
                        drag.core,
                        drag.uid,
                        drag.kind,
                    );
                    true
                }
                Err(err) => {
                    log::warn!(
                        "manual chart move line failed: core={} uid={} kind={:?} price={price:.8}: {err:#}",
                        drag.core,
                        drag.uid,
                        drag.kind,
                    );
                    false
                }
            }
        });
        if sent {
            let stop_moves_failed = self
                .backend
                .read(cx)
                .session
                .store()
                .core(drag.core)
                .map_or(0, |data| data.stop_moves_failed);
            self.pending_order_drag = Some(PendingOrderDrag {
                core: drag.core,
                uid: drag.uid,
                kind: drag.kind,
                price: drag.current_price as f32,
                started: Instant::now(),
                stop_moves_failed,
            });
            self.apply_order_visual(cx);
            self.arm_order_drag_preview_timeout(cx);
        } else {
            self.pending_order_drag = None;
            self.apply_order_visual(cx);
        }
        sent
    }

    pub(super) fn sync_native_cursor(&mut self, cx: &App) -> bool {
        let cursor = self
            .input
            .cursor
            .and_then(|(x, y)| self.input.hovered_pane.map(|pane| (pane, x, y)));
        // In locked compare mode, publish the cursor price to peer charts in the tab. Each peer
        // renders a ghost horizontal line and its own volume/percentage through its Y mapping. This
        // bypasses GPUI notification because each peer schedules presentation when the price
        // changes; `None` clears the ghosts when the cursor leaves.
        if !self.ghost_peers.is_empty() {
            let price = cursor.and_then(|(pane, _x, y)| self.price_at_pane_y(pane, y));
            for peer in &self.ghost_peers {
                peer.set_price(price);
            }
        }
        let moved = self.chart.set_cursor(cursor);
        // A measuring caption reads the POINTER, not the market, so this is the only path that can
        // refresh it — a still market would otherwise leave it stating the moment the mouse left.
        // Costs one comparison on a chart that carries no such caption.
        let source = self.backend.read(cx).session.market_source();
        let measured = self.chart.sync_cursor_volumes(&source);
        moved || measured
    }
}

/// The session's send result and any refusal the originating window should display.
#[derive(Default)]
pub(crate) struct BookOrderSent {
    /// A successful send does not confirm that the order has filled.
    pub(crate) placed: bool,
    pub(crate) refusal: Option<String>,
}

impl BookOrderSent {
    /// Let the originating panel display one refusal for either a key or a pointer action.
    fn refused(reason: String) -> Self {
        Self {
            placed: false,
            refusal: Some(reason),
        }
    }
}

/// Check workspace access and manual terms before sending an order at the selected book price.
///
/// The caller resolves the target and price. The pointer position is only used for logging.
pub(crate) fn send_book_order(
    b: &mut Backend,
    workspace_group: Option<&str>,
    core: CoreId,
    market: &str,
    price: f64,
    intent: Placement,
    pos: (f32, f32),
) -> BookOrderSent {
    // A market gesture must never turn into a limit at the cursor price.
    let Placement::AtPrice { short, pending } = intent else {
        return BookOrderSent::default();
    };
    // Warn, not debug, and for the reason the identical guard on `move_orders_to_price`
    // states: a window that may not trade this core looks exactly like a gesture that
    // missed. The other refusals here really are "you aimed wrong" and stay on the channel.
    if !b.workspace_action_allows_core(workspace_group, core) {
        log::warn!(
            "manual order refused: {} market={market} is outside this window's \
             workspace, nothing sent",
            moon_core::feed::core_label(core)
        );
        return BookOrderSent::refused(
            rust_i18n::t!("errors.order_scope", market = market).to_string(),
        );
    }
    let terms = match b.manual_order_terms(core, market, price, short, None) {
        Ok(terms) => terms,
        Err((kind, reason)) => {
            log::warn!(
                "manual chart order blocked: {} market={market} reason={kind}",
                moon_core::feed::core_label(core)
            );
            return BookOrderSent::refused(reason);
        }
    };
    let Some(usd) = terms.size_usd else {
        return BookOrderSent::refused(
            rust_i18n::t!("errors.order_size", market = market).to_string(),
        );
    };
    let sent = if pending {
        // NOTHING derived from an entry price rides with a pending, because it has no entry
        // yet: the core prices it at the trigger moved by its own pending spread
        // (`pending_orders_spread` ships at 0.5%, more than a whole take profit on many
        // manual orders). That rules out `planned_sell`, an absolute price on the wire, and
        // it rules out queueing the visible stop, which is written onto the published order
        // as an absolute level computed from the entry. The core applies the exits it holds
        // when the order really opens: the generation this one waits behind, or its
        // strategy.
        //
        // KNOWN GAP, and the slot's hint states it rather than leaving the trader to find
        // it: `queue_visible_stop` is what carries an EDITED panel SL onto a manual-strategy
        // order, and pins a bare order's stop at its fill, so a pending gets neither: it
        // takes the strategy's stop, or the core's shared general level. Queueing it here
        // would not fix that — an intent matches the next order to appear within seconds,
        // while a pending may wait hours and then open at a price this side never saw. The real fix
        // is a per-order stop intent that survives until its own uid leaves the pending
        // state and is computed from the entry the core actually used; that is a feature,
        // and `docs-internal/HOTKEYS_UNIFIED_PLAN.md` carries it.
        b.session.place_pending_order(
            core,
            market.to_owned(),
            short,
            price,
            terms.size_base,
            terms.strategy_id,
            terms.exit,
            terms.sync_exit,
        )
    } else {
        // The visible stop rides with it, and a failed send takes it back: the step every
        // manual entry shares, the New Long key's market entry included.
        crate::hotkeys::send_manual_limit(b, core, market, price, short, &terms)
    };
    let placed = match sent {
        Ok(()) => {
            // The pointer position is in the SUCCESS line too, so a log holding both
            // outcomes shows where the accepting zone actually starts — a refusal alone
            // gives one side of the boundary and leaves the other to guesswork.
            log::info!(
                "manual chart order: {} market={market} side={} {}={price:.8} size={} usd={usd} at ({:.1}, {:.1})",
                moon_core::feed::core_label(core),
                if short { "short" } else { "long" },
                if pending { "trigger" } else { "price" },
                terms.size_base,
                pos.0,
                pos.1
            );
            true
        }
        Err(err) => {
            log::warn!(
                "manual chart order failed: {} market={market} price={price:.8}: {err:#}",
                moon_core::feed::core_label(core)
            );
            return BookOrderSent::refused(rust_i18n::t!("core_expert.svc_not_sent").to_string());
        }
    };
    BookOrderSent {
        placed,
        refusal: None,
    }
}

#[cfg(test)]
mod tests;
