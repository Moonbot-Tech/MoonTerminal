//! Deferred workspace window reconciliation and topology guard transitions.

use super::*;
use crate::shell::docks;
use crate::shell::presets::DockReset;

impl Shell {
    /// Publish dock membership, mode parking and the installed feeds Main follows.
    pub(in crate::shell) fn sync_chart_hosts(&mut self, cx: &mut Context<Shell>) {
        use moon_core::config::presets::ids::{BlockKind, kind_of};
        let dock = self.dock.read(cx).topology_by_name(cx);
        crate::panels::instance::twin_label::sync(&self.group, &dock, &self.backend, cx);
        let mut names = dock.panel_names();
        let b = self.backend.read(cx);
        if let Some(session) = crate::shell::presets::windows::session(
            &b.presets,
            &self.group,
            b.workspace_mode(&self.group).into(),
        )
        .filter(|s| s.claim.is_some())
        {
            for item in &session.open {
                names.extend(item.window.dock.panel_names());
            }
        }
        let detects: Vec<_> = names
            .iter()
            .cloned()
            .chain(self.preset_detached(cx))
            .filter(|name| {
                matches!(
                    kind_of(name),
                    Some(BlockKind::Detects | BlockKind::DetectsStrip)
                )
            })
            .collect();
        let ordered: Vec<_> = names
            .into_iter()
            .filter(|name| kind_of(name) == Some(BlockKind::Chart))
            .collect();
        let backend = self.backend.read(cx);
        let parked = if let Some(classic) = &self.classic_dock_layout {
            classic.panel_names()
        } else if bridge::marked(&backend.presets, &self.group, PresetMode::Auto)
            && let Some(auto) = backend.auto_dock_topology()
        {
            // Before the first AUTO visit no entities exist for its private strips.
            auto.panel_names()
        } else {
            self.editor.parked_charts.clone()
        };
        self.editor.parked_charts = parked
            .into_iter()
            .filter(|name| kind_of(name) == Some(BlockKind::Chart) && !ordered.contains(name))
            .collect();
        let mode = backend.workspace_mode(&self.group);
        let legacy_hidden = ordered.is_empty()
            && mode == WorkspaceMode::Classic
            && !bridge::marked(&backend.presets, &self.group, PresetMode::Manual)
            && backend
                .preset_charts
                .get(&self.group)
                .is_some_and(|h| h.by_name.contains_key(BlockKind::Chart.panel_name()));
        if legacy_hidden {
            // The retained Main belongs to the manual book even if AUTO just used it.
            self.editor
                .parked_charts
                .retain(|name| name != BlockKind::Chart.panel_name());
        }
        let current = backend.preset_charts.get(&self.group);
        let same_charts = self.chart_hosts.as_ref() == Some(&ordered)
            && current.is_some_and(|hosts| {
                hosts.parked == self.editor.parked_charts && hosts.legacy_hidden == legacy_hidden
            });
        if same_charts && current.is_some_and(|hosts| hosts.detects == detects) {
            return;
        }
        self.backend.update(cx, |b, cx| {
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            hosts.detects = detects;
            // A feed change does not transfer stacks or publish a new strip order.
            if same_charts {
                return;
            }
            if hosts.legacy_hidden != legacy_hidden {
                hosts.legacy_hidden = legacy_hidden;
                hosts.ordered = false;
            }
            // Legacy chart settings and detects still belong to the hidden first strip.
            let legacy = [BlockKind::Chart.panel_name().to_owned()];
            let names = if legacy_hidden { &legacy[..] } else { &ordered };
            b.sync_chart_hosts(&self.group, names, &self.editor.parked_charts, cx);
        });
        self.chart_hosts = Some(ordered);
    }

    /// Start the blocking exchange-logo cache prewarm off-thread exactly once for this Shell.
    ///
    /// Args:
    ///     cx: Shell context used to spawn work and publish the ready edge on the UI executor.
    ///
    /// Returns:
    ///     Nothing; completion updates only a live weak Shell and requests one repaint.
    pub(super) fn start_exchange_logo_prewarm(&mut self, cx: &mut Context<Self>) {
        if self.exchange_logo_prewarm_started {
            return;
        }
        self.exchange_logo_prewarm_started = true;
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async { crate::media::exchange_logos::prewarm() })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.exchange_logos_ready = true;
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Begin one programmatic dock transition and return its guard generation.
    ///
    /// Returns:
    ///     A generation token that only its deferred completion may release.
    pub(in crate::shell) fn begin_auto_topology_application(&mut self) -> u64 {
        self.auto_topology_guard_generation = self.auto_topology_guard_generation.wrapping_add(1);
        self.applying_auto_topology = true;
        self.auto_topology_guard_generation
    }

    /// Keep the current topology guard through queued Dock events, then release it weakly.
    ///
    /// Args:
    ///     generation: Token returned by [`Self::begin_auto_topology_application`].
    ///     cx: Shell context used to enqueue work after dock-event effects.
    ///
    /// Returns:
    ///     Nothing; a newer generation or closed Shell makes the callback a no-op.
    pub(in crate::shell) fn finish_auto_topology_application(
        &mut self,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        self.sync_chart_hosts(cx);
        let shell = cx.entity().downgrade();
        defer_auto_topology_guard_release(shell, generation, cx);
    }

    /// Schedule one window-aware reconciliation of persisted mode and addressed chart requests.
    ///
    /// Args:
    ///     cx: Shell context used to defer through the owning native window.
    ///
    /// Returns:
    ///     Nothing; repeated notifications coalesce while one reconciliation is queued.
    pub(in crate::shell) fn defer_workspace_window_sync(&mut self, cx: &mut Context<Self>) {
        if self.workspace_sync_pending {
            return;
        }
        self.workspace_sync_pending = true;
        let shell = cx.entity().downgrade();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                let _ = shell.update(app, |this, cx| {
                    this.workspace_sync_pending = false;
                    this.reconcile_workspace_window(window, cx);
                });
            });
        });
    }

    /// Apply workspace state and reveal the latest ordered group-local Auto surface when required.
    ///
    /// Args:
    ///     window: Owning group window required by the live DockArea APIs.
    ///     cx: Shell context used to read Backend and update the dock.
    ///
    /// Returns:
    ///     Nothing; Classic observes surface revisions but never changes dock activation for them.
    fn reconcile_workspace_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (mode, surface_request) = {
            let backend = self.backend.read(cx);
            (
                backend.workspace_mode(&self.group),
                backend.auto_workspace_surface_request(&self.group),
            )
        };
        let surface = crate::workspace::resolve_auto_workspace_surface(
            mode,
            &mut self.last_auto_surface_revision,
            surface_request,
        );
        if mode != self.applied_workspace_mode {
            self.flip_preset_mode(mode, window, cx);
        }
        self.defer_first_preset(window, cx);
        self.drain_dock_layout_reset(window, cx);
        self.drain_dock_open_requests(window, cx);

        if let Some(surface) = surface {
            // Opening a coin reveals its receiving strip, never a new sibling of that strip.
            let name = if surface == crate::workspace::AutoWorkspaceSurface::ChartTabs {
                let b = self.backend.read(cx);
                match b.main_host(&self.group) {
                    Some(host) => host.to_owned(),
                    None if bridge::marked(&b.presets, &self.group, PresetMode::Auto) => return,
                    None => surface.panel_name().to_owned(),
                }
            } else {
                surface.panel_name().to_owned()
            };
            self.sync_auto_dock_topology(Some(&name), window, cx);
            self.dock.update(cx, |dock, cx| {
                dock.activate_panel_by_name(&name, window, cx);
            });
        }
    }

    /// Settings may replace a borrowed view without making a draft gesture. Re-resolve
    /// those views on the next draw, after the dock has finished updating its instances.
    fn refresh_editor_views(&self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editing {
            editor.update(cx, |_, c| {
                c.emit(crate::shell::editor::EditorEvent::Changed)
            });
        }
    }

    /// Resolve opens against this group's dock and detached windows after mode and layout changes.
    fn drain_dock_open_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.read(cx).dock_open_requests.is_empty() {
            return;
        }
        let requests: Vec<_> = self.backend.update(cx, |backend, _| {
            backend
                .dock_open_requests
                .extract_if(.., |request| request.group == self.group)
                .collect()
        });
        for request in requests {
            let name = request.name;
            // Beside the charts only an on-demand panel opens; "+" adds ordinary tabs.
            let kind = match request.strip {
                Some(_) => crate::panels::registry::find(name),
                None => docks::on_demand_panel(name),
            };
            let Some(kind) = kind else {
                continue;
            };
            docks::open_dock_panel(
                &self.dock,
                &request,
                self.applied_workspace_mode,
                self.backend
                    .read(cx)
                    .is_detached(&self.group, name)
                    .then_some(&self.backend),
                |window, cx| {
                    // Only insertion consumes the dormant payload. Activation, Auto and
                    // detached windows leave both the live view and its saved state alone.
                    let info = self.backend.update(cx, |b, _| {
                        let state = b.dock_states.get_mut(&self.group)?.hidden.remove(name)?;
                        b.dock_dirty = true;
                        Some(state.info)
                    });
                    if let Some(panel) = docks::take_parked_panel(&mut self.preset_hidden, name, cx)
                    {
                        return panel;
                    }
                    kind.build_docked(&self.backend, &self.group, info.as_ref(), window, cx)
                },
                window,
                cx,
            );
            if request.strip.is_some() {
                self.keep_strip_size(name, cx);
            }
            self.refresh_editor_views(cx);
        }
    }

    /// Serve one in-app dock-layout reset for this Shell's currently applied workspace mode.
    ///
    /// The window returns to the layout of its active preset. A window without one gets the default
    /// layout: Auto rewrites the shared topology authority, which
    /// [`Self::sync_auto_dock_topology`] then applies, and Classic rebuilds the default centre from
    /// live instances. A Classic layout retained while Auto is showing is left alone.
    ///
    /// Args:
    ///     window: Owning group window required by Classic dock reconstruction.
    ///     cx: Shell context used to read the generation and update dock or Backend.
    ///
    /// Returns:
    ///     Nothing; an already-served generation is a no-op, and one an order edit holds back is
    ///     served by a later reconciliation.
    fn drain_dock_layout_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.backend.read(cx).dock_layout_reset_generation();
        if self.served_dock_layout_reset == generation {
            return;
        }
        let reset = self.reset_preset_dock(window, cx);
        if reset == DockReset::Later {
            return;
        }
        self.served_dock_layout_reset = generation;
        self.refresh_editor_views(cx);
        if reset == DockReset::Done {
            return;
        }
        self.dock.update(cx, |dock, dock_cx| {
            dock.clear_zoom(window, dock_cx);
        });
        if self.applied_workspace_mode == WorkspaceMode::AutoTrading {
            self.backend.update(cx, |backend, backend_cx| {
                backend.reset_auto_dock_topology(default_auto_workspace_topology(), backend_cx);
            });
        } else {
            self.reset_classic_dock_layout(window, cx);
        }
    }
}
