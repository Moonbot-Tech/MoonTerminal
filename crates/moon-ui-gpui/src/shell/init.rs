//! [`Shell::new`] construction: assemble a group window's dock and panels, wire observers and
//! subscriptions for inputs, sliders, dock events, and window activation, and delegate metric
//! wiring to `wire_metric_subscriptions`. Factored out of `shell/mod.rs`.

use std::rc::Rc;
use std::time::Instant;

use gpui::*;

use moon_ui::{
    DockArea, DockEvent, MoonBackgroundPolicy, MoonInputEvent, MoonInputState, MoonSliderEvent,
    MoonSliderState, PanelView,
};

use moon_core::feed::ClientSettingsEdit;
use moon_core::session::CoreId;

use super::Shell;
use crate::chart_tabs::ChartTabs;
use crate::panels::DetectsPanel;
use crate::persistence::dock_persist::{DOCK_VERSION, is_compatible_version};
use crate::shell::core_settings_popup;
use crate::{Backend, controls};
use rust_i18n::t;

#[cfg(test)]
mod tests;

impl Shell {
    /// Construct a group window shell, restore or create its dock, and wire its long-lived inputs.
    ///
    /// Args:
    ///     backend: Shared backend entity for the group window.
    ///     group: Window group name.
    ///     focus: Optional core and market to focus when constructing the chart area.
    ///     epoch: Initial chart epoch.
    ///     theme: Initial chart theme.
    ///     window: Window used to construct dock and input entities.
    ///     cx: Shell context used to create child entities and subscriptions.
    ///
    /// Returns:
    ///     A fully initialized shell with all controlled popovers closed.
    pub(crate) fn new(
        backend: Entity<Backend>,
        group: String,
        focus: Option<(CoreId, String)>,
        epoch: f64,
        theme: moon_core::config::ChartTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::design::window_look::bind(&backend, &group, window, cx);
        let ground = crate::window::windowing::configure_shell_clear_color(window, cx);
        crate::shell::editor::gate::on_window_begin(
            &backend,
            window.window_handle(),
            cx,
            |this, cx| {
                // Discard pending edits before the usual blur callbacks can publish them.
                this.size_edit = None;
                this.sell_edit = None;
                this.pending_preset_selection = None;
                this.open_metric_popup = None;
                this.close_core_settings_popup();
                this.set_strat_slots_open(false);
                this.header_core_selector_open = false;
                this.header_workspace_mode_open = false;
                this.header_market_open = false;
                this.close_ticker_popup(cx);
                this.ticker_popup_hovered = false;
                this.lite_settings_open = false;
                this.picker.close_editor();
                this.rail_settings_open = false;
                this.quiet_settings_open = false;
                this.editor.press = None;
                this.rail_split = crate::controls::held_split::HeldSplit::new(cx);
                this.dock_dragging.set(false);
                this.modifier_watch.interrupt();
            },
        );
        crate::problem_report::front::track(&backend, cx);
        let window_handle = window.window_handle();
        let updater = backend.read(cx).updater.clone();
        // Use one DockArea per group window. Charts occupy center-left, Detects the right split,
        // and Orders plus the other utility panels the bottom tabs. No-fill background policies
        // let MoonPalette and the chart UnderScene control their own backgrounds.
        let dock = cx.new(|cx| {
            let mut area = DockArea::new("group-dock", Some(DOCK_VERSION), window, cx)
                .background_policy(MoonBackgroundPolicy::NoFill)
                .tab_background_policy(MoonBackgroundPolicy::NoFill);
            area.set_panel_control_tooltips(Self::resolved_dock_control_tooltips(), cx);
            let add_tab = super::docks::tabs::add_tab_predicate(
                backend.clone(),
                group.clone(),
                cx.entity().downgrade(),
            );
            area.set_add_tab_predicate(Some(add_tab), cx);
            area
        });
        let weak = dock.downgrade();

        // Restore a version-compatible saved layout through `DockArea::load`; PanelRegistry
        // recreates panels from panel name and group. Build the default layout only when no
        // compatible saved state exists. This ports full dock persistence.
        // Register a late group's selection before its first dock application.
        if backend.read(cx).presets_writable
            && !backend.read(cx).presets.groups.contains_key(&group)
        {
            backend.update(cx, |b, _| super::presets::migrate_group(b, &group));
        }
        backend.update(cx, |b, app| {
            crate::panels::instance::own::slots::register(b, &group, app);
        });
        let saved = backend
            .read(cx)
            .dock_states
            .get(&group)
            .filter(|s| is_compatible_version(s.dock.version))
            .map(|s| {
                let fit = (!super::presets::bridge::marked(
                    &backend.read(cx).presets,
                    &group,
                    moon_core::config::presets::PresetMode::Manual,
                ))
                .then(|| super::presets::DockFit::restored(&s.shares));
                (s.dock.clone(), fit)
            });

        if let Some((state, fit)) = saved {
            if let Some(fit) = fit {
                backend.update(cx, |b, _| b.manual_fits.insert(group.clone(), fit));
            }
            dock.update(cx, |area, cx| {
                if let Err(e) = area.load(state, window, cx) {
                    log::warn!(
                        "failed to restore dock layout for {}: {e}",
                        moon_core::feed::group_label(&group)
                    );
                }
            });
        } else {
            // Chart tabs (Main and AddToChart-N) use their own strip in chart_tabs/strip.rs for explicit
            // active-tab and detach control. Detects and bottom tabs are GPUI dock panels.
            let charts = cx.new(|cx| {
                ChartTabs::new(
                    backend.clone(),
                    group.clone(),
                    focus,
                    epoch,
                    theme.clone(),
                    window,
                    cx,
                )
            });
            let detects =
                cx.new(|cx| DetectsPanel::new(backend.clone(), group.clone(), window_handle, cx));

            // Build bottom tabs while omitting detached panels, whose windows startup restores.
            // Detaching removes the panel from the dock, so persisted dock state excludes it.
            // Build the default bottom strip from the panel registry in home-tab order: Orders,
            // Assets, Report, Alerts, News, CoreStatus, Log. `shell::docks` uses that same registry
            // order to re-seat a returning panel, so the two cannot disagree. A panel restored as a
            // detached window during startup is skipped so it is not also docked here;
            // `build_docked(None)` starts each panel fresh, matching a first-run layout.
            let mut bottom_tabs: Vec<Rc<dyn PanelView>> = Vec::new();
            for name in crate::panels::registry::home_ordered_names() {
                if backend.read(cx).is_detached(&group, name) {
                    continue;
                }
                if let Some(kind) = crate::panels::registry::find(name) {
                    bottom_tabs.push(kind.build_docked(&backend, &group, None, window, cx));
                }
            }

            // Place the entire default layout in the center split. The same builder is the
            // Classic reset path, so a fresh window and a reset cannot diverge.
            let center = Self::default_classic_center(
                Rc::new(charts) as Rc<dyn PanelView>,
                Rc::new(detects) as Rc<dyn PanelView>,
                bottom_tabs,
                &weak,
                window,
                cx,
            );
            dock.update(cx, |area, cx| area.set_center(center, window, cx));
        }

        // Seed Shell's surface cursor from this group's latest existing request. A request produced
        // before this group window existed must not steal the Auto tab after startup or rebuild.
        let (initial_workspace_mode, last_auto_surface_revision) = {
            let backend = backend.read(cx);
            (
                backend.workspace_mode(&group),
                backend
                    .auto_workspace_surface_request(&group)
                    .map(|(revision, _)| revision)
                    .unwrap_or(0),
            )
        };
        // A chart can leave under a stationary mouse on a hotkey or a virtual-list change.
        // Refresh only its own shell so the next frame captures the new pointer generation.
        let owner = window.window_handle();
        cx.subscribe(
            &backend,
            move |_, _, lost: &crate::hotkeys::ChartHoverLost, cx| {
                if lost.0 == owner {
                    cx.notify();
                }
            },
        )
        .detach();

        // Header and status bar read Backend, but a top-down GPUI repaint also pulls in the heavy
        // Orders view. Throttle ordinary notifications to at most 4 Hz; book/CPU/FPS updates need
        // no faster visual cadence even if their source changes up to 10 Hz.
        cx.observe(&backend, |this, backend, cx| {
            crate::diag::bump(&crate::diag::SHELL_OBS_FIRE);
            // Repins first. Both defer, so whichever is queued first runs first — and a detach
            // requested while a repin of the same panel is still pending would hit the "already
            // detached" guard and be swallowed, because the pending repin has not yet cleared the
            // spec. Draining repins first makes detach-after-close work in a single tick.
            this.drain_repin_requests(cx);
            this.drain_panel_detach_requests(cx);
            this.drain_engine_action_toasts(cx);
            this.drain_restart_offers(cx);
            this.drain_server_chart_toasts(cx);
            this.drain_trade_sound_toast(cx);
            this.drain_strategy_edit_toasts(cx);
            this.drain_missing_sound_toasts(cx);
            // Main-open requests live on Backend, while DockArea activation needs this native
            // window. Coalesce the bridge through the stored handle after this observer returns.
            this.defer_workspace_window_sync(cx);
            let now = Instant::now();
            // User-triggered Follow/Live changes, plus any order-size revision, bypass
            // the 250ms throttle. Autonomous book/CPU/FPS updates remain throttled to 4 Hz.
            let (follow, order_size_rev) = {
                let b = backend.read(cx);
                (b.follow, b.order_size_rev)
            };
            let follow_changed = follow != this.last_follow;
            let size_changed = order_size_rev != this.last_order_size_rev;
            if size_changed {
                this.picker.invalidate();
            }
            this.last_follow = follow;
            this.last_order_size_rev = order_size_rev;
            let due = follow_changed
                || size_changed
                || this
                    .last_notify
                    .map(|t| now.duration_since(t).as_millis() >= 250)
                    .unwrap_or(true);
            if due {
                this.last_notify = Some(now);
                crate::diag::bump(&crate::diag::SHELL_OBS_NOTIFY);
                cx.notify();
            }
        })
        .detach();

        // Lite mode publishes on its own channel (`chrome::lite::LiteBus`): a flipped visibility
        // flag or a «Show» flash repaints the chrome rows that draw it, without a backend notify
        // waking every panel that observes the backend.
        cx.observe_global::<crate::chrome::lite::LiteBus>(|this, cx| this.on_lite_bus(cx))
            .detach();

        // Update availability and progress are rare process-wide edges and must repaint every
        // group header immediately, without riding the backend's ordinary 4 Hz throttle.
        cx.observe(&updater, |_this, _updater, cx| cx.notify())
            .detach();

        // Workspace mode, selected core, singleton owner, and window lifecycle publish on a
        // dedicated channel so an otherwise idle Shell redraws and applies a cross-group switch.
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _, cx| {
            this.defer_workspace_window_sync(cx);
            cx.notify();
        })
        .detach();

        cx.subscribe(
            &backend,
            |this, _, event: &super::presets::AutoDockCopied, _| {
                this.copy_editor_projection(
                    moon_core::config::presets::PresetMode::Auto,
                    &event.source,
                    &event.copy,
                );
            },
        )
        .detach();

        // Shared Auto topology, rail width and rail folds have a separate channel: edits in one
        // group must update every other open Auto Shell without waking all scoped panel queries.
        let auto_layout_revision = backend.read(cx).auto_workspace_layout_revision();
        cx.observe_in(&auto_layout_revision, window, |this, _, window, cx| {
            // Market updates must not reinstall the last saved layout during a divider drag.
            this.picker.invalidate();
            this.sync_auto_dock_topology(None, window, cx);
            cx.notify();
        })
        .detach();

        // Wake Shell once per second so the header clock advances while idle; backend notifications
        // are data-gated and would otherwise leave it frozen. One 1 Hz timer per window is below
        // the status bar's 4 Hz cadence and stops when the Shell entity is gone.
        cx.spawn(async move |this, cx| {
            loop {
                let executor = cx.update(|cx| cx.background_executor().clone());
                executor.timer(std::time::Duration::from_secs(1)).await;
                let alive = cx.update(|cx| {
                    this.update(cx, |_this, cx| {
                        crate::diag::bump(&crate::diag::CLOCK_NOTIFY);
                        cx.notify();
                    })
                    .is_ok()
                });
                if !alive {
                    break;
                }
            }
        })
        .detach();

        cx.subscribe_in(
            &backend,
            window,
            |this, _, event: &super::presets::sections::auto_dock::AutoApplied, window, cx| {
                if this.applied_workspace_mode == moon_core::config::WorkspaceMode::AutoTrading {
                    if super::presets::marked(
                        &this.backend.read(cx).presets,
                        &this.group,
                        moon_core::config::presets::PresetMode::Auto,
                    ) {
                        this.sync_editor_auto(event.0.clone(), None, true, window, cx);
                        this.backend
                            .update(cx, |b, _| b.set_auto_dock_shares(Vec::new()));
                        return;
                    }
                    this.sync_auto_dock_topology(None, window, cx);
                    // Refit the initiating window's pixels to this window's shares.
                    this.auto_fit.remember_preset(&event.0);
                    this.refit_dock(window, cx);
                    this.save_auto_shares(cx);
                    this.dock.update(cx, |dock, app| {
                        super::presets::sections::manual_dock::activate_layout(
                            &event.0, dock, window, app,
                        );
                    });
                }
            },
        )
        .detach();

        // Route one dock's events to its current mode authority. Classic dumps retain panel payload
        // and group-local state in `docks.json`; Auto publishes only normalized name topology to
        // the process-wide `auto_dock.json` authority.
        cx.subscribe_in(
            &dock,
            window,
            |this, dock, event: &DockEvent, window, cx| {
                this.picker.notices.dock_changed();
                let _stall = matches!(event, DockEvent::LayoutChanged).then(|| {
                    crate::diag::stall::span(crate::diag::stall::StallKind::Resize, "dock:layout")
                });
                let auto = this.backend.read(cx).workspace_mode(&this.group)
                    == moon_core::config::WorkspaceMode::AutoTrading;
                match event {
                    DockEvent::DetachRequested { panel_name } => {
                        if !super::presets::windows::can_detach(this.backend.read(cx), &this.group)
                        {
                            return;
                        }
                        this.defer_detach_panel(panel_name.to_string(), true, cx);
                        return;
                    }
                    DockEvent::PanelCloseRequested { panel_name } => {
                        if auto {
                            this.rehome_auto_panel_from_user(panel_name, cx);
                            return;
                        }
                        this.defer_restore_closed_panel(panel_name.to_string(), cx);
                        return;
                    }
                    DockEvent::PanelActivated { panel_name } => {
                        this.remember_editor_tab(panel_name, cx);
                        if let Some(panel_name) = super::workspace::auto_workspace_tab_to_persist(
                            auto,
                            this.applying_auto_topology,
                            panel_name,
                        ) {
                            let group = this.group.clone();
                            this.backend.update(cx, |backend, _| {
                                backend.set_auto_workspace_tab(&group, panel_name);
                            });
                        }
                        return;
                    }
                    DockEvent::TabContextMenu {
                        panel_name,
                        position,
                    } => {
                        // The dock carries no menu of its own; display policy for a tab lives here.
                        // Returns early: a right-click moved no panel, so re-dumping the dock tree and
                        // rewriting `docks.json` below would be work for nothing.
                        let remove = this.tab_removal(panel_name, cx);
                        crate::panels::tab_menu::open(
                            panel_name,
                            *position,
                            &this.backend.clone(),
                            remove,
                            window,
                            cx,
                        );
                        return;
                    }
                    DockEvent::AddTabRequested { panels, position } => {
                        this.open_add_tab_menu(panels, *position, window, cx);
                        return;
                    }
                    DockEvent::LayoutChanged => {
                        if this.applying_auto_topology {
                            return;
                        }
                        // Publishing a transient divider position also reinstalls the
                        // shared layout in every Auto window. Wait for end_resize.
                        // GPUI tile drags have no final resize event and must persist normally.
                        if this.dock_dragging.get() && !cx.has_active_drag() {
                            return;
                        }
                        this.sync_chart_hosts(cx);
                        if this.picker.invalidate() {
                            cx.notify();
                        }
                    }
                }
                if this.remember_editor_change(window, cx) {
                    return;
                }
                if auto {
                    if !super::workspace::auto_workspace_topology_is_persistable(
                        auto,
                        this.applying_auto_topology,
                    ) {
                        return;
                    }
                    let topology = dock.read(cx).topology_by_name(cx);
                    let topology = this.auto_fit.preferred_topology(topology);
                    this.backend.update(cx, |backend, backend_cx| {
                        backend.set_auto_dock_topology(topology, backend_cx);
                    });
                    this.refit_dock(window, cx);
                    this.save_auto_shares(cx);
                    return;
                }
                // Refit first: a strip dragged onto the divider floor is saved at its own height.
                this.refit_dock(window, cx);
                crate::diag::bump(&crate::diag::DOCK_DUMP);
                let _dump_us = crate::diag::scope(&crate::diag::DOCK_DUMP_US);
                let state = dock.read(cx).dump(cx);
                let group = this.group.clone();
                this.backend.update(cx, |b, _| {
                    b.store_manual_edit(group, state);
                });
            },
        )
        .detach();

        let mut last_zoom = window.content_zoom();
        cx.observe_window_bounds(window, move |this, window, cx| {
            // Monitor changes can cap either axis, even at an unchanged preset scale.
            let look = this.backend.read(cx).workspace_look(&this.group);
            if look.owns_scale() {
                crate::window::group_window::sync_minimum(look, window, cx);
            }
            crate::window::preset_window::main_placement::on_bounds(window, cx);
            crate::shell::presets::windows::display_event(&this.backend, cx);
            if this.picker.invalidate() {
                cx.notify();
            }
            // GPUI sends the same event for a content zoom as for a native resize.
            // A preview or its cancellation must not create a saved window position.
            let zoom = window.content_zoom();
            if std::mem::replace(&mut last_zoom, zoom) == zoom {
                this.persist_group_geometry(window, cx);
            }
        })
        .detach();

        // Track window activation for Main's idle auto-close. Mouse movement over an unfocused
        // window must not reset inactivity; gaining focus records activity so charts are not closed
        // immediately after the user returns.
        cx.observe_window_activation(window, |this, window, cx| {
            crate::shell::editor::gate::activation(&this.backend, window, cx);
            this.window_active = window.is_window_active();
            if !this.window_active {
                // A window without focus is not told about key-ups, and the platform re-announces
                // the whole modifier state when it comes back. Forgetting here — never on the way
                // in, which arrives AFTER that re-announcement — keeps the snapshot from reading as
                // a Caps Lock press or as a tap of the modifier that Alt+Tab was still holding.
                // A platform that sends no such re-announcement simply costs the first press after
                // the window comes back, which is the safe side of this trade.
                this.modifier_watch.forget();
                this.dock_dragging.set(false);
                this.editor.press = None;
                // The cancel hold dies with focus for the same reason the modifier snapshot does.
                this.backend.update(cx, |b, _| b.cancel_hold.clear());
            }
            if this.window_active {
                crate::shell::presets::windows::display_event(&this.backend, cx);
                let group = this.group.clone();
                this.backend.update(cx, |b, bcx| {
                    b.preset_windows.focused = None;
                    b.note_main_input(&group);
                    b.focus_singleton_owner(&group, bcx);
                });
                // Bring this group's detached charts up from under other apps, by the cores'
                // checkbox (#850); this window keeps focus.
                crate::backend::chart_follow::on_main_window_activated(
                    &this.backend,
                    &group,
                    window,
                    cx,
                );
            }
        })
        .detach();

        // Never focused: the state behind the Lite popup's picture of the strip's market search.
        let lite_search_preview = cx.new(|cx| MoonInputState::new(window, cx));

        // Inline order-size editor opened by double-clicking an F1-F6 button. Every valid positive
        // Change updates the group's USD-equivalent preset immediately and schedules a
        // background save, so a hotkey or click before Enter uses the text already typed. Blur or
        // Enter only closes the editor. Rewriting a rounded label would change the size.
        let size_input = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&size_input, |this, inp, ev: &MoonInputEvent, cx| {
            if crate::shell::editor::gate::is_edited(this.backend.read(cx), this.window_handle) {
                return;
            }
            if matches!(ev, MoonInputEvent::Change) {
                this.reconcile_presets(cx);
                let Some((owner, ix)) = this.size_edit else {
                    return;
                };
                if let Ok(v) = inp.read(cx).value().trim().replace(',', ".").parse::<f64>()
                    && v > 0.0
                {
                    this.backend.update(cx, |b, bcx| {
                        b.manual_mut()
                            .set_order_size_value(&this.group, owner, ix, v);
                        b.order_size_rev = b.order_size_rev.wrapping_add(1);
                        bcx.notify();
                    });
                }
                return;
            }
            if !matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                return;
            }
            this.size_edit = None;
            cx.notify();
        })
        .detach();

        // Inline fixed-sell percentage editor opened by double-clicking an S button. Blur or Enter
        // updates the captured group; empty, nonnumeric, or negative input is
        // ignored.
        let sell_input = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&sell_input, |this, inp, ev: &MoonInputEvent, cx| {
            if crate::shell::editor::gate::is_edited(this.backend.read(cx), this.window_handle) {
                return;
            }
            if !matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                return;
            }
            this.reconcile_presets(cx);
            let Some((_, ix, original)) = this.sell_edit.take() else {
                return;
            };
            let raw = inp.read(cx).value();
            if raw.as_ref() != original
                && let Ok(v) = raw.trim().replace(',', ".").parse::<f64>()
                && v.is_finite()
                && v >= 0.0
            {
                this.backend.update(cx, |b, bcx| {
                    b.edit_group_exit(
                        &this.group,
                        ClientSettingsEdit::SetFixedSellPct {
                            slot: ix + 1,
                            pct: v,
                        },
                    );
                    b.order_size_rev = b.order_size_rev.wrapping_add(1);
                    bcx.notify();
                });
            }
            cx.notify();
        })
        .detach();

        // The fields outlive their cells. Release the submitting field before the next
        // keystroke, even when the frame that unmounts it has not been painted yet.
        for field in [&size_input, &sell_input] {
            cx.subscribe_in(
                field,
                window,
                |this, input, event: &MoonInputEvent, window, cx| {
                    if matches!(event, MoonInputEvent::PressEnter { .. })
                        && !crate::shell::editor::gate::is_edited(
                            this.backend.read(cx),
                            this.window_handle,
                        )
                    {
                        crate::hotkeys::release_field_focus(input, window, cx);
                        crate::hotkeys::restore_root_focus(&this.focus, window, cx);
                    }
                },
            )
            .detach();
        }

        // Trading-metric popups pair a slider for quick selection with an input for exact values.
        // Bounds come from `controls`; TP has normal and extended sliders selected by `x_tmode`.
        // Popup opening seeds the current value through `on_open_change`; constructors use defaults.
        let mk_slider = |cx: &mut Context<Self>, (min, max, step): (f32, f32, f32), def: f32| {
            cx.new(|_| {
                MoonSliderState::new()
                    .max(max)
                    .min(min)
                    .step(step)
                    .default_value(def)
            })
        };
        let tp_slider_normal = mk_slider(cx, controls::TP_NORMAL, 1.0);
        let tp_slider_ext = mk_slider(cx, controls::TP_EXT, 100.0);
        // The fixed 0..2 TP fine slider is enabled only when the upper normal TP slider reaches 2.
        let tp_fine_slider = Self::make_tp_fine_slider(cx);
        let sl_slider = mk_slider(cx, controls::SL_BOUNDS, 0.0);
        let lev_slider = mk_slider(cx, controls::LEV_BOUNDS, 1.0);
        let tp_input = cx.new(|cx| MoonInputState::new(window, cx));
        let sl_input = cx.new(|cx| MoonInputState::new(window, cx));
        let lev_input = cx.new(|cx| MoonInputState::new(window, cx));
        // Quiet-mode schedule and bypass editors, committing the WHOLE popup (see `shell::quiet`).
        // NOT on Change: every keystroke of an `HH:MM` field is a valid time of its own ("2" is
        // 02:00), so a per-keystroke commit would make half-typed hours the live schedule and could
        // silence real detects mid-edit. Enter and Blur cover the ordinary paths, and closing the
        // popup commits once more — which is what catches a value typed and then dismissed with the
        // ✕ or a click on a checkbox, neither of which blurs the field.
        let quiet_from_input = cx.new(|cx| MoonInputState::new(window, cx));
        let quiet_to_input = cx.new(|cx| MoonInputState::new(window, cx));
        let quiet_charts_input = cx.new(|cx| MoonInputState::new(window, cx));
        for input in [&quiet_from_input, &quiet_to_input, &quiet_charts_input] {
            cx.subscribe(input, |this, _inp, ev: &MoonInputEvent, cx| {
                if matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. })
                    && !crate::shell::editor::gate::is_edited(
                        this.backend.read(cx),
                        this.window_handle,
                    )
                {
                    this.commit_quiet_editors(cx);
                }
            })
            .detach();
        }
        let ticker_input = cx.new(|cx| MoonInputState::new(window, cx).placeholder("BTC…"));
        // Ticker-search changes only repaint; layer rendering computes the filtered list.
        cx.subscribe(&ticker_input, |_this, _inp, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        // Metric sliders and fields send guarded edits for the popup's core and keep numeric inputs
        // synchronized. `wire_metric_subscriptions` keeps the repeated subscription plumbing out of
        // this constructor.
        Self::wire_metric_subscriptions(
            cx,
            &tp_slider_normal,
            &tp_slider_ext,
            &sl_slider,
            &lev_slider,
            &tp_input,
            &sl_input,
        );

        // Focus the window root immediately so hotkeys, including F keys, work even when Main is
        // empty and the dock has nothing else to focus; see the `focus` field.
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        let served_dock_layout_reset = backend.read(cx).dock_layout_reset_generation();
        let dock_control_tooltips_locale = SharedString::from(rust_i18n::locale().to_string());
        let mut shell = Self {
            backend,
            updater,
            group,
            dock,
            classic_dock_layout: None,
            classic_only_panels: Vec::new(),
            preset_hidden: Vec::new(),
            chart_hosts: None,
            first_preset_scheduled: false,
            dock_extent: Default::default(),
            auto_only_panels: Vec::new(),
            exchange_logo_prewarm_started: false,
            exchange_logos_ready: false,
            rail_model: Default::default(),
            status_model: Default::default(),
            workspace_scroll: Default::default(),
            auto_fit: Default::default(),
            dock_dragging: Default::default(),
            editor: Default::default(),
            editing: None,
            applying_auto_topology: false,
            auto_topology_guard_generation: 0,
            rail_split: crate::controls::held_split::HeldSplit::new(cx),
            applied_workspace_mode: moon_core::config::WorkspaceMode::Classic,
            served_dock_layout_reset,
            last_auto_surface_revision,
            workspace_sync_pending: false,
            last_frame: None,
            fps: 0.0,
            last_notify: None,
            last_follow: true,
            last_order_size_rev: 0,
            dock_control_tooltips_locale,
            window_handle,
            size_input,
            size_first: Default::default(),
            size_edit: None,
            sell_input,
            sell_edit: None,
            lite_search_preview,
            pending_preset_selection: None,
            strat_slot_menu: None,
            strat_slots_open: false,
            header_strat_room: None,
            header_needs: None,
            tp_slider_normal,
            tp_slider_ext,
            tp_fine_slider,
            sl_slider,
            lev_slider,
            tp_input,
            sl_input,
            lev_input,
            core_settings_tab: core_settings_popup::CoreSettingsTab::default(),
            core_settings_streamer: None,
            core_settings_draft: None,
            core_settings_seed: None,
            core_settings_editors: Default::default(),
            open_metric_popup: None,
            focus,
            modifier_watch: moon_ui::MoonHotkeyModifierWatch::default(),
            window_active: true,
            header_core_selector_open: false,
            header_workspace_mode_open: false,
            header_market_open: false,
            core_settings_open: false,
            core_settings_target: None,
            core_settings_armed: None,
            core_settings_bl_expanded: false,
            core_settings_bl_highlight: None,
            quiet_settings_open: false,
            lite_settings_open: false,
            picker: Default::default(),
            lite_reveal_armed: false,
            // All set: the first frame sees no edge, so a popup a request opened before it stays.
            lite_hidden_popup_controls: u64::MAX,
            rail_settings_open: false,
            quiet_from_input,
            quiet_to_input,
            quiet_charts_input,
            ticker_popup_open: false,
            ticker_expanded: std::collections::HashSet::new(),
            ticker_popup_hovered: false,
            ticker_input,
            // The shell installed its own ground before constructing the dock.
            ground,
        };
        // Every Shell is constructed from its saved/default Classic dock first. Persisted Auto then
        // captures that local named layout and applies the process-wide topology before first frame.
        shell.apply_workspace_mode(initial_workspace_mode, window, cx);
        shell.sync_chart_hosts(cx);
        shell.defer_first_preset(window, cx);
        shell
    }

    /// Subscribe the TP/SL/leverage popup editors to guarded writes and live field updates.
    ///
    /// Each callback writes only while its metric popup is still open for the group-local exit or
    /// leverage core and market from which it was seeded. The entities are passed in because `new`
    /// registers these subscriptions before `Shell` itself has been assembled.
    fn wire_metric_subscriptions(
        cx: &mut Context<Self>,
        tp_slider_normal: &Entity<MoonSliderState>,
        tp_slider_ext: &Entity<MoonSliderState>,
        sl_slider: &Entity<MoonSliderState>,
        lev_slider: &Entity<MoonSliderState>,
        tp_input: &Entity<MoonInputState>,
        sl_input: &Entity<MoonInputState>,
    ) {
        cx.subscribe(tp_slider_normal, |this, _e, ev: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end();
                this.commit_metric_edit(
                    controls::TradeMetric::Tp,
                    ClientSettingsEdit::TakeProfit {
                        pct: v as f64,
                        extended: false,
                    },
                    cx,
                );
                // Reaching the upper slider's minimum of 2 enables the fine slider and sets it to 2.
                if v <= controls::TP_FINE_MAX {
                    this.defer_set_slider(this.tp_fine_slider.clone(), controls::TP_FINE_MAX, cx);
                }
            }
        })
        .detach();
        cx.subscribe(tp_slider_ext, |this, _e, ev: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end();
                this.commit_metric_edit(
                    controls::TradeMetric::Tp,
                    ClientSettingsEdit::TakeProfit {
                        pct: v as f64,
                        extended: true,
                    },
                    cx,
                );
            }
        })
        .detach();
        cx.subscribe(sl_slider, |this, _e, ev: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end();
                this.commit_metric_edit(
                    controls::TradeMetric::Sl,
                    ClientSettingsEdit::StopLossPct(v),
                    cx,
                );
            }
        })
        .detach();
        cx.subscribe(lev_slider, |this, _e, ev: &MoonSliderEvent, cx| {
            // Do not apply leverage while dragging because it is an exchange action. Only mirror
            // the value into the field; the popup's Apply button reads and commits it.
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end();
                this.live_set_field(this.lev_input.clone(), format!("{}", v as i32), cx);
            }
        })
        .detach();

        // Enter and Blur can follow each other, including after a slider change.
        // Only text the trader actually edited can change the stored mode or stop.
        for (input, metric) in [
            (tp_input, controls::TradeMetric::Tp),
            (sl_input, controls::TradeMetric::Sl),
        ] {
            cx.subscribe(input, move |this, inp, ev: &MoonInputEvent, cx| {
                if !matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                    return;
                }
                let raw = inp.read(cx).value();
                if this
                    .open_metric_popup
                    .as_ref()
                    .is_none_or(|open| open.metric != metric || open.field_text == raw.as_ref())
                {
                    return;
                }
                if let Ok(pct) = raw.trim().replace(',', ".").parse::<f64>()
                    && pct.is_finite()
                {
                    let edit = if metric == controls::TradeMetric::Sl {
                        ClientSettingsEdit::StopLossPct(pct as f32)
                    } else if pct < f64::from(controls::TP_FINE_MAX) && !this.active_tp_extended(cx)
                    {
                        ClientSettingsEdit::ScalpTakeProfit(pct)
                    } else {
                        ClientSettingsEdit::TakeProfit {
                            pct,
                            extended: this.active_tp_extended(cx),
                        }
                    };
                    this.commit_metric_edit(metric, edit, cx);
                }
            })
            .detach();
        }
        // The leverage field never commits on Blur or Enter. Leverage is an exchange action sent
        // only by the popup's Apply button; the field and slider merely select its value.
    }

    /// Resolve the dock-header control tooltips against the current global locale.
    ///
    /// Shared by construction and by `render`'s locale compare (`dock_control_tooltips_locale`) so
    /// a language change re-pushes exactly what a fresh Shell would have built.
    pub(super) fn resolved_dock_control_tooltips() -> moon_ui::DockPanelControlTooltips {
        moon_ui::DockPanelControlTooltips {
            detach: Some(t!("dock.detach_hint").into()),
            zoom_in: Some(t!("dock.ctl.zoom_in").into()),
            zoom_out: Some(t!("dock.ctl.zoom_out").into()),
            // One text serves every tab, so it also names the panels that have no home strip.
            close: Some(
                t!(
                    "dock.ctl.close",
                    coins = t!("dock.tab.coins"),
                    btc = t!("dock.tab.btc_mini"),
                    books = t!("dock.tab.exchange_books")
                )
                .into(),
            ),
            overflow: Some(t!("dock.ctl.overflow").into()),
            add_tab: Some(t!("dock.ctl.add_tab").into()),
        }
    }
}
