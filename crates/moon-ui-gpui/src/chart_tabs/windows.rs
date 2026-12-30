//! Detached chart tabs: OS-window lifecycle, including Classic-mode creation, restoration,
//! repinning, geometry and scale persistence, plus the `DetachedChartHost` window view. Auto
//! refuses new detachment before any lifecycle or persistence work. The tab strip interacts with
//! this subsystem through a small set of `pub(super)` methods called from event and observe paths.

use gpui::*;
use moon_ui::{MoonBackgroundPolicy, Root};

use super::detached_host::DetachedChartHost;
use super::{AddChartStack, ChartTabs, Tab, chart_pane_label, coin_search};
use crate::persistence::chart_persist::{self, StackLayoutMode, StackOrientation};
use moon_core::config::{ChartBucket, WorkspaceMode};
use moon_core::session::CoreId;

/// Return whether ChartTabs may create a new independent chart window in this workspace mode.
///
/// Only Classic can detach without a separate editor-owned window policy.
pub(super) fn chart_detach_allowed(mode: WorkspaceMode) -> bool {
    mode != WorkspaceMode::AutoTrading
}

/// Geometry a chart window falls back to the first time its tab is detached.
///
/// Its origin is deliberately NOT a display hint: the point lies inside the primary display, so
/// treating it as a remembered position would answer "primary" for every first detach and hide the
/// monitor the group window is actually on. [`ChartWindowPlacement::geom`] being `None` is what says
/// "no real position", and this is materialized only after that question is answered.
pub(super) const FIRST_DETACH_GEOM: chart_persist::WinGeom = chart_persist::WinGeom {
    x: 200,
    y: 160,
    w: 900,
    h: 620,
    maximized: false,
    fullscreen: false,
    // A window nobody has opened yet belongs to no display; the owner's is chosen instead.
    display_uuid: None,
};

/// Where one detached chart window should be created.
///
/// Grouped rather than passed as loose arguments because both answer one question between them —
/// which monitor this window belongs on — and each is a different partial answer.
pub(super) struct ChartWindowPlacement {
    /// Remembered position and size from `charts.json`, or `None` for a tab detached for the first
    /// time. Only a remembered rectangle may pick a display; see [`FIRST_DETACH_GEOM`].
    pub geom: Option<chart_persist::WinGeom>,
    /// Display of the group window, captured by the caller. Inside that window's own update it is
    /// the ONLY resolvable answer, because its slot in `cx.windows` is taken.
    pub owner_display: Option<DisplayId>,
}

impl ChartTabs {
    /// Gather this group's detached chart windows from the Main window's tab-strip control.
    /// Every platform activates them; Windows additionally restores, shows, and cascades them onto
    /// the primary display, while the position reset is a no-op elsewhere.
    pub(super) fn gather_windows(&mut self, cx: &mut Context<Self>) {
        let group = self.group.clone();
        let handles: Vec<_> = self
            .backend
            .read(cx)
            .detached_chart_windows
            .iter()
            .filter(|(g, _)| *g == group)
            .map(|(_, h)| *h)
            .collect();
        for (i, handle) in handles.into_iter().enumerate() {
            let _ = handle.update(cx, |_, window, _| {
                crate::window::windowing::reset_window_onscreen(window, i);
                window.activate_window();
            });
        }
    }

    /// Detach an AddToChart or Custom tab into a separate OS window and remove it from the strip.
    /// Custom tabs live in `self.custom`, regular tabs in `self.add`, and both use `AddChartStack`.
    ///
    /// Args:
    ///     tab: Attached AddToChart or Custom tab to move into its own window.
    ///     owner_display: Display of the tab strip's own window, captured by the event handler
    ///         because this runs inside that window's update and the owner fallback cannot resolve.
    ///     cx: Parent context used to open the window and synchronize active state.
    ///
    /// Returns:
    ///     Nothing; ordinary Auto, Main, missing tabs, and failed window creation are ignored.
    pub(super) fn detach(
        &mut self,
        tab: Tab,
        owner_display: Option<DisplayId>,
        cx: &mut Context<Self>,
    ) {
        let b = self.backend.read(cx);
        if (!chart_detach_allowed(b.workspace_mode(&self.group))
            && !b.editor_chart_layout(&self.group))
            || !crate::shell::presets::windows::can_detach(b, &self.group)
            || b.quitting
            || cx.has_active_drag()
            || b.preset_guards.blocked(&self.group)
            || crate::shell::editor::gate::is_edited(b, self.window_handle)
        {
            return;
        }
        let (n, bucket, is_custom) = match tab.clone() {
            Tab::Add(n, b) => (n, b, false),
            Tab::Custom(n, b) => (n, b, true),
            Tab::Main => return,
        };
        let from = if is_custom { &self.custom } else { &self.add };
        let Some(pos) = from
            .iter()
            .position(|(num, c, _)| *num == n && *c == bucket)
        else {
            return;
        };
        let panel = from[pos].2.clone();
        // Previously detached geometry, or `None` so the window falls back to the first-detach cascade.
        let geom = self.spec_geom(cx, n, &bucket);
        // The geometry the window ACTUALLY opened with, which is not the requested one for a first
        // detach: its cascade point is resolved onto the chosen display. Persisting the request
        // instead would move the window on the next launch.
        let opened = if crate::shell::presets::windows::claimed(b, &self.group) {
            if !self.move_into_preset(n, &bucket, &panel, owner_display, cx) {
                return;
            }
            None
        } else {
            let Some(opened) = self.open_chart_window(
                n,
                panel.clone(),
                bucket.clone(),
                ChartWindowPlacement {
                    geom,
                    owner_display,
                },
                cx,
            ) else {
                return;
            };
            Some(opened)
        };
        let origin = panel.read(cx).origin_host.clone();
        self.lend_stack(is_custom, pos, opened.is_none(), cx);
        let Some((geom, window)) = opened else {
            self.publish_host(true, cx);
            cx.notify();
            return;
        };
        // Mark the tab detached in `charts.json` so it restores as a window next launch.
        super::common::upsert_spec(&self.backend, &self.group, &origin, n, &bucket, cx, |s| {
            s.detached = Some(geom)
        });
        moon_core::detect_diag::line(&format!(
            "[detach] n={n} bucket={bucket:?} → detached=Some({},{},{},{})",
            geom.x, geom.y, geom.w, geom.h
        ));
        // Raised last, once the tab has left the strip and its spec is recorded — the same order
        // both panel routes follow. On macOS a window created on another display otherwise stays
        // hidden until the next application activation.
        crate::window::windowing::activate_new_window(window.into(), cx);
        cx.notify();
    }

    /// The original strip retains the live stack while its tab is represented by a window.
    /// A managed window paints its own block, so suspend its lender's order book too.
    pub(super) fn lend_stack(
        &mut self,
        custom: bool,
        pos: usize,
        suspend: bool,
        cx: &mut Context<Self>,
    ) {
        let (num, bucket, panel) = if custom {
            self.custom.remove(pos)
        } else {
            let stack = self.add.remove(pos);
            self.reoffer_loans(cx);
            stack
        };
        panel.update(cx, |p, c| {
            p.set_orderbook_suspended(suspend, c);
            p.set_scene_visible(false, c);
            p.set_detached(true, c);
        });
        let tab = if custom {
            Tab::Custom(num, bucket.clone())
        } else {
            Tab::Add(num, bucket.clone())
        };
        self.detached.push((num, bucket, panel));
        if self.active == tab {
            self.active = Tab::Main;
            self.select_available();
            self.sync_seen_for_active(cx);
            self.sync_inactive_chart_visibility(cx);
            self.sync_main_chart_target(cx);
        }
    }

    /// Open an OS window for a detached tab during either detachment or startup restoration.
    /// The panel remains in `detached` so ordinary Add tabs receive ingest by number/core, while
    /// Custom tabs seed from their specs and the `gpu_canvas` moves with the window's GPUI scene.
    /// `DetachedChartHost` persists geometry and requests repinning on close; group tracking closes
    /// it with the group window.
    ///
    /// Returns the geometry the window was created with — which differs from the requested one when
    /// a cascade point was resolved or saved bounds were fitted onto the chosen display — together
    /// with its handle, or `None` when the window could not be created. The handle goes back to the caller
    /// rather than being raised here, because only the caller knows whether a gesture asked for this
    /// window and whether the move it belongs to has finished.
    pub(super) fn open_chart_window(
        &mut self,
        n: u32,
        panel: Entity<AddChartStack>,
        bucket: ChartBucket,
        placement: ChartWindowPlacement,
        cx: &mut Context<Self>,
    ) -> Option<(chart_persist::WinGeom, WindowHandle<Root>)> {
        let ChartWindowPlacement {
            geom,
            owner_display,
        } = placement;
        let remembered = geom.is_some();
        let geom = geom.unwrap_or(FIRST_DETACH_GEOM);
        // Multi-monitor restoration requires `display_id`; otherwise GPUI creates the window on
        // the primary display and rejects bounds outside it. Non-macOS resolves the display from
        // the saved point — but only a REMEMBERED one, because the first-detach cascade point lies
        // inside the primary display and would answer for every monitor. macOS skips containment
        // entirely (its coordinates are display-relative) and relies on the owner. Both detach and
        // startup restoration run while the group window's slot is borrowed, so `owner_display`
        // captured by the caller is the only display either of them can resolve.
        let origin = point(px(geom.x as f32), px(geom.y as f32));
        let owner = self
            .backend
            .read(cx)
            .group_windows
            .get(&self.group)
            .copied()
            .map(Into::into);
        let saved = remembered.then_some(Bounds {
            origin,
            size: size(px(geom.w as f32), px(geom.h as f32)),
        });
        let display_id = crate::window::windowing::saved_or_owner_display_id(
            geom.display_uuid,
            saved,
            owner,
            owner_display,
            cx,
        );
        // A first-open size is design pixels; the window API takes the platform's.
        let zoom = self.backend.read(cx).workspace_look(&self.group).zoom(cx);
        let fallback = crate::window::windowing::detached_fallback_bounds(
            owner,
            display_id,
            size(
                px(FIRST_DETACH_GEOM.w as f32 * zoom),
                px(FIRST_DETACH_GEOM.h as f32 * zoom),
            ),
            cx,
        );
        let bounds = saved.unwrap_or_else(|| Bounds {
            origin: crate::window::windowing::cascade_origin_on(origin, display_id, cx),
            ..fallback
        });
        let bounds = crate::window::windowing::reachable_window_bounds(
            bounds,
            display_id,
            Some(fallback),
            cx,
        );
        let origin = bounds.origin;
        // The identity of the display finally chosen, so what gets persisted names the monitor the
        // window is on rather than the one it was last remembered on.
        let geom = chart_persist::WinGeom {
            x: f32::from(origin.x) as i32,
            y: f32::from(origin.y) as i32,
            maximized: geom.maximized,
            fullscreen: geom.fullscreen,
            w: f32::from(bounds.size.width) as u32,
            h: f32::from(bounds.size.height) as u32,
            // The display actually chosen, falling back to what was remembered — the one rule the
            // panel and tool windows carry as `keeping_display_of`. An unknown identity is not
            // evidence the window moved: off macOS it is the ordinary answer, so overwriting here
            // would wipe a `charts.json` carried over from a Mac on the first detach.
            display_uuid: crate::window::windowing::display_identity(display_id, cx)
                .or(geom.display_uuid),
        };
        let title = {
            let origin = panel.read(cx).origin_host.clone();
            let (backend, group, bucket) =
                (self.backend.clone(), self.group.clone(), bucket.clone());
            move |cx: &App| {
                format!(
                    "MoonTerminal — {}",
                    chart_pane_label(&backend, &group, &origin, n, &bucket, cx)
                )
            }
        };
        let mut opts = crate::window::windowing::detached_chart_window_options(
            title(cx),
            crate::window::windowing::window_bounds_for(geom.maximized, geom.fullscreen, bounds),
            display_id,
        );
        // Clear with the themed chart background. The transparent window body must not cover the
        // own-pass `UnderScene`, so clear color supplies the background beneath and between charts.
        let bg = self.backend.read(cx).workspace_chart_theme(&self.group).bg;
        opts.window_clear_color = Some(gpui::rgb(
            ((bg[0] as u32) << 16) | ((bg[1] as u32) << 8) | bg[2] as u32,
        ));
        let backend = self.backend.clone();
        let group = self.group.clone();
        let host_bucket = bucket.clone();
        let address = super::desktop::Detached::new(n, &bucket, &panel, cx);
        let open_span =
            crate::diag::stall::span(crate::diag::stall::StallKind::Open, "chart:detach");
        let opened = cx.open_window(opts, move |window, cx| {
            let host = cx.new(|cx| {
                DetachedChartHost::new(panel, backend, group, n, host_bucket, window, cx)
            });
            cx.new(|cx| {
                crate::window::windowing::frame(
                    Root::new(host, window, cx).background_policy(MoonBackgroundPolicy::NoFill),
                )
            })
        });
        drop(open_span);
        match opened {
            Ok(handle) => {
                // Independent, not owned: `detached_chart_window_options`.
                crate::window::titles::track(handle.into(), false, title, cx);
                let group = self.group.clone();
                self.backend.update(cx, |b, c| {
                    b.preset_windows.charts.insert(handle.window_id(), address);
                    b.detached_chart_windows.push((group, handle));
                    b.refresh_chart_mark(&self.group, c);
                });
                Some((geom, handle))
            }
            Err(error) => {
                log::warn!(
                    "failed to open detached chart window for {} n={} bucket={:?}: {error:#}",
                    moon_core::feed::group_label(&self.group),
                    n,
                    bucket
                );
                None
            }
        }
    }

    /// Return the persisted geometry for a detached tab window, if present in `charts.json`.
    pub(super) fn spec_geom(
        &self,
        cx: &App,
        num: u32,
        bucket: &ChartBucket,
    ) -> Option<chart_persist::WinGeom> {
        self.backend
            .read(cx)
            .chart_specs
            .iter()
            .find(|s| s.matches(&self.group, self.stack_origin(num, bucket, cx), num, bucket))
            .and_then(|s| s.detached)
    }

    /// Find or create a tab spec by group, number, and bucket, apply a mutation, and mark it dirty.
    /// This wraps [`super::common::upsert_spec`] so main and detached windows share one path.
    pub(super) fn upsert_spec(
        &self,
        cx: &mut Context<Self>,
        num: u32,
        bucket: &ChartBucket,
        f: impl FnOnce(&mut chart_persist::ChartTabSpec),
    ) {
        let host = self.stack_origin(num, bucket, cx).to_owned();
        super::common::upsert_spec(&self.backend, &self.group, &host, num, bucket, cx, f);
    }

    /// Identify an independent window even if Main holds two equal tab numbers for other hosts.
    pub(super) fn detached_slot(
        &self,
        owner: &str,
        num: u32,
        bucket: &ChartBucket,
        cx: &App,
    ) -> Option<usize> {
        self.detached.iter().position(|(n, key, stack)| {
            *n == num && key == bucket && stack.read(cx).origin_host == owner
        })
    }

    /// Drain detached-tab repin requests after a user closes a host window.
    /// Move the panel from `detached` to `add` and clear the spec's detached flag. During app quit
    /// requests remain undrained so the detached window restores on the next launch.
    pub(super) fn drain_chart_repin(&mut self, cx: &mut Context<Self>) {
        // Never repin during app quit; closing detached windows must preserve restoration state,
        // and `on_app_quit` has already performed the final save.
        if self.backend.read(cx).quitting {
            return;
        }
        let reqs: Vec<_> = self.backend.update(cx, |b, cx| {
            let main = b.main_host(&self.group) == Some(&self.host);
            let hosts = b.preset_charts.get(&self.group);
            b.chart_repin_request
                .extract_if(.., |(group, owner, n, bucket)| {
                    if *group != self.group {
                        return false;
                    }
                    if hosts.is_some_and(|h| h.order.is_empty()) {
                        return self.detached_slot(owner, *n, bucket, cx).is_some();
                    }
                    // Closing a mode-parked set repins it in that mode, while ordinary
                    // Add windows still return to the visible Main.
                    if hosts
                        .is_some_and(|h| h.parked.contains(owner) && h.has_set(owner, *n, bucket))
                    {
                        return *owner == self.host;
                    }
                    hosts.is_some_and(|h| h.order.contains(&self.host))
                        && (*owner == self.host
                            || (main && hosts.and_then(|h| h.named(owner)).is_none()))
                })
                .collect()
        });
        for (_, owner, n, bucket) in reqs {
            // A preset may restore the originating strip while Main holds the detached stack.
            let local = self.detached_slot(&owner, n, &bucket, cx);
            let held = local.map(|pos| self.detached.remove(pos)).or_else(|| {
                // A mode flip suspends the originating strip with its detached handles intact.
                // Only the closing stack moves to the live Main.
                let parked = self
                    .backend
                    .read(cx)
                    .preset_charts
                    .get(&self.group)
                    .filter(|hosts| hosts.parked.contains(&owner))
                    .and_then(|hosts| hosts.by_name.get(&owner)?.view.as_ref()?.upgrade());
                for peer in self.peer_strips(cx).into_iter().chain(parked) {
                    if let Some(pos) = peer.read(cx).detached_slot(&owner, n, &bucket, cx) {
                        return Some(peer.update(cx, |tabs, _| tabs.detached.remove(pos)));
                    }
                }
                None
            });
            let Some((num, c, pnl)) = held else {
                continue;
            };
            let is_custom = self
                .backend
                .read(cx)
                .preset_charts
                .get(&self.group)
                .is_some_and(|h| h.has_set(&owner, n, &bucket));
            super::common::upsert_spec(&self.backend, &self.group, &owner, n, &bucket, cx, |s| {
                s.detached = None
            });
            {
                // New markets inherit the strip's scale. Keep the current view
                // and the detached window's saved override for its next opening.
                let layout = &self.backend.read(cx).layout;
                let ppm = layout.chart_x_ppm_by_group.get(&self.group).copied();
                pnl.update(cx, |s, c| {
                    s.set_detached(false, c);
                    s.set_x_ppm(ppm, false, c);
                });
                if is_custom {
                    self.observe_set(num, &c, &pnl, cx);
                    self.custom.push((num, c, pnl));
                } else {
                    self.receive_add((num, c, pnl), cx);
                }
            }
            moon_core::detect_diag::line(&format!(
                "[repin] n={n} bucket={bucket:?} custom={is_custom} → detached=None (окно закрыли/репин)"
            ));
            // A repinned Custom tab is inactive in the strip, so start its five-second order-book gate.
            if is_custom {
                self.refresh_orderbook_gates(cx);
            }
            cx.notify();
        }
    }

    /// Restore detached windows deferred from `charts.json`.
    /// Opening OS windows during render invalidates GPUI's element arena, so construction queues
    /// the work through `cx.defer` instead.
    ///
    /// Args:
    ///     owner_display: Display of the group window, read by `ChartTabs::new` from the window it
    ///         is being built into. The deferred work below cannot ask for it: `group_windows` is
    ///         filled only after `open_window` returns, so at that point the group window is neither
    ///         registered nor addressable, and every restored chart would fall back to the primary
    ///         display.
    ///     cx: Parent context used to defer window creation and retain stack observers.
    ///
    /// Returns:
    ///     Nothing; pending specifications are drained and restored asynchronously.
    pub(super) fn restore_detached(
        &mut self,
        owner_display: Option<DisplayId>,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        cx.defer(move |app| {
            this.update(app, |this, cx| {
                let backend = this.backend.read(cx);
                if backend.quitting || crate::shell::presets::windows::claimed(backend, &this.group)
                {
                    return;
                }
                if cx.has_active_drag() {
                    if backend
                        .chart_specs
                        .iter()
                        .any(|s| s.group == this.group && s.detached.is_some())
                    {
                        super::desktop::resume(&this.backend, &this.group, cx);
                    }
                    return;
                }
                if !this.docked(cx) {
                    this.parked = true;
                    return;
                }
                this.restore_absent_sets(cx);
                let b = this.backend.read(cx);
                let hosts = b.preset_charts.get(&this.group);
                let main = b.main_host(&this.group) == Some(&this.host);
                let pending: Vec<_> = b
                    .chart_specs
                    .iter()
                    .filter(|s| {
                        s.group == this.group
                            && s.num >= 1
                            && (s.host == this.host
                                || (main && hosts.is_some_and(|h| !h.owns_strip(&s.host))))
                            && (this
                                .detached_slot(&s.host, s.num, &s.bucket(), cx)
                                .is_some()
                                || !hosts.is_some_and(|h| h.has_set(&s.host, s.num, &s.bucket())))
                    })
                    .filter_map(|s| Some((s.host.clone(), s.num, s.bucket(), s.detached?, s.scale)))
                    .collect();
                let (epoch, theme) = (this.epoch, this.theme.clone());
                // Detached charts are always independent because ownership would raise Main when
                // clicking a chart on another display. Policy plus a Windows fallback hides taskbar entries.
                for (owner, n, bucket, geom, scale) in pending {
                    if this.has_native_chart(&owner, n, &bucket, cx) {
                        continue;
                    }
                    if let Some(pos) = this.detached_slot(&owner, n, &bucket, cx) {
                        let panel = this.detached[pos].2.clone();
                        if this
                            .open_chart_window(
                                n,
                                panel.clone(),
                                bucket,
                                ChartWindowPlacement {
                                    geom: Some(geom),
                                    owner_display,
                                },
                                cx,
                            )
                            .is_some()
                        {
                            panel.update(cx, |p, c| p.set_orderbook_suspended(false, c));
                        }
                        continue;
                    }
                    if this.peer_strips(cx).iter().any(|peer| {
                        peer.read(cx)
                            .detached_slot(&owner, n, &bucket, cx)
                            .is_some()
                    }) || this
                        .backend
                        .read(cx)
                        .preset_charts
                        .get(&this.group)
                        .is_some_and(|h| h.holds_detached(&owner, n, &bucket, cx))
                    {
                        continue;
                    }
                    let backend = this.backend.clone();
                    let workspace_group = this.group.clone();
                    let panel = cx.new(|_| {
                        AddChartStack::new(backend, workspace_group, n, epoch, theme.clone())
                    });
                    let symbolic = owner == this.host
                        && !super::blocks::stores_coins(
                            this.backend.read(cx),
                            &this.group,
                            &owner,
                            n,
                        );
                    panel.update(cx, |s, _| s.origin_host.clone_from(&owner));
                    if scale.is_some() {
                        panel.update(cx, |p, pcx| p.set_scale(scale, pcx));
                    }
                    // Detect ingest does not populate a detached custom tab, so seed its markets
                    // and layout, orientation, and pin settings directly from the spec.
                    #[allow(clippy::type_complexity)]
                    let custom: Option<(
                        Vec<(CoreId, String)>,
                        (Option<StackLayoutMode>, Option<u16>, Option<u16>),
                        Option<StackOrientation>,
                        Option<bool>,
                        Option<bool>,
                        Option<bool>,
                        Option<(CoreId, String)>,
                        bool,
                        Option<chart_persist::PriceAxisPos>,
                        Option<bool>,
                        Option<moon_core::config::ChartGraphicsCfg>,
                        Option<moon_core::config::ChartLabelsCfg>,
                        Option<bool>,
                        (Option<bool>, Option<bool>),
                        (Option<u8>, Option<bool>, Option<u16>),
                    )> = {
                        let specs = &this.backend.read(cx).chart_specs;
                        specs
                            .iter()
                            .find(|s| s.matches(&this.group, &owner, n, &bucket))
                            .and_then(|s| {
                                s.custom_coins.as_ref().map(|coins| {
                                    (
                                        if symbolic { Vec::new() } else { coins.clone() },
                                        (
                                            s.layout_mode,
                                            s.layout_height_fit,
                                            s.layout_height_scroll,
                                        ),
                                        s.layout_orientation,
                                        s.orderbook_enabled,
                                        s.show_zone,
                                        s.auto_pin,
                                        if symbolic {
                                            None
                                        } else {
                                            s.compare_anchor.clone()
                                        },
                                        !symbolic && s.compare_orderbook_only,
                                        s.price_axis_pos,
                                        s.time_axis_visible,
                                        s.chart_graphics,
                                        s.chart_labels.clone(),
                                        s.arrival_flash,
                                        (s.arrival_core_color, s.arrival_hold),
                                        (
                                            s.layout_columns,
                                            s.layout_columns_exact,
                                            s.layout_min_slot,
                                        ),
                                    )
                                })
                            })
                    };
                    if let Some((
                        coins,
                        layout,
                        orientation,
                        ob,
                        sz,
                        ap,
                        anchor,
                        broom,
                        axis_pos,
                        time_axis,
                        chart_graphics,
                        chart_labels,
                        arrival_flash,
                        arrival_frame,
                        grid,
                    )) = custom
                    {
                        panel.update(cx, |s, c| {
                            s.symbolic = symbolic;
                            s.set_hold_vacated(false);
                            s.set_orientation(
                                Some(orientation.unwrap_or(StackOrientation::Horizontal)),
                                c,
                            );
                            s.set_layout(layout.0, layout.1, layout.2, c);
                            if let Some(v) = ob {
                                s.set_orderbook_enabled(Some(v), c);
                            }
                            if let Some(v) = sz {
                                s.set_show_zone(Some(v), c);
                            }
                            if let Some(v) = ap {
                                s.set_auto_pin(Some(v), c);
                            }
                            if axis_pos.is_some() {
                                s.set_price_axis_pos(axis_pos, c);
                            }
                            if time_axis.is_some() {
                                s.set_time_axis_visible(time_axis, c);
                            }
                            // BEFORE the markets: adding one starts this tile's durable history
                            // request, and a tab whose own setting draws no trades at all skips that
                            // read entirely. Applying the override afterwards would pay for a read
                            // whose result is then hidden.
                            if chart_graphics.is_some() {
                                s.set_chart_graphics(chart_graphics, c);
                            }
                            if chart_labels.is_some() {
                                s.set_chart_labels(chart_labels, c);
                            }
                            // Also before the markets: every one of them ARRIVES, and the window
                            // host applies this same value a moment later — too late to keep a
                            // restored window from flashing its whole set once on startup.
                            if arrival_flash.is_some() {
                                s.set_arrival_flash(arrival_flash, c);
                            }
                            if arrival_frame.0.is_some() || arrival_frame.1.is_some() {
                                s.set_arrival_frame(arrival_frame.0, arrival_frame.1, c);
                            }
                            if grid.0.is_some() || grid.1.is_some() || grid.2.is_some() {
                                s.set_layout_columns(grid.0, grid.1, grid.2, c);
                            }
                            for (core, market) in &coins {
                                s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c);
                            }
                            s.pin_all(c);
                        });
                        if anchor.is_some() || broom {
                            panel.update(cx, |s, c| s.restore_compare(anchor.clone(), broom, c));
                        }
                        // This membership subscription is ineffective while the stack is detached;
                        // the detached host persists it then, and the subscription resumes after repin.
                        this.observe_set(n, &bucket, &panel, cx);
                    } else {
                        this.watch_regular_stack_target(&panel, cx);
                    }
                    if this
                        .open_chart_window(
                            n,
                            panel.clone(),
                            bucket.clone(),
                            ChartWindowPlacement {
                                // Restored geometry is remembered by definition: it came from `charts.json`.
                                geom: Some(geom),
                                owner_display,
                            },
                            cx,
                        )
                        .is_some()
                    {
                        panel.update(cx, |p, pcx| p.set_scene_visible(false, pcx));
                        panel.update(cx, |s, c| s.set_detached(true, c));
                        this.detached.push((n, bucket, panel));
                    }
                }
                this.follow_coins(cx);
                this.publish_host(true, cx);
                cx.notify();
            });
        });
    }
}
