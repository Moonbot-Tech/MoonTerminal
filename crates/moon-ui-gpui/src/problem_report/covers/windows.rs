//! Window eligibility is determined by the owning handle, never by a caption.

use gpui::{AnyElement, AnyWindowHandle, App, Entity, Window};
use gpui_component::WindowExt as _;
use moon_ui::{DockArea, PanelInfo, PanelState, Root};

use super::{Refusal, map};
use crate::{Backend, window::windowing::ToolWindow};

/// A known host is a candidate. Eligibility still requires a complete map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportWindow {
    Group,
    Panel,
    Chart,
    Trade,
    NotYet,
    Never,
}

/// Require an explicit privacy decision for each new tool.
fn tool(kind: ToolWindow) -> ReportWindow {
    match kind {
        ToolWindow::Analytics
        | ToolWindow::ProfitMonitor
        | ToolWindow::Screener
        | ToolWindow::Assets
        | ToolWindow::Strategies
        | ToolWindow::Report => ReportWindow::Panel,
        ToolWindow::Settings
        | ToolWindow::CoreExpert
        | ToolWindow::CoreCommands
        | ToolWindow::ConnectWizard { .. }
        | ToolWindow::TapeDownload { .. } => ReportWindow::Never,
    }
}

/// Unknown windows, including transient login and command windows, cannot opt in by default.
pub(crate) fn kind_of(backend: &Backend, handle: AnyWindowHandle) -> ReportWindow {
    let Some(root) = handle.downcast::<Root>() else {
        return ReportWindow::Never;
    };
    if backend.group_windows.values().any(|w| *w == root) {
        return ReportWindow::Group;
    }
    if backend.detached_panel_windows.values().any(|w| *w == root) {
        return ReportWindow::Panel;
    }
    if backend
        .detached_chart_windows
        .iter()
        .any(|(_, w)| *w == root)
    {
        return ReportWindow::Chart;
    }
    if backend.trade_windows.iter().any(|(_, w)| *w == root) {
        return ReportWindow::Trade;
    }
    if backend.multi_coin_windows.contains(&root) {
        return tool(ToolWindow::Report);
    }
    for (window, kind) in [
        (backend.analytics_window, ToolWindow::Analytics),
        (backend.strategies_window, ToolWindow::Strategies),
        (backend.profit_monitor_window, ToolWindow::ProfitMonitor),
        (backend.screener_window, ToolWindow::Screener),
        (backend.assets_window, ToolWindow::Assets),
        (backend.report_window, ToolWindow::Report),
        (backend.settings_window, ToolWindow::Settings),
        (backend.core_expert_window, ToolWindow::CoreExpert),
    ] {
        if window == Some(root) {
            return tool(kind);
        }
    }
    ReportWindow::Never
}

/// Root-owned layers paint outside the panel subtree, so a panel cover cannot certify them.
pub(super) fn unwrapped_layer(window: &mut Window, cx: &mut App) -> bool {
    let root = Root::read(window, cx);
    root.has_active_context_menu()
        || root.active_dialog_count() != 0
        || root.notification_count(cx) != 0
        || window.has_active_sheet(cx)
        || cx.has_active_drag()
}

/// Only names with a rendering fixture belong here, including dock-only surfaces.
pub(super) const PROVEN_PANELS: &[&str] = &[
    "Orders",
    "Assets",
    "Report",
    "Alerts",
    "News",
    "CoreStatus",
    "Log",
    "BtcMini",
    "Coins",
    "ExchangeBooks",
    "ChartTabs",
    "Detects",
    "DetectsStrip",
];

/// Never put a user-supplied persistence string into a public refusal.
fn unproven(name: &str) -> Option<Refusal> {
    let name = crate::persistence::panel_meta::base(name);
    (!PROVEN_PANELS.contains(&name)).then(|| {
        let public = crate::panels::registry::find(name).map_or("UnknownPanel", |panel| panel.name);
        Refusal::UnverifiedSurface(public)
    })
}

/// Only the active tab contributes its body. Splits and floating tiles can show several bodies.
fn inspect_panel(node: &PanelState) -> Option<Refusal> {
    match &node.info {
        PanelInfo::Tabs { active_index } => node
            .children
            .get((*active_index).min(node.children.len().saturating_sub(1)))
            .and_then(inspect_panel),
        PanelInfo::Stack { .. } | PanelInfo::Tiles { .. } => {
            node.children.iter().find_map(inspect_panel)
        }
        PanelInfo::Panel(_) if node.panel_name.is_empty() => None,
        PanelInfo::Panel(_) => unproven(&node.panel_name),
    }
}

/// Use the live dock snapshot, including local tab choices and collapsed side docks.
fn inspect_dock(dock: &DockArea, cx: &App) -> Option<Refusal> {
    let state = dock.dump(cx);
    inspect_panel(&state.center).or_else(|| {
        [state.left_dock, state.right_dock, state.bottom_dock]
            .into_iter()
            .flatten()
            .filter(|side| side.open)
            .find_map(|side| inspect_panel(&side.panel))
    })
}

/// Describe the content the current render actually hosts, separately from window ownership.
pub(crate) enum Host<'a> {
    Group(&'a Entity<DockArea>),
    Panel(&'a str),
    Screener,
    ProfitMonitor,
    Strategies,
    Analytics,
    Chart,
    Trade,
}

/// Check each armed draw against the registered owner and the live content. The chart pass
/// and deferred paint can still invalidate the union after this decision.
pub(crate) fn host_stamp(
    backend: &Entity<Backend>,
    host: Host<'_>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if !map::matches_window(window) {
        return None;
    }
    let handle = window.window_handle();
    let kind = super::kind_of(backend.read(cx), handle);
    let reason = match (kind, host) {
        _ if unwrapped_layer(window, cx) => Some(Refusal::UnwrappedLayer),
        (ReportWindow::Group, Host::Group(dock)) => inspect_dock(dock.read(cx), cx),
        (ReportWindow::Panel, Host::Panel(name)) => unproven(name),
        (ReportWindow::Panel, Host::Screener)
            if backend
                .read(cx)
                .screener_window
                .is_some_and(|w| w.window_id() == handle.window_id()) =>
        {
            None
        }
        (ReportWindow::Panel, Host::ProfitMonitor)
            if backend
                .read(cx)
                .profit_monitor_window
                .is_some_and(|w| w.window_id() == handle.window_id()) =>
        {
            None
        }
        // A singleton tool must never certify a dock panel with the same persistence name.
        (ReportWindow::Panel, Host::Strategies)
            if backend
                .read(cx)
                .strategies_window
                .is_some_and(|handle| handle.window_id() == window.window_handle().window_id()) =>
        {
            None
        }
        (ReportWindow::Panel, Host::Analytics) => None,
        (ReportWindow::Chart, Host::Chart) => unproven("ChartTabs"),
        (ReportWindow::Trade, Host::Trade) => None,
        _ => Some(Refusal::WrongWindow),
    };
    map::stamp(window, reason)
}
