//! Drains backend requests for inline order-size and fixed-sell editing, presents Engine-action
//! results, and routes group-window root hotkeys. Extracted from `shell/mod.rs` without changing
//! behavior.

use gpui::*;

use super::Shell;

/// Select what a newly rendered editor holds, through the same registered action as Ctrl+A.
///
/// Call from the frame mounting the editor: its dispatch tree is ready when the defer runs.
/// The input's selection methods are private to MoonUI. Target its own focus handle and skip
/// selection if focus has moved elsewhere, so another field can never receive this action.
pub(crate) fn select_input_after_render(
    input: &Entity<moon_ui::MoonInputState>,
    window: &Window,
    cx: &mut App,
) {
    let focus = input.read(cx).focus_handle(cx);
    let action = match cx.build_action("input::SelectAll", None) {
        Ok(action) => action,
        Err(error) => {
            static LOG_ONCE: std::sync::Once = std::sync::Once::new();
            LOG_ONCE.call_once(|| log::warn!("select-all action unavailable: {error}"));
            return;
        }
    };
    window.defer(cx, move |window, cx| {
        if focus.is_focused(window) {
            focus.dispatch_action(action.as_ref(), window, cx);
        }
    });
}

/// Take an inline-edit request only when it belongs to the observing Shell's group.
fn take_group_edit(
    request: &mut Option<(String, usize)>,
    shell_group: &str,
) -> Option<(String, usize)> {
    request
        .as_ref()
        .is_some_and(|(request_group, _)| request_group == shell_group)
        .then(|| request.take())
        .flatten()
}

/// Print the stored f32 in its own units before shifting the decimal point.
/// Rounding a widened x10 value first would turn 10.55 into 10.549999.
fn sell_editor_text(exit: moon_core::config::GroupExitSettings, ix: usize) -> String {
    let pct = exit.fixed_sell_pcts[ix];
    if exit.take_profit_mode == moon_core::config::TakeProfitMode::Extended {
        format!("{}e1", (pct / 10.0) as f32)
            .parse::<f64>()
            .unwrap_or(pct)
            .to_string()
    } else {
        (pct as f32).to_string()
    }
}

impl Shell {
    /// Open, focus, and select this group's F1-F6 number without consuming another group's request.
    pub(super) fn drain_order_size_edit_request(&mut self, cx: &mut Context<Self>) {
        let group = self.group.clone();
        let edit_req = self.backend.update(cx, |b, _| {
            take_group_edit(&mut b.order_size_edit_req, &group)
        });
        let Some((group, ix)) = edit_req.filter(|(_, i)| *i < 6) else {
            return;
        };
        // Seed from the SAME resolution the write (`set_order_size_value`) will target, not the
        // group-local getter: showing the group's number while editing overwrites the core's would
        // let the user "confirm" a value that was never on screen (goal A2 FIX-1).
        let b = self.backend.read(cx);
        let cur = b.write_aligned_order_sizes(&group).0[ix];
        self.size_edit = Some((
            b.manual().manual_write_core(b.active_trade_core(&group)),
            ix,
        ));
        let input = self.size_input.clone();
        self.pending_preset_selection = Some(input.clone());
        let value = cur.to_string();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                input.update(app, |st, cx| {
                    st.set_value(value, window, cx);
                    st.focus(window, cx);
                });
            });
        });
    }

    /// A detect can switch the active core between a keypress and the next frame.
    /// Keep a shared group editor but never move typed values into another set.
    pub(super) fn reconcile_presets(&mut self, cx: &App) {
        let b = self.backend.read(cx);
        if self.size_edit.is_some_and(|(owner, _)| {
            owner
                != b.manual()
                    .manual_write_core(b.active_trade_core(&self.group))
        }) {
            self.size_edit = None;
        }
        if self.sell_edit.as_ref().is_some_and(|(target, ..)| {
            !target.is_live(crate::controls::TradeMetric::Tp, b, &self.group)
        }) {
            self.sell_edit = None;
        }
    }

    /// Open the assign menu for one quick-select slot, closing any other.
    pub(crate) fn open_strat_slot_menu(&mut self, core: moon_core::session::CoreId, slot: usize) {
        self.strat_slot_menu = Some((core, slot));
    }

    /// Close the assign menu, whichever slot owns it.
    pub(crate) fn close_strat_slot_menu(&mut self) {
        self.strat_slot_menu = None;
    }

    /// Open or close the quick-select settings popup.
    ///
    /// The popup reads the group's active trade core as it renders, so there is nothing to capture
    /// here; closing it also drops any slot context menu left open over a button.
    pub(crate) fn set_strat_slots_open(&mut self, open: bool) {
        self.strat_slots_open = open;
        self.strat_slot_menu = None;
    }

    /// Record the width the header's manual-strategy stretch was laid out at.
    ///
    /// Called from the header's prepaint every frame. Returns whether the width really moved — a
    /// window resize, or a rigid neighbour such as the balance or the ticker changing its width —
    /// so the caller asks for exactly one more render then and none otherwise. The half-pixel
    /// tolerance absorbs layout rounding, which would otherwise repaint the header on every frame.
    ///
    /// It does not notify by itself: a notify raised inside the window's FIRST draw is dropped,
    /// because the window only starts tracking this view once that draw has finished, and the
    /// buttons would then stay hidden until something unrelated repainted. The caller defers the
    /// notify to the next frame instead.
    pub(crate) fn set_header_strat_room(&mut self, room: f32) -> bool {
        if self
            .header_strat_room
            .is_some_and(|known| (known - room).abs() < 0.5)
        {
            return false;
        }
        self.header_strat_room = Some(room);
        true
    }

    /// The manual-strategy stretch's width from the last laid-out header frame.
    pub(crate) fn header_strat_room(&self) -> Option<f32> {
        self.header_strat_room
    }

    /// Drain Engine-action results such as leverage, hedge, cancel-all, and transfers into toasts.
    ///
    /// The queue is shared in `CoreStore`, so only the active window's Shell drains it; otherwise
    /// every group window observing the same Backend would show the same toast. While no window is
    /// active, results accumulate up to the `CoreData` cap and appear after activation and notify.
    pub(super) fn drain_engine_action_toasts(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let toasts: Vec<_> = self.backend.update(cx, |b, _| {
            b.session
                .take_engine_action_toasts()
                .into_iter()
                .map(|(core, r)| {
                    let brand = toast_core_brand(&b.session, &core);
                    (core, r, brand)
                })
                .collect()
        });
        if toasts.is_empty() {
            return;
        }
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                for (core, r, brand) in toasts {
                    let action = engine_action_label(&r.kind, brand);
                    // A switched core restarts, and a restart that wins the race with the
                    // answer ends the wait as a timeout or a closed receiver: the switch may
                    // well have worked, so this is no failure — the badge tells after the
                    // reconnect. An accepted currency switch never answers at all: the core
                    // closes every session instead (moonproto docs/ui.md), so the same two
                    // endings are its success as often as not. A deployer switch has no answer
                    // either; the store gives up on it with the same "timed out" when neither a
                    // refusal nor the session reset came.
                    let no_answer_key = match r.kind {
                        moon_core::feed::EngineActionKind::ExtremeMemoryMode { .. } => {
                            Some("shell.engine_action.extreme_memory_no_answer")
                        }
                        moon_core::feed::EngineActionKind::SpotCurrency { .. } => {
                            Some("shell.engine_action.spot_currency_no_answer")
                        }
                        moon_core::feed::EngineActionKind::DexSwitch { .. } => {
                            Some("shell.engine_action.dex_switch_no_answer")
                        }
                        _ => None,
                    }
                    .filter(|_| {
                        !r.success
                            && (r.error_msg.contains("timed out")
                                || r.error_msg.contains("closed before response"))
                    });
                    let note = if matches!(
                        r.kind,
                        moon_core::feed::EngineActionKind::MoveStopLoss { unknown: true, .. }
                    ) {
                        // A position's protection is in doubt, so the card stays until it is read.
                        moon_ui::MoonNotification::warning(
                            rust_i18n::t!("shell.engine_action.move_stop_loss_unknown").to_string(),
                        )
                        .title(format!("{core}: {action}"))
                        .autohide(false)
                    } else if let Some(key) = no_answer_key {
                        moon_ui::MoonNotification::warning(rust_i18n::t!(key).to_string())
                            .title(format!("{core}: {action}"))
                    } else if r.success {
                        moon_ui::MoonNotification::success(action)
                            .title(rust_i18n::t!("shell.engine_toast.ok", core = core).to_string())
                    } else {
                        let err = match r.kind {
                            // The core can switch the mode remotely only as a Linux systemd
                            // service; any other core says so in English, and the reader needs
                            // where to do it instead.
                            moon_core::feed::EngineActionKind::ExtremeMemoryMode { .. }
                                if r.error_msg.contains("systemd") =>
                            {
                                rust_i18n::t!("shell.engine_action.extreme_memory_needs_linux")
                                    .to_string()
                            }
                            // The feed's last guard saw the strategy running or checked after
                            // the dialog let it through; the English guard text is for the log,
                            // the reader needs what to do.
                            moon_core::feed::EngineActionKind::DeleteStrategy {
                                stop_first: true,
                                ..
                            } => rust_i18n::t!("shell.engine_action.delete_strategy_stop_first")
                                .to_string(),
                            // The core's English reason is for the log; the reader needs what
                            // already happened: the Report panels dropped that core's selection
                            // and read the report again.
                            moon_core::feed::EngineActionKind::ReportRowsRejected => {
                                rust_i18n::t!("report.selection.rejected").to_string()
                            }
                            // The reason is English and for the log; the reader needs to know that
                            // the stop stands where it stood.
                            moon_core::feed::EngineActionKind::MoveStopLoss { .. } => {
                                rust_i18n::t!("shell.engine_action.move_stop_loss_refused")
                                    .to_string()
                            }
                            _ => engine_error_text(&r.error_msg, r.error_code),
                        };
                        moon_ui::MoonNotification::error(format!("{action}: {err}"))
                            .title(
                                rust_i18n::t!("shell.engine_toast.fail", core = core).to_string(),
                            )
                            .autohide(false)
                    };
                    window.push_notification(note, app);
                }
            });
        });
    }

    /// Offer to restart a Compact core whose whitelists dropped coins it still holds markets for.
    ///
    /// Drained only by the active window's shell, like [`Self::drain_engine_action_toasts`]. The
    /// toast's button does not restart anything by itself: it opens the same confirmation as the
    /// Core Status menu, because a restart stops the core's strategies and, with the matching core
    /// setting, cancels its entries on the way out.
    pub(super) fn drain_restart_offers(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let offers = self
            .backend
            .update(cx, |b, _| b.session.take_restart_offers());
        if offers.is_empty() {
            return;
        }
        let handle = self.window_handle;
        let backend = self.backend.clone();
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                use rust_i18n::t;
                for (core, name, coins) in offers {
                    let backend = backend.clone();
                    let core_name = crate::display_text::flatten_lines(&name);
                    let restart_name = core_name.clone();
                    let note = moon_ui::MoonNotification::info(
                        t!("shell.compact_restart.body", coins = coins.join(", ")).to_string(),
                    )
                    .title(t!("shell.compact_restart.title", core = core_name).to_string())
                    .action(
                        t!("shell.compact_restart.action").to_string(),
                        move |window, app| {
                            crate::panels::confirm_core_restart(
                                backend.clone(),
                                std::rc::Rc::from([core]),
                                std::rc::Rc::from([restart_name.clone()]),
                                window,
                                app,
                            );
                        },
                    )
                    // The offer waits for an answer: dismissing it is the answer "not now".
                    .autohide(false);
                    window.push_notification(note, app);
                }
            });
        });
    }

    /// Show an unseen trade once, in the group window that was active when the sound started.
    pub(super) fn drain_trade_sound_toast(&mut self, cx: &mut Context<Self>) {
        use moon_core::feed::trade_sound::TradeEdge;
        use rust_i18n::t;

        let handle = self.window_handle;
        let active = cx.active_window();
        let Some(toast) = self
            .backend
            .update(cx, |b, _| b.take_trade_sound_toast(handle, active))
        else {
            return;
        };
        let backend = self.backend.clone();
        let source_group = self.group.clone();
        cx.defer(move |app| {
            if app.active_window() != Some(handle) {
                return;
            }
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                let market = toast.event.market;
                let coin = crate::display_text::flatten_lines(&market);
                let message = match toast.event.edge {
                    TradeEdge::Open => t!("shell.trade_sound_toast.open", coin = coin),
                    TradeEdge::Close => t!("shell.trade_sound_toast.close", coin = coin),
                };
                let mut note = moon_ui::MoonNotification::info(message.to_string())
                    .title(crate::display_text::flatten_lines(&toast.core_name));
                if backend
                    .read(app)
                    .trade_sound_target_available(&toast.core_group, toast.core)
                {
                    note = note.action(t!("coin_menu.open").to_string(), move |_, app| {
                        backend.update(app, |b, cx| {
                            b.open_trade_sound_target(
                                &source_group,
                                &toast.core_group,
                                toast.core,
                                market.clone(),
                                cx,
                            );
                        });
                    });
                }
                window.push_notification(note, app);
            });
        });
    }

    /// Drain coin-menu strategy-edit outcomes into toasts.
    ///
    /// The ownership split across this feature is deliberate, so nobody adds a second pump for
    /// the same signal: the params panel reads `CoreData` directly and renders in place (no
    /// toast); the Analytics window owns its own banner and toast, because `push_notification`
    /// targets the ACTIVE window and Analytics is a separate one; THIS drain is the only toast
    /// pump for edit outcomes in the shell's main window.
    ///
    /// Guarded the same way as [`Self::drain_engine_action_toasts`] and for the same reason: the
    /// queue lives on the shared `Backend`, so every group window observing it would otherwise
    /// show the same toast.
    pub(super) fn drain_strategy_edit_toasts(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let toasts = self
            .backend
            .update(cx, |b, _| b.take_strategy_edit_toasts());
        if toasts.is_empty() {
            return;
        }
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                for toast in toasts {
                    window.push_notification(strategy_edit_toast_notification(toast), app);
                }
            });
        });
    }

    /// Names each sound that was asked for and could not be found — the default played instead.
    ///
    /// The player records the miss (`media::sound::missing`), once per name per session; this is
    /// the only pump that shows it, guarded like the two drains above so one miss is one toast,
    /// not one per group window. The toast uses the standard auto-hide: the same miss is already
    /// in the log, and the sound lists mark the name, so a card that stays until dismissed only
    /// stacks over the chart.
    pub(super) fn drain_missing_sound_toasts(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let notices = crate::media::sound::take_missing_notices();
        if notices.is_empty() {
            return;
        }
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                let folder = moon_core::config::paths::sounds_dir().display().to_string();
                let fallback = crate::media::sound::DEFAULT_SOUND;
                for notice in notices {
                    log::warn!("sound not found, default plays: {notice:?}");
                    let note = missing_sound_notification(notice, &folder, fallback);
                    window.push_notification(note, app);
                }
            });
        });
    }

    /// Open, focus, and select the number after a fixed-sell S button is double-clicked.
    /// Seeds it with the group's current preset percentage, mirroring the order-size editor.
    pub(super) fn drain_sell_edit_request(&mut self, cx: &mut Context<Self>) {
        let group = self.group.clone();
        let edit_req = self
            .backend
            .update(cx, |b, _| take_group_edit(&mut b.sell_edit_req, &group));
        let Some((group, ix)) = edit_req.filter(|(_, i)| *i < 6) else {
            return;
        };
        // Seed from the SAME resolution the write (`edit_group_exit`) will target, not the
        // group-local getter: showing the group's percentage while editing overwrites the core's
        // would let the user "confirm" a value that was never on screen (goal A2 FIX-2).
        let b = self.backend.read(cx);
        let Some(target) = crate::controls::TradeMetric::Tp.target(b, &group) else {
            return;
        };
        let exit = b.write_aligned_group_exit(&group);
        let value = sell_editor_text(exit, ix);
        self.sell_edit = Some((target, ix, value.clone()));
        let input = self.sell_input.clone();
        self.pending_preset_selection = Some(input.clone());
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                input.update(app, |st, cx| {
                    st.set_value(value, window, cx);
                    st.focus(window, cx);
                });
            });
        });
    }

    /// Route a group-window root hotkey through the shared [`crate::hotkeys`] resolver.
    ///
    /// Actions delegated to [`crate::hotkeys::apply`] target the group's fullscreen Main-chart
    /// market and active trading core. NewLong and NewShort go through [`crate::hotkeys::new_long`]
    /// with the same target, because the globally hovered chart decides between a placement at the
    /// pointer and a market entry. Scaling uses the group's revision mechanism rather than `apply`.
    /// Stop propagation only when the resolved action reports that it was handled.
    ///
    /// Args:
    ///     ev: Key-down event to resolve against built-in and configured shortcuts.
    ///     window: The window the key arrived at. The chart shot needs it to reach the OS window
    ///         behind the chart and to report what it managed to copy.
    ///     cx: Shell context used to route the resolved action.
    ///
    /// Returns:
    ///     Nothing; handled actions stop event propagation.
    pub(super) fn on_hotkey(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Before the bindings are even consulted: Escape leaves the Sells-to-zone mode, whatever
        // modifier the drawing hand still holds down.
        if crate::hotkeys::escape_leaves_sells_zone(ev, &self.backend, cx) {
            cx.stop_propagation();
            return;
        }
        // Read before the backend borrow, and handed to the resolver rather than acted on here:
        // withholding the bindings a focused field consumes is the resolver's rule, exactly as it
        // is for Caps Lock and lone modifiers below.
        let typing = window.is_text_input_active();
        let action = {
            let b = self.backend.read(cx);
            let hk = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
            crate::hotkeys::resolve(ev, hk, typing)
        };
        let Some(action) = action else {
            return;
        };
        // Action-owned policies run before this window's routing: auto-repeat suppression, and the
        // cursor-addressed target that makes Split act on the order under the pointer.
        if crate::hotkeys::pre_dispatch(action, ev.is_held, &self.backend, cx) {
            cx.stop_propagation();
            return;
        }
        if self.dispatch_hotkey(
            action,
            crate::hotkeys::HotkeyPress::key(&ev.keystroke, ev.is_held),
            window,
            cx,
        ) {
            cx.stop_propagation();
        }
    }

    /// Route a hotkey bound to Caps Lock or to a lone modifier, which arrive as a modifier change.
    ///
    /// Kept apart from [`Self::on_hotkey`] only where the two genuinely differ: there is no
    /// auto-repeat to suppress and no keystroke to hand the Sells-to-zone escape, so this resolves
    /// the press and hands it to the same routing every other binding goes through.
    pub(super) fn on_modifier_hotkey(
        &mut self,
        ev: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = window.is_text_input_active();
        let action = {
            let b = self.backend.read(cx);
            let hk = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
            crate::hotkeys::resolve_modifiers(&mut self.modifier_watch, ev, hk, typing)
        };
        let Some(action) = action else {
            return;
        };
        if crate::hotkeys::pre_dispatch(action, false, &self.backend, cx) {
            cx.stop_propagation();
            return;
        }
        if self.dispatch_hotkey(action, crate::hotkeys::HotkeyPress::POINTER, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Execute one resolved action against this group window.
    ///
    /// Args:
    ///     action: The action a binding resolved to, whichever event carried it.
    ///     press: The key that produced the dispatch, or `HotkeyPress::POINTER` for a modifier
    ///         change or a mouse-gesture click, which have no keystroke.
    ///     window: The window the binding arrived at.
    ///     cx: Shell context used to route the action.
    ///
    /// Returns:
    ///     Whether the action was handled here, which is what decides propagation.
    pub(crate) fn dispatch_hotkey(
        &mut self,
        action: crate::hotkeys::HotkeyAction,
        press: crate::hotkeys::HotkeyPress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::hotkeys::HotkeyAction;
        let group = self.group.clone();

        match action {
            HotkeyAction::SuperZoomIn | HotkeyAction::SuperZoomOut => {
                self.backend.update(cx, |b, bcx| {
                    b.super_zoom_group = Some(group.clone());
                    b.super_zoom_in = matches!(action, HotkeyAction::SuperZoomIn);
                    b.super_zoom_rev = b.super_zoom_rev.wrapping_add(1);
                    bcx.notify();
                });
                true
            }
            // Step the active tab's Y scale and address the revision to this group. Its ChartTabs
            // applies the change to the active panel and consumes only revisions for its group.
            HotkeyAction::ScalePlus | HotkeyAction::ScaleMinus => {
                // "+" is the scale NUMBER growing, not the zoom: Moonbot's Scale + widens the band.
                let scale_up = matches!(action, HotkeyAction::ScalePlus);
                self.backend.update(cx, |b, bcx| {
                    let next = crate::controls::step_scale(b.price_scale, scale_up);
                    b.price_scale = next;
                    b.price_scale_group = Some(group.clone());
                    b.price_scale_rev = b.price_scale_rev.wrapping_add(1);
                    bcx.notify();
                });
                true
            }
            // Moonbot's Ctrl+Right hits every chart, so the revision is global and unaddressed:
            // each `ChartTabs` centres every stack it holds, detached windows included.
            HotkeyAction::CenterChart => {
                self.backend.update(cx, |b, bcx| {
                    b.center_chart_rev = b.center_chart_rev.wrapping_add(1);
                    bcx.notify();
                });
                true
            }
            // Same flip as the toolbar Live/Pause button: every live chart applies it through
            // `ChartEngine::set_follow` on the next present.
            HotkeyAction::ToggleLive => {
                self.backend.update(cx, |b, bcx| {
                    b.toggle_follow();
                    bcx.notify();
                });
                true
            }
            HotkeyAction::StepChartTab { forward } => {
                self.backend.update(cx, |_, bcx| {
                    bcx.emit(crate::chart_tabs::TabStep {
                        window: window.window_handle(),
                        forward,
                    });
                });
                true
            }
            // Advance this group's active fullscreen Main chart through a dedicated group revision.
            // Keeping it separate from the scale revision prevents switching and zooming from
            // consuming each other's signals.
            HotkeyAction::SwitchCharts => {
                self.backend.update(cx, |b, bcx| {
                    b.switch_charts_group = Some(group.clone());
                    b.switch_charts_rev = b.switch_charts_rev.wrapping_add(1);
                    bcx.notify();
                });
                true
            }
            // The globally hovered chart places at the pointer when the pointer is in its book and
            // is bought through the spread when it is elsewhere on it, whichever window has focus;
            // with the pointer on no chart, the one chart the tab stands for is. The Exchange books
            // panel under the pointer comes before all of them.
            HotkeyAction::NewLong | HotkeyAction::NewShort => {
                let target = self.chart_fallback(window, cx);
                crate::hotkeys::new_long(
                    &self.backend,
                    matches!(action, HotkeyAction::NewShort),
                    target,
                    &group,
                    window,
                    cx,
                )
            }
            // The chart shot is scoped to THIS window: a group window has no single unambiguous
            // chart, so it resolves through the hover trail recorded for its own window rather
            // than naming a panel here.
            HotkeyAction::ChartShot => {
                crate::panels::shot::copy_active_chart(&self.backend, window, cx)
            }
            // Built-in Ctrl+Shift+F10 restores all windows to on-screen positions.
            HotkeyAction::ResetWindows => {
                crate::window::windowing::reset_all_windows_onscreen(cx);
                true
            }
            // Built-in Tab/Delete cancels the order tracked by the hovered chart.
            HotkeyAction::CancelHoveredOrder => {
                crate::hotkeys::cancel_hovered_order(&self.backend, &press, window, cx)
            }
            // Delete aims at the figure under the cursor, then cancels the entry order under the
            // cursor, and only with no order deletes the selected figure (`hotkeys::fig_target`).
            // The default figure binding resolves before built-in Tab/Delete and would otherwise
            // shadow order cancellation permanently.
            HotkeyAction::FigDelete => {
                crate::hotkeys::fig_delete_or_cancel(&self.backend, &press, window, cx)
            }
            // Built-in Shift+Escape increments the global revision that closes every Main stack.
            HotkeyAction::CloseAllCharts => {
                self.backend.update(cx, |b, bcx| {
                    b.close_all_charts_rev = b.close_all_charts_rev.wrapping_add(1);
                    bcx.notify();
                });
                true
            }
            // Built-in Escape closes this group's active Main chart in either presentation. As in
            // Moonbot, it leaves drawing mode enabled and does not close the group or detached window.
            HotkeyAction::CloseActiveChart => {
                self.backend.update(cx, |b, bcx| {
                    b.close_active_chart_group = Some(group.clone());
                    b.close_active_chart_rev = b.close_active_chart_rev.wrapping_add(1);
                    // ChartTabs consumes this revision through its Backend observer. Without an
                    // explicit notification, Escape waits for an unrelated market-data repaint.
                    bcx.notify();
                });
                true
            }
            other => {
                let own = self.chart_fallback(window, cx);
                let target = crate::hotkeys::aimed_target(&self.backend, &group, own, cx);
                if crate::hotkeys::refuse_several_charts(other, &target, press.repeat, cx) {
                    return true;
                }
                let target = target.market();
                self.backend.update(cx, |b, bcx| {
                    let active_core = b.active_trade_core(&group);
                    crate::hotkeys::apply(other, b, bcx, &group, target, active_core)
                })
            }
        }
    }

    /// Both market entry and chart-targeted commands wait for a fresh hit after losing a book.
    fn chart_fallback(&self, window: &Window, cx: &App) -> crate::hotkeys::WindowTarget {
        use crate::hotkeys::WindowTarget;
        let b = self.backend.read(cx);
        match b.window_target(&self.group) {
            WindowTarget::Market(market) => b
                .chart_pointer_guard
                .fallback(window.window_handle(), Some(market))
                .into(),
            other => other,
        }
    }
}

/// Title and body of the missing-sound toast, in the active locale.
///
/// Args:
///     notice: The name or ordinal the player could not find.
///     folder: The terminal's sounds directory, shown so the file has somewhere to go.
///     fallback: The clip that played instead, `ding1` today.
///
/// Returns:
///     `(title, body)`. The title is `sounds.missing_title`; the body is `sounds.missing_name`
///     or `sounds.missing_ordinal`.
fn missing_sound_copy(
    notice: &crate::media::sound::MissingSound,
    folder: &str,
    fallback: &str,
) -> (String, String) {
    let title = rust_i18n::t!("sounds.missing_title").to_string();
    let body = match notice {
        crate::media::sound::MissingSound::Name(name) => rust_i18n::t!(
            "sounds.missing_name",
            name = name,
            folder = folder,
            fallback = fallback
        )
        .to_string(),
        crate::media::sound::MissingSound::Ordinal(n) => rust_i18n::t!(
            "sounds.missing_ordinal",
            n = n,
            folder = folder,
            fallback = fallback
        )
        .to_string(),
    };
    (title, body)
}

/// The missing-sound toast. Auto-hide stays at MoonNotification's default: a sticky card is
/// what stacked one warning per custom Moonbot name over the chart.
///
/// Args:
///     notice: The name or ordinal the player could not find.
///     folder: The terminal's sounds directory.
///     fallback: The clip that played instead.
///
/// Returns:
///     A warning notification that hides on its own.
fn missing_sound_notification(
    notice: crate::media::sound::MissingSound,
    folder: &str,
    fallback: &str,
) -> moon_ui::MoonNotification {
    let (title, body) = missing_sound_copy(&notice, folder, fallback);
    moon_ui::MoonNotification::warning(body).title(title)
}

/// Build the toast for one coin-menu strategy-edit outcome.
///
/// The `Sent` receipt auto-hides, while `Adjusted`/`Superseded`/`TimedOut` must remain visible
/// until dismissed (see [`Self::drain_engine_action_toasts`] and `panels/report/actions.rs`).
/// `Confirmed` never reaches here -- the absence of a toast IS the success signal, so
/// `Backend::take_strategy_edit_toasts` never emits an event for it.
fn strategy_edit_toast_notification(
    toast: crate::backend::StrategyEditToast,
) -> moon_ui::MoonNotification {
    use crate::backend::StrategyEditToast as T;
    use rust_i18n::t;
    match toast {
        T::Sent { coin } => {
            moon_ui::MoonNotification::info(t!("shell.strat_edit_sent", coin = coin).to_string())
        }
        T::Adjusted { coin, changes } => moon_ui::MoonNotification::warning(
            t!(
                "shell.strat_edit_adjusted",
                coin = coin,
                diffs = crate::strategies::adjusted_diff_suffix(&changes)
            )
            .to_string(),
        )
        .autohide(false),
        T::Superseded { coin } => moon_ui::MoonNotification::warning(
            t!("shell.strat_edit_superseded", coin = coin).to_string(),
        )
        .autohide(false),
        T::TimedOut { coin } => moon_ui::MoonNotification::warning(
            t!("shell.strat_edit_timeout", coin = coin).to_string(),
        )
        .autohide(false),
    }
}

/// The reason a failed Engine-action toast prints: the core's message, or its code when the
/// message says nothing.
///
/// "Says nothing" includes a bare placeholder such as `*`, not only an empty string: on
/// 2026-11-08 a Binance core rejected a leverage change with `-4421 "Subaccounts are restricted
/// from using leverage greater than 5x."` in its own log, yet sent the terminal `code=400 msg=*`,
/// and the toast read "…: *". A code at least tells the user the exchange refused.
///
/// Args:
///     msg: Error text from the core's Engine-action event.
///     code: Error code from the same event.
///
/// Returns:
///     The text to append after the action label.
fn engine_error_text(msg: &str, code: i32) -> String {
    let msg = msg.trim();
    if msg.chars().any(char::is_alphanumeric) {
        msg.to_string()
    } else {
        format!("code {code}")
    }
}

/// Return the brand of the core an Engine-action toast came from, which names its wallets.
///
/// The toast queue identifies a core only by its display name, so the brand is read through
/// every session of that name and given only when they all agree. Two cores sharing a name on
/// different exchanges get `None` — the generic wallet names — rather than one of them guessed.
///
/// Args:
///     session: Session holding the cores and their venue directory.
///     name: Display name the toast carries.
///
/// Returns:
///     The one brand every core of that name trades on, or `None`.
fn toast_core_brand(
    session: &moon_core::session::SessionManager,
    name: &str,
) -> Option<moon_core::venue::Brand> {
    let venues = session.core_venues();
    let mut brands = session
        .sessions()
        .iter()
        .filter(|core| core.name == name)
        .map(|core| venues.get(&core.id).and_then(|venue| venue.brand()));
    let first = brands.next()??;
    brands.all(|brand| brand == Some(first)).then_some(first)
}

/// Build the human-readable Engine-action label for a result accepted or rejected by the core.
///
/// Wallet names come from `WalletKind::label_key` for the core's brand, matching the Assets
/// wallet headings and the transfer dialog.
///
/// Args:
///     kind: The action the core reported.
///     brand: Brand of the reporting core, which names its wallets.
///
/// Returns:
///     The localized action label.
fn engine_action_label(
    kind: &moon_core::feed::EngineActionKind,
    brand: Option<moon_core::venue::Brand>,
) -> String {
    use moon_core::feed::EngineActionKind as K;
    use rust_i18n::t;
    match kind {
        K::CancelAllOrders => t!("shell.engine_action.cancel_all").to_string(),
        K::TriggerKeys { arm, keys } => {
            // As runs: a core's reset carries every key there is.
            let keys = moon_core::feed::trigger_keys::runs(keys)
                .into_iter()
                .map(|(a, b)| match a == b {
                    true => a.to_string(),
                    false => format!("{a}–{b}"),
                })
                .collect::<Vec<_>>()
                .join(" ");
            match arm {
                true => t!("shell.engine_action.trigger_arm", keys = keys).to_string(),
                false => t!("shell.engine_action.trigger_clear", keys = keys).to_string(),
            }
        }
        K::SetLeverage { market, leverage } => t!(
            "shell.engine_action.set_leverage",
            market = market,
            lev = leverage
        )
        .to_string(),
        K::SetHedgeMode { on: true } => t!("shell.engine_action.hedge_on").to_string(),
        K::SetHedgeMode { on: false } => t!("shell.engine_action.hedge_off").to_string(),
        K::ChangePositionType { market } => {
            t!("shell.engine_action.change_position_type", market = market).to_string()
        }
        K::ConvertDust => t!("shell.engine_action.convert_dust").to_string(),
        K::ConfirmRiskLimit { market } => {
            t!("shell.engine_action.confirm_risk_limit", market = market).to_string()
        }
        K::SetMaMode { on: true } => t!("shell.engine_action.ma_on").to_string(),
        K::SetMaMode { on: false } => t!("shell.engine_action.ma_off").to_string(),
        K::TransferAsset {
            asset,
            qty,
            from,
            to,
        } => t!(
            "shell.engine_action.transfer",
            // The amount as sent, cut at the core's places: a two-digit rounding read
            // `0.012648` as `0.013`, a figure the exchange would have refused (#1316).
            qty = moon_core::util::fmt::transfer_amount(*qty),
            asset = asset,
            from = t!(from.label_key(brand)).to_string(),
            to = t!(to.label_key(brand)).to_string()
        )
        .to_string(),
        K::ReloadOrderBook => t!("shell.engine_action.reload_order_book").to_string(),
        K::RequestStrategiesSnapshot => {
            t!("shell.engine_action.request_strategies_snapshot").to_string()
        }
        K::MoonStreamer(action) => moon_streamer_action_label(*action),
        K::ExtremeMemoryMode { on: true } => {
            t!("shell.engine_action.extreme_memory_on").to_string()
        }
        K::ExtremeMemoryMode { on: false } => {
            t!("shell.engine_action.extreme_memory_off").to_string()
        }
        K::ExpandCompactMarkets { added: Some(n) } => {
            t!("shell.engine_action.expand_compact_added", n = n).to_string()
        }
        K::ExpandCompactMarkets { added: None } => {
            t!("shell.engine_action.expand_compact").to_string()
        }
        K::SpotCurrency { currency } => {
            t!("shell.engine_action.spot_currency", currency = currency).to_string()
        }
        K::DexSwitch { deployer } => {
            // The main book's wire name is empty; MoonBot captions it `crypto`.
            let caption = if deployer.is_empty() {
                t!("header.market.main_book").to_string()
            } else {
                deployer.clone()
            };
            t!("shell.engine_action.dex_switch", deployer = caption).to_string()
        }
        K::CoreRestart => t!("shell.engine_action.core_restart").to_string(),
        K::CoreRestarted => t!("shell.engine_action.core_restarted").to_string(),
        K::DeleteStrategy { name, .. } => {
            t!("shell.engine_action.delete_strategy", name = name).to_string()
        }
        K::ReportRowsRejected => t!("report.selection.rows_change").to_string(),
        K::MoveStopLoss { market, price, .. } => t!(
            "shell.engine_action.move_stop_loss",
            market = market,
            // As the chart's price axis prints it: the line was dropped on that axis.
            price = moon_chart::axes::format_price(*price, None)
        )
        .to_string(),
    }
}

/// The toast caption of one Moon Streamer request, naming what was switched and to what.
fn moon_streamer_action_label(action: moon_core::feed::MoonStreamerAction) -> String {
    use moon_core::feed::{MoonStreamerAction as A, MoonStreamerSource};
    use rust_i18n::t;
    match action {
        A::Refresh => t!("shell.engine_action.moon_streamer_refresh").to_string(),
        A::Source(MoonStreamerSource::Common) => {
            t!("shell.engine_action.moon_streamer_source_common").to_string()
        }
        A::Source(MoonStreamerSource::Custom(ip)) => t!(
            "shell.engine_action.moon_streamer_source_custom",
            ip = ip.to_string()
        )
        .to_string(),
        A::Reception { on: true } => t!("shell.engine_action.moon_streamer_rx_on").to_string(),
        A::Reception { on: false } => t!("shell.engine_action.moon_streamer_rx_off").to_string(),
        A::Distribution { on: true } => t!("shell.engine_action.moon_streamer_tx_on").to_string(),
        A::Distribution { on: false } => t!("shell.engine_action.moon_streamer_tx_off").to_string(),
        A::Reconnect => t!("shell.engine_action.moon_streamer_reconnect").to_string(),
        A::Subscribers => t!("shell.engine_action.moon_streamer_subscribers").to_string(),
    }
}

mod server_chart;

#[cfg(test)]
mod tests;
