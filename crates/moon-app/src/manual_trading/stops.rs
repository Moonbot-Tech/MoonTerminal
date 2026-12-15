//! Manual stop overlays and pending stop reconciliation.

use super::state::{ManualEdit, ManualTrading, ManualView};
use super::terms::{signed_stop_pct, stop_write_is_redundant};
use super::types::{
    ManualStop, PENDING_STOP_TTL, PIN_MATCH_TTL, PendingStop, PinStep, StopIntent,
    pin_at_fill_step, stop_price,
};
use moon_core::config::{GroupExitSettings, ManualStratState};
use moon_core::feed::OrderLinePriceKind;
use moon_core::session::{CoreId, SessionManager};
use std::time::Instant;

impl ManualView<'_> {
    /// Whether this core repeats Moonbot's own stop rule for manual-strategy orders.
    ///
    /// See [`ManualStratState::mb_logic`]. On for a core that has never had this state at all, so
    /// the answer is the same before and after the first selection is stored.
    pub fn ms_mb_logic(self, core: CoreId) -> bool {
        self.stored_manual_strat(core)
            .map(|stored| stored.mb_logic)
            .unwrap_or_else(|| ManualStratState::default().mb_logic)
    }
}

impl ManualEdit<'_> {
    /// Set this core's Moonbot-stop-rule switch. Local state; nothing is sent.
    pub fn set_ms_mb_logic(&mut self, core: CoreId, on: bool) {
        if self.view().ms_mb_logic(core) == on {
            return;
        }
        let mut next = self
            .view()
            .stored_manual_strat(core)
            .cloned()
            .unwrap_or_default();
        next.mb_logic = on;
        self.update_server(core, |server| server.manual_strategy = Some(next.clone()));
    }
}

impl ManualView<'_> {
    /// Who owns this core's stop right now, and what it is.
    ///
    /// Read LIVE from the strategy the core will apply, not from the exit overlay: while the rule
    /// is on nothing here can edit the stop, so there is no local adjustment to preserve, and the
    /// overlay is a snapshot that would keep reporting a number the strategy has since moved away
    /// from. It also settles the case the overlay cannot express — the strategy is in force but its
    /// value is unreadable — which must be STATED rather than filled in from the saved generation,
    /// a different number that no order will carry.
    pub fn manual_stop(self, core: CoreId) -> ManualStop {
        if !self.ms_mb_logic(core) {
            return ManualStop::Free;
        }
        let Some(strategy_id) = self.manual_strat_active(core) else {
            return ManualStop::Free;
        };
        let Some(source) = self.exit_source_strategy(core, strategy_id) else {
            return ManualStop::Unknown;
        };
        let Some((on, pct, _)) = self.strategy_exit(core, source) else {
            return ManualStop::Unknown;
        };
        ManualStop::Strategy {
            on,
            pct: GroupExitSettings::canonical_stop_loss_pct(signed_stop_pct(Some(pct)))
                .unwrap_or(0.0),
        }
    }

    /// Whether the stop on screen belongs to the strategy and must not be edited here.
    ///
    /// The one predicate behind both halves of that promise: the toolbar disables its SL control
    /// with it, and `edit_group_exit` swallows a stop edit that reaches it by another route — a
    /// popup left open as the mode came on. Without the second half such an edit would fall through
    /// to the SAVED generation, quietly moving a value the trader cannot see.
    pub fn manual_stop_locked(self, core: CoreId) -> bool {
        self.manual_stop(core).locked()
    }
}

impl ManualEdit<'_> {
    /// Queue the visible stop for the order about to be placed, so the order keeps the stop the
    /// trader set for IT.
    ///
    /// Two cases, two moments:
    /// - with no manual strategy the core arms the order's stop from its general drop level, which
    ///   the barrier sets to the visible SL ahead of the order — exact, from the fill — but which
    ///   the NEXT order's barrier rewrites for every bare position at once. The stop is therefore
    ///   pinned at the fill, at the very price the core already arms ([`StopIntent::AtFill`]);
    /// - with a manual strategy and Moonbot's stop rule off, the visible stop overrides the
    ///   strategy's, and must be fixed BEFORE the fill or the strategy fixes its own then
    ///   ([`StopIntent::Now`]).
    ///
    /// Args:
    ///     core: Core the order goes to.
    ///     market: Market it is placed on.
    ///     price: Clicked price; the stop is measured from the fill it is expected to get.
    ///     short: Position side; a short's stop sits ABOVE its entry.
    ///     exit: Visible exit generation the order was composed under.
    ///
    /// Returns:
    ///     Whether a stop was queued, so a failed send cancels this click's and nobody else's.
    pub fn queue_visible_stop(
        &mut self,
        core: CoreId,
        market: &str,
        price: f64,
        short: bool,
        exit: GroupExitSettings,
    ) -> bool {
        let Some(strategy_id) = self.view().manual_strat_active(core) else {
            return self.desk().queue_bare_stop(core, market, short, exit);
        };
        // Moonbot's own rule, and the default: a manual-strategy order's stop is the strategy's (or
        // its hook's), full stop. There is nothing to override because nothing here was editable —
        // `manual_stop_locked` held the SL control shut — so the whole per-order write is off.
        if self.view().ms_mb_logic(core) {
            return false;
        }
        // What the trader SEES while MS is on, which is the overlay — the saved generation is not
        // on screen in this mode and must not be what the order gets.
        let (stop_on, stop_pct) = self
            .view()
            .manual_exit_overlay(core)
            .map(|ms| (ms.stop_on, ms.stop_pct))
            .unwrap_or((exit.stop_loss_enabled, exit.stop_loss_pct));
        // The strategy already puts this exact stop on the order, so saying it again costs a round
        // trip and makes the line visibly jump from the strategy's level to an identical one. The
        // per-order write exists to OVERRIDE the strategy; with nothing to override there is
        // nothing to send. Right after a selection this is the common case, because
        // `seed_exit_from_strategy` sets the screen to the strategy's own values.
        // Against the strategy the core will ACTUALLY read the stop from — the hook's when one is
        // set. Comparing with the selected strategy's own number while a hook supplies the real one
        // is how a visible -3% silently became the hook's -4.51% on 2026-09-01. A hook that names no
        // row here answers `None`, and an unknown stop is never equal to the visible one: the write
        // goes out.
        if let Some(source) = self.view().exit_source_strategy(core, strategy_id)
            && let Some((strat_on, strat_pct, _)) = self.view().strategy_exit(core, source)
        {
            // Exact equality because both sides come out of `signed_stop_pct`: the overlay compared
            // against was produced from the same strategy field by the same conversion, so an
            // untouched stop matches exactly and only a real edit differs. With both sides disabled
            // there is no percentage on screen to differ.
            if stop_write_is_redundant((strat_on, strat_pct), (stop_on, stop_pct)) {
                log::debug!(
                    "core {} market {market}: the visible stop equals the strategy's, no per-order \
                     write",
                    moon_core::feed::core_label(core)
                );
                return false;
            }
        }
        // From where the order is expected to FILL, not from the click: a long clicked above the
        // ask fills at the ask, and a stop measured from the click sat that much higher.
        let entry = self.view().manual_expected_fill(core, market, price, short);
        let level = stop_price(entry, f64::from(stop_pct), short);
        // A stop that is ON but has no price is not something this write can express: without a
        // fixed level the core resolves it from the wire, the strategy or ClientSettings — the very
        // sources this exists to override — so the order would silently keep the stop the trader is
        // trying to replace. Better to send nothing and leave the strategy's own in place than to
        // send a form that means something else.
        if stop_on && level.is_none() {
            log::warn!(
                "core {} market {market}: visible stop {stop_pct}% yields no price at {entry}, no \
                 per-order write",
                moon_core::feed::core_label(core)
            );
            return false;
        }
        let form = moon_core::feed::OrderStopsForm {
            sl: Some(moon_core::feed::StopGroupEdit {
                on: stop_on,
                // A FIXED price, not the percentage mode: the percentage mode resolves its level
                // from the wire, the strategy, or ClientSettings — and the strategy is exactly the
                // source this exists to override.
                fixed: stop_on && level.is_some(),
                price: level.unwrap_or(0.0),
            }),
            ..Default::default()
        };
        self.desk()
            .queue_stop_intent(core, market, short, StopIntent::Now(form));
        true
    }

    /// Queue the stop-loss a position's closing orders hold, so the limit close the core is about
    /// to put in their place keeps it.
    ///
    /// Called by the Assets `Order` button right before it sends the close; see
    /// [`super::selectors::position_stops_to_carry`] for why the core's new order has no stop of its
    /// own. Each stop goes out the way a dragged stop line does — that one price through
    /// `move_order_stop_price` — the moment the new order appears, through the same queue a click
    /// on the chart uses. A position with no stop queues nothing, and its close stays as the core
    /// makes it.
    ///
    /// Args:
    ///     core: Core holding the position.
    ///     market: Core market name the close command addresses.
    ///
    /// Returns:
    ///     How many stops were queued, so a close that failed to send can take back exactly those.
    pub fn queue_position_stop_carry(&mut self, core: CoreId, market: &str) -> usize {
        let stops = self
            .session
            .store()
            .core(core)
            .map(|data| super::selectors::position_stops_to_carry(&data.orders, market))
            .unwrap_or_default();
        for &(short, price) in &stops {
            log::info!(
                "core {} market {market}: carrying the position's stop {price} (short={short}) onto \
                 its limit close",
                moon_core::feed::core_label(core)
            );
            self.desk()
                .queue_stop_intent(core, market, short, StopIntent::Carry(price));
        }
        stops.len()
    }

    /// Drop a queued visible stop whose order never went out; see [`StopDesk::cancel_pending_stop`].
    pub fn cancel_pending_stop(&mut self, core: CoreId, market: &str) {
        self.desk().cancel_pending_stop(core, market);
    }

    /// Apply each queued stop to the manual order it belongs to; see [`StopDesk::tick`].
    ///
    /// Returns whether anything was applied, so the caller knows to repaint.
    pub fn tick_pending_stops(&mut self) -> bool {
        self.desk().tick()
    }

    /// The per-order stop queue of this state, over the same sessions.
    fn desk(&mut self) -> StopDesk<'_> {
        StopDesk {
            state: &mut *self.state,
            session: self.session,
        }
    }
}

/// The per-order stop queue on its own: the manual-trading state and the sessions it sends
/// through, without the configuration and Settings draft a [`ManualEdit`] also carries.
///
/// The terminal reaches it through [`ManualEdit`]. The Mini App's chart order — hosted by the
/// terminal and by the station, neither with a window group behind it — queues and ticks its stops
/// through it directly, so matching a stop to its order and pinning it at the fill exist once.
pub struct StopDesk<'a> {
    /// Manual-trading state; only its stop queues are read and written here.
    pub state: &'a mut ManualTrading,
    /// Core sessions: the order lines a stop is matched against and the channel it is sent on.
    pub session: &'a SessionManager,
}

impl StopDesk<'_> {
    /// Queue the stop a BARE manual order (no manual strategy) carries, to be pinned at its fill.
    ///
    /// The core arms such an order's stop from its general drop level, which the exit barrier sets
    /// to `exit`'s stop ahead of the order — exact, from the fill — but which the NEXT order's
    /// barrier rewrites for every bare position at once. The stop is therefore pinned at the fill,
    /// at the very price the core already arms ([`StopIntent::AtFill`]).
    ///
    /// Args:
    ///     core: Core the order goes to.
    ///     market: Market it is placed on.
    ///     short: Position side; a short's stop sits ABOVE its entry.
    ///     exit: Exit generation the order waits behind.
    ///
    /// Returns:
    ///     Whether a stop was queued, so a failed send cancels this order's and nobody else's.
    pub fn queue_bare_stop(
        &mut self,
        core: CoreId,
        market: &str,
        short: bool,
        exit: GroupExitSettings,
    ) -> bool {
        // A stop switched off goes out off through the barrier and has nothing to pin; a zero
        // distance is no stop either. The percent is the one the barrier stores in the core —
        // snapped to its 0.1% grid — so the pin lands on the very price the core arms and the
        // line does not move.
        let pct = GroupExitSettings::wire_stop_loss_pct(exit.stop_loss_pct).unwrap_or(0.0);
        if exit.stop_loss_enabled && pct < 0.0 {
            self.queue_stop_intent(core, market, short, StopIntent::AtFill { pct });
            return true;
        }
        false
    }

    /// Remember what to write to the next order of this side that appears in `market`.
    ///
    /// Queued per click, not one per market: two quick clicks must each find their own order,
    /// or the first order takes the second click's stop and the second keeps none.
    fn queue_stop_intent(&mut self, core: CoreId, market: &str, short: bool, intent: StopIntent) {
        let before_uids = self
            .session
            .store()
            .core(core)
            .map(|data| {
                data.order_lines
                    .iter_market(market)
                    .map(|order| order.uid)
                    .collect()
            })
            .unwrap_or_default();
        self.state
            .pending_stops
            .entry((core, market.to_string()))
            .or_default()
            .push_back(PendingStop {
                before_uids,
                short,
                intent,
                at: Instant::now(),
            });
    }

    /// Drop a queued visible stop whose order never went out.
    ///
    /// A pending stop waits for the next order to appear in its market, so an order command that
    /// failed to send must take its stop with it rather than leave it to catch an unrelated one.
    pub fn cancel_pending_stop(&mut self, core: CoreId, market: &str) {
        let key = (core, market.to_string());
        // The click that failed is the one queued last; earlier clicks still wait for theirs.
        let dropped = self
            .state
            .pending_stops
            .get_mut(&key)
            .and_then(|queue| queue.pop_back())
            .is_some();
        if self
            .state
            .pending_stops
            .get(&key)
            .is_some_and(|queue| queue.is_empty())
        {
            self.state.pending_stops.remove(&key);
        }
        if dropped {
            log::debug!(
                "core {} market {market}: dropped the queued stop, its order never went out",
                moon_core::feed::core_label(core)
            );
        }
    }

    /// Apply each queued stop to the manual order it belongs to: an override the moment the core
    /// publishes the order, a pin once the order's entry has filled.
    ///
    /// The terminal ticks its own state through [`ManualEdit::tick_pending_stops`]; the Mini App
    /// ticks its own, on the bot's owner loop.
    ///
    /// A manual order placed WITH a strategy takes its stop from that strategy at the fill, so the
    /// generation the terminal pushes ahead of the order never reaches it — which is why an
    /// on-screen stop of -3% ended up as the strategy's own. The order therefore gets its stop
    /// individually, as an absolute price, the same way the Active-order dialog sets one. A bare
    /// order's pin waits for the fill instead, with no deadline: a limit clicked away from the book
    /// may rest for hours, and its stop must still be measured from wherever it finally fills.
    ///
    /// Returns whether anything was applied, so the caller knows to repaint.
    pub fn tick(&mut self) -> bool {
        if self.state.pending_stops.is_empty() && self.state.stops_at_fill.is_empty() {
            return false;
        }
        let mut applied = Vec::new();
        for ((core, market), queue) in &self.state.pending_stops {
            // Uids already given to an earlier click of this tick, or already waiting for a pin:
            // each order takes ONE intent, the oldest still looking for it.
            let mut claimed: Vec<u64> = Vec::new();
            for (index, pending) in queue.iter().enumerate() {
                let ttl = match pending.intent {
                    StopIntent::Now(_) | StopIntent::Carry(_) => PENDING_STOP_TTL,
                    StopIntent::AtFill { .. } => PIN_MATCH_TTL,
                };
                if pending.at.elapsed() >= ttl {
                    applied.push((*core, market.clone(), index, None));
                    continue;
                }
                let uid = self.session.store().core(*core).and_then(|data| {
                    data.order_lines
                        .iter_market(market)
                        .find(|order| {
                            order.closed_ms.is_none()
                            && !pending.before_uids.contains(&order.uid)
                            && !claimed.contains(&order.uid)
                            && !self.state.stop_bound_uids.contains(&(*core, order.uid))
                            // A pin is for a BARE order: a bot or strategy order opening on the
                            // same market inside the window must never take a manual click's stop.
                            && (!matches!(pending.intent, StopIntent::AtFill { .. })
                                || order.strat_id == 0)
                            // A carried position stop is for the core's limit close, which holds
                            // the position the moment it appears; a fresh entry of a bot or a click
                            // opening on this market inside the window does not, and must not take
                            // the old position's stop. Read from the order table: the lines carry
                            // no phase. A close the table has not published yet waits a tick.
                            && (!matches!(pending.intent, StopIntent::Carry(_))
                                || data
                                    .orders
                                    .iter()
                                    .any(|row| row.uid == order.uid && row.filled))
                            // A stop is queued only for an IMMEDIATE order, so a row still waiting on
                            // its trigger is never that order. The core publishes a pending in the
                            // ordinary order stream the moment it is created, so without this a
                            // pending gesture fired within the TTL of an immediate click would take
                            // that order's absolute stop — computed for an entry the pending has not
                            // reached — and leave the order it was meant for unstopped.
                            //
                            // `pending` clears when the trigger FIRES, so this flag alone leaves a
                            // window; the side below narrows what is left, and it is the same
                            // pre-existing race any other new row in the market has always been in.
                            // The full answer is to pick by lowest `seq` among side-matching
                            // candidates — see the plan's debt list.
                            && !order.pending
                            && order.is_short == pending.short
                        })
                        .map(|order| order.uid)
                });
                if let Some(uid) = uid {
                    claimed.push(uid);
                    applied.push((*core, market.clone(), index, Some((uid, pending.intent))));
                }
            }
        }
        // Remove from the back so earlier indices stay valid.
        applied.sort_by(|a, b| (a.0, &a.1, b.2).cmp(&(b.0, &b.1, a.2)));
        let mut sent = false;
        for (core, market, index, target) in applied {
            let key = (core, market.clone());
            if let Some(queue) = self.state.pending_stops.get_mut(&key) {
                queue.remove(index);
                if queue.is_empty() {
                    self.state.pending_stops.remove(&key);
                }
            }
            let Some((uid, intent)) = target else {
                log::warn!("pending stop for core={core} market={market} expired unapplied");
                continue;
            };
            // Whatever happens next, this order has had its click: a later intent queued before it
            // appeared must not bind to it again.
            self.state.stop_bound_uids.insert((core, uid));
            let result = match intent {
                StopIntent::Now(form) => self.session.update_order_stops(core, uid, form),
                StopIntent::Carry(price) => self.session.move_order_stop_price(
                    core,
                    uid,
                    OrderLinePriceKind::StopLoss,
                    price,
                ),
                StopIntent::AtFill { pct } => {
                    log::info!(
                        "core {core} market {market} order {uid}: stop {pct}% to pin at the fill"
                    );
                    self.state.stops_at_fill.insert((core, uid), pct);
                    continue;
                }
            };
            match result {
                Ok(()) => {
                    log::info!("core {core} market {market} order {uid}: applying the queued stop");
                    sent = true;
                }
                Err(error) => {
                    log::warn!("pending stop failed: core={core} order={uid}: {error:#}");
                }
            }
        }
        let pinned = self.pin_filled_stops();
        self.forget_closed_bound_uids();
        sent | pinned
    }

    /// Forget bound uids whose orders have closed, so the set stays as small as the number of live
    /// manual orders.
    ///
    /// Liveness comes from the order LINES, not the order table: a new order reaches the lines
    /// first and the table only on its own, slower publication, so a table lookup would forget a
    /// just-bound order and let a later click bind to it again.
    fn forget_closed_bound_uids(&mut self) {
        if self.state.stop_bound_uids.is_empty() {
            return;
        }
        let store = self.session.store();
        self.state.stop_bound_uids.retain(|(core, uid)| {
            store.core(*core).is_some_and(|data| {
                data.order_lines
                    .order_state(*uid)
                    .is_some_and(|state| state.active)
            })
        });
    }

    /// Pin the stop of every bare order whose entry has filled; see [`pin_at_fill_step`].
    ///
    /// Returns whether anything was sent.
    fn pin_filled_stops(&mut self) -> bool {
        let mut done = Vec::new();
        let mut sent = false;
        for (&(core, uid), &pct) in &self.state.stops_at_fill {
            let data = self.session.store().core(core);
            let row = data.and_then(|data| data.orders.iter().find(|row| row.uid == uid));
            // Not in the order table yet is not "closed": the binding came from the order lines,
            // which the core's new order reaches first, and the table follows on its own slower
            // publication. Dropping here lost every pin (BB1 FIGHTUSDT, 2026-12-01). Only an order
            // the lines no longer hold open is gone.
            let alive = data.is_some_and(|data| {
                data.order_lines
                    .order_state(uid)
                    .is_some_and(|state| state.active)
            });
            let step = match row {
                Some(row) => pin_at_fill_step(row, pct),
                None if alive => PinStep::Wait,
                None => PinStep::Drop,
            };
            let price = match step {
                PinStep::Wait => continue,
                PinStep::Drop => {
                    done.push((core, uid));
                    continue;
                }
                PinStep::Write(price) => price,
            };
            log::info!(
                "core {core} order {uid}: pinning the stop at {price} ({pct}% from the fill at {})",
                row.map(|row| row.buy_price).unwrap_or_default()
            );
            // One attempt. The send fails only when the core has no session at all, and the next
            // tick would fail the same way ten times a second; the order then keeps the core's
            // shared stop, which is what the warning says.
            done.push((core, uid));
            // As a dragged stop line goes: alone on a core from 7.73 N11, so a trailing or take
            // profit changed meanwhile survives the pin, and inside the whole set on an older one.
            match self
                .session
                .move_order_stop_price(core, uid, OrderLinePriceKind::StopLoss, price)
            {
                Ok(()) => sent = true,
                Err(error) => log::warn!(
                    "stop pin not sent, the order keeps the core's shared stop: core={core} \
                     order={uid}: {error:#}"
                ),
            }
        }
        for key in done {
            self.state.stops_at_fill.remove(&key);
        }
        sent
    }
}
