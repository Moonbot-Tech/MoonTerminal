//! Group-owned Main chart targets and surface requests.

use super::ChartHistoryScope;
use crate::Backend;
use crate::hotkeys::{ExitScope, WindowTarget};
use gpui::{Context, WindowId};
use moon_core::config::WorkspaceMode;
use moon_core::config::auto_figures::TfId;
use moon_core::market::MarketLimits;
use moon_core::session::CoreId;

#[cfg(test)]
thread_local! {
    /// Count primary reverse lookups independently of wall time and roster size.
    pub(crate) static PRIMARY_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What an ordinary chart tab, neither Main nor a comparison, lends to the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabCharts {
    /// What a trading key acts on with the pointer on no chart.
    pub(crate) keys: WindowTarget,
    /// The coin of the Exchange books panel. On a tab of several charts it is the one the pointer
    /// last rested on, which must never aim a key.
    pub(crate) books: Option<(CoreId, String)>,
}

impl Backend {
    /// Called by the dock after construction, reorder, parking or removal.
    pub(crate) fn sync_chart_hosts(
        &mut self,
        group: &str,
        ordered: &[String],
        parked: &[String],
        cx: &mut Context<Self>,
    ) {
        let hosts = self.preset_charts.entry(group.to_owned()).or_default();
        if hosts.ordered && hosts.order == ordered && hosts.parked == parked && !hosts.ready() {
            return;
        }
        let removed = hosts.reorder(ordered, parked);
        self.refresh_chart_mark(group, cx);
        self.refresh_chart_window(group, true);
        let backend = cx.entity();
        let group = group.to_owned();
        cx.defer(move |app| {
            crate::chart_tabs::handover::handover(&backend, &group, removed, app);
        });
        cx.notify();
    }

    /// Main belongs to the first block declaring it, independent of pointer activity.
    pub(crate) fn main_host<'a>(&'a self, group: &str) -> Option<&'a str> {
        self.main_host_in(group, self.group_window_id(group))
            .or_else(|| self.main_host_in(group, None))
    }

    /// The group's primary can be absent while the first dock is being built.
    pub(crate) fn group_window_id(&self, group: &str) -> Option<WindowId> {
        self.group_windows.get(group).map(|w| w.window_id())
    }

    /// A secondary dock represents its current owner, never the handle that last owned it.
    pub(crate) fn terminal_group(&self, window: WindowId) -> Option<&str> {
        if let Some(live) = self.preset_windows.live.get(&window) {
            return live.current(self).then_some(live.binding.group.as_str());
        }
        #[cfg(test)]
        PRIMARY_SCANS.set(PRIMARY_SCANS.get() + 1);
        self.group_windows
            .iter()
            .find_map(|(group, w)| (w.window_id() == window).then_some(group.as_str()))
    }

    /// Each physical window has its own Main, with the first local strip as a fallback.
    pub(crate) fn main_host_in<'a>(
        &'a self,
        group: &str,
        window: Option<WindowId>,
    ) -> Option<&'a str> {
        let hosts = self.preset_charts.get(group)?;
        hosts
            .live_in(window)
            .find(|(name, _)| crate::chart_tabs::blocks::has_main(self, group, name))
            .or_else(|| hosts.live_in(window).next())
            .map(|(name, _)| name)
    }

    /// View keys still reach a sole strip behind a dock tab or a visible legacy book.
    /// Only navigation may choose Main when several strips are ambiguous.
    pub(crate) fn chart_key_host(&self, group: &str, id: WindowId, close: bool) -> Option<String> {
        let window = Some(id);
        let hosts = self.preset_charts.get(group)?;
        if self.hidden_without_book(group, false) {
            return None;
        }
        let mut live = hosts.live_in(window);
        let (name, _) = live.next()?;
        if live.next().is_none() {
            return Some(name.to_owned());
        }
        if let Some(active) = hosts.active_in(window) {
            return Some(active.host.clone());
        }
        let mut visible = hosts.live_in(window).filter(|(_, s)| s.visible);
        let first = visible.next()?.0;
        if visible.next().is_none() {
            return Some(first.to_owned());
        }
        (!close)
            .then(|| self.main_host_in(group, window).map(str::to_owned))
            .flatten()
    }

    /// Project the leading strip onto the original header, books and scope APIs.
    pub(crate) fn refresh_chart_window(&mut self, group: &str, initial: bool) {
        let Some(hosts) = self.preset_charts.get(group) else {
            return;
        };
        let state = self
            .main_host(group)
            .and_then(|name| hosts.by_name.get(name));
        let target = state.and_then(|s| s.target.clone());
        let tab = state.and_then(|s| s.tab.clone());
        if initial {
            let open = hosts.merged(false);
            let books = hosts.merged(true);
            self.set_main_open_markets(group, open);
            self.set_chart_books(group, books);
            self.initialize_main_chart_target(group, target);
        } else if tab.is_none() {
            self.set_main_chart_target(group, target);
        }
        if let Some(tab) = tab {
            self.set_tab_charts(group, tab);
        }
    }

    /// Rebuild Orders' list only when a stack publishes its own membership.
    pub(crate) fn publish_open_markets(
        &mut self,
        group: &str,
        host: &str,
        markets: Vec<(CoreId, String)>,
    ) {
        let Some(hosts) = self.preset_charts.get_mut(group) else {
            return;
        };
        let Some(state) = hosts.by_name.get_mut(host) else {
            return;
        };
        state.open = markets;
        let open = hosts.merged(false);
        self.set_main_open_markets(group, open);
    }

    /// Return whether a live core currently belongs to a Main window group.
    ///
    /// Args:
    ///     group: Window group that must own the core.
    ///     core: Stable core UID to validate.
    ///
    /// Returns:
    ///     `true` only while the matching live session remains in `group`.
    pub(crate) fn core_belongs_to_group(&self, group: &str, core: CoreId) -> bool {
        self.session
            .sessions()
            .iter()
            .any(|session| session.id == core && session.group == group)
    }

    /// Resolve the pending Main request's current owner from live session state.
    ///
    /// Returns:
    ///     Current group of the pending target core, or `None` after removal/consumption.
    fn current_open_main_group(&self) -> Option<&str> {
        let core = self.open_main_request.pending_core()?;
        self.session
            .sessions()
            .iter()
            .find(|session| session.id == core)
            .map(|session| session.group.as_str())
    }

    /// Reconcile pending Main routing after session topology changes.
    ///
    /// Returns:
    ///     `true` when a moved core retargeted the request or a removed core cancelled it.
    pub(crate) fn reconcile_open_main_request_group(&mut self) -> bool {
        let current_group = self.current_open_main_group().map(str::to_string);
        let authority_valid = match (
            self.open_main_request.authority_group(),
            self.open_main_request.pending_core(),
        ) {
            (Some(authority_group), Some(core)) => {
                current_group.as_deref() == Some(authority_group)
                    && self.workspace_action_allows_core(Some(authority_group), core)
            }
            (None, Some(_)) => true,
            (_, None) => false,
        };
        let current_group = authority_valid.then_some(current_group).flatten();
        self.open_main_request.reconcile_group(current_group)
    }

    /// Return a pending Main target only to its current live group.
    ///
    /// Args:
    ///     group: ChartTabs group requesting a read-phase target copy.
    ///
    /// Returns:
    ///     Borrowed target only when the target core currently belongs to `group`.
    pub(crate) fn pending_open_main_request_for_group(
        &self,
        group: &str,
    ) -> Option<&(CoreId, String)> {
        (self.current_open_main_group() == Some(group))
            .then_some(())
            .and(self.open_main_request.pending_target())
    }

    /// Return the pending Main revision only to its current live group.
    ///
    /// Args:
    ///     group: ChartTabs group assembling its observer signature.
    ///
    /// Returns:
    ///     Request revision when the pending core currently belongs to `group`, otherwise zero.
    pub(crate) fn pending_open_main_revision_for_group(&self, group: &str) -> u64 {
        if self.current_open_main_group() == Some(group) {
            self.open_main_request.revision()
        } else {
            0
        }
    }

    /// Revalidate and drain a matching Main request from its current live group.
    ///
    /// Args:
    ///     group: ChartTabs group attempting consumption.
    ///     expected: Target copied during the preceding read phase.
    ///     cx: Backend context used to wake the request's newly resolved owner.
    ///
    /// Returns:
    ///     Owned target, history scope, timeframe, and activation bit only when current session
    ///     ownership still matches.
    pub(crate) fn take_open_main_request_if_matches(
        &mut self,
        group: &str,
        expected: &(CoreId, String),
        cx: &mut Context<Self>,
    ) -> Option<(CoreId, String, ChartHistoryScope, Option<TfId>, bool)> {
        if self.reconcile_open_main_request_group() {
            cx.notify();
        }
        self.open_main_request.take_if_matches(group, expected)
    }

    /// Return whether this panel is currently recorded as detached from `group`.
    ///
    /// The question every detach route asks before opening a window: a panel already pulled out
    /// must not be detached twice, or the second window takes over `detached_panel_windows` and
    /// leaves the first unable to repin.
    ///
    /// Args:
    ///     group: Window group the panel would be detached from.
    ///     panel: Stable panel name shared by `DetachedSpec` and the dock.
    ///
    /// Returns:
    ///     `true` while a `DetachedSpec` for this pair exists.
    pub(crate) fn is_detached(&self, group: &str, panel: &str) -> bool {
        (self.workspace_mode(group) == WorkspaceMode::Classic || !self.editor_chart_layout(group))
            && self
                .detached
                .iter()
                .any(|spec| spec.group == group && spec.panel == panel)
            || self
                .preset_windows
                .reserved
                .get(group)
                .is_some_and(|names| names.contains(panel))
    }

    /// Seed the group's runtime Main target without replacing a durable manual selection.
    ///
    /// Construction publishes restored Main state once after startup. Treating that baseline as a
    /// user-visible target change would immediately overwrite the core restored from layout.toml.
    ///
    /// Args:
    ///     group: Window group whose initial target is being published.
    ///     target: Restored active core and market, or `None`. Invalid cross-group targets are
    ///         treated as absent.
    ///
    /// Returns:
    ///     Nothing; only the process-lifetime target cache is initialized.
    pub(crate) fn initialize_main_chart_target(
        &mut self,
        group: &str,
        target: Option<(CoreId, String)>,
    ) {
        let target = target.filter(|(core, _)| self.core_belongs_to_group(group, *core));
        self.tab_charts.remove(group);
        self.store_main_chart_target(group, target);
    }

    /// Publish the group's current Main target and remember a genuine Classic core change.
    ///
    /// Repeated synchronization of the same target preserves a manual header selection. In
    /// Classic, moving Main or a locked comparison anchor to another core makes that core the new
    /// durable selection. In Auto, the target remains runtime chart context and cannot overwrite
    /// `active_trade_core_by_group`.
    ///
    /// Args:
    ///     group: Window group whose target changed.
    ///     target: Active core and market, or `None` when no Main trading target exists. A target
    ///         whose live core no longer belongs to `group` is treated as `None`.
    ///
    /// Returns:
    ///     Nothing; runtime target state and, only for a Classic core change, layout state update.
    pub(crate) fn set_main_chart_target(&mut self, group: &str, target: Option<(CoreId, String)>) {
        self.tab_charts.remove(group);
        let target = target.filter(|(core, _)| self.core_belongs_to_group(group, *core));
        if self.main_chart_targets.get(group) == target.as_ref() {
            return;
        }
        let prev_core = self.main_chart_targets.get(group).map(|(core, _)| *core);
        if let Some(new_core) = target.as_ref().and_then(|(new_core, _)| {
            Self::classic_trade_core_for_main_transition(
                self.workspace_mode(group),
                prev_core,
                *new_core,
            )
        }) {
            self.set_active_trade_core(group, new_core);
        }
        self.store_main_chart_target(group, target);
    }

    /// Resolve whether a Main target transition may update durable Classic trade state.
    ///
    /// This is the exact production guard used by [`Self::set_main_chart_target`]. It remains a
    /// narrow associated function so the Auto chart-open regression can mutate and prove the real
    /// decision without constructing the unrelated report, chart, and window fields of Backend.
    ///
    /// Args:
    ///     mode: Current group workspace mode.
    ///     previous_core: Core previously targeted by Main, if any.
    ///     new_core: Newly published Main core.
    ///
    /// Returns:
    ///     Core to remember only for a genuine Classic transition, otherwise `None`.
    pub(super) fn classic_trade_core_for_main_transition(
        mode: WorkspaceMode,
        previous_core: Option<CoreId>,
        new_core: CoreId,
    ) -> Option<CoreId> {
        (previous_core != Some(new_core)
            && crate::workspace::should_remember_classic_trade_core(mode))
        .then_some(new_core)
    }

    /// Replace one group's process-lifetime Main target cache entry.
    ///
    /// Args:
    ///     group: Window group that owns the entry.
    ///     target: Validated core and market, or `None` to remove the entry.
    ///
    /// Returns:
    ///     Nothing; durable selection state is not changed here.
    fn store_main_chart_target(&mut self, group: &str, target: Option<(CoreId, String)>) {
        match target {
            Some(target) => {
                if self.main_chart_targets.get(group) != Some(&target) {
                    self.main_chart_targets.insert(group.to_string(), target);
                }
            }
            None => {
                self.main_chart_targets.remove(group);
            }
        }
    }

    /// Return the one market the group's window stands for now, while it still belongs to that live
    /// group. A tab of several charts stands for none.
    ///
    /// Args:
    ///     group: Window group whose target is requested.
    ///
    /// Returns:
    ///     The stored core and market, or `None` when absent or stale after a group move.
    pub(crate) fn main_chart_target(&self, group: &str) -> Option<(CoreId, String)> {
        self.main_chart_target_ref(group)
            .map(|(core, market)| (core, market.to_owned()))
    }

    /// Only opening a coin may reach a covered reader. Keys require an active
    /// dock tab or a live detached window, even while a detached spec survives.
    pub(super) fn hidden_without_book(&self, group: &str, include_covered: bool) -> bool {
        let Some(hosts) = self.preset_charts.get(group).filter(|h| h.legacy_hidden) else {
            return false;
        };
        if self.workspace_mode(group) != WorkspaceMode::Classic
            || !crate::panels::ExchangeBooksPanel::follows_legacy_strip(self, group)
        {
            return true;
        }
        let name = moon_core::config::presets::ids::BlockKind::Books.panel_name();
        let visible = hosts
            .visible_book
            .as_ref()
            .and_then(|book| book.upgrade())
            .is_some()
            || self
                .detached_panel_windows
                .keys()
                .any(|(owner, panel)| owner == group && panel == name);
        !(visible
            || include_covered
                && crate::persistence::dock_persist::docked_panels(&self.dock_states)
                    .contains(&(group, name)))
    }

    /// Borrow the visible target only while its live core remains in the owning group.
    pub(crate) fn main_chart_target_ref(&self, group: &str) -> Option<(CoreId, &str)> {
        if self.hidden_without_book(group, false) {
            return None;
        }
        let shown = match self.tab_charts.get(group) {
            Some(TabCharts { keys, .. }) => match keys {
                WindowTarget::Market(market) => Some(market),
                WindowTarget::SeveralCharts | WindowTarget::NoChart => None,
            },
            None => self.main_chart_targets.get(group),
        };
        self.live_target(group, shown)
    }

    /// Use the same published mark as the chart accent. When it vanishes the
    /// sole remaining pane can still identify a market without inheriting the mark.
    pub(crate) fn header_chart(&self, group: &str) -> Option<(CoreId, &str)> {
        let window = self.group_window_id(group);
        let hosts = self.preset_charts.get(group)?;
        hosts.live_in(window).nth(1)?;
        let pane = hosts.active_in(window).or_else(|| {
            let mut visible = hosts.panes_in(window);
            let first = visible.next()?;
            visible.next().is_none().then_some(first)
        });
        let market = pane.map(|p| &p.market).or_else(|| {
            hosts
                .live_in(window)
                .filter(|(_, s)| s.visible && !s.numbered)
                .find_map(|(_, s)| {
                    s.target
                        .as_ref()
                        .filter(|market| s.panes.iter().any(|p| &p.market == *market))
                })
        });
        self.live_target(group, market)
    }

    /// The AUTO rail takes precedence over a marked chart of another core.
    pub(crate) fn header_chart_core(&self, group: &str) -> Option<CoreId> {
        let (core, _) = self.header_chart(group)?;
        if self.workspace_mode(group) == WorkspaceMode::AutoTrading {
            self.scoped_trade_core(group)
        } else {
            self.core_displayed_in_group(group, core).then_some(core)
        }
    }

    /// The last chart that led the group, even while an ordinary tab covers it. Only the header's
    /// fallback core reads it: a covered chart takes no key and is shown by no panel.
    pub(super) fn leading_chart_target(&self, group: &str) -> Option<(CoreId, &str)> {
        self.live_target(group, self.main_chart_targets.get(group))
    }

    /// Borrow the coin the Exchange books panel shows: the window's own target, or on a tab of
    /// several charts the one the pointer last rested on.
    pub(crate) fn books_target_ref(&self, group: &str) -> Option<(CoreId, &str)> {
        if self.hidden_without_book(group, false) {
            return None;
        }
        let window = self.group_window_id(group);
        let followed = self
            .preset_charts
            .get(group)
            .filter(|hosts| hosts.live_in(window).nth(1).is_some())
            .and_then(|hosts| hosts.active_in(window))
            .map(|chart| &chart.market);
        let books = followed.or_else(|| self.tab_charts.get(group)?.books.as_ref());
        if books.is_some() || self.tab_charts.contains_key(group) {
            self.live_target(group, books)
        } else {
            self.main_chart_target_ref(group)
        }
    }

    /// A final editor strip can outlive the leading tab publication it replaced.
    #[cfg(test)]
    pub(crate) fn single_editor_strip(
        &self,
        group: &str,
    ) -> Option<&crate::chart_tabs::hosts::HostState> {
        self.single_strip_in(group, self.group_window_id(group))
    }

    /// Preserve the independent tab and viewport rules for a single local strip.
    pub(crate) fn single_strip_in(
        &self,
        group: &str,
        window: Option<WindowId>,
    ) -> Option<&crate::chart_tabs::hosts::HostState> {
        let mut live = self.preset_charts.get(group)?.live_in(window);
        let (name, state) = live.next()?;
        if live.next().is_some() {
            return None;
        }
        (self.editor_chart_layout(group)
            || window != self.group_window_id(group)
            || name != crate::persistence::chart_persist::FIRST_HOST)
            .then_some(state)
    }

    /// Detached windows and saved loans follow the current dock's explicit editor mark.
    pub(crate) fn editor_chart_layout(&self, group: &str) -> bool {
        crate::shell::presets::marked(&self.presets, group, self.workspace_mode(group).into())
    }

    /// What a trading key pressed in the group's window acts on with the pointer on no chart.
    #[cfg(test)]
    pub(crate) fn window_target(&self, group: &str) -> WindowTarget {
        self.window_aim(group, self.group_window_id(group)).0
    }

    /// Resolve scope and target from the same publication, including the last editor strip.
    pub(crate) fn window_aim(
        &self,
        group: &str,
        window: Option<WindowId>,
    ) -> (WindowTarget, ExitScope) {
        let none = (WindowTarget::NoChart, ExitScope::Workspace);
        if self.hidden_without_book(group, false) {
            return none;
        }
        let (target, scope) = if let Some(hosts) = self.preset_charts.get(group)
            && hosts.live_in(window).take(2).count() != 1
        {
            hosts.window_target(window)
        } else if let Some(strip) = self.single_strip_in(group, window) {
            // Main and a comparison anchor keep their selection outside the viewport.
            // An ordinary numbered tab can retain an unrelated previous Main target.
            if !strip.visible
                || (strip.tab.is_none()
                    && strip.target.as_ref().is_some_and(|target| {
                        !strip.panes.iter().any(|pane| &pane.market == target)
                    }))
            {
                return (WindowTarget::NoChart, ExitScope::Covered);
            }
            match &strip.tab {
                Some(tab) => (tab.keys.clone(), ExitScope::Independent),
                None => (strip.target.clone().into(), ExitScope::Workspace),
            }
        } else if window.is_some_and(|id| self.preset_windows.live.contains_key(&id)) {
            return none;
        } else {
            match self.tab_charts.get(group) {
                Some(tab) => (tab.keys.clone(), ExitScope::Independent),
                None => (self.main_chart_target(group).into(), ExitScope::Workspace),
            }
        };
        match target {
            WindowTarget::Market((core, _)) if !self.core_belongs_to_group(group, core) => none,
            other => (other, scope),
        }
    }

    /// Publish an ordinary chart tab that is on screen. It moves no core in the header.
    pub(crate) fn set_tab_charts(&mut self, group: &str, tab: TabCharts) {
        if self.tab_charts.get(group) != Some(&tab) {
            self.tab_charts.insert(group.to_string(), tab);
        }
    }

    /// Drop a target whose core has left the group.
    fn live_target<'a>(
        &self,
        group: &str,
        target: Option<&'a (CoreId, String)>,
    ) -> Option<(CoreId, &'a str)> {
        target
            .filter(|(core, _)| self.core_belongs_to_group(group, *core))
            .map(|(core, market)| (*core, market.as_str()))
    }

    /// Return one market's exchange trading limits, for the leverage control.
    ///
    /// Takes the core and market EXPLICITLY rather than resolving a group's current chart, because
    /// its two consumers ask different questions: the toolbar readout wants the market on screen
    /// now, while an open leverage popup must ask about the address it was SEEDED from — the chart
    /// can move to another coin while that popup stands open, and answering with the new coin's cap
    /// is how a limit gets read against the wrong market. A group-shaped convenience here would
    /// make the wrong call the easy one.
    ///
    /// Args:
    ///     core: Core whose provider owns the market data.
    ///     market: Canonical market name.
    ///
    /// Returns:
    ///     The limits, or `None` while the provider snapshot or the market has not arrived.
    pub(crate) fn market_limits(&self, core: CoreId, market: &str) -> Option<MarketLimits> {
        self.session.market_source().market_limits(core, market)
    }

    /// Publish the markets open in a group's Main stack from `MainChartStack`.
    pub(crate) fn set_main_open_markets(&mut self, group: &str, markets: Vec<(CoreId, String)>) {
        if markets.is_empty() {
            self.main_open_markets.remove(group);
        } else {
            self.main_open_markets.insert(group.to_string(), markets);
        }
    }

    /// Return the markets open in a group's Main stack for highlighting and sorting in Orders.
    pub(crate) fn main_open_markets(&self, group: &str) -> &[(CoreId, String)] {
        self.main_open_markets
            .get(group)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Return one group's latest ordered Auto dock-surface transition.
    ///
    /// Args:
    ///     group: Exact group window whose navigation cursor is being reconciled.
    ///
    /// Returns:
    ///     Latest revision and surface, or `None` before the group publishes its first transition.
    pub(crate) fn auto_workspace_surface_request(
        &self,
        group: &str,
    ) -> Option<(u64, crate::workspace::AutoWorkspaceSurface)> {
        self.auto_workspace_surface_requests.current(group)
    }

    /// Publish ChartTabs after a group opens a Main request, or the comparison tab a Screener click
    /// asked for in its place.
    ///
    /// Args:
    ///     group: Exact group whose `ChartTabs` accepted the request.
    ///
    /// Returns:
    ///     Nothing; the shared sequence advances after every such open.
    pub(crate) fn request_chart_tabs_after_main_open(&mut self, group: &str) {
        self.auto_workspace_surface_requests
            .request(group, crate::workspace::AutoWorkspaceSurface::ChartTabs);
    }

    /// Publish Report only after Escape actually empties an Auto group's Main stack.
    ///
    /// Args:
    ///     group: Exact group addressed by the Escape request.
    ///     closed: Whether `MainChartStack::close_active` removed a chart.
    ///     main_surface_active: Whether Main was visible instead of an Add or Custom chart tab.
    ///
    /// Returns:
    ///     `true` when a new Report transition was published and observers need notification.
    pub(crate) fn request_report_after_main_close(
        &mut self,
        group: &str,
        closed: bool,
        main_surface_active: bool,
    ) -> bool {
        if !crate::workspace::should_return_to_report_after_main_close(
            self.workspace_mode(group),
            closed,
            main_surface_active,
            self.main_open_markets(group).len(),
        ) {
            return false;
        }
        self.auto_workspace_surface_requests
            .request(group, crate::workspace::AutoWorkspaceSurface::Report);
        true
    }

    /// Publish Assets so Auto can reveal the group-owned panel instead of a detached window.
    ///
    /// Classic is a no-op: the request is not published, so a header double-click opens the Assets
    /// window on its own path rather than relying on this method.
    ///
    /// Args:
    ///     group: Exact group whose Assets surface should become visible.
    ///
    /// Returns:
    ///     `true` when a new Auto Assets transition was published and observers need notification.
    pub(crate) fn request_assets_surface(&mut self, group: &str) -> bool {
        if self.workspace_mode(group) != WorkspaceMode::AutoTrading {
            return false;
        }
        self.auto_workspace_surface_requests
            .request(group, crate::workspace::AutoWorkspaceSurface::Assets);
        true
    }

    /// Record group-wide activity and reset Main's inactivity-close timer.
    ///
    /// Any active group-owned window can refresh this timestamp, including the primary window,
    /// detached chart windows, and detached panel windows.
    pub(crate) fn note_main_input(&mut self, group: &str) {
        self.last_main_input
            .insert(group.to_string(), std::time::Instant::now());
    }

    /// Return the last group-wide activity time used by Main's inactivity timeout.
    pub(crate) fn main_input_at(&self, group: &str) -> Option<std::time::Instant> {
        self.last_main_input.get(group).copied()
    }

    /// Return Main's configured inactivity-close timeout in seconds, where zero disables it.
    pub(crate) fn main_idle_close_secs(&self) -> u32 {
        self.preview
            .as_ref()
            .unwrap_or(&self.config)
            .main_idle_close_secs
    }
}
