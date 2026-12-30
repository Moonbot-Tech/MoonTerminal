//! Compose the group-window frame (`Render for Shell`) and the content of the open trading-metric
//! popup.

use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::*;

use moon_ui::{MoonPalette, v_flex};

use super::Shell;
use crate::chrome::terminal_chrome;
use crate::window::input_hook::window_mouse_hook;
use crate::{controls, design};

impl Shell {
    /// Resolve one leverage address into the exchange limits for it and the quote token they are
    /// denominated in.
    ///
    /// THE reason this is a function and not two similar blocks: the toolbar row and the open
    /// popover must never state different caps for one coin, and they ask about slightly different
    /// addresses — the row asks about the target the group resolves to NOW, the popover about the
    /// target it was SEEDED from. Sharing the resolution makes that the ONLY difference between
    /// them; two hand-copied blocks would leave the guarantee resting on them staying in sync.
    ///
    /// Args:
    ///     target: The leverage address to describe, or `None` when there is none.
    ///     cx: Context used to read the backend.
    ///
    /// Returns:
    ///     A limits-and-quote tuple; its limits element is `None` and its quote token is empty when the
    ///     address is absent or incomplete.
    pub(super) fn limits_for(
        &self,
        target: Option<&controls::MetricTarget>,
        cx: &App,
    ) -> (Option<moon_core::market::MarketLimits>, String) {
        match target.map(|t| (t.core, t.market.as_deref())) {
            Some((Some(core), Some(market))) => (
                self.backend.read(cx).market_limits(core, market),
                moon_core::symbol::resolve_quote(market),
            ),
            _ => (None, String::new()),
        }
    }

    /// Build the CONTENT of the open trading-metric popup (TP/SL/leverage), or `None` when closed.
    ///
    /// Content only. The box around it — frame, background, width, and above all its POSITION —
    /// belongs to the anchored `MoonPopover` that `controls::toolbar` wraps around the matching
    /// metric button. That is the whole point of the arrangement: the popup follows its trigger by
    /// construction, so no layout term in the toolbar can desync it.
    fn open_metric_content(&self, p: MoonPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.open_metric_popup.clone()?;
        use controls::TradeMetric;
        let metric = open.metric;
        let extended = self.active_tp_extended(cx);
        let (slider, input) = match metric {
            TradeMetric::Tp => (
                if extended {
                    &self.tp_slider_ext
                } else {
                    &self.tp_slider_normal
                },
                &self.tp_input,
            ),
            TradeMetric::Sl => (&self.sl_slider, &self.sl_input),
            TradeMetric::Lev => (&self.lev_slider, &self.lev_input),
        };
        let hedge_on = {
            let b = self.backend.read(cx);
            b.active_trade_core(&self.group)
                .and_then(|c| b.session.store().core(c))
                .and_then(|d| d.hedge_mode)
                .unwrap_or(false)
        };
        // Read against the popup's SEEDED address, not the group's current one: the Main chart can
        // move to another coin while this popup stands open, and answering with the new coin's cap
        // would print one market's limit over another market's editor.
        let (limits, quote) = self.limits_for(Some(&open.target), cx);
        Some(controls::metric_popup_content(
            &open,
            limits,
            &quote,
            slider,
            &self.tp_fine_slider,
            input,
            extended,
            hedge_on,
            &self.backend,
            &self.group,
            p,
            cx,
        ))
    }
}

/// Replace the two chrome rows with empty boxes of the same height, for one measurement.
///
/// `MOON_CHROME_STUB=1`. Not a feature and not a setting — an A/B knob, and the cheapest honest
/// answer to "what share of a frame do the header and the toolbar actually cost". The element
/// trees they build are counted (`shell_header_us`, `shell_toolbar_us`), but LAYOUT, text shaping
/// and paint happen below `render`, where nothing the terminal can install will see them — and
/// those are 83% of a frame. Two runs of the same drag, and the difference in `frame_draw_us` per
/// draw is their real share.
///
/// The boxes keep each row's HEIGHT so the dock below is laid out over the same area. Dropping
/// the rows outright would hand the dock more height, more visible table rows and a more
/// expensive frame — an A/B measuring its own distortion.
///
/// Read once: a `var_os` on the render path would join the cost it is meant to measure.
fn chrome_stubbed() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MOON_CHROME_STUB").is_ok_and(|value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off"
            )
        })
    })
}

impl Render for Shell {
    /// Render the chrome and the live dock or the isolated draft scene for this window.
    ///
    /// Args:
    ///     window: Current OS window used for viewport state and input hooks.
    ///     cx: Shell context used to read state, build elements, and wire callbacks.
    ///
    /// Returns:
    ///     The complete window element tree for the current frame.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::SHELL_RENDER);
        #[cfg(test)]
        super::presets::tests::terminal::record_frame(self, window, cx);
        let _render_us = crate::diag::scope(&crate::diag::SHELL_RENDER_US);
        let prelude_us = crate::diag::timer();
        crate::hotkeys::restore_root_focus(&self.focus, window, cx);

        // A language save reaches this Shell only as a plain repaint (`cx.refresh_windows()`);
        // every other label re-translates because it calls `t!()` inline right here, but the dock
        // header tooltips are resolved once and stored, so they need this explicit re-push.
        // Compared field by field for the same reason `pane_cache` compares locale on a hit: owning
        // it means allocating it, and a miss is the rare case.
        let locale = rust_i18n::locale();
        let locale: &str = &locale;
        if self.dock_control_tooltips_locale.as_ref() != locale {
            self.dock_control_tooltips_locale = SharedString::from(locale.to_string());
            self.dock.update(cx, |dock, dock_cx| {
                dock.set_panel_control_tooltips(Self::resolved_dock_control_tooltips(), dock_cx);
            });
        }

        // Collect frame and status diagnostics here; chart data, input, and axes stay in ChartPanel.
        // Smoothed render FPS is shown in the status bar, matching the egui host.
        let now_inst = Instant::now();
        if let Some(prev) = self.last_frame {
            let dt = now_inst.duration_since(prev).as_secs_f32().max(1e-4);
            self.fps = self.fps * 0.9 + (1.0 / dt) * 0.1;
            // Bucket the gap since the previous repaint. The smoothed FPS above cannot
            // answer "is it jerky": it is an average, and an average hides exactly the
            // burst-and-gap pattern a stutter is made of. See `diag::SHELL_FRAME_SLOW`.
            let gap_ms = dt * 1000.0;
            crate::diag::note_frame_gap_us((dt * 1_000_000.0) as u64);
            if gap_ms > 50.0 {
                crate::diag::bump(&crate::diag::SHELL_FRAME_STALL);
            } else if gap_ms > 20.0 {
                crate::diag::bump(&crate::diag::SHELL_FRAME_SLOW);
            }
        }
        self.last_frame = Some(now_inst);
        let fps = self.fps;

        let (status, snap, book_levels) = {
            let b = self.backend.read(cx);
            let locale = rust_i18n::locale();
            let inputs = super::status_bar::StatusInputs {
                config: &b.config,
                store: b.session.store(),
                group: &self.group,
                locale: locale.as_ref(),
                now_ms: moon_core::util::time::now_unix_ms_i64(),
            };
            let sessions = b
                .session
                .sessions()
                .iter()
                .filter(|session| session.group == self.group)
                .map(|session| (session.id, session.name.as_str()));
            let status = self.status_model.resolve(&inputs, sessions, || {
                super::status_bar::StatusModel::build(
                    &inputs,
                    b.session.conn_summary_group(&self.group),
                    b.session.license_summary_group(&self.group),
                )
            });
            let snap = b.snap;
            // The status bar needs only the order-book level count for the current Main chart.
            let book_levels = match b.main_chart_target(&self.group) {
                Some((core, m)) => b.session.with_orderbook_view(core, &m, |data| {
                    data.map(|(book, _)| book.len()).unwrap_or(0)
                }),
                None => 0,
            };
            (status, snap, book_levels)
        };
        let chrome_width = f32::from(window.viewport_size().width);
        let p = MoonPalette::active(cx);
        // The chart's price and time gutters (and, under Facet, the Auto rail, the chart tab strip
        // and the gaps between chart tiles) paint no fill, so the window's clear colour is what
        // stands there and has to follow the theme.
        self.ground.sync(p.shell, window, cx);

        // Reconcile an orphaned metric popup before building content for the remaining open one.
        // The toolbar's `MoonPopover` owns the box and trigger-relative position. Keeping the metric
        // and content paired prevents the row from attaching one metric's editor to another button.
        self.reconcile_metric_popup(cx);
        self.reconcile_presets(cx);
        let metric_popup = self
            .open_metric_popup
            .as_ref()
            .map(|open| open.metric)
            .zip(self.open_metric_content(p, cx));

        // Exchange limits for the coin the row is trading NOW. Read once, here, through the same
        // accessor the popup uses, so the row and the popover can never state different caps for
        // one coin — an open popup still asks about the address it was SEEDED from, which is the
        // one difference between them and a deliberate one.
        //
        // Resolved through `TradeMetric::Lev.target`, NOT through `main_chart_target` directly.
        // That method is the one place that decides which (core, market) a leverage edit is
        // addressed to: it supplies a scope-gated core and the chart supplies only the MARKET.
        // In Auto mode those can be different exchanges, and in Overview the core is absent.
        // Reading the row's cap from the chart's core would let the toolbar state exchange B's
        // limit for an order that Apply then sends to core A. One identity for the readout, the
        // popup, and the command.
        let row_target = controls::TradeMetric::Lev.target(self.backend.read(cx), &self.group);
        let (row_limits, toolbar_quote) = self.limits_for(row_target.as_ref(), cx);
        #[cfg(test)]
        let row_limits = row_limits.or_else(|| {
            let target = row_target.as_ref()?;
            let (core, market, limits) = cx
                .try_global::<controls::toolbar::ToolbarProbe>()?
                .limits
                .get()?;
            (target.core == Some(core) && target.market.as_deref() == Some(market))
                .then_some(limits)
        });
        let toolbar_max_order = controls::MaxCeiling::of(row_limits);

        // Auto Overview draws NO per-core header cluster at all — no gear, no manual-strategy
        // switch — so the popups those elements own lose the only thing that could close them:
        // their own `on_open_change`. Left alone the core-settings gear and the quick-select
        // settings gear would spring back open over whichever core is selected NEXT, and a stale
        // slot menu would reappear over its original button.
        //
        // Removing the ELEMENT is also why the blur below is not optional. A controlled
        // `MoonPopover` runs its open→closed focus hand-back from its OWN render
        // (MoonUI `popover.rs::sync_open_focus`, reached only through `MoonPopover::render`), so a
        // popover that stops being rendered in the same frame its flag clears never hands focus
        // back at all. Focus then sits on a handle nothing draws, the window's dispatch path goes
        // empty, and EVERY hotkey is dead until the user clicks something else — the exact failure
        // MoonUI documents at that function. Neither gear dismisses on an outside click, so the
        // rail click that enters Overview really can leave focus inside one. Blurring hands focus
        // back to the window root, which is what MoonUI's own close path does in this case.
        let overview = self.backend.read(cx).is_auto_overview_scope(&self.group);
        // The core-settings gear strands focus whenever it stops drawing a popover — in Overview
        // AND in expert mode, which `Shell::gear_popup_unavailable` names as one predicate. The
        // quick-select gear and the slot menu go with Overview alone: expert mode does not touch
        // them.
        let strands_focus = (self.core_settings_open && self.gear_popup_unavailable(cx))
            || (overview && (self.strat_slots_open || self.strat_slot_menu.is_some()));
        if overview && (self.strat_slots_open || self.strat_slot_menu.is_some()) {
            // Closing the popup drops the slot menu with it — the same coupling a click-away
            // already relies on.
            self.set_strat_slots_open(false);
        }

        // Drop the gear popup before building its content if the core it was seeded from is no
        // longer the active one — its editors hold that core's values, not this one's. In Overview
        // it closes outright, on the predicate above.
        self.reconcile_core_settings_popup(cx);
        self.reconcile_header_market_picker(cx);
        if !crate::shell::editor::gate::is_edited(self.backend.read(cx), window.window_handle()) {
            self.drain_core_settings_goto(window, cx);
        }

        // Lite: what this window draws this frame, resolved once for the header, the toolbar and
        // the ticker popup's offset alike. A popup whose trigger it no longer draws closes here,
        // before its content is built, and hands focus back like the Overview case above.
        let mut editing = super::editor::mount(self, window, cx);
        let mut lite = editing
            .as_ref()
            .and_then(|screen| screen.lite(cx))
            .unwrap_or_else(|| {
                crate::chrome::lite::LiteView::resolve(
                    self.backend.read(cx),
                    &self.group,
                    window.window_handle(),
                    cx,
                )
            });
        let strands_focus =
            self.reconcile_lite_hidden_popups(&mut lite, window, cx) || strands_focus;

        if strands_focus {
            window.blur();
        }

        // Build core-settings content only while the Shell-controlled `MoonPopover` is open; the
        // popover itself anchors the content to its button.
        let core_settings_content = self
            .core_settings_open
            .then(|| self.core_settings_popup_content(p, window, cx));

        // Same rule for the quiet-mode popup: build its body only while it is up, since
        // `MoonPopover` takes content eagerly and this runs on every header repaint.
        let quiet_settings_content = self
            .quiet_settings_open
            .then(|| self.quiet_settings_content(p, cx));
        // And for the Lite popup, whose previews are real controls and not free to build.
        let lite_settings_content = self
            .lite_settings_open
            .then(|| self.lite_settings_content(p, window, cx));

        // Read the persisted header-ticker selection or its cached default without mutating Backend.
        let ticker_sel = self.backend.read(cx).header_ticker();
        let preset = self.header_preset(cx);
        let (steady, header_key) = if self.can_replay_regions(window, cx) {
            let steady = super::regions::steady_controls(&lite, window, cx);
            let key = steady.zip(self.header_inputs(ticker_sel.as_ref(), preset.clone(), cx));
            (steady, key)
        } else {
            (None, None)
        };
        // The header, toolbar and dock have their own timers.
        crate::diag::record_us(&crate::diag::SHELL_PRELUDE_US, prelude_us);
        let (header, fit) = if chrome_stubbed() {
            (
                div()
                    .w_full()
                    .h(px(design::header_height(cx)))
                    .into_any_element(),
                terminal_chrome::HeaderFit::default(),
            )
        } else {
            let slot = super::regions::region("terminal-header", header_key, window, cx);
            let owner = cx.entity();
            let header_lite = lite.clone();
            let build = move |shell: &Shell, window: &mut Window, cx: &mut App| {
                let _t = crate::diag::scope(&crate::diag::SHELL_HEADER_US);
                terminal_chrome::header(
                    &shell.group,
                    shell.backend.clone(),
                    shell.updater.clone(),
                    owner,
                    ticker_sel,
                    preset,
                    shell.header_workspace_mode_open,
                    shell.header_core_selector_open,
                    shell.header_market_open,
                    core_settings_content,
                    quiet_settings_content,
                    lite_settings_content,
                    &header_lite,
                    shell.strat_slot_menu,
                    shell.strat_slots_open,
                    shell.header_strat_room(),
                    chrome_width,
                    p,
                    window,
                    cx,
                )
            };
            // Open overlays need this frame's geometry before we can reconcile
            // focus. Only a closed, unchanged header may defer measurement.
            if let Some(needs) = self.header_needs.filter(|_| slot.stable) {
                let fit = needs.fit(chrome_width, &lite, cx);
                let height = design::header_height_px(cx) * if fit.stacked { 2. } else { 1. };
                let shell = cx.entity();
                let header = slot.show(
                    StyleRefinement::default().w_full().h(height).flex_none(),
                    move |window, cx| shell.update(cx, |shell, cx| build(shell, window, cx).0),
                );
                (header, fit)
            } else {
                let (header, needs, fit) = build(self, window, cx);
                self.header_needs = Some(needs);
                (
                    slot.show(StyleRefinement::default(), move |_, _| header),
                    fit,
                )
            }
        };
        // Pins are settled before measurement. If the badge step still had to go, dismiss
        // its popovers now, before focus can be stranded on a removed trigger.
        if self.quiet_settings_open && !fit.quiet {
            self.set_quiet_settings_open(false, window, cx);
            window.blur();
        }
        if (self.strat_slots_open || self.strat_slot_menu.is_some()) && !fit.manual {
            self.set_strat_slots_open(false);
            window.blur();
        }
        if self.header_market_open && !fit.badges {
            self.header_market_open = false;
            window.blur();
        }
        let (ticker_overlay, ticker_dismiss) = self.ticker_popup_layers(fit, p, window, cx);

        // Track Main activity with a window-level listener so movement over widgets, panels, and
        // the chart still counts even when they block the root hitbox. Record activity only for an
        // active window. No notification is needed because this updates only a timestamp.
        //
        // Use the capture phase rather than bubble: the chart's element-level mouse-move handler
        // calls `stop_propagation`, which would suppress a bubble listener. Capture runs first, so
        // movement over the chart cannot be missed and accidentally trigger inactivity closure.
        //
        // Registered through a paint-phase hook rather than called here: `on_mouse_event`
        // belongs to paint and `render` runs a phase earlier (`window::input_hook`).
        let activity_hook = {
            let backend = self.backend.clone();
            let group = self.group.clone();
            window_mouse_hook(
                move |_event: &MouseMoveEvent, phase, window: &mut Window, cx| {
                    if phase == DispatchPhase::Capture && window.is_window_active() {
                        backend.update(cx, |b, _| {
                            b.note_main_input(&group);
                        });
                    }
                },
            )
        };

        // A modifier held for a MOUSE gesture — the Ctrl+Left order move, an Alt drag — is a
        // prefix too, and releasing it must not fire a lone-modifier binding. Window-level and in
        // the capture phase for the same reason as the move listener above: the chart consumes its
        // own presses, so a bubble listener on the root would never see them.
        //
        // Same hook, same reason.
        let modifier_hook = {
            let view = cx.entity();
            window_mouse_hook(
                move |event: &MouseDownEvent, phase, _window: &mut Window, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| {
                            this.modifier_watch.interrupt();
                            if event.button == MouseButton::Left && this.editing.is_none() {
                                this.editor_press(cx);
                            }
                        });
                    }
                },
            )
        };

        if let Some(input) = self.pending_preset_selection.take() {
            super::actions::select_input_after_render(&input, window, cx);
        }

        v_flex()
            .size_full()
            .relative() // Anchor absolute popup layers over the dock.
            // A focusable root receives `on_key_down` hotkeys even when Main is empty.
            .track_focus(&self.focus)
            // Main inactivity tracking uses the window-level `on_mouse_event::<MouseMoveEvent>`
            // above because a gated root `.on_mouse_move` cannot see movement over mouse-blocking
            // widgets.
            // Do not set a root background: the central chart region remains transparent for its
            // UnderScene own-pass, while header, toolbar, panels, and status paint their own chrome.
            .font_family(design::mono())
            .text_color(rgb(p.text))
            .text_size(design::t_body(cx))
            .on_key_down(
                cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_hotkey(ev, window, cx)),
            )
            // Caps Lock and a lone modifier are bindable too, and neither arrives as a key press.
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, window, cx| {
                this.on_modifier_hotkey(ev, window, cx)
            }))
            // Capture phase, unlike the hotkey listener above: a key consumed by a focused field
            // never bubbles here, and a modifier held while it was typed must still lose its claim
            // to being a binding of its own.
            // It is also the only place that sees a press unconditionally, which is what the
            // `log.hotkeys` trace needs to tell a swallowed key from an unbound one.
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, _cx| {
                crate::hotkeys::trace_key_arrived(ev);
                this.modifier_watch.interrupt();
            }))
            // Capture phase, like the key-down trace below it: a key-up consumed by a focused field never
            // bubbles, and a release the root never hears would leave the cancel hold armed.
            .capture_key_up(cx.listener(|this, ev: &KeyUpEvent, window, cx| {
                crate::shell::editor::gate::release_key(&this.backend, &ev.keystroke.key, cx);
                if !crate::shell::editor::gate::is_edited(
                    this.backend.read(cx),
                    window.window_handle(),
                ) {
                    crate::hotkeys::release_cancel_key(&this.backend, &ev.keystroke, cx);
                }
            }))
            // ── Header ──────────────────────────────────────────────
            .children(editing.as_ref().map(|screen| screen.input()))
            .child(crate::shell::editor::gate::capture(
                &self.backend,
                &self.group,
            ))
            .children(editing.as_ref().map(|screen| screen.strip(window, cx)))
            .child(header)
            .child({
                if let Some(screen) = &editing {
                    screen.fit_scale(self, &lite, window, cx);
                }
                let toolbar = if chrome_stubbed() {
                    div()
                        .w_full()
                        .h(px(design::toolbar_height(cx)))
                        .into_any_element()
                } else {
                    let _t = crate::diag::scope(&crate::diag::SHELL_TOOLBAR_US);
                    let inputs =
                        controls::toolbar::ToolbarInputs::read(&self.backend, &self.group, cx);
                    let size_edit = self.size_edit.map(|(_, ix)| ix);
                    let sell_edit = self.sell_edit.as_ref().map(|(_, ix, _)| *ix);
                    let own_scale = self
                        .backend
                        .read(cx)
                        .scene_look(&self.group, window)
                        .owns_scale();
                    let key = steady
                        .filter(|_| {
                            metric_popup.is_none() && size_edit.is_none() && sell_edit.is_none()
                        })
                        .map(|shown| {
                            (
                                shown,
                                // An explicit zoom also reserves the fixed stop controls.
                                own_scale,
                                inputs.clone(),
                                toolbar_max_order,
                                toolbar_quote.clone(),
                                moon_core::util::fmt::notation(),
                            )
                        });
                    let backend = self.backend.clone();
                    let group = self.group.clone();
                    let size_input = self.size_input.clone();
                    let size_first = self.size_first.clone();
                    let sell_input = self.sell_input.clone();
                    let shell = cx.entity();
                    super::regions::region("trade-toolbar", key, window, cx).show(
                        StyleRefinement::default()
                            .w_full()
                            .h(px(design::toolbar_height(cx)))
                            .flex_none(),
                        move |_, cx| {
                            let _t = crate::diag::scope(&crate::diag::SHELL_TOOLBAR_US);
                            controls::toolbar(
                                inputs,
                                &backend,
                                &group,
                                &size_first,
                                size_edit,
                                &size_input,
                                sell_edit,
                                &sell_input,
                                &shell,
                                metric_popup,
                                toolbar_max_order,
                                &toolbar_quote,
                                chrome_width,
                                own_scale,
                                &lite,
                                cx,
                            )
                            .into_any_element()
                        },
                    )
                };
                let status = {
                    let _t = crate::diag::scope(&crate::diag::SHELL_STATUS_US);
                    self.status_bar(&status, snap, book_levels, fps, chrome_width, cx)
                        .into_any_element()
                };
                if let Some(screen) = &mut editing {
                    screen.workspace(toolbar, status, window, cx)
                } else {
                    let dock = {
                        let _t = crate::diag::scope(&crate::diag::SHELL_DOCK_US);
                        self.workspace_body(chrome_width, p, window, cx)
                    };
                    super::workspace_stack(
                        toolbar,
                        dock,
                        status,
                        &self.workspace_scroll,
                        window,
                        cx,
                    )
                }
            })
            // The header's in-flow logo and spacer own dragging. A fixed overlay here would
            // cover MANUAL/AUTO when the responsive header hides its logo (#712).
            // Header price-ticker source picker and its dismiss layer.
            .children(ticker_dismiss)
            .children(ticker_overlay)
            .children(self.preset_toast(p, cx))
            // The window-level input hooks, installed when these are painted.
            .child(activity_hook)
            .when(editing.is_none(), |root| {
                root.child(dock_drag_hook(self.dock_dragging.clone()))
            })
            .child(modifier_hook)
            .child(crate::panels::chart::watch_presses(&self.backend))
            .child(crate::shell::editor::gate::finish_release(&self.backend))
            .when(editing.is_none(), |root| {
                root.children(crate::shell::editor::gate::shield(
                    self.backend.read(cx),
                    window,
                    design::header_height_px(cx) * if fit.stacked { 2. } else { 1. },
                ))
            })
            .children(
                editing
                    .as_ref()
                    .and_then(|screen| screen.overlay(window, cx)),
            )
            .children(crate::problem_report::covers::host_stamp(
                &self.backend,
                crate::problem_report::covers::Host::Group(&self.dock),
                window,
                cx,
            ))
    }
}

/// Capture the same move and release signals that the dock consumes in bubble.
/// A move with no button also terminates a drag released outside this window.
pub(super) fn dock_drag_hook(dragging: std::rc::Rc<std::cell::Cell<bool>>) -> impl IntoElement {
    let moving = dragging.clone();
    div()
        .absolute()
        .size_0()
        .child(window_mouse_hook(
            move |event: &MouseMoveEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    moving.set(event.dragging());
                }
            },
        ))
        .child(window_mouse_hook(move |_: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                dragging.set(false);
            }
        }))
}

/// Keep the frame buttons pinned. When stacked chrome leaves less than a chart and
/// its controls, the toolbar, full dock and footer scroll together below the title.
pub(crate) fn workspace_stack(
    toolbar: impl IntoElement,
    dock: impl IntoElement,
    status: impl IntoElement,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let minimum = design::ui_px(cx, 300.);
    let body = v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .child(toolbar)
        .child(
            v_flex()
                .w_full()
                .flex_1()
                .min_h(minimum)
                // Inner lists own their wheel, even at the last item. The toolbar,
                // footer and workspace scrollbar still reach the whole workspace.
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(dock),
        )
        .child(status);
    let bar = moon_ui::moon_scrollbar_overlay_with_palette(
        "workspace-overflow-bar",
        scroll,
        moon_ui::MoonScrollAxis::Vertical,
        moon_ui::MoonScrollbarVisibility::Always,
        MoonPalette::active(cx),
        window,
        cx,
    );
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            body.id("workspace-overflow")
                .h_full()
                .overflow_y_scroll()
                .track_scroll(scroll),
        )
        // The MoonUI overlay spans the workspace but only its track owns input.
        // Block every mouse button there, including gestures bound to trading.
        .when(scroll.max_offset().y > px(0.), |root| {
            root.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(design::ui_px(cx, moon_ui::MOON_SCROLLBAR_TRACK)
                        .max(design::ui_px(cx, 6.) + px(1.)))
                    .occlude()
                    .on_scroll_wheel({
                        let scroll = scroll.clone();
                        move |event, window, cx| {
                            let delta = event.delta.pixel_delta(window.line_height());
                            scroll.set_offset(point(px(0.), scroll.offset().y + delta.y));
                            window.refresh();
                            cx.stop_propagation();
                        }
                    })
                    .children(bar),
            )
        })
}
