//! Static contracts for the dock chrome shared by every panel (Goal C): the pinned-scope chip,
//! the one footer rule, and the toolbar band `detects/popup.rs` shares with its siblings.
//!
//! `panels/common.rs` is consumed by five panel hosts and six footers at once, so nothing here
//! belongs to any single panel's own module — it is the shared surface itself.

use super::support::*;

/// `panels/common.rs::pinned_scope_label`'s label child must stay `.min_w_0().truncate()`.
///
/// Mutation: drop either call from the label child. Consequence: a long pinned core name
/// overflows a narrow (~400 px) dock instead of clipping, pushing the sibling toolbar controls
/// off screen — and five panels inherit the chip at once, so one dropped clamp regresses all of
/// them together.
#[test]
fn pinned_scope_label_stays_clipped() {
    let common = code_only(&read_src("panels/common.rs"));
    let label = braced_body(&common, "fn pinned_scope_label(");
    assert!(
        label.contains(".min_w_0()") && label.contains(".truncate()"),
        "pinned_scope_label's label child must keep both .min_w_0() and .truncate()"
    );
}

/// `pinned_scope_label` is a STATIC, non-interactive chip — the host owns the tooltip and the
/// selection stays workspace-owned.
///
/// Mutation: add an `.on_click(` / `.hover(` / `.cursor_pointer()` to it. Consequence: a scope
/// the workspace owns becomes clickable and can silently rewrite the retained Classic selection;
/// `core_host.rs:98 core_selection_pinned`'s guard is only the second half of that defence, so a
/// clickable chip would reopen the hole from the other side.
#[test]
fn pinned_scope_label_stays_non_interactive() {
    let common = code_only(&read_src("panels/common.rs"));
    let label = braced_body(&common, "fn pinned_scope_label(");
    assert!(
        !label.contains(".on_click(")
            && !label.contains(".hover(")
            && !label.contains(".cursor_pointer()"),
        "pinned_scope_label must stay a static chip: no .on_click(, .hover(, or .cursor_pointer()"
    );
}

/// `panels/common.rs::footer_row` must carry a height floor.
///
/// Mutation: drop `min_h(panel_band_min_h_px(cx))`. Consequence: footer height jumps between
/// panels — the one carrying a Micro button sits taller than the ones carrying only text — which
/// is the exact inconsistency this change removes.
#[test]
fn footer_row_keeps_its_height_floor() {
    let common = code_only(&read_src("panels/common.rs"));
    let footer_row = braced_body(&common, "fn footer_row(");
    assert!(
        footer_row.contains("min_h(design::panel_band_min_h_px(cx))"),
        "footer_row must keep min_h(design::panel_band_min_h_px(cx)) or footer heights drift again"
    );
}

/// Every footer that adopts the shared helper must keep adopting it — the "one footer rule" is
/// only a rule while every site actually calls the shared builder.
///
/// Mutation: a panel keeps (or a new panel grows) its own hand-rolled
/// `h_flex()....px_2().py_1()` footer container instead of `common::footer_row` /
/// `common::footer_caption`. Consequence: the one-footer rule silently stops being one rule, one
/// site at a time. The five footers are `report/render.rs`, `assets/table.rs`,
/// `orders/render.rs`, `news/mod.rs`, and `assets/balances.rs`'s caption path.
/// Core Status dropped its footer; its scope marker lives on the health strip.
#[test]
fn every_footer_adopts_the_shared_footer_helpers() {
    let sites: [(&str, &str); 5] = [
        ("panels/report/render.rs", "footer_row("),
        ("panels/assets/table.rs", "footer_row("),
        ("panels/orders/render.rs", "footer_row("),
        ("panels/news/mod.rs", "footer_row("),
        ("panels/assets/balances.rs", "footer_caption("),
    ];
    for (path, needle) in sites {
        let source = code_only(&read_src(path));
        assert!(
            source.contains(needle),
            "{path} must adopt the shared `{needle}` helper rather than a hand-rolled footer \
             container of its own"
        );
    }
}

/// `panels/common.rs::pinned_scope_host` must actually wrap the chip in the tooltip that explains
/// why the pinned selector cannot be clicked — the tooltip host the fix barrier factored OUT of
/// all seven call sites into this one place.
///
/// Mutation: drop the `.tooltip(...)` call. Consequence: every pinned selector across Report,
/// Orders, Assets, Core Status, Alerts, and both Log hosts silently stops explaining itself at
/// once — a single dropped line regresses all seven, which is the entire reason the shared host
/// exists.
#[test]
fn pinned_scope_host_keeps_its_tooltip() {
    let common = code_only(&read_src("panels/common.rs"));
    let host = braced_body(&common, "fn pinned_scope_host(");
    assert!(
        host.contains(".tooltip(text_tooltip(")
            && host.contains("workspace.scope.pinned_hint")
            && host.contains("scope = label.clone()")
            && host.contains(".child(pinned_scope_label(chip_id, label, width, p, cx))"),
        "pinned_scope_host must wrap the chip in the shared tooltip, or every pinned selector \
         stops explaining itself at once"
    );
}

/// `design::action_control_h_value` and `design::glyph_btn_w` must read the SAME upstream MoonUI
/// metric — `glyph_btn_w` now delegates straight to `action_control_h_value`, which itself reads
/// the control tier's `control_metrics().height` rather than a hand-copied literal. Source vs
/// source, not a constant compared against its own literal: this is the one oracle available for
/// either, since neither can be checked against the private `MoonButtonMetrics` directly.
///
/// Mutation: re-fork them — give `glyph_btn_w` its own literal instead of delegating, or have
/// `action_control_h_value` stop reading `CONTROL_TIER.control_metrics().height`. Consequence:
/// the pinned chip (sized off `glyph_btn_w`) stops matching the control-tier controls standing
/// beside it in the same row — a drift neither function's own body would ever reveal by itself.
#[test]
fn action_control_h_value_agrees_with_glyph_btn_w() {
    let design = code_only(&read_unsplit("design.rs"));
    let action = braced_body(&design, "fn action_control_h_value(");
    let glyph = braced_body(&design, "fn glyph_btn_w(");
    assert!(
        action.contains("CONTROL_TIER.control_metrics().height")
            && glyph.contains("action_control_h_value(cx)"),
        "glyph_btn_w must delegate to action_control_h_value, which must read the control \
         tier's own control_metrics — anything else re-forks the two Action metrics this goal \
         exists to unify"
    );
}

/// The two new locale keys Goal C lands must each carry every shipped language.
///
/// Mutation: land `workspace.scope.pinned_hint` or `assets.refresh_hint` with `ru` only.
/// Consequence: the per-language dictionaries are compiled by the `i18n!` proc macro, so a key
/// missing in one language surfaces at runtime as the raw key rather than as a build error.
#[test]
fn goal_c_locale_keys_carry_all_three_languages() {
    let cases = [
        ("workspace", "workspace.scope.pinned_hint"),
        ("assets", "assets.refresh_hint"),
    ];
    for (area, key) in cases {
        assert_locale_key_in_every_language(area, key);
    }
}

/// `panels/detects/popup.rs::toolbar` must stay on the shared `panel_band` chrome, and
/// `p.tabbar` must have no other use in the crate once it lands.
///
/// Mutation: reintroduce a hard-coded `.h(design::fit_h_px(cx, 28.0` or `.bg(rgb(p.tabbar))`
/// there. Consequence: the Detects band misaligns with every sibling tab again — the defect this
/// change fixes. `p.tabbar` is expected to have no other use in the crate after this change; a
/// contract on that is cheap.
#[test]
fn detects_toolbar_keeps_the_shared_band_and_drops_tabbar() {
    let popup = code_only(&read_src("panels/detects/popup.rs"));
    let toolbar = braced_body(&popup, "fn toolbar(");
    assert!(
        !toolbar.contains("design::fit_h_px(cx, 28.0") && !toolbar.contains(".bg(rgb(p.tabbar))"),
        "Detects' toolbar must not reintroduce its own hard-coded height or tabbar background"
    );
    assert!(
        toolbar.contains("panel_band("),
        "Detects' toolbar must adopt the shared panel_band chrome"
    );

    let mut sources = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    let hits: Vec<String> = sources
        .iter()
        .filter_map(|path| {
            let text = fs::read_to_string(path).ok()?.replace("\r\n", "\n");
            code_only(&text)
                .contains("p.tabbar")
                .then(|| path.display().to_string())
        })
        .collect();
    assert!(
        hits.is_empty(),
        "p.tabbar is expected to have no remaining use once Goal C lands; found in {hits:?}"
    );
}

/// Every `MoonDataTable::new` builder must apply `design::table_style(p)`.
///
/// Breakage this pins: add a fifteenth table, or remove this adapter from one of the fourteen named
/// builders. Its column headers would then fall back to the low-contrast muted ink while every
/// sibling table remains readable, making the missing call look like a panel-local rendering bug.
#[test]
fn every_data_table_applies_the_chrome_header_style() {
    const TABLES: [(&str, &str); 14] = [
        // The expert window's observer table (hang watchdog, #1173).
        ("core_expert/pages/special/watchdog.rs", "fn table("),
        ("panels/alerts/table.rs", "pub(super) fn table("),
        ("panels/assets/table.rs", "pub(super) fn assets_table("),
        // The Coins panel's chart-core coin table.
        ("panels/coins/mod.rs", "fn render("),
        (
            "panels/core_status/problems.rs",
            "pub(super) fn problems_view(",
        ),
        (
            "panels/core_status/table.rs",
            "pub(super) fn core_status_table(",
        ),
        (
            "panels/core_status/updates_list.rs",
            "pub(super) fn updates_table(",
        ),
        ("panels/core_status/warnings.rs", "fn alarms_table("),
        // The Backtest page's sets with their weights.
        (
            "analytics/tuner/ticks/tapes/manage/table.rs",
            "pub(super) fn sets_grid(",
        ),
        ("panels/orders/table.rs", "pub(super) fn orders_table("),
        ("panels/report/render.rs", "pub(super) fn table_el("),
        (
            "screener/view.rs",
            "fn table(&self, cx: &mut Context<Self>)",
        ),
        ("strategies/distribution/trades.rs", "fn trades_table("),
        // The Triggers tab's key × core matrix.
        ("strategies/triggers/matrix.rs", "fn matrix_table("),
    ];

    let mut sources = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    let table_count: usize = sources
        .iter()
        // Sibling layout probes use real tables without adding a production table surface.
        .filter(|path| {
            path.file_name().is_none_or(|name| name != "tests.rs")
                && !path.components().any(|part| part.as_os_str() == "tests")
        })
        .map(|path| {
            let source = fs::read_to_string(path)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
            code_only(&source).matches("MoonDataTable::new(").count()
        })
        .sum();
    assert_eq!(
        table_count, 14,
        "the fourteen planned MoonDataTable builders are the complete app-side table surface"
    );

    for (path, signature) in TABLES {
        let source = code_only(&read_src(path));
        assert_eq!(
            source.matches("MoonDataTable::new(").count(),
            1,
            "{path} must contain exactly one MoonDataTable builder"
        );
        let body = braced_body(&source, signature);
        assert_eq!(
            body.matches("MoonDataTable::new(").count(),
            1,
            "{path}:{signature} must retain its one table builder"
        );
        let _builder_chain = chain_between(
            body,
            "MoonDataTable::new(",
            ".style(design::table_style(p))",
            path,
        );
    }
}

/// `design::chrome_label_color` and `design::table_style` must preserve the contrast lift.
///
/// Breakage this pins: simplify the label helper back to muted or dim ink, or theme the table
/// style before MoonUI applies its runtime palette. Muted ink loses the light-theme contrast floor,
/// while dim ink can erase the active-versus-inactive distinction in the dark palette.
#[test]
fn chrome_label_helpers_keep_the_single_contrast_lift() {
    let design = code_only(&read_unsplit("design.rs"));
    let label_color = braced_body(&design, "fn chrome_label_color(");
    assert!(
        label_color.contains("p.text_soft"),
        "chrome_label_color must select text_soft for the chrome contrast lift"
    );
    for rejected in ["p.text_muted", "p.text_dim"] {
        assert!(
            !label_color.contains(rejected),
            "chrome_label_color must not regress to {rejected}"
        );
    }

    let table_style = braced_body(&design, "fn table_style(");
    assert!(
        table_style.contains("header_text: chrome_label_color(p)"),
        "table_style must route header ink through chrome_label_color"
    );
    assert!(
        !table_style.contains(".themed("),
        "table_style must leave runtime palette resolution to MoonDataTable"
    );
}

/// Broadening `shell/workspace.rs:drain_dock_layout_reset` into a config or detached-window clear
/// must fail: Reset panel layout would silently erase table preferences, saved servers, or a
/// detached window instead of only rebuilding the current workspace layout.
#[test]
fn dock_layout_reset_changes_only_layout_authorities() {
    let workspace = code_only(&read_shell_workspace());
    let docks = code_only(&read_src("shell/docks.rs"));
    let drain = braced_body(&workspace, "fn drain_dock_layout_reset(");
    let classic = braced_body(&docks, "fn reset_classic_dock_layout(");
    let classic_compact = classic.split_whitespace().collect::<String>();

    let ordered = drain
        .split_once("self.reset_preset_dock(window, cx)")
        .map(|(_, fallback)| fallback)
        .expect("reset must ask the active preset before any default layout");
    assert!(
        ordered.contains("default_auto_workspace_topology()")
            && ordered.contains("self.reset_classic_dock_layout(window, cx)"),
        "reset must select the existing default builder for Auto and the scoped Classic reset"
    );
    assert!(
        classic.contains("dock_states.remove(&group)")
            && classic_compact.contains("dock_split_slot.retain")
            && classic.contains("dock_placement_key_belongs_to(key, &group)")
            && classic.contains("default_classic_center(")
            && classic.contains("set_center("),
        "Classic reset must discard only its saved dock state, filter only its group's placements, and rebuild one default center"
    );
    for forbidden in [
        "table_sorts",
        "chart_specs",
        "config.save",
        "servers",
        "detached.retain",
        "detached.push",
        "settings_window",
    ] {
        assert!(
            !drain.contains(forbidden) && !classic.contains(forbidden),
            "reset must not touch {forbidden}; that state is outside panel-layout recovery"
        );
    }
}

/// Removing a tooltip field, either shared-resolver call, or a locale sibling must fail: an Auto
/// user would again see an unlabeled zoom-only dock control with no recovery hint after opening or
/// after changing language.
#[test]
fn dock_header_controls_and_reset_labels_keep_localized_tooltips() {
    let init = code_only(&read_src("shell/init.rs"));
    let render = code_only(&read_src("shell/render.rs"));
    let panel = code_only(&read_src("panels/buttons_panel/layout.rs"));
    let menu = braced_body(&panel, "fn overflow(");
    let overflow = code_only(&read_src("chrome/controls/overflow.rs"));
    let trigger = braced_body(&overflow, "fn more_trigger(");
    let face = braced_body(&overflow, "fn more_face(");
    assert!(
        menu.contains("Drawn::more_trigger(")
            && trigger.contains("more_face(id, p)")
            && face.contains(r#".tooltip(t!("toolbar.more_launchers")"#)
            && [menu, trigger]
                .iter()
                .all(|body| !body.contains(".tooltip("))
            && [menu, trigger, face]
                .iter()
                .all(|body| !body.contains("dock.ctl.overflow")),
        "the panel must retain the shared localized controls tooltip through both wrappers"
    );
    assert_locale_key_in_every_language("shell", "toolbar.more_launchers");
    let tooltips = braced_body(&init, "pub(super) fn resolved_dock_control_tooltips()");
    let construction = braced_body(&init, "let dock = cx.new(|cx|");
    let locale_refresh = braced_body(&render, "fn render(");

    for key in [
        "dock.detach_hint",
        "dock.ctl.zoom_in",
        "dock.ctl.zoom_out",
        "dock.ctl.close",
        "dock.ctl.overflow",
        "dock.ctl.add_tab",
    ] {
        assert!(
            tooltips.contains(key),
            "dock control tooltip must name {key}"
        );
    }
    assert!(
        !tooltips.contains("None"),
        "every dock header control must receive a non-empty tooltip"
    );
    assert!(
        construction.contains(
            "area.set_panel_control_tooltips(Self::resolved_dock_control_tooltips(), cx)"
        ) && locale_refresh.contains(
            "dock.set_panel_control_tooltips(Self::resolved_dock_control_tooltips(), dock_cx)"
        ),
        "construction and locale refresh must both install the complete shared tooltip bundle"
    );
    for key in [
        "dock.detach_hint",
        "dock.ctl.zoom_in",
        "dock.ctl.zoom_out",
        "dock.ctl.close",
        "dock.ctl.overflow",
        "dock.ctl.add_tab",
    ] {
        assert_locale_key_in_every_language("dock", key);
    }
    for key in [
        "iface.dock_reset",
        "iface.dock_reset_btn",
        "iface.dock_reset_tip",
    ] {
        assert_locale_key_in_every_language("interface", key);
    }
}
