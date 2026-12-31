//! Toolbar metric popups (TP/SL/Lev): open-state reconciliation, editor seeding, and guarded edits
//! bound to the settings, strategy or market captured at open time.

use gpui::*;

use moon_ui::{MoonInputState, MoonSliderEvent, MoonSliderState};

use moon_core::feed::ClientSettingsEdit;

use crate::controls;
use crate::controls::toolbar::{FoldedEditors, TradePlace};

use super::Shell;

#[cfg(test)]
mod tests;

impl Shell {
    /// Opening a field and returning it to a button can leave every trade value unchanged.
    /// Invalidate the exact cached mounts, including the previous owner on close or transfer.
    pub(super) fn repaint_trade_editors(
        &self,
        previous: &mut [Option<EntityId>; 3],
        cx: &mut Context<Self>,
    ) {
        let active = [
            self.open_metric_popup
                .as_ref()
                .and_then(|open| open.place.as_ref()),
            self.size_edit
                .as_ref()
                .and_then(|(_, cell)| cell.place.as_ref()),
            self.sell_edit
                .as_ref()
                .and_then(|(_, cell, _)| cell.place.as_ref()),
        ]
        .map(|place| place.and_then(TradePlace::cached_mount));
        for (old, current) in previous.iter_mut().zip(active) {
            if let Some(mount) = current {
                App::notify(cx, mount);
            }
            if *old != current
                && let Some(mount) = *old
            {
                App::notify(cx, mount);
            }
            *old = current;
        }
    }

    /// A size input on a different copy must not shift this strip's visible interval.
    pub(crate) fn editing_size_at(
        &self,
        place: &moon_core::config::presets::sections::bars::PlaceId,
    ) -> Option<usize> {
        let cell = &self.size_edit.as_ref()?.1;
        (cell.place.as_ref()?.id() == place).then_some(cell.index)
    }

    /// A child picker owns its outside presses. A preset field is part of More itself:
    /// dismissing More is a normal blur, so commit only its own pending sell percentage.
    pub(crate) fn overflow_editors(
        &self,
        keys: &[SharedString],
        focused: bool,
        window: &Window,
        cx: &App,
    ) -> (bool, Option<EntityId>) {
        let contains = |place: &TradePlace| keys.contains(place.key());
        let popup = self
            .open_metric_popup
            .as_ref()
            .and_then(|open| open.place.as_ref())
            .is_some_and(contains);
        let sell = self
            .sell_edit
            .as_ref()
            .and_then(|(_, cell, _)| cell.place.as_ref())
            .filter(|place| contains(place))
            .map(|place| place.mount);
        let inline = focused
            && ((sell.is_some() && self.sell_input.read(cx).focus_handle(cx).is_focused(window))
                || (self
                    .size_edit
                    .as_ref()
                    .and_then(|(_, cell)| cell.place.as_ref())
                    .is_some_and(contains)
                    && self.size_input.read(cx).focus_handle(cx).is_focused(window)));
        let nested = popup || self.header_places.in_menu(keys, cx) || (focused && !inline);
        (nested, sell)
    }

    /// Accept a sell percentage once on Enter, blur, or deliberate dismissal of the
    /// overflow that owns this input. Removing a trigger still cancels through release_trade_place.
    pub(crate) fn finish_sell_edit(
        &mut self,
        dismissal: Option<(EntityId, &mut Window)>,
        cx: &mut Context<Self>,
    ) {
        if super::editor::gate::is_edited(self.backend.read(cx), self.window_handle) {
            return;
        }
        if let Some((mount, window)) = dismissal {
            let place = self
                .sell_edit
                .as_ref()
                .and_then(|(_, cell, _)| cell.place.as_ref());
            if place.is_none_or(|place| place.mount != mount) {
                return;
            }
            crate::hotkeys::release_field_focus(&self.sell_input, window, cx);
        }
        self.reconcile_presets(cx);
        let Some((_, cell, original)) = self.sell_edit.take() else {
            return;
        };
        let raw = self.sell_input.read(cx).value();
        if raw.as_ref() != original
            && let Ok(v) = raw.trim().replace(',', ".").parse::<f64>()
            && v.is_finite()
            && v >= 0.0
        {
            self.backend.update(cx, |b, bcx| {
                b.edit_group_exit(
                    &self.group,
                    ClientSettingsEdit::SetFixedSellPct {
                        slot: cell.index + 1,
                        pct: v,
                    },
                );
                b.order_size_rev = b.order_size_rev.wrapping_add(1);
                bcx.notify();
            });
        }
        cx.notify();
    }

    /// Return the long-lived input only to the face that started editing the cell.
    pub(crate) fn trade_input(
        &self,
        sell: bool,
        place: Option<&TradePlace>,
    ) -> Option<(usize, Entity<MoonInputState>)> {
        let (cell, input) = if sell {
            (&self.sell_edit.as_ref()?.1, &self.sell_input)
        } else {
            (&self.size_edit.as_ref()?.1, &self.size_input)
        };
        (cell.place.as_ref() == place).then(|| (cell.index, input.clone()))
    }

    /// Another copy of this metric can be lit without owning the editor.
    pub(crate) fn shows_metric(
        &self,
        metric: controls::TradeMetric,
        place: Option<&TradePlace>,
    ) -> bool {
        self.open_metric_popup
            .as_ref()
            .is_some_and(|open| open.metric == metric && open.place.as_ref() == place)
    }

    /// A covered tab or a fold can remove a trigger without changing the preset.
    /// Cancel before blur so an unsaved S value cannot commit through a disappearing input.
    pub(crate) fn release_trade_place(
        &mut self,
        mount: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lost = |place: &TradePlace| place.mount == mount;
        let folded = FoldedEditors {
            size: self
                .size_edit
                .as_ref()
                .and_then(|(_, cell)| cell.place.as_ref())
                .is_some_and(lost),
            sell: self
                .sell_edit
                .as_ref()
                .and_then(|(_, cell, _)| cell.place.as_ref())
                .is_some_and(lost),
            metric: self
                .open_metric_popup
                .as_ref()
                .and_then(|open| open.place.as_ref())
                .is_some_and(lost),
        };
        if folded != FoldedEditors::default() {
            self.close_folded_editors(folded, window, cx);
            cx.notify();
        }
    }

    /// Drop an open metric popup that no longer belongs where it was opened.
    ///
    /// Two classes of change can orphan it, neither of which produces an event to hang this on, so
    /// both are reconciled at render time like the state polled by the panels:
    ///
    /// * **the metric stopped being editable** (its SL toggle switched off, the manual strategy
    ///   armed, or Auto scope switched to Overview and no longer names a leverage core).
    ///   `MoonPopover` then renders only a disabled trigger and fires no `on_open_change`,
    ///   so the popup vanishes while the state stays `Some` — and pops back open, unclicked, the
    ///   moment the metric is available again, holding values seeded before the change.
    /// * **the edit target changed underneath it.** A different selected core or Main chart market
    ///   moves leverage; Auto Overview removes its target altogether. Group-local TP and SL
    ///   deliberately keep the same address across core
    ///   changes. Event handlers resolve the address when they fire, so availability alone cannot
    ///   distinguish a stale leverage popup from a live one.
    ///
    /// Lives beside the state it guards rather than in the frame-composition module, so the next
    /// rule added to [`controls::TradeMetric`] is edited within sight of it.
    pub(super) fn reconcile_metric_popup(&mut self, window: &mut Window, cx: &App) {
        let stale = self.open_metric_popup.as_ref().is_some_and(|open| {
            let b = self.backend.read(cx);
            !open.is_live(b, &self.group)
        });
        if stale {
            self.close_folded_editors(
                controls::toolbar::FoldedEditors {
                    metric: true,
                    ..Default::default()
                },
                window,
                cx,
            );
        }
    }

    /// Commit a group-exit edit on behalf of the open TP or SL popup.
    ///
    /// Refuses when the popup is not open for `metric`, or when the address it was seeded from is
    /// no longer the one this metric resolves to. That check has to happen HERE, at event time:
    /// [`Self::reconcile_metric_popup`] takes a stale popup off the screen, but only at the next
    /// render, and repaints pass three stacked throttles. A slider drag inside that window would
    /// otherwise continue changing the no-longer-visible core or leverage market.
    pub(super) fn commit_metric_edit(
        &mut self,
        metric: controls::TradeMetric,
        edit: ClientSettingsEdit,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open_metric_popup.as_mut() else {
            return;
        };
        if open.metric != metric {
            return;
        }
        let b = self.backend.read(cx);
        if !open.is_live(b, &self.group) {
            self.open_metric_popup = None;
            cx.notify();
            return;
        }
        let main_tp = matches!(edit, ClientSettingsEdit::EngageMainTakeProfit);
        let value = self.backend.update(cx, |b, bcx| {
            // Opening TP also turns off the fixed-sell light in cached chart and panel rows.
            if b.edit_group_exit(&self.group, edit) && main_tp {
                b.order_size_rev = b.order_size_rev.wrapping_add(1);
                bcx.notify();
            }
            metric.current(b, &self.group)
        });
        if main_tp {
            return;
        }
        // Echo the stored grid point, which can differ from the typed number.
        let Some(value) = value else { return };
        let (input, text) = match metric {
            controls::TradeMetric::Tp => (self.tp_input.clone(), controls::fmt_field2(value)),
            controls::TradeMetric::Sl => {
                (self.sl_input.clone(), controls::fmt_field2_signed(value))
            }
            controls::TradeMetric::Lev => return,
        };
        open.field_text.clone_from(&text);
        self.live_set_field(input, text, cx);
    }

    /// Programmatic dismissal applies to the current metric regardless of its host.
    pub(crate) fn set_metric_popup_open(
        &mut self,
        metric: controls::TradeMetric,
        open: bool,
        exit_target: Option<&controls::MetricTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self
            .open_metric_popup
            .as_ref()
            .filter(|_| !open)
            .and_then(|p| p.place.clone());
        self.set_placed_metric_open(metric, open, exit_target, place.as_ref(), window, cx);
    }

    /// Open or close only the popup belonging to the triggering placement.
    ///
    /// Opening seeds the slider and field with the current group or leverage-target value.
    ///
    /// The `EngageMainTakeProfit` edit goes out ONLY on OPENING TP. `MoonPopover` fires
    /// `on_open_change` for every close — a click elsewhere, Escape, a second click on the trigger —
    /// and none of those is the user acting on TP. Closing therefore only clears UI state.
    ///
    /// Opening is a no-op unless both the target and its seed value exist. Group-local TP and SL
    /// always satisfy that guard; leverage still needs a core, Main-chart market, and known value.
    /// Without the guard, its long-lived editor could show stale data from the previous target.
    pub(crate) fn set_placed_metric_open(
        &mut self,
        metric: controls::TradeMetric,
        open: bool,
        exit_target: Option<&controls::MetricTarget>,
        place: Option<&TradePlace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            let b = self.backend.read(cx);
            if !TradePlace::matches(place, b, &self.group, None) {
                return;
            }
            // BOTH an address and a value to show, or the popup does not open at all.
            //
            // The editors are long-lived entities: they keep whatever the LAST popup left in them.
            // Group-local TP and SL always have a complete value. Leverage seeding can still give
            // up when there is no active core, Main-chart market, or leverage entry; opening its
            // editor in that state would display the previous core's or coin's number as current.
            // For leverage that is not merely misleading: Apply sends the FIELD, which the user need
            // never have touched, straight to the exchange.
            //
            // This is a backstop, not the user-facing rule: the toolbar folds the same readiness
            // into the button's enabled state, so a button that cannot open is drawn disabled rather
            // than swallowing the click.
            let Some(target) = metric.target(b, &self.group) else {
                return;
            };
            // A detect can change the owner before the button is redrawn.
            // Opening TP already clears a preset, before the first field edit.
            if (metric != controls::TradeMetric::Lev || exit_target.is_some())
                && exit_target != Some(&target)
            {
                return;
            }
            if metric.seed_value(b, &self.group).is_none() {
                return;
            }
            // The coin's stated maximum leverage, read ONCE here so the range the slider is seeded
            // with and the figure the popup later compares against cannot come from two different
            // reads. Zero for TP and SL, which have no coin, and zero when the exchange has stated
            // no maximum for this market.
            //
            // Through the SAME resolver the row and the popover use, so all three agree by
            // construction rather than by three matching copies of one match.
            let lev_coin_max = match metric {
                controls::TradeMetric::Lev => self
                    .limits_for(Some(&target), cx)
                    .0
                    .map(|limits| limits.max_leverage)
                    .unwrap_or(0),
                _ => 0,
            };
            // Recorded BEFORE the seed and before any edit goes out, so both address the same place
            // — see [`Self::reconcile_metric_popup`] and [`Self::commit_metric_edit`].
            self.open_metric_popup = Some(controls::OpenMetricPopup {
                metric,
                place: place.cloned(),
                target,
                lev_coin_max,
                field_text: String::new(),
            });
            // Clicking TP hands control back to the main take profit (extinguishing the active S
            // slot) without changing the TP value itself.
            if metric == controls::TradeMetric::Tp {
                self.commit_metric_edit(metric, ClientSettingsEdit::EngageMainTakeProfit, cx);
            }
            self.seed_metric_popup(metric, window, cx);
        } else if self.shows_metric(metric, place) {
            self.open_metric_popup = None;
        }
        cx.notify();
    }

    /// Build the fine TP slider over `0..=TP_FINE_CAP` in `0.01` steps.
    /// Changes send the scalp TP edit and update the numeric field live; popup rendering controls
    /// whether the slider is enabled.
    pub(super) fn make_tp_fine_slider(cx: &mut Context<Self>) -> Entity<MoonSliderState> {
        let s = cx.new(|_| {
            MoonSliderState::new()
                .max(controls::TP_FINE_CAP)
                .min(0.0)
                .step(0.01)
                .default_value(0.0)
        });
        cx.subscribe(&s, |this, _e, ev: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end();
                this.commit_metric_edit(
                    controls::TradeMetric::Tp,
                    ClientSettingsEdit::ScalpTakeProfit(v as f64),
                    cx,
                );
            }
        })
        .detach();
        s
    }

    /// Seed a metric popup from the group exit or the active core's Main-chart leverage.
    /// TP selects its normal or extended slider from the group's exact take-profit mode.
    fn seed_metric_popup(
        &mut self,
        metric: controls::TradeMetric,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use controls::TradeMetric;
        // Read the value first so entity updates do not retain a backend borrow.
        let val = metric.current(self.backend.read(cx), &self.group);
        let Some(val) = val else { return };
        let extended = self.active_tp_extended(cx);
        let Some(open) = self.open_metric_popup.as_mut() else {
            return;
        };
        match metric {
            TradeMetric::Tp => {
                let slider = if extended {
                    &self.tp_slider_ext
                } else {
                    &self.tp_slider_normal
                };
                slider.update(cx, |st, c| st.set_value(val, window, c));
                open.field_text = controls::fmt_field2(val);
                self.tp_input
                    .update(cx, |st, c| st.set_value(open.field_text.clone(), window, c));
                // Clamp the current TP into the lower fine slider's `0..=TP_FINE_CAP` range.
                let fine = val.clamp(0.0, controls::TP_FINE_CAP);
                self.tp_fine_slider
                    .update(cx, |st, c| st.set_value(fine, window, c));
            }
            TradeMetric::Sl => {
                self.sl_slider
                    .update(cx, |st, c| st.set_value(val, window, c));
                open.field_text = controls::fmt_field2_signed(val);
                self.sl_input
                    .update(cx, |st, c| st.set_value(open.field_text.clone(), window, c));
            }
            TradeMetric::Lev => {
                // The slider stops at THIS COIN's maximum, not at the terminal's 1..125 fallback.
                // Taken from the maximum recorded when the popup opened, so the range the slider
                // gets and the figure the popup later compares against come from one read.
                let coin_max = self
                    .open_metric_popup
                    .as_ref()
                    .map(|open| open.lev_coin_max)
                    .unwrap_or(0);
                let (lo, hi, step) = controls::lev_bounds_for(coin_max);
                self.lev_slider.update(cx, |st, c| {
                    // Replace the state's VALUE in place; never `cx.new(..)` a fresh entity here.
                    // `Shell::init` registers a subscription on THIS entity that mirrors drags into
                    // the leverage field, and a replacement entity drops it silently — the slider
                    // would keep moving while the field, which is what Apply actually sends, froze.
                    *st = MoonSliderState::new().max(hi).min(lo).step(step);
                    st.set_value(val, window, c);
                });
                self.lev_input.update(cx, |st, c| {
                    st.set_value(format!("{}", val as i32), window, c)
                });
            }
        }
    }

    /// Return the extended-TP mode for edits entered in the TP field, read through the SAME
    /// source those edits will write to.
    ///
    /// Not the plain group-local getter: a `TakeProfit` edit carries this mode alongside its pct
    /// (see [`Self::seed_metric_popup`] and the TP field's blur/Enter handler in `shell::init`),
    /// and if the write targets a core opted into the per-core route, reading the group's mode
    /// here would carry the wrong mode into that core alongside the edit (goal A2 FIX-2).
    pub(super) fn active_tp_extended(&self, cx: &App) -> bool {
        let b = self.backend.read(cx);
        b.write_aligned_group_exit(&self.group).take_profit_mode
            == moon_core::config::TakeProfitMode::Extended
    }

    /// Update a popup field from its slider to provide live numeric feedback while dragging.
    /// Defers through the window handle because `MoonInputState::set_value` requires `&mut Window`.
    pub(super) fn live_set_field(
        &self,
        input: Entity<MoonInputState>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                input.update(app, |st, c| st.set_value(text, window, c));
            });
        });
    }

    /// Set a slider programmatically through a deferred window-handle update.
    pub(super) fn defer_set_slider(
        &self,
        slider: Entity<MoonSliderState>,
        val: f32,
        cx: &mut Context<Self>,
    ) {
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                slider.update(app, |st, c| st.set_value(val, window, c));
            });
        });
    }
}
