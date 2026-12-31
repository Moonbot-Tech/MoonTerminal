//! Static contracts for Auto workspace docking, availability, ownership, scope, and delayed action
//! authority.

use super::support::*;

/// Replacing `Backend::membership_scope`'s pre-retained `cores.len()` membership count
/// with the final retained scope count makes a money panel claim that its workspace preset hid
/// cores that its local filter actually removed.
#[test]
fn marker_counts_come_from_the_membership_boundary() {
    let scope_model = read_src("workspace.rs");
    assert!(
        scope_model.contains("computed by the caller before Classic or\n    /// Auto retained filtering narrows `ids` further"),
        "EffectiveCoreScope documents that membership counts precede retained filtering"
    );
    let backend = read_backend();
    for caller in ["fn live_workspace_scope(", "fn configured_workspace_scope("] {
        assert!(code_only(braced_body(&backend, caller)).contains("self.membership_scope("));
    }
    let scope = code_only(braced_body(&backend, "fn membership_scope("));
    assert!(
        scope.contains("let membership_shown = cores.len();"),
        "shown count must come from membership-filtered cores, not retained IDs"
    );
    let total = scope
        .find("let membership_total = available.len();")
        .expect("membership total must be captured before filtering");
    let membership_filter = scope
        .find("let cores: Vec<CoreId> = available")
        .expect("the membership filter must derive the displayed cores");
    let shown = scope
        .find("let membership_shown = cores.len();")
        .expect("the asserted membership count must have a source position");
    let retained = scope
        .find("crate::workspace::resolve_group_scope(")
        .expect("retained panel filtering must remain downstream of membership counts");

    assert!(
        total < membership_filter && membership_filter < shown && shown < retained,
        "the marker must carry counts from the membership boundary before retained filtering"
    );
    assert!(
        scope.contains(".with_membership_counts(membership_shown, membership_total)"),
        "the resolved scope must receive the membership-boundary counts"
    );
}

/// A report coin must uncover its receiving strip. A secondary window owns its
/// own dock, while primary opens and closes use the ordered group cursor.
#[test]
fn auto_workspace_keeps_one_dock_and_the_chart_route() {
    let shell = code_only(&read_src("shell/mod.rs"));
    let init = code_only(&read_src("shell/init.rs"));
    let workspace = code_only(&read_shell_workspace());
    let chart_tabs = code_only(&read_src("chart_tabs/mod.rs"));

    assert_eq!(
        shell.matches("dock: Entity<DockArea>").count(),
        1,
        "Shell must own exactly one live DockArea"
    );
    assert_eq!(
        init.matches("DockArea::new(").count(),
        1,
        "group construction must create exactly one DockArea"
    );
    assert!(
        !workspace.contains("DockArea::new("),
        "Auto must transform the existing dock rather than construct another"
    );
    let reconcile = code_only(braced_body(&workspace, "fn reconcile_workspace_window("));
    let reveal = braced_body(&reconcile, "if let Some(surface) = surface");
    assert!(
        in_order(
            &reconcile,
            &[
                "auto_workspace_surface_request(&self.group)",
                "let surface = crate::workspace::resolve_auto_workspace_surface(",
                "&mut self.last_auto_surface_revision",
                "surface_request,",
                "if let Some(surface) = surface",
            ]
        ) && !reconcile.contains("open_main_request"),
        "only this group's latest unseen Auto surface may reach named dock activation"
    );
    let chart = braced_body(
        reveal,
        "let name = if surface == crate::workspace::AutoWorkspaceSurface::ChartTabs",
    );
    assert!(
        chart.contains("match b.main_host(&self.group)")
            && chart.contains("Some(host) => host.to_owned()")
            && chart.contains(
                "None if bridge::marked(&b.presets, &self.group, PresetMode::Auto) => return"
            )
            && chart.contains("None => surface.panel_name().to_owned()")
            && braced_body(reveal, "else {").contains("surface.panel_name().to_owned()")
            && in_order(
                reveal,
                &[
                    "self.sync_auto_dock_topology(Some(&name)",
                    "dock.activate_panel_by_name(&name, window, cx)"
                ]
            ),
        "Auto must reveal the receiving chart host or the requested non-chart panel in the same dock"
    );
    let open = code_only(braced_body(&chart_tabs, "fn handle_open_request("));
    let accepted = braced_body(
        &open,
        "if let Some((core, market, history, tf, activate)) = req",
    );
    let custom = code_only(&read_src("chart_tabs/custom.rs"));
    let route = braced_body(&custom, "fn reveal_after_click(");
    let secondary = braced_body(
        route,
        "if let Some(host) = b.preset_windows.live.get(&self.window_handle.window_id())",
    );
    assert!(
        accepted.contains("self.reveal_after_click(cx)")
            && secondary
                .contains("preset_window::reveal(host.handle, self.host.clone(), false, bcx)")
            && !secondary.contains("request_chart_tabs_after_main_open(")
            && braced_body(route, "else {")
                .contains("request_chart_tabs_after_main_open(&self.group)")
            && route.contains("bcx.notify()"),
        "Main must uncover the receiving secondary strip or publish the ordered group surface"
    );
    let close = code_only(braced_body(&chart_tabs, "fn sync_close_active_chart("));
    assert!(
        close.contains("matches!(self.active, Tab::Main)")
            && close.contains("request_report_after_main_close("),
        "only Escape from visible Main may publish the ordered Report surface after close"
    );
}

/// Catches swapping the `WorkspaceMode` values in
/// `chrome/terminal_chrome.rs:workspace_mode_picker`'s picker rows; choosing AUTO or MANUAL
/// would silently save the opposite workspace mode.
#[test]
fn header_workspace_mode_maps_dropdown_rows_and_current_trigger() {
    let chrome = code_only(&read_src("chrome/terminal_chrome.rs"));
    let selector = code_only(braced_body(&chrome, "fn workspace_mode_selector("));
    let picker = code_only(braced_body(&chrome, "fn workspace_mode_picker("));
    let trigger = chain_between(
        &picker,
        "let (label, tooltip) = if auto {",
        "    let pill = workspace_pill(",
        "workspace-mode trigger label",
    );
    let row_for = |row_id: &str| {
        let id_at = picker
            .find(row_id)
            .unwrap_or_else(|| panic!("workspace-mode dropdown row must contain `{row_id}`"));
        let start = picker[..id_at]
            .rfind("(\n")
            .unwrap_or_else(|| panic!("workspace-mode dropdown row `{row_id}` must start a tuple"));
        let end = picker[id_at..]
            .find("\n            ),")
            .unwrap_or_else(|| panic!("workspace-mode dropdown row `{row_id}` must end a tuple"));
        &picker[start..id_at + end]
    };
    let auto_row = row_for("header-workspace-mode-auto");
    let manual_row = row_for("header-workspace-mode-manual");

    assert!(
        picker.contains("let auto = mode == WorkspaceMode::AutoTrading;")
            && picker.contains("let auto_label = t!(\"workspace.mode.auto\")")
            && picker.contains("let manual_label = t!(\"workspace.mode.classic\")")
            && trigger.contains("auto_label.clone()")
            && trigger.contains("manual_label.clone()"),
        "the trigger must name AUTO for AutoTrading and MANUAL for Classic"
    );
    assert!(
        auto_row.contains("WorkspaceMode::AutoTrading")
            && auto_row.contains("auto_label,")
            && auto_row.contains("workspace.mode.auto_description")
            && manual_row.contains("WorkspaceMode::Classic")
            && manual_row.contains("manual_label,")
            && manual_row.contains("workspace.mode.classic_description"),
        "AUTO and MANUAL dropdown rows must retain their distinct workspace-mode mappings"
    );
    assert!(
        selector.contains("backend.read(cx).workspace_mode(group)")
            && selector.contains("backend.set_workspace_mode(&group, mode, backend_cx)"),
        "dropdown selection must keep using the shared workspace-mode persistence authority"
    );
}

/// Catches routing Auto `LayoutChanged` through the Classic dump or restoring the removed opaque
/// snapshot dance; an Auto edit would overwrite `docks.json` or lose independent Classic state.
#[test]
fn auto_and_classic_persist_to_separate_layout_authorities() {
    let init = code_only(&read_src("shell/init.rs"));
    let event_gate = chain_between(
        &init,
        "let auto = this.backend.read(cx).workspace_mode(&this.group)",
        "cx.observe_window_bounds",
        "dock event persistence",
    );
    let topology_at = event_gate
        .find("let topology = dock.read(cx).topology_by_name(cx)")
        .expect("Auto events must project topology without panel payload");
    let classic_dump_at = event_gate
        .find("let state = dock.read(cx).dump(cx)")
        .expect("Classic events must retain their full group-local dump");
    assert!(
        topology_at < classic_dump_at
            && event_gate[topology_at..classic_dump_at]
                .contains("backend.set_auto_dock_topology(topology, backend_cx)"),
        "Auto topology must publish and return before the Classic persistence-facing dump"
    );

    let workspace = code_only(&read_shell_workspace());
    let mode = code_only(braced_body(
        &workspace,
        "pub(super) fn apply_workspace_mode(",
    ));
    assert!(
        mode.contains("named_layout(cx)")
            && mode.contains("apply_topology_by_name(")
            && mode.contains("apply_named_layout(")
            && !workspace.contains("normal_dock_layout")
            && !workspace.contains("snapshot_layout()"),
        "mode transitions must use independent name-based Classic and Auto layouts"
    );
}

/// Catches relocking the Auto dock, allowing detach, or moving Charts back among the operational
/// tabs in `shell/workspace.rs`; Auto must keep both Classic-only surfaces out while preserving
/// their exact instances, pinning Charts first, and allowing close to re-home a stray surface.
#[test]
fn auto_dock_is_modular_attached_and_charts_first() {
    let workspace = code_only(&read_shell_workspace());
    let mode = code_only(braced_body(
        &workspace,
        "pub(super) fn apply_workspace_mode(",
    ));
    let auto_branch = mode
        .split("WorkspaceMode::AutoTrading => {")
        .nth(1)
        .and_then(|tail| tail.split("WorkspaceMode::Classic =>").next())
        .expect("workspace mode application must retain its Auto branch");
    assert!(
        auto_branch.contains("dock.set_layout_editable(true, dock_cx)")
            && auto_branch.contains("dock.set_detach_allowed(false, dock_cx)")
            && auto_branch.contains("dock.set_close_allowed(true, dock_cx)")
            && auto_branch
                .contains("dock.set_pinned_leading_panels(vec![\"ChartTabs\".into()], dock_cx)",),
        "Auto must allow in-window dock edits and re-home close while disabling detach and pinning Charts"
    );
    assert!(
        mode.contains("dock.set_detach_allowed(true, dock_cx)")
            && mode.contains("dock.set_close_allowed(true, dock_cx)")
            && mode.contains("auto_classic_only_panel_names()")
            && mode.contains("dock.take_panel_by_name(panel_name, window, dock_cx)")
            && mode.contains("self.classic_only_panels.clone()"),
        "Auto must suspend both Classic-only panels while Classic restores their exact identities"
    );

    let order = workspace
        .split("const AUTO_PANEL_ORDER")
        .nth(1)
        .and_then(|tail| tail.split("];\n").next())
        .expect("Auto panel order must remain a bounded static slice");
    assert!(
        order.find("\"ChartTabs\"").expect("Charts must be present")
            < order.find("\"Report\"").expect("Report must be present"),
        "Charts must be the strict first Auto tab before operational panels"
    );
    assert!(
        !order.contains("\"News\"")
            && !order.contains("\"Alerts\"")
            && order.contains("\"Detects\""),
        "neither Classic-only surface may enter the first-run Auto seed"
    );
    let take = mode
        .find("dock.take_panel_by_name(panel_name, window, dock_cx)")
        .expect("Auto must extract every Classic-only live identity");
    let apply = mode
        .find("dock.apply_topology_by_name(")
        .expect("Auto must apply its saved or default topology");
    assert!(
        take < apply,
        "an old topology naming Alerts must not recreate Figures after exact identities are removed"
    );
    let preset = code_only(braced_body(
        &workspace,
        "fn default_auto_workspace_topology()",
    ));
    assert!(
        preset.contains("DockTopologyNode::Split {")
            && preset.contains("horizontal: false")
            && preset.contains(".filter(|name| *name != \"Orders\")")
            && preset.contains("name: \"Orders\".to_string()")
            && workspace
                .contains("const AUTO_ORDERS_HEIGHT: f32 = 260.0 + 4.0 * design::TABLE_ROW_H;")
            && preset.contains("sizes: vec![None, Some(AUTO_ORDERS_HEIGHT)]"),
        "first-run Auto must keep Log in the flexible upper tabs and reserve four more rows for Orders"
    );
    assert!(
        mode.contains("resolved_auto_workspace_tab(backend.auto_workspace_tab(&self.group))")
            && mode.contains("dock.activate_panel_by_name(&active_panel, window, dock_cx)"),
        "Auto must reveal the saved eligible tab or its deterministic Report fallback"
    );
}

/// Catches Auto availability growing a per-core window gate, and catches duplicating
/// group enumeration. A core with a live session stays selectable from its active flag
/// and its group's window lifecycle.
#[test]
fn headless_core_uses_its_live_group_window_owner() {
    let backend = code_only(&read_backend());
    let availability = code_only(braced_body(
        &backend,
        "pub(crate) fn workspace_core_availability_resolved(",
    ));
    assert!(
        braced_body(&backend, "pub(crate) fn workspace_core_availability(")
            .contains("self.workspace_core_availability_resolved(")
    );
    assert!(
        availability.contains("server.active")
            && availability.contains("WorkspaceWindowState::Live")
            && availability.contains("WorkspaceWindowState::Opening")
            && availability.contains("WorkspaceWindowState::Missing"),
        "Auto scope follows the core's active flag and its group's window lifecycle"
    );

    let configured = code_only(braced_body(&backend, "fn group_is_configured("));
    assert!(
        configured.contains("crate::window::group_window::groups(&self.config)"),
        "workspace ownership must reuse the canonical group-window enumeration"
    );
}

/// Catches removing Auto ownership refresh from native window activation; switching group windows
/// would otherwise leave Analytics and Strategies scoped to the previously active Auto group.
#[test]
fn activating_an_auto_group_window_refreshes_singleton_ownership() {
    let init = code_only(&read_src("shell/init.rs"));
    let activation = chain_between(
        &init,
        "cx.observe_window_activation(",
        ".detach();",
        "group-window activation observer",
    );
    assert!(
        activation.contains("if this.window_active")
            && activation.contains("b.note_main_input(&group);")
            && activation.contains("b.focus_singleton_owner(&group, bcx);")
            && activation
                .matches("b.focus_singleton_owner(&group, bcx);")
                .count()
                == 1,
        "native activation must refresh Auto singleton ownership without losing Main activity"
    );
}

/// Catches either detached-panel activation or interaction omitting Auto singleton ownership; the
/// last interacted Auto group must own singleton tools.
#[test]
fn detached_panel_activation_and_activity_refresh_auto_singleton_ownership() {
    let detached = code_only(&read_src("window/detached.rs"));
    let new = code_only(braced_body(
        &detached,
        "fn new(\n        backend: Entity<Backend>",
    ));
    assert!(
        new.contains("cx.observe_window_activation(")
            && new.contains("b.note_main_input(&activation_group);")
            && new.contains("b.focus_singleton_owner(&activation_group, bcx);")
            && new
                .matches("b.focus_singleton_owner(&activation_group, bcx);")
                .count()
                == 1,
        "native detached-panel activation must attribute both activity and Auto ownership once"
    );
    // Anchored on the signature without its first parameter NAME: the detached root no longer
    // takes `window` in render, because its window-level listener is installed by a paint-phase
    // hook (`window::input_hook`) rather than called from render.
    let render = code_only(braced_body(&detached, "fn render(&mut self,"));
    assert!(
        render.contains("phase == DispatchPhase::Capture && window.is_window_active()")
            && render.contains("b.note_main_input(&group);")
            && render.contains("b.focus_singleton_owner(&group, bcx);"),
        "active detached-panel interaction must refresh Main activity and Auto ownership"
    );
}

/// Catches detached-chart native activation relying on idle-close polling, or the later activity
/// path recording only Main activity; both routes must attribute Auto singleton ownership.
#[test]
fn detached_chart_activation_and_activity_refresh_auto_singleton_ownership() {
    let host = code_only(&read_src("chart_tabs/detached_host/mod.rs"));
    let new = code_only(braced_body(&host, "pub(super) fn new("));
    let activation = chain_between(
        &new,
        "cx.observe_window_activation(",
        ".detach();",
        "detached chart activation observer",
    );
    assert!(
        activation.contains("chart_follow::chart_taskbar_policy(")
            && activation.contains("if window.is_window_active()")
            && activation.contains("b.focus_singleton_owner(&group, bcx)"),
        "native detached-chart activation must focus its Auto owner independently of idle polling"
    );

    let stack = code_only(&read_src("chart_tabs/main_stack/close.rs"));
    let prune = code_only(braced_body(&stack, "fn prune_idle("));
    assert!(
        prune.contains(".any(|h| h.is_active(cx).unwrap_or(false))")
            && prune.contains("b.note_main_input(&group);")
            && prune.contains("b.focus_singleton_owner(&group, bcx);"),
        "active detached chart windows must refresh Main activity and Auto ownership"
    );
}

/// Catches trusting a request's stale stored group after session reconciliation; a moved target
/// must wake/consume only in its current group, while a removed target must cancel its reveal.
#[test]
fn main_open_requests_revalidate_live_group_before_signature_and_consume() {
    let backend = code_only(&read_backend());
    let pending = code_only(braced_body(
        &backend,
        "pub(crate) fn pending_open_main_request_for_group(",
    ));
    assert!(
        pending.contains("self.current_open_main_group() == Some(group)")
            && pending.contains("self.open_main_request.pending_target()"),
        "read-phase routing must use the target core's current live group"
    );
    let signature = code_only(braced_body(
        &backend,
        "pub(crate) fn pending_open_main_revision_for_group(",
    ));
    assert!(
        signature.contains("self.current_open_main_group() == Some(group)"),
        "ChartTabs signatures must wake only the target core's current group"
    );
    let take = code_only(braced_body(
        &backend,
        "pub(crate) fn take_open_main_request_if_matches(",
    ));
    let reconcile_at = take
        .find("self.reconcile_open_main_request_group()")
        .expect("consume must reconcile current session ownership");
    let take_at = take
        .find("self.open_main_request.take_if_matches(group, expected)")
        .expect("consume must retain compare-and-take semantics");
    assert!(
        reconcile_at < take_at && take.contains("cx.notify();"),
        "live ownership must reconcile before compare-and-take and wake the new owner"
    );

    let chart_tabs = code_only(&read_src("chart_tabs/mod.rs"));
    let handler = code_only(braced_body(&chart_tabs, "fn handle_open_request("));
    assert!(
        handler.contains("pending_open_main_request_for_group")
            && handler.contains("take_open_main_request_if_matches")
            && !handler.contains("open_main_request.pending_for_group")
            && !handler.contains("open_main_request.take_if_matches"),
        "ChartTabs must not bypass the live-group routing authority"
    );
    let sig = code_only(&read_src("chart_tabs/sig.rs"));
    assert!(
        sig.contains("b.pending_open_main_revision_for_group(group)")
            && !sig.contains("open_main_request.pending_revision_for_group"),
        "observer signatures must not trust stale stored routing"
    );
    let settings = code_only(&read_src("settings/apply.rs"));
    let reconciliation = chain_between(
        &settings,
        "b.sessions_reconcile(&before.servers, bcx);",
        "let rebuild = delta.needs_window_rebuild(split_changed);",
        "session/open-main reconciliation",
    );
    assert!(
        reconciliation.contains("b.reconcile_open_main_request_group()")
            && reconciliation.contains("bcx.notify();"),
        "session reconciliation must atomically retarget/cancel reveal metadata and notify"
    );
}

/// Catches startup splitting one primary close across separate registry and workspace mutations;
/// the Backend method owns removal, direct focus fallout, and one revision publication.
#[test]
fn primary_group_close_uses_one_production_workspace_transition() {
    let startup = code_only(&read_startup());
    let close = chain_between(
        &startup,
        "cx.on_window_closed(",
        ".detach();",
        "primary window close callback",
    );
    assert!(
        close.contains("b.close_group_window(closed_id, bcx)")
            && !close.contains("b.group_windows.remove(")
            && !close.contains("b.publish_workspace_window_change("),
        "startup must delegate a primary close as one production transition"
    );

    let backend = code_only(&read_backend());
    let helper = code_only(braced_body(&backend, "pub(crate) fn close_group_window("));
    assert!(
        helper.contains("self.group_windows.remove(&group)?;")
            && helper.contains("close_workspace_owner(&mut self.workspace_focus, &group);")
            && helper
                .matches("self.publish_workspace_revision(cx);")
                .count()
                == 1,
        "the registered-close method must remove once, clear focus directly, and publish once"
    );
}

/// Catches replacing the virtualized all-config rail with an ad-hoc list or bypassing the pure
/// cross-group plan; large core fleets would regress and a click could retarget the wrong window.
#[test]
fn workspace_navigation_uses_the_shared_virtual_rail_and_owner_action() {
    let workspace = code_only(&read_shell_workspace());
    let rail = code_only(braced_body(&workspace, "fn workspace_rail("));
    assert!(
        rail.contains("CoreOrder::new(&backend.config)")
            && rail.contains("MoonVirtualList::new(")
            && rail.contains("derive_workspace_roster("),
        "the rail must keep canonical ordering, all-config derivation, and MoonUI virtualization"
    );
    let execute = code_only(braced_body(&workspace, "fn execute_workspace_navigation("));
    assert!(
        execute.contains("WorkspaceNavigationAction::SelectCurrent { group, core }")
            && execute.contains("select_auto_workspace_core(&group, Some(core), backend_cx)")
            && execute.contains("workspace_core_availability(&group, core)")
            && execute.contains(".is_available()")
            && execute.contains("activate_auto_workspace_core(&group, core, backend_cx)")
            && execute.contains("backend.group_windows.get(&group).copied()")
            && execute.contains("window.activate_window()"),
        "rail dispatch must revalidate its captured owner before selecting or activating a window"
    );
}

/// Removing the full-width centered summary wrapper or the Overview content group must fail: the
/// two high-level choices would return to left alignment or lose symmetric clipping at narrow widths.
///
/// Re-pinned for goal B (Auto workspace rail): the summary used to have ONE truncating child
/// (`div().min_w_0().truncate().text_center().child(summary_text)`); goal B replaced that
/// Full/Compact child with a segmented alarm render (`problem_color`) inside the SAME centered
/// wrapper, which stays byte-identical, and moved the CLIPPING duty from that one child's
/// `truncate()` onto the fixed-height summary bar's own `.overflow_hidden()` (`workspace.rs:1037`)
/// so several independently-truncating segments cannot force the bar taller. The old single-child
/// pin no longer applies; this asserts the centered wrapper, the bar-level clip, and the alarm
/// segment's own clip-safety instead. PROVE-repaired against real code: the implementer did not
/// use `flex_none` on the alarm segment (AUTHOR's guess from the plan text), and wraps the colour
/// in `rgb(..)` like every sibling segment.
///
/// RE-PROVE-repaired: the alarm segment now also carries an explicit
/// `.flex_shrink(design::RAIL_ALARM_SHRINK)` between `.truncate()` and `.text_color(..)`, fixing
/// the bug where both segments shared gpui's default `flex_shrink: 1.0` and the short problem
/// count lost its digit first under proportional shrink. That call is now part of the pinned chain.
///
/// RE-PROVE-repaired again, after the rail-summary layout fix: the segments used to be chained
/// onto their own nested `h_flex()` row inside the centered wrapper; that row measured its
/// truncating children at zero and collapsed the whole line to the alarm text alone at full rail
/// width. The fix hands the segments to the centered wrapper directly as a `Vec<AnyElement>` via
/// `.children(..)`, so each segment is now a DIRECT child of the wrapper this test already pins,
/// never wrapped back into a row of its own. The alarm chain no longer opens with `.child(` — it
/// is a member of that `Vec` — so this test pins the chain on its own and pins the wrapper's
/// `.children(summary_content)` call as directly adjacent to `.justify_center()`, which a
/// reintroduced nested row would break.
#[test]
fn auto_rail_centers_only_the_summary_and_overview_content() {
    let workspace = code_only(&read_shell_workspace());
    let rail = braced_body(&workspace, "fn workspace_rail(")
        .split_whitespace()
        .collect::<String>();
    assert!(
        rail.contains(".child(div().w_full().min_w_0().flex().justify_center()"),
        "the summary must own a full-width centered group"
    );
    assert!(
        rail.contains(".h(design::fit_h_px(cx,38.0,11.0,8.0)).overflow_hidden()"),
        "the fixed-height summary bar must clip its segmented content rather than overflow, now \
         that the summary is several independently-truncating segments instead of one"
    );
    let alarm_pos = rail
        .find(
            "div().min_w_0().truncate().flex_shrink(design::RAIL_ALARM_SHRINK).text_color(rgb(problem_color))"
        )
        .expect(
            "the alarm segment must stay clip-safe (min_w_0 + truncate) and explicitly \
             shrink-guarded like its sibling segments",
        );
    let segments_vec = rail
        .find("letmutsegments=vec![")
        .expect("the summary segments must be built as a Vec, not chained .child() calls");
    assert!(
        segments_vec < alarm_pos,
        "the alarm segment must be a member of the segments Vec, not re-nested into a row of its own"
    );
    assert!(
        rail.contains(".justify_center().children(summary_content)"),
        "the segments must render as DIRECT children of the centered wrapper — a nested flex row \
         around them measures its truncating children at zero and collapses the whole summary line"
    );

    let render = braced_body(&workspace, "fn render_rail_item(")
        .split_whitespace()
        .collect::<String>();
    let overview = render
        .split("RailItem::Overview{selected}=>")
        .nth(1)
        .and_then(|tail| tail.split("RailItem::Exchange").next())
        .expect("Overview must remain a bounded rail-item arm");
    let overview_group = overview
        .find("h_flex().flex_1().min_w_0().justify_center().gap(design::ui_px(cx,7.0))")
        .expect("Overview must own one centered flexing group");
    let overview_dot = overview
        .find("design::status_dot_sized(p.accent,7.0,cx)")
        .expect("the centered Overview group must retain its status dot");
    let overview_label = overview
        .find("div().min_w_0().truncate().child(visible)")
        .expect("the centered Overview group must retain its truncating density label");
    assert!(overview_group < overview_dot && overview_dot < overview_label);
    assert!(
        overview.contains("rail_row_base(\"workspace-overview\",selected,true")
            && overview.contains(".on_click(")
            && !overview.contains(".justify_center().on_click("),
        "selected background and click authority must stay on the full Overview row"
    );
}

/// Catches restoring the zero-height Auto dock, a local-only rail, or terminal-group sections.
///
/// Plausible breakage: removing `dock_host`'s full cross-axis height under MoonUI `h_flex`
/// reproduces the blank body from the runtime screenshot; replacing the resizable composition with
/// a plain row removes the divider; omitting the Backend resize write stops live/restart sharing;
/// grouping from `ServerConfig::group` hides exchanges.
#[test]
fn auto_body_keeps_a_visible_dock_resizable_rail_and_exchange_sections() {
    let workspace = code_only(&read_shell_workspace());
    let body = code_only(braced_body(&workspace, "pub(super) fn workspace_body("));
    assert!(
        body.contains("moon_h_resizable(state_id)")
            && body.contains("with_state(resize_state)")
            && body.contains(".on_resize(")
            && body.contains("backend.set_auto_workspace_rail_width(width, backend_cx)")
            && body.contains("workspace_rail_density(rail_width)")
            && body.contains("moon_resizable_panel()")
            && body.contains("dock_host(self.dock.clone())"),
        "Auto body must use the globally shared draggable state around the one live DockArea"
    );

    assert!(
        body.contains("self.backend.read(cx).auto_workspace_rail_width()")
            && body.contains(".at(chrome_width, rail_width * scale, cx)")
            && body.matches("set_auto_workspace_rail_width(").count() == 1
            && braced_body(&body, ".on_resize(").contains("set_auto_workspace_rail_width("),
        "fit the shared preference in the current viewport and publish only the drag result"
    );

    let dock_host = code_only(braced_body(&workspace, "fn dock_host("));
    assert!(
        dock_host.contains(".h_full()") && dock_host.contains(".child(dock)"),
        "the absolute DockArea host must own full cross-axis height"
    );

    let rail = code_only(braced_body(&workspace, "fn workspace_rail("));
    let flatten = code_only(braced_body(&workspace, "fn append_roster_items("));
    assert!(
        rail.contains("core_venues()")
            && rail.contains("venues.get(&server.id).cloned()")
            && rail.contains("append_roster_items(")
            && flatten.contains("RosterSectionHeading::Exchange(venue)")
            && flatten.contains("RailItem::Exchange {"),
        "the rail must section canonical rows by venue identity, not by a reported caption"
    );
}

/// Catches resolving logos before the background ready edge or drawing them on core leaves;
/// either change puts blocking SVG work back on the first UI frame or repeats brand marks on every
/// core instead of using one exchange branch marker.
#[test]
fn auto_rail_prewarm_and_exchange_only_logo_contract_stays_explicit() {
    let workspace = code_only(&read_shell_workspace());
    let prewarm = code_only(braced_body(&workspace, "fn start_exchange_logo_prewarm("));
    assert!(
        prewarm.contains("cx.background_spawn(async { crate::media::exchange_logos::prewarm() })")
            && prewarm.contains("this.exchange_logos_ready = true")
            && prewarm.contains("cx.notify();"),
        "blocking logo prewarm must publish one Shell-owned UI ready edge"
    );

    let rail = code_only(braced_body(&workspace, "fn workspace_rail("));
    let ready_edge = rail
        .find("let logos_ready = self.exchange_logos_ready")
        .expect("logo resolution must read the ready edge");
    // The gate itself: the venue passes on only once the ready edge has fired.
    let ready = rail[ready_edge..]
        .find(".then_some(venue)")
        .map(|offset| ready_edge + offset)
        .expect("logo resolution must be gated by the ready edge");
    let resolve = rail
        .find("and_then(crate::media::exchange_logos::exchange_logo)")
        .expect("ready rail build must resolve each brand through the shared cache");
    let virtual_list = rail
        .find("MoonVirtualList::new(")
        .expect("the rail must remain virtualized");
    assert!(ready < resolve && resolve < virtual_list);

    // Exchange headings hand their resolved logo to the shared heading renderer; server headings
    // pass none, and core leaves never reach it.
    let render = code_only(braced_body(&workspace, "fn render_rail_item("));
    let exchange = render
        .find("RailItem::Exchange {")
        .expect("exchange headings must own the resolved logo");
    let core = render
        .find("RailItem::Core {")
        .expect("core leaves must remain explicit");
    assert!(exchange < core);
    assert!(
        render[exchange..core].contains("render_heading(")
            && render[exchange..core].contains("logo,"),
        "exchange headings must forward their logo to the heading renderer"
    );
    let heading = code_only(braced_body(&workspace, "fn render_heading("));
    assert!(
        heading.contains("img(logo)"),
        "the heading renderer must draw known brand logos"
    );
    assert!(
        !render[core..].contains("img(")
            && !render[core..].contains("render_heading(")
            && workspace.matches("exchange_logos::exchange_logo").count() == 1,
        "core rows and the virtual row closure must never resolve or render exchange logos"
    );
}

/// The Exchange books panel shows books of cores that a MANUAL window does not display. Its
/// order paths must keep refusing those cores even if a press reaches them.
#[test]
fn view_only_books_never_widen_the_dispatch_check() {
    let routing = code_only(&read_src("backend/request_routing.rs"));
    let check = braced_body(&routing, "fn workspace_action_allows_core(");
    assert!(
        check.contains("self.core_belongs_to_group(group, core)")
            && check.contains("&& self.core_displayed_in_group(group, core)")
            && !check.contains("CoreAccess"),
        "an undisplayed core must stay refused in every mode"
    );
    let trade = code_only(&read_src("panels/chart/trade.rs"));
    let send = braced_body(&trade, "fn send_book_order(");
    assert!(
        send.contains("workspace_action_allows_core"),
        "a book order must be authorized again at dispatch"
    );
    let hotkeys = code_only(&read_src("hotkeys.rs"));
    let market = braced_body(&hotkeys, "fn market_entry(");
    let guard = market
        .find("if !b.workspace_action_allows_core(workspace_group, core)")
        .expect("a market order must be authorized again at dispatch");
    let send = market
        .find("send_manual_limit(")
        .expect("the market entry must send through the shared step");
    assert!(guard < send, "the refusal must precede the send");
}

/// Inventory every workspace-scoped query/cache/menu/action adapter and the three deliberate
/// aggregate exceptions, so a new direct retained-core consumer cannot bypass the authority.
#[test]
fn every_workspace_scoped_surface_uses_the_effective_authority() {
    // The binding resolves the workspace first. A saved selection can only narrow it.
    let binding = code_only(&read_src("panels/common/table_scope.rs"));
    let scope = braced_body(&binding, "fn scope(");
    let narrow = braced_body(&binding, "fn narrow(");
    let selection = braced_body(&binding, "fn narrow_selection(");
    assert!(
        scope.contains("return b.effective_workspace_scope(&self.group, retained)")
            && scope.contains("self.narrow(")
            && scope.contains("b.effective_workspace_scope(&self.group, RetainedCoreScope::All)")
            && narrow.contains("narrow_selection(b, &self.group, &table.cores, scope)")
            && in_order(
                selection,
                &[
                    "let ids: Vec<_> = scope",
                    ".ids()",
                    ".filter(|id| selected.contains(id))",
                    "resolve_group_scope(mode, rail, &ids,"
                ]
            ),
        "table copies must intersect the saved filter with the workspace"
    );
    for (path, method, selection) in [
        ("panels/alerts/mod.rs", "effective_scope", "retained"),
        ("panels/core_status/scope.rs", "effective_scope", "retained"),
        ("panels/orders/mod.rs", "effective_scope", "retained"),
        ("panels/assets/mod.rs", "effective_scope", "retained"),
        ("panels/report/mod.rs", "workspace_scope", "retained"),
        (
            "panels/log/mod.rs",
            "effective_selection",
            "RetainedCoreScope::All",
        ),
        (
            "panels/log/mod.rs",
            "data_sources",
            "RetainedCoreScope::All",
        ),
    ] {
        let panel = code_only(&read_src(path));
        assert!(
            braced_body(&panel, &format!("fn {method}("))
                .contains(&format!("self.block.scope(b, {selection})")),
            "{path}: {method} must read the workspace through the table binding"
        );
    }
    let scoped = [
        ("panels/core_status/interactions.rs", "effective_scope"),
        ("panels/news/mod.rs", "scope_cores(b)"),
        ("panels/detects/mod.rs", "detection_core_visible"),
        ("panels/chart/trade.rs", "workspace_action_allows_core"),
        (
            "panels/exchange_books/adapter.rs",
            "workspace_action_allows_core",
        ),
        (
            "panels/exchange_books/access.rs",
            "workspace_action_allows_core",
        ),
        ("panels/exchange_books/panel.rs", "CoreAccess::of"),
        (
            "panels/chart/market_actions.rs",
            "workspace_action_allows_core",
        ),
        (
            "panels/chart/render_input.rs",
            "workspace_action_allows_core",
        ),
        ("panels/assets/cache.rs", "query_cores"),
        ("panels/assets/render.rs", "scope_cores"),
        ("panels/report/mod.rs", "effective_core_ids"),
        ("panels/report/actions.rs", "effective_core_ids"),
        ("panels/report/controls.rs", "workspace_scope"),
        ("analytics/session.rs", "analytics_workspace_scope"),
        ("analytics/session.rs", "analytics_display_scope"),
        ("analytics/toolbar.rs", "analytics_core_filter_ids"),
        ("analytics/tuner/mod.rs", "strategy_selection_visible"),
        ("analytics/tuner/save.rs", "action_core_ids"),
        ("analytics/purge.rs", "purge_core_visible"),
        ("analytics/tuner/list/menu.rs", "action_core_ids"),
        ("strategies/state.rs", "singleton_strategy_scope"),
        ("strategies/state.rs", "singleton_display_cores"),
        ("strategies/logic.rs", "strategy_core_is_visible"),
        ("strategies/actions.rs", "strategy_core_is_visible"),
        ("strategies/versions.rs", "selected_key"),
        ("strategies/window.rs", "workspace_allows_reveal"),
        ("strategies/tree/ui.rs", "visible_strategy_cores"),
        ("strategies/tree/dialogs.rs", "strategy_core_is_visible"),
        ("strategies/tree/dnd.rs", "action_cores_visible"),
        (
            "strategies/tree/moon/strategy_row.rs",
            "strategy_core_is_visible",
        ),
    ];
    for (path, authority) in scoped {
        assert!(
            code_only(&read_src(path)).contains(authority),
            "{path} must route its Phase 4 consumer through {authority}"
        );
    }
    let tuner_save = code_only(&read_src("analytics/tuner/save.rs"));
    assert!(
        tuner_save.contains("write_source(store.core(core), target, self.action_core_ids())")
            && tuner_save.matches("self.checked_targets(").count() >= 3
            && tuner_save.contains("inline_current("),
        "Tuner must validate the entire live selection at preview and on Save or Copy"
    );
    let purge = code_only(&read_src("analytics/purge.rs"));
    assert!(
        purge.contains("purge_core_visible(view.action_core_ids(), self.core_uid)")
            && purge.contains("backend.strategy_group_allows(group, self.core_uid)")
            && purge.matches("self.guard_current(cx, step)?;").count() >= 5
            && purge.contains("Err(PurgeStop::Failed(step, PurgeFail::TargetChanged))"),
        "Analytics purge must revalidate its Auto core before every later read, wait, and command"
    );

    let assets = code_only(&read_src("panels/assets/mod.rs"));
    assert!(
        assets.contains("let AssetsScope::Group(group) = &self.scope else")
            && assets.contains("return None;"),
        "global Assets must remain deliberately aggregate"
    );
    let report = code_only(&read_src("panels/report/mod.rs"));
    assert!(
        report.contains("if self.standalone") && report.contains("return None;"),
        "Analytics-owned standalone Report must retain its explicit historical scope"
    );
    let detects = code_only(&read_src("panels/detects/mod.rs"));
    let ingest = code_only(braced_body(&detects, "fn ingest("));
    assert!(
        ingest.contains(".filter(|s| s.group == self.group)")
            && !ingest.contains("effective_workspace_scope"),
        "Detects ingest and cursors must stay group-wide; availability and membership apply at presentation"
    );
    let backend = read_backend();
    let feed_scope = code_only(braced_body(
        &backend,
        "pub(crate) fn group_workspace_scope(",
    ));
    assert!(
        feed_scope.contains(
            "self.live_workspace_scope(group, crate::workspace::RetainedCoreScope::All, None)"
        ) && detects.contains("b.group_workspace_scope(&self.group)"),
        "Detects must show the live displayed group without applying the Auto rail selection"
    );
}

/// `analytics/query.rs:AnalyticsView::action_core_ids` must not fall back to `display_scope`;
/// adding that fallback would make Save, Copy, or purge write through an unconfirmed Classic
/// membership boundary instead of preserving Classic's unconfined action authority.
#[test]
fn analytics_classic_display_membership_never_becomes_action_authority() {
    let analytics = code_only(&read_src("analytics/query.rs"));
    let action = code_only(braced_body(
        &analytics,
        "pub(in crate::analytics) fn action_core_ids(&self)",
    ));
    let selected = code_only(braced_body(&analytics, "fn cores_selected(&self)"));

    assert!(
        !action.contains("display_scope"),
        "Classic display membership must stay outside Analytics write/action authority"
    );
    assert!(
        selected.contains("self.read_core_ids()") && selected.contains("self.hidden_core_ids()"),
        "Analytics queries must combine the read pin with the Classic hidden-core narrowing"
    );
}

/// `analytics/session.rs:analytics_display_scope` and `strategies/state.rs:singleton_strategy_scope`
/// must retain the Classic display-membership path; removing its guard or reverting either body to
/// `singleton_workspace()` makes every Classic member visible again despite workspace membership.
#[test]
fn singleton_classic_membership_uses_display_authority_without_changing_auto_scope() {
    let analytics = code_only(&read_src("analytics/session.rs"));
    let analytics_display = code_only(braced_body(&analytics, "fn analytics_display_scope("));
    assert!(
        analytics_display
            .contains("backend.display_preset(crate::workspace::DisplayOwner::Singleton)")
            && analytics_display
                .contains("preset != Some(moon_core::config::WorkspaceMode::Classic)")
            && analytics_display.contains("hidden_core_ids.is_empty()"),
        "Analytics must read Classic membership only from the singleton display preset and leave unaffected states unscoped"
    );

    let strategies = code_only(&read_src("strategies/state.rs"));
    let display = code_only(braced_body(&strategies, "fn singleton_display_cores("));
    let singleton = code_only(braced_body(&strategies, "fn singleton_strategy_scope("));
    assert!(
        display.contains("b.display_preset(crate::workspace::DisplayOwner::Singleton)")
            && display.contains("excluded.then_some(shown)"),
        "Strategies must derive a Classic display scope only when membership actually excludes a core"
    );
    assert!(
        singleton.contains("b.singleton_workspace()")
            && singleton.contains("singleton_display_cores(b)"),
        "Strategies must preserve its Auto singleton scope before falling through to Classic display membership"
    );
}

/// Removing the mode guard from `Backend::store_classic_dock_state`, or bypassing the helper from
/// Orders/Alerts persistence, would serialize Auto topology and temporary panels into Classic.
#[test]
fn panel_payload_persistence_cannot_overwrite_classic_from_auto() {
    let backend = code_only(&read_backend());
    let helper = code_only(braced_body(
        &backend,
        "pub(crate) fn store_classic_dock_state(",
    ));
    assert!(
        helper.contains("if self.workspace_mode(&group) == WorkspaceMode::AutoTrading {")
            && helper.contains("return false;")
            && helper.find("WorkspaceMode::AutoTrading").unwrap()
                < helper.find("self.dock_states.entry(").unwrap()
    );

    let store = helper
        .find("stored.store(state, self.manual_fits.get(&group))")
        .expect("persist the dump with its fit");
    assert!(
        store
            < helper
                .find("fingerprint(&stored.dock)")
                .expect("manual signature")
    );
    let persist = code_only(&read_src("persistence/dock_persist.rs"));
    let writer = braced_body(&persist, "pub(crate) fn store(");
    assert!(
        writer
            .find("fit.restore(&mut dump)")
            .expect("undo temporary fit")
            < writer.find("self.dock = dump;").expect("persist dump")
    );
    for path in ["panels/orders/persist.rs", "panels/alerts/mod.rs"] {
        let source = code_only(&read_src(path));
        assert!(source.contains("b.store_classic_dock_state(group, state);"));
        assert!(!source.contains("b.dock_states.insert(group, state);"));
    }
}

/// Catches moving delayed row, menu, picker, and scan callbacks outside the live workspace guard;
/// after an Auto A-to-B switch they must refuse the captured A target before their first effect.
#[test]
fn delayed_workspace_actions_revalidate_inside_the_dispatch_path() {
    let compact = |source: &str| {
        code_only(source)
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
    };
    let backend = read_backend();
    let authority = compact(braced_body(
        &backend,
        "pub(crate) fn workspace_action_allows_core(",
    ));
    assert!(
        authority.contains("WorkspaceMode::AutoTrading")
            && authority.contains("effective_workspace_scope(")
            && authority.contains(".contains(core)"),
        "the shared action guard must preserve Classic/unscoped behavior and test current Auto membership"
    );

    let coin_menu = read_src("controls/coin_menu.rs");
    let menu_builder = compact(braced_body(&coin_menu, "fn build_items("));
    let order_actions = read_src("controls/coin_menu/own.rs");
    let menu_guard = compact(braced_body(&coin_menu, "fn workspace_action_allows_cores("));
    assert!(
        menu_guard.contains("backend.workspace_action_allows_core(group,*core)"),
        "every order action built here must revalidate all captured cores atomically"
    );
    // The immunity actions sit one level down: the builder reaches them through their submenu.
    let immunity = compact(braced_body(&order_actions, "fn immunity("));
    assert!(
        menu_builder.contains("own::immunity("),
        "the order menu must offer the immunity submenu"
    );
    for (action, reached) in [
        ("order_edit", menu_builder.contains("own::order_edit(")),
        ("join_sells", menu_builder.contains("own::join_sells(")),
        ("split_order", menu_builder.contains("own::split_order(")),
        ("cancel_order", menu_builder.contains("own::cancel_order(")),
        ("immune_order", immunity.contains("immune_order(")),
        ("immune_market", immunity.contains("immune_market(")),
    ] {
        assert!(
            reached
                && compact(braced_body(&order_actions, &format!("fn {action}("))).contains(
                    "workspace_action_allows_cores(b,workspace_group.as_deref(),&[core])"
                ),
            "the {action} menu callback must revalidate the captured workspace and core"
        );
    }

    let orders = read_src("panels/orders/table.rs");
    let stop_toggle = compact(braced_body(&orders, "fn flag_toggle_cell("));
    let stop_guard = stop_toggle
        .find("b.workspace_action_allows_core(Some(&group),core)")
        .expect("Orders stop toggle must revalidate its rendered core");
    let stop_send = stop_toggle
        .find("b.session.set_order_stop(core,uid,kind,!on)")
        .expect("Orders stop toggle must retain its command");
    let stop_overlay = stop_toggle
        .find("this.stop_overlay.insert(")
        .expect("Orders stop toggle must retain its optimistic overlay");
    assert!(
        stop_guard < stop_send && stop_send < stop_overlay,
        "Orders must authorize and send before drawing an optimistic state for a stale target"
    );

    let alerts = read_src("panels/alerts/table.rs");
    let alert_commit = compact(braced_body(&alerts, "fn commit_core("));
    let settings = compact(braced_body(&alerts, "fn settings_popover("));
    assert!(
        alert_commit.contains("workspace_action_allows_core(Some(&self.group),core)")
            && settings
                .contains("workspace_action_allows_core(Some(&toggle_group),toggle_target.core)",)
            && settings.contains("WorkspaceAuthority::Group(ctx.group.clone())"),
        "Alerts row and figure-settings callbacks must share current group authority"
    );

    let figstyle = read_src("figstyle/mod.rs");
    for writer in ["fn edit_style(", "fn edit_switch("] {
        assert!(
            compact(braced_body(&figstyle, writer)).contains("if!authority.allows(b,target)"),
            "{writer} must refuse stale Alerts-owned figure writes"
        );
    }

    let trade_log = read_src("panels/report/trade_log.rs");
    let open_log = compact(braced_body(&trade_log, "pub(super) fn open_trade_log("));
    assert!(
        open_log.contains("scan_entity.upgrade()")
            && open_log.contains("this.state=TradeLogState::Ready")
            && !open_log.contains("workspace"),
        "a read-only trade log must finish in its own surviving dialog after a group switch"
    );

    let news = read_src("panels/news/mod.rs");
    assert!(compact(braced_body(&news, "fn open_coin(")).contains("coin_open::open("));
    let opener = read_src("controls/coin_open.rs");
    let open = compact(braced_body(&opener, "pub(crate) fn open("));
    assert!(
        open.matches("open_on_main_if_authorized(Some(&group),")
            .count()
            == 2,
        "News direct and retained-picker navigation must revalidate the current Auto core"
    );

    let chart_tabs = compact(&read_src("chart_tabs/mod.rs"));
    assert!(
        chart_tabs.contains("this.handle_open_request(false,cx);")
            && chart_tabs.contains("this.handle_open_request(true,cx);"),
        "ChartTabs must consume startup-pending requests without activation and live requests with it"
    );
}

/// Catches restoring the Auto header popover branch or its remembered-Classic fallback in
/// `chrome/terminal_chrome.rs:core_selector`; the header would become a second server selector and
/// Overview would misleadingly display the Classic server.
#[test]
fn auto_header_core_is_a_passive_overview_aware_indicator() {
    let chrome = code_only(&read_src("chrome/terminal_chrome.rs"));
    let header = braced_body(&chrome, "pub fn header(");
    let ordered = code_only(&read_src("chrome/terminal_chrome/ordered.rs"));
    let controls = code_only(&read_src("chrome/controls/header.rs"));
    let widths = code_only(&read_src("chrome/terminal_chrome/widths.rs"));
    let measured = braced_body(&widths, "fn measure(");
    let selector = braced_body(&chrome, "fn core_selector(");
    let choice = braced_body(braced_body(&chrome, "impl CoreSelector"), "fn read(");
    let face = braced_body(braced_body(&chrome, "impl CoreFace"), "fn render(");
    let pill = braced_body(&chrome, "fn header_core_pill(");
    let fit = code_only(&read_src("chrome/terminal_chrome/fit.rs"));
    let probe = braced_body(&fit, "impl ScaleProbe");
    assert!(
        choice.contains("let auto = b.workspace_mode(group) == WorkspaceMode::AutoTrading")
            && choice.contains("let active = if auto {\n            b.valid_auto_workspace_core(group)\n        } else {\n            b.active_trade_core(group)\n        };")
            && choice.contains("t!(\"workspace.overview\").to_string()")
            && choice.contains("name: raw_active_name")
            && choice.contains("dot: dot_color")
            && face.contains("header_core_pill(&self.name, self.dot, self.auto, chrome_width, p, cx)")
            && pill.contains(".disabled(auto)")
            && pill.contains(".caret(false)")
            && pill.contains("if !auto"),
        "Auto must render a passive scope pill from its own selected core or Overview"
    );
    assert!(
        header.contains("core: CoreSelector::read(b, group, p).face,")
            && header.contains("widths.measure(labels, account, &ticker, clock, window, cx)")
            && measured.contains("last.labels == labels")
            && measured.contains("labels.core.render(width, p, cx)")
            && header.contains("ordered::compose(&request, &native, p, window, cx)")
            && braced_body(&ordered, "fn compose(").contains("host.header_control(")
            && braced_body(braced_body(&controls, "fn header_control("), "CORE =>").contains(
                "header::core_selector(&group, &backend, place, state.open, available, p, cx)"
            )
            && selector.contains("let choice = CoreSelector::read(b, group, p);")
            && selector.contains("choice.face.render(chrome_width, p, cx)")
            && selector.contains("let auto = choice.face.auto;")
            && selector.contains("if auto {\n        return pill.into_any_element();")
            && braced_body(probe, "fn new(")
                .contains("core: CoreSelector::read(b, group, MoonPalette::active(cx)).face")
            && braced_body(probe, "fn measure(").contains("self.core.render(width, p, cx)")
            && braced_body(probe, "fn measure(")
                .contains("ordered.widths(faces, self.core.render(width, p, cx), window, cx)"),
        "the live selector and every candidate zoom must use the same scope and face"
    );
}

/// Catches removing `flex_none` from either explicit-height chrome row; the larger Auto body can
/// then shrink the header or toolbar and make both rows jump when the mode toggle changes.
#[test]
fn fixed_header_rows_cannot_flex_shrink_between_modes() {
    let chrome = code_only(&read_src("chrome/terminal_chrome.rs"));
    let header = code_only(braced_body(&chrome, "pub fn header("));
    let toolbar_src = code_only(&read_unsplit("controls/toolbar.rs"));
    let toolbar = code_only(braced_body(&toolbar_src, "pub fn toolbar("));
    assert!(
        header.contains(".h(design::header_height_px(cx))\n        .flex_none()"),
        "the explicit-height header must be a non-shrinking flex child"
    );
    assert!(
        toolbar.contains(".h(px(design::toolbar_height(cx)))\n        .flex_none()"),
        "the explicit-height toolbar must be a non-shrinking flex child"
    );
}

/// Rebuilding `Backend::configured_workspace_scope` from live sessions would make an all-offline
/// Report query use the fleet, while using availability or membership helpers would reintroduce liveness.
#[test]
fn configured_workspace_scope_is_derived_from_configuration_not_sessions() {
    let backend = code_only(&read_backend());
    let configured = code_only(braced_body(
        &backend,
        "pub(crate) fn configured_workspace_scope(",
    ));

    assert!(
        configured.contains(".servers") && configured.contains("is_configured_active()"),
        "configured scope must enumerate configured servers and use configuration activity"
    );
    for forbidden in [
        "group_cores(",
        "core_belongs_to_group(",
        ".is_available()",
        "live_session",
    ] {
        assert!(
            !configured.contains(forbidden),
            "configured scope must not derive its universe through {forbidden}"
        );
    }
}

// ---- goal B: Auto workspace rail (breakage-proof AUTHOR Task, run_06f99d9f96b9) ----
//
// Every test below is authored against plan-B.md before the implementation lands, so each pins
// literal source text taken verbatim from the plan rather than from code that exists yet. That
// text is a best-effort guess at what the implementer will write, not a confirmed shape: repair,
// never re-author, at the PROVE Task once the real diff exists.

/// A1 (band A) — a silent alarm is worse than no alarm: the rail summary's problem segment must
/// resolve to the danger colour whenever the roster's `problem` count is non-zero and fall back to
/// `text_muted` at zero, and it must stay clip-safe (`min_w_0` + `truncate`) like its sibling
/// segments. `crates/moon-ui-gpui/src/shell/workspace.rs::workspace_rail`, summary block.
///
/// PROVE-repaired: the real gate is `let has_problem = roster.summary.problem > 0;` feeding
/// `problem_color`, not an inline `if problem > 0` (AUTHOR's guess from the plan text).
///
/// RE-PROVE-repaired: the segment is no longer bare — both segments used to share gpui's default
/// `flex_shrink: 1.0`, which taffy 0.10.1 distributes PROPORTIONALLY across negative space, so the
/// short `проблем: N` segment ellipsized at the same percentage as the long `cores_ready` sibling
/// and lost its digit first (the opposite of the old "the longer sibling absorbs shrink" claim).
/// The fix pins an explicit `.flex_shrink(design::RAIL_ALARM_SHRINK)`, strictly between `0.0` and
/// `cores_ready`'s implicit `1.0`, so `cores_ready` now absorbs shrink first for real. This test
/// now also pins that mechanism: deleting the `.flex_shrink(..)` call, or widening the constant
/// back to `1.0`, must redden it — that is exactly the defect the repair closed.
///
/// RE-PROVE-repaired again, after the rail-summary layout fix: the segment chain no longer opens
/// with `.child(` — the summary's segments moved off a nested `h_flex()` row and onto a plain
/// `Vec<AnyElement>` handed to the wrapper's `.children(..)`, so the alarm chain is pinned on its
/// own instead of as a `.child(...)` call.
///
/// Future edit that must redden this: change `roster.summary.problem > 0` to `> 1`, drop the
/// `danger_color` branch so every segment renders `text_muted`, or delete the
/// `.flex_shrink(design::RAIL_ALARM_SHRINK)` call / raise the constant to `1.0`.
#[test]
fn rail_summary_problem_segment_alarms_in_danger_colour_and_resists_truncation() {
    let design = read_unsplit("design.rs");
    let alarm_shrink = parse_f32_const(&design, "RAIL_ALARM_SHRINK")
        .expect("design.rs must define RAIL_ALARM_SHRINK as a goal-B token");
    assert!(
        0.0 < alarm_shrink && alarm_shrink < 1.0,
        "RAIL_ALARM_SHRINK ({alarm_shrink}) must sit strictly between 0.0 and cores_ready's \
         implicit default flex_shrink of 1.0, or the alarm segment loses its shrink-priority edge"
    );

    let workspace = code_only(&read_shell_workspace());
    let rail = braced_body(&workspace, "fn workspace_rail(")
        .split_whitespace()
        .collect::<String>();
    assert!(
        rail.contains(
            "lethas_problem=roster.summary.problem>0;letproblem_color=ifhas_problem{design::danger_color(p)}else{p.text_muted};"
        ),
        "the alarm segment's colour must branch on the roster's problem count: danger above zero, \
         muted at zero"
    );
    let alarm = rail
        .find(
            "div().min_w_0().truncate().flex_shrink(design::RAIL_ALARM_SHRINK).text_color(rgb(problem_color))"
        )
        .expect(
            "the alarm segment must stay clip-safe (min_w_0 + truncate), explicitly \
             shrink-guarded via RAIL_ALARM_SHRINK, and driven by problem_color",
        );
    let tooltip = rail
        .find(".tooltip(")
        .expect("the summary block must still carry its tooltip");
    assert!(
        alarm < tooltip,
        "the alarm segment must render inside the summary block, before its tooltip is attached"
    );
}

/// A3 (band B) — a problem core's status dot must render larger than a ready core's, in every
/// rail density, or the operator loses the one enlargement cue that used to live only in colour.
/// `crates/moon-ui-gpui/src/shell/workspace.rs::render_rail_item`, the `RailItem::Core` arm.
///
/// NAME-ONLY item, anchor corrected but NOT mutation-proven (out of the PROVE Task's TOP-2 cap):
/// the real gate is `matches!(row.status, WorkspaceCoreStatus::Unavailable | WorkspaceCoreStatus::Problem)`,
/// not a bare `row.status == WorkspaceCoreStatus::Problem` (AUTHOR's guess from the plan text) —
/// the implementer deliberately widened enlargement to `Unavailable` too (source comment beside
/// it: "Enlarges for every status the summary's `problem` count includes"), while colour stays
/// `Problem`-only via `workspace_status_color`, untouched by this change.
///
/// Future edit that must redden this: delete the `+ design::RAIL_PROBLEM_DOT_STEP` term, or drop
/// `Unavailable` from the `matches!` guard, so an enlarged-eligible dot renders at
/// `metrics.dot_size`. `core_rail_metrics(density)` already varies `dot_size` per density, so this
/// contract holds identically at every density without density itself being named here.
#[test]
fn rail_problem_core_dot_is_larger_than_the_ready_dot_in_every_density() {
    let workspace = code_only(&read_shell_workspace());
    let render = braced_body(&workspace, "fn render_rail_item(");
    let core_start = render
        .find("RailItem::Core {")
        .expect("render_rail_item must keep an explicit Core arm");
    let core_arm = render[core_start..].split_whitespace().collect::<String>();
    assert!(
        core_arm.contains(
            "letdot_size=ifmatches!(row.status,WorkspaceCoreStatus::Unavailable|WorkspaceCoreStatus::Problem){metrics.dot_size+design::RAIL_PROBLEM_DOT_STEP}else{metrics.dot_size};"
        ),
        "a Problem- or Unavailable-status dot must render metrics.dot_size + RAIL_PROBLEM_DOT_STEP; \
         a Ready dot must keep metrics.dot_size unchanged"
    );
}

/// A4 (band B) — a core's name is the user's data and must render verbatim: a product rule, not a
/// cosmetic choice, so it must never be recoloured by connection status; only the dot and the
/// (Full-only) status label carry colour. Same `RailItem::Core` arm as A3.
///
/// Future edit that must redden this: add `.text_color(rgb(dot))` to the name div (plan-B.md
/// explicitly forbids this: "the name div gets no colour — never colour the user's core name").
#[test]
fn rail_core_name_is_never_recoloured_by_status() {
    let workspace = code_only(&read_shell_workspace());
    let render = braced_body(&workspace, "fn render_rail_item(");
    let core_start = render
        .find("RailItem::Core {")
        .expect("render_rail_item must keep an explicit Core arm");
    let core_arm = render[core_start..].split_whitespace().collect::<String>();
    assert!(
        core_arm.contains(".child(div().flex_1().min_w_0().truncate().child(name))"),
        "the name's own div chain must carry no colour call between .truncate() and .child(name)"
    );
}

/// A5 (band C) — the rail's hover state must stay visibly weaker than its selected state but
/// strictly above zero, and hover must remain gated behind `selectable` so a disabled row never
/// highlights. `crates/moon-ui-gpui/src/controls/core_rail.rs::rail_row_base`, plus the two new
/// `design.rs` alpha tokens (plan-B.md Step 0).
///
/// Future edit that must redden this: set `RAIL_ROW_HOVER_ALPHA` to `0.0`, or move `.hover(..)`
/// outside `.when(selectable, ..)` so a disabled row also highlights.
#[test]
fn rail_hover_alpha_sits_strictly_between_zero_and_selected_and_stays_selectable_gated() {
    let design = read_unsplit("design.rs");
    let hover = parse_f32_const(&design, "RAIL_ROW_HOVER_ALPHA")
        .expect("design.rs must define RAIL_ROW_HOVER_ALPHA as a goal-B token");
    let selected = parse_f32_const(&design, "RAIL_ROW_SELECTED_ALPHA")
        .expect("design.rs must define RAIL_ROW_SELECTED_ALPHA as a goal-B token");
    assert!(
        0.0 < hover && hover < selected,
        "hover ({hover}) must sit strictly between 0.0 and the selected alpha ({selected})"
    );

    let workspace = code_only(&read_src("controls/core_rail.rs"));
    let row_base = braced_body(&workspace, "fn rail_row_base(")
        .split_whitespace()
        .collect::<String>();
    let guard = row_base
        .find(".when(selectable,")
        .expect("hover chrome must stay gated behind the selectable guard");
    let hover_call = row_base
        .find(".hover(")
        .expect("the row must still paint a hover state");
    let guard_close = row_base[guard..]
        .find("})")
        .map(|offset| guard + offset)
        .expect("the selectable guard closure must close");
    assert!(
        guard < hover_call && hover_call < guard_close,
        ".hover( must remain inside the .when(selectable, ..) closure, not applied unconditionally"
    );
}

/// Reverting Auto close permission or dropping `rehome_auto_panel_from_user` from
/// `shell/init.rs:PanelCloseRequested` must fail: a stale Auto split would persist outside the
/// tab strip and leave the user back at deleting cfg files to recover it.
#[test]
fn auto_close_routes_a_split_panel_back_to_its_home_strip() {
    let workspace = code_only(&read_shell_workspace());
    let init = code_only(&read_src("shell/init.rs"));
    let auto_branch = workspace
        .split("WorkspaceMode::AutoTrading =>")
        .nth(1)
        .and_then(|tail| tail.split("WorkspaceMode::Classic =>").next())
        .expect("workspace mode application must retain its Auto branch");
    let close_arm = init
        .split("DockEvent::PanelCloseRequested")
        .nth(1)
        .and_then(|tail| tail.split("DockEvent::PanelActivated").next())
        .expect("dock event routing must retain the panel-close arm");

    assert!(
        auto_branch.contains("dock.set_close_allowed(true, dock_cx)")
            && close_arm.contains("this.rehome_auto_panel_from_user(panel_name, cx)"),
        "Auto close must remain enabled and route through topology-level re-homing"
    );
}
