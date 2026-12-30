//! Workspace entities, dock topology, and revision publication.

use crate::Backend;
use crate::persistence::dock_persist::SlotShare;
use gpui::Context;
use gpui::SharedString;
use gpui::WindowId;
use moon_core::config::WorkspaceMode;
use moon_core::session::CoreId;
use moon_ui::DockAreaState;
use moon_ui::DockTopologyByName;
use std::collections::HashSet;

impl Backend {
    /// Resolve the live Auto owner inherited by Analytics and Strategies.
    ///
    /// Returns:
    ///     Last focused live Auto group plus its valid selected core, or `None` so the singleton
    ///     retains its own Classic filter.
    pub(crate) fn singleton_workspace(&self) -> Option<crate::workspace::SingletonWorkspace> {
        let focus = self.workspace_focus.as_ref()?;
        let group = focus.group();
        let owner_registered =
            self.group_windows.contains_key(group) || self.opening_group_windows.contains(group);
        let live_cores = self
            .group_cores(group)
            .into_iter()
            .map(|(core, _)| core)
            .filter(|core| {
                self.workspace_core_availability(group, *core)
                    .is_available()
            })
            .filter(|core| self.core_displayed_in_group(group, *core))
            .collect::<Vec<_>>();
        crate::workspace::resolve_singleton_workspace(
            group,
            owner_registered,
            self.workspace_mode(group),
            self.layout.auto_workspace_core_by_group.get(group).copied(),
            &live_cores,
        )
    }

    /// Return the dedicated entity observed by cached and asynchronous workspace consumers.
    ///
    /// Returns:
    ///     Shared revision entity whose notifications describe effective-scope invalidations.
    pub(crate) fn workspace_revision(&self) -> gpui::Entity<crate::workspace::WorkspaceRevision> {
        self.workspace_revision.clone()
    }

    /// Return the revision entity notified after retained market data changes.
    ///
    /// Returns:
    ///     The price-data wake channel used by consumers such as Screener.
    pub(crate) fn market_data_revision(&self) -> gpui::Entity<crate::MarketDataRevision> {
        self.market_data_revision.clone()
    }

    /// Wake catalog-sensitive consumers without searching market aliases on every price update.
    pub(crate) fn market_catalog_revision(&self) -> gpui::Entity<crate::MarketCatalogRevision> {
        self.market_catalog_revision.clone()
    }

    /// Return the terminal's one reader of the crowd's public statistics.
    ///
    /// Returns:
    ///     The shared service. It is never observed FOR the backend's sake: it carries its own two
    ///     wake channels, one per audience, so nothing here wakes the other sixteen views.
    pub(crate) fn crowd(&self) -> gpui::Entity<crate::crowd::service::CrowdService> {
        self.crowd.clone()
    }

    /// Return the cores the Profit Monitor is currently broadcasting.
    ///
    /// Returns:
    ///     Selected core ids; empty means every core, matching each panel's own retained filter.
    pub(crate) fn core_filter(&self) -> &HashSet<CoreId> {
        &self.core_filter
    }

    /// Return the wake channel every core-selector panel observes for the broadcast filter.
    ///
    /// Returns:
    ///     Shared notification-only entity advanced by [`Self::set_core_filter`].
    pub(crate) fn core_filter_revision(&self) -> gpui::Entity<crate::CoreFilterRevision> {
        self.core_filter_revision.clone()
    }

    /// Publish a new cross-window core filter to every panel that owns a core selector.
    ///
    /// Equality-guarded: a click that resolves to the selection already on air must not wake five
    /// panels into rebuilding rows that cannot have changed.
    ///
    /// Args:
    ///     cores: Replacement selection; empty releases every panel back to all cores.
    ///     cx: Backend context used to notify the dedicated revision entity.
    ///
    /// Returns:
    ///     Nothing; observers see the new value only after the notification.
    pub(crate) fn set_core_filter(&mut self, cores: HashSet<CoreId>, cx: &mut Context<Self>) {
        if self.core_filter == cores {
            return;
        }
        self.core_filter = cores;
        self.core_filter_revision
            .update(cx, |_revision, revision_cx| revision_cx.notify());
    }

    /// Return the revision entity observed by every Auto Shell layout consumer.
    ///
    /// Returns:
    ///     Shared notification authority for topology, global rail-width and rail-fold changes.
    pub(crate) fn auto_workspace_layout_revision(
        &self,
    ) -> gpui::Entity<crate::workspace::AutoWorkspaceLayoutRevision> {
        self.auto_workspace_layout_revision.clone()
    }

    /// Borrow the persisted process-wide Auto dock topology authority.
    ///
    /// Returns:
    ///     Normalized panel-name topology loaded from or destined for `auto_dock.json`, or `None`
    ///     so a Shell uses the deterministic safe preset for missing or protected invalid data.
    pub(crate) fn auto_dock_topology(&self) -> Option<&DockTopologyByName> {
        self.auto_dock_topology
            .as_ref()
            .map(|stored| &stored.topology)
    }

    /// Window shares of the shared Auto slots, for a Shell that has not fitted them yet.
    pub(crate) fn auto_dock_shares(&self) -> &[SlotShare] {
        self.auto_dock_topology
            .as_ref()
            .map_or(&[], |stored| &stored.shares)
    }

    /// Save the shares of the window that has just changed the shared layout. Every window
    /// fits the pixels itself, so this wakes nobody.
    pub(crate) fn set_auto_dock_shares(&mut self, shares: Vec<SlotShare>) {
        if let Some(stored) = &mut self.auto_dock_topology
            && stored.shares != shares
        {
            stored.shares = shares;
            self.auto_dock_dirty |= self.auto_dock_automatic_persistence_allowed;
        }
    }

    /// Replace the shared tree. A share whose slot changed is void until a window saves it anew.
    fn install_auto_topology(&mut self, topology: DockTopologyByName) {
        match &mut self.auto_dock_topology {
            Some(stored) => stored.topology = topology,
            None => self.auto_dock_topology = Some(topology.into()),
        }
    }

    /// Keep a normal post-switch edit paired with its new persisted authority.
    /// A startup repair must not adopt a stale dock during crash recovery.
    fn refresh_auto_fingerprint(&mut self, user_edit: bool) {
        if self.presets_writable
            && self.presets.applied_auto.is_some()
            && let Some(tree) = self.auto_dock_topology()
        {
            let hash = crate::shell::presets::auto_fingerprint(tree);
            self.presets_dirty |= self.presets.refresh_auto_signature(hash, user_edit);
        }
    }

    /// Accept a user-edited shared Auto dock topology when its normalized value changed.
    ///
    /// Args:
    ///     topology: Topology-only panel-name tree projected from the user-edited Auto dock.
    ///     cx: Backend context used to notify every other open Auto Shell.
    ///
    /// Returns:
    ///     `true` when the authority changed and now awaits persistence to `auto_dock.json`.
    pub(crate) fn set_auto_dock_topology(
        &mut self,
        topology: DockTopologyByName,
        cx: &mut Context<Self>,
    ) -> bool {
        let topology = topology.normalized();
        if self.auto_dock_topology() == Some(&topology) {
            return false;
        }
        self.auto_dock_automatic_persistence_allowed = true;
        self.install_auto_topology(topology);
        self.refresh_auto_fingerprint(true);
        self.auto_dock_dirty = true;
        self.publish_auto_workspace_layout_revision(cx);
        true
    }

    /// Force the shared Auto topology back to `topology` and unlock persistence even on equality.
    ///
    /// [`Self::set_auto_dock_topology`] returns before unlocking when the in-memory tree already
    /// matches, which is exactly the locked-invalid-file case a user reset has to repair.
    ///
    /// Args:
    ///     topology: First-run Auto topology to install as the shared authority.
    ///     cx: Backend context used to notify every open Auto Shell.
    ///
    /// Returns:
    ///     Nothing; persistence is unlocked and dirtied regardless of equality.
    pub(crate) fn reset_auto_dock_topology(
        &mut self,
        topology: DockTopologyByName,
        cx: &mut Context<Self>,
    ) {
        self.install_auto_topology(topology.normalized());
        self.refresh_auto_fingerprint(false);
        self.auto_dock_automatic_persistence_allowed = true;
        self.auto_dock_dirty = true;
        self.publish_auto_workspace_layout_revision(cx);
    }

    /// Store a live dock dump only while the group is in Classic mode.
    ///
    /// Args:
    ///     group: Group whose live DockArea produced the state.
    ///     state: Complete serialized live dock state.
    ///
    /// Returns:
    ///     `true` when Classic persistence accepted the state; Auto callers are ignored so their
    ///     shared topology and temporary panel instances cannot overwrite `docks.json`.
    pub(crate) fn store_classic_dock_state(&mut self, group: String, state: DockAreaState) -> bool {
        if self.workspace_mode(&group) == WorkspaceMode::AutoTrading {
            return false;
        }
        // Orders and Alerts persist their payload without emitting a layout event.
        // Restore the preferred bases before either hashing or saving any live dump.
        let stored = self.dock_states.entry(group.clone()).or_default();
        stored.store(state, self.manual_fits.get(&group));
        if self.presets_writable
            && let Some(entry) = self.presets.groups.get_mut(&group)
            && entry.applied_manual.is_some()
            && !entry.skip_manual_capture
        {
            let hash = crate::shell::presets::fingerprint(&stored.dock);
            if entry.applied_manual != Some(hash) {
                entry.applied_manual = Some(hash);
                self.presets_dirty = true;
            }
        }
        self.dock_dirty = true;
        true
    }

    /// Only a user layout event supersedes a mismatched boot dump. Panel payload writes do not.
    pub(crate) fn store_manual_edit(&mut self, group: String, state: DockAreaState) {
        if self.presets_writable
            && self.workspace_mode(&group) == WorkspaceMode::Classic
            && let Some(entry) = self.presets.groups.get_mut(&group)
        {
            entry.skip_manual_capture = false;
        }
        self.store_classic_dock_state(group, state);
    }

    /// Reconcile topology produced by a programmatic Auto install or name-based repair.
    ///
    /// Missing first-run state and valid loaded state may persist this automatic transition.
    /// Invalid or unreadable startup state remains protected until
    /// [`Self::set_auto_dock_topology`] receives a distinct user-edited topology.
    ///
    /// Args:
    ///     topology: Actual normalized topology resolved against one Shell's live panel names.
    ///     cx: Backend context used to notify other Auto Shells when the authority changes.
    ///
    /// Returns:
    ///     `true` when the in-memory authority changed.
    pub(crate) fn reconcile_auto_dock_topology(
        &mut self,
        topology: DockTopologyByName,
        cx: &mut Context<Self>,
    ) -> bool {
        let topology = topology.normalized();
        if self.auto_dock_topology() == Some(&topology) {
            return false;
        }
        self.install_auto_topology(topology);
        self.refresh_auto_fingerprint(false);
        if self.auto_dock_automatic_persistence_allowed {
            self.auto_dock_dirty = true;
        }
        self.publish_auto_workspace_layout_revision(cx);
        true
    }

    /// Return the persisted logical-pixel Auto rail width shared by every group window.
    ///
    /// Returns:
    ///     Finite width clamped by the layout decoder and every runtime setter.
    pub(crate) fn auto_workspace_rail_width(&self) -> f32 {
        self.layout.auto_workspace_rail_width()
    }

    /// Persist and publish a global Auto rail resize only when its normalized value changed.
    ///
    /// Args:
    ///     requested: Raw logical-pixel width reported by one Shell resize state.
    ///     cx: Backend context used to notify every other open Shell.
    ///
    /// Returns:
    ///     `true` when the clamped preference changed; repeated equal samples are ignored.
    pub(crate) fn set_auto_workspace_rail_width(
        &mut self,
        requested: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(width) = crate::workspace::changed_auto_workspace_rail_width(
            self.auto_workspace_rail_width(),
            requested,
        ) else {
            return false;
        };
        self.layout.auto_workspace_rail_width = Some(width);
        self.layout_dirty = true;
        self.publish_auto_workspace_layout_revision(cx);
        true
    }

    /// Return the Auto rail headings folded in every group window.
    ///
    /// Returns:
    ///     Persisted heading identities (`shell::workspace` builds them); empty means all expanded.
    pub(crate) fn auto_workspace_rail_folded(&self) -> &std::collections::BTreeSet<String> {
        &self.layout.auto_workspace_rail_folded
    }

    /// Fold or unfold one Auto rail heading, persist it, and publish it to every open window.
    ///
    /// Rides the same revision channel as the rail width: the fold is one shared preference, so
    /// every Auto Shell redraws its rail, and nothing on the ordinary backend channel wakes for it.
    /// Every Shell observes that channel, Classic ones too, and runs its guarded window
    /// reconciliation once per click — the price the width already pays, once per user action.
    ///
    /// Args:
    ///     key: The heading's persisted identity, carried by its rail item.
    ///     cx: Backend context used to notify every open Shell.
    pub(crate) fn toggle_auto_workspace_rail_fold(&mut self, key: &str, cx: &mut Context<Self>) {
        let folded = &mut self.layout.auto_workspace_rail_folded;
        if !folded.remove(key) {
            folded.insert(key.to_owned());
        }
        self.layout_dirty = true;
        self.publish_auto_workspace_layout_revision(cx);
    }

    /// Whether the core-settings gear opens the expert window instead of the compact popup.
    pub(crate) fn core_settings_expert(&self) -> bool {
        self.layout.core_settings_expert.unwrap_or(false)
    }

    /// Persist which face the core-settings gear opens.
    ///
    /// Only the shared backend is woken: both surfaces that read this observe it, and neither is on
    /// the frame path — the gear reads the flag when it is CLICKED, not while it renders. An
    /// unchanged value exits without touching layout state.
    pub(crate) fn set_core_settings_expert(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.core_settings_expert() == on {
            return;
        }
        self.layout.core_settings_expert = Some(on);
        self.layout_dirty = true;
        cx.notify();
    }

    /// Persist a group workspace mode and publish one effective-scope transition.
    ///
    /// Args:
    ///     group: Live configured group whose preset changes.
    ///     mode: New workspace preset.
    ///     cx: Backend context used to publish the dedicated revision.
    ///
    /// Returns:
    ///     `true` when mode or singleton ownership changed.
    pub(crate) fn set_workspace_mode(
        &mut self,
        group: &str,
        mode: WorkspaceMode,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.group_is_configured(group) {
            return false;
        }
        let mode_changed = self.workspace_mode(group) != mode;
        if mode_changed && self.preset_guards.blocked(group) {
            return false;
        }
        let focus_changed = match mode {
            WorkspaceMode::Classic => false,
            WorkspaceMode::AutoTrading => {
                crate::workspace::focus_workspace_owner(&mut self.workspace_focus, group)
            }
        };
        if !mode_changed && !focus_changed {
            return false;
        }
        if mode_changed {
            crate::shell::presets::windows::flush_moves(self, cx);
            self.layout
                .workspace_mode_by_group
                .insert(group.to_string(), mode);
            self.layout_dirty = true;
        }
        self.publish_workspace_revision(cx);
        true
    }

    /// Ask one Classic group to reveal an on-demand panel on its next window update.
    pub(crate) fn request_open_dock_panel(
        &mut self,
        group: &str,
        name: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.push_dock_open_request(group, name, None, cx);
    }

    /// Ask one Classic group to end the strip holding `strip` with the ordinary panel `name`.
    pub(crate) fn request_add_dock_tab(
        &mut self,
        group: &str,
        name: &'static str,
        strip: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.push_dock_open_request(group, name, Some(strip), cx);
    }

    /// Queue a dock request for the group's Shell. AUTO owns its own set of tabs.
    fn push_dock_open_request(
        &mut self,
        group: &str,
        name: &'static str,
        strip: Option<Vec<SharedString>>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_mode(group) != WorkspaceMode::Classic {
            return;
        }
        self.dock_open_requests
            .push(crate::shell::docks::DockOpenRequest {
                group: group.to_owned(),
                name,
                strip,
            });
        self.publish_workspace_revision(cx);
    }

    /// Ask every open group window to reset the current workspace mode's dock layout once.
    ///
    /// Settings has no handle on those windows, so the request rides the existing workspace
    /// revision channel. A generation (not a bool) is what lets each Shell compare-and-serve
    /// exactly once, including when several group windows are open.
    ///
    /// Args:
    ///     cx: Backend context used to publish the dedicated revision.
    ///
    /// Returns:
    ///     Nothing; each Shell that existed at the request serves it on its next reconcile.
    pub(crate) fn request_dock_layout_reset(&mut self, cx: &mut Context<Self>) {
        self.dock_layout_reset_generation = self.dock_layout_reset_generation.wrapping_add(1);
        self.publish_workspace_revision(cx);
    }

    /// Return the runtime dock-layout reset generation.
    ///
    /// Returns:
    ///     The current generation, including `0` when no reset has been requested this process.
    pub(crate) fn dock_layout_reset_generation(&self) -> u64 {
        self.dock_layout_reset_generation
    }

    /// Select one live core or Overview for an already active Auto workspace.
    ///
    /// Args:
    ///     group: Owning group window.
    ///     core: Live group core, or `None` for Overview.
    ///     cx: Backend context used to publish one revision.
    ///
    /// Returns:
    ///     `true` when persisted selection or singleton ownership changed.
    pub(crate) fn select_auto_workspace_core(
        &mut self,
        group: &str,
        core: Option<CoreId>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.workspace_mode(group) != WorkspaceMode::AutoTrading
            || core
                .is_some_and(|core| !self.workspace_core_availability(group, core).is_available())
        {
            return false;
        }
        let previous = self.layout.auto_workspace_core_by_group.get(group).copied();
        if let Some(core) = core {
            self.layout
                .auto_workspace_core_by_group
                .insert(group.to_string(), core);
        } else {
            self.layout.auto_workspace_core_by_group.remove(group);
        }
        let selection_changed = previous != core;
        let focus_changed =
            crate::workspace::focus_workspace_owner(&mut self.workspace_focus, group);
        if !selection_changed && !focus_changed {
            return false;
        }
        if selection_changed {
            self.layout_dirty = true;
        }
        self.publish_workspace_revision(cx);
        true
    }

    /// Enter Auto mode and select a destination core as one cross-group transition.
    ///
    /// Args:
    ///     group: Destination group whose existing window will be activated by the caller.
    ///     core: Live core in that destination group.
    ///     cx: Backend context used to publish one revision.
    ///
    /// Returns:
    ///     `true` when activation is allowed, including an already active destination.
    pub(crate) fn activate_auto_workspace_core(
        &mut self,
        group: &str,
        core: CoreId,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.workspace_core_availability(group, core).is_available() {
            return false;
        }
        let mode_changed = self.workspace_mode(group) != WorkspaceMode::AutoTrading;
        if mode_changed && self.preset_guards.blocked(group) {
            return false;
        }
        let selection_changed = self.valid_auto_workspace_core(group) != Some(core);
        let focus_changed =
            crate::workspace::focus_workspace_owner(&mut self.workspace_focus, group);
        if !mode_changed && !selection_changed && !focus_changed {
            return true;
        }
        if mode_changed {
            crate::shell::presets::windows::flush_moves(self, cx);
        }
        self.layout
            .workspace_mode_by_group
            .insert(group.to_string(), WorkspaceMode::AutoTrading);
        self.layout
            .auto_workspace_core_by_group
            .insert(group.to_string(), core);
        self.layout_dirty |= mode_changed || selection_changed;
        self.publish_workspace_revision(cx);
        true
    }

    /// Record a live group's window as the current singleton-tool owner.
    ///
    /// Any group whose window is live may own singleton scope now — this is the display-membership
    /// question (`Backend::display_preset(DisplayOwner::Singleton)`), independent of Auto's own
    /// selected-core question (`Backend::singleton_workspace`), which re-gates on
    /// `WorkspaceMode::AutoTrading` itself inside `workspace::resolve_singleton_workspace` and is
    /// therefore unaffected by widening this setter.
    ///
    /// Args:
    ///     group: Group whose toolbar or interaction established ownership.
    ///     cx: Backend context used to publish one revision.
    ///
    /// Returns:
    ///     `true` when focus moved to this group.
    pub(crate) fn focus_singleton_owner(&mut self, group: &str, cx: &mut Context<Self>) -> bool {
        if !self.group_windows.contains_key(group)
            || !crate::workspace::focus_workspace_owner(&mut self.workspace_focus, group)
        {
            return false;
        }
        self.publish_workspace_revision(cx);
        true
    }

    /// Remove one registered primary group window and publish its workspace transition once.
    ///
    /// Args:
    ///     closed_id: Native window identity reported by GPUI.
    ///     cx: Backend context used for the single workspace revision publication.
    ///
    /// Returns:
    ///     Closed group and whether it was the last primary window, or `None` for detached and
    ///     already-processed window identities.
    pub(crate) fn close_group_window(
        &mut self,
        closed_id: WindowId,
        cx: &mut Context<Self>,
    ) -> Option<(String, bool)> {
        let group = self
            .group_windows
            .iter()
            .find(|(_, handle)| handle.window_id() == closed_id)
            .map(|(group, _)| group.clone())?;
        crate::shell::presets::windows::flush_moves(self, cx);
        self.group_windows.remove(&group)?;
        if self.preset_windows.reserved.contains_key(&group) {
            crate::shell::presets::windows::leave(self, &group);
        }
        let close = crate::shell::presets::windows::retire_groups(self, |owner| owner == group, cx);
        if !close.is_empty() {
            cx.defer(move |app| crate::window::windowing::close_all(close, app));
        }
        self.manual_fits.remove(&group);
        self.preset_charts.remove(&group);
        self.initialize_main_chart_target(&group, None);
        self.set_main_open_markets(&group, Vec::new());
        self.set_chart_books(&group, Vec::new());
        self.opening_group_windows.remove(&group);
        crate::workspace::close_workspace_owner(&mut self.workspace_focus, &group);
        crate::shell::presets::windows::schedule(self, cx);
        self.publish_workspace_revision(cx);
        Some((group, self.group_windows.is_empty()))
    }

    /// Keep a closed or disabled group and the fallback offered when no server is active.
    /// A removed group must not pass its look to a future group with the same name.
    pub(super) fn retain_window_looks(&mut self) {
        let groups = crate::window::group_window::groups(&self.config);
        self.window_looks.retain(|group, _| {
            self.group_windows.contains_key(group)
                || groups.contains(group)
                || self
                    .config
                    .servers
                    .iter()
                    .any(|server| server.group == *group)
        });
    }

    /// Publish one final combined config and group-window lifecycle transition.
    ///
    /// Args:
    ///     closed_groups: Groups removed in this final transition; empty for a completed open.
    ///     cx: Backend context used to publish exactly one transition.
    ///
    /// Returns:
    ///     Nothing; ownership is reconciled once against final state before the notification.
    pub(crate) fn publish_workspace_window_change(
        &mut self,
        closed_groups: &[String],
        cx: &mut Context<Self>,
    ) {
        self.retain_window_looks();
        let focus_valid = self.workspace_focus.as_ref().is_none_or(|focus| {
            self.group_is_configured(focus.group())
                && !closed_groups.iter().any(|group| group == focus.group())
                && (self.group_windows.contains_key(focus.group())
                    || self.opening_group_windows.contains(focus.group()))
        });
        crate::workspace::reconcile_workspace_focus(&mut self.workspace_focus, focus_valid);
        crate::shell::presets::windows::schedule(self, cx);
        self.publish_workspace_revision(cx);
    }

    /// Return whether a group still has an active configured window owner.
    ///
    /// Args:
    ///     group: Group name to validate against the committed configuration.
    ///
    /// Returns:
    ///     `true` when the group appears in the canonical group-window enumeration.
    fn group_is_configured(&self, group: &str) -> bool {
        crate::window::group_window::groups(&self.config)
            .iter()
            .any(|configured| configured == group)
    }

    /// Advance and notify the dedicated workspace revision entity.
    ///
    /// Args:
    ///     cx: Backend context whose app handle updates the revision entity.
    ///
    /// Returns:
    ///     Nothing; one call produces one generation increment and one notification.
    fn publish_workspace_revision(&mut self, cx: &mut Context<Self>) {
        self.workspace_revision
            .update(cx, |revision, revision_cx| revision.advance(revision_cx));
    }

    /// Publish one equality-guarded Auto topology or rail-width transition, or one rail fold.
    ///
    /// Args:
    ///     cx: Backend context whose app handle updates the shared revision entity.
    ///
    /// Returns:
    ///     Nothing; callers must update their authority before publishing.
    fn publish_auto_workspace_layout_revision(&mut self, cx: &mut Context<Self>) {
        self.auto_workspace_layout_revision
            .update(cx, |_, cx| cx.notify());
    }
}
