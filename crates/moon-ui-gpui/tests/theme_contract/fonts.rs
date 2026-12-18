//! Static font-family contracts for data surfaces and paired width measurements.
//!
//! `moon-ui-gpui` is a binary crate, so these tests read render sources rather than importing
//! views. Each assertion names a data surface whose values users compare across rows or read as
//! figures; changing one to the UI family would make a font sweep silently corrupt that visual
//! distinction.

use super::support::{braced_body, chain_between, code_only, read_src};

/// Return one render-root body without permitting comments to satisfy a source contract.
fn render_root(source: &str, render_impl: &str) -> String {
    let render_impl = braced_body(source, render_impl);
    code_only(braced_body(render_impl, "fn render("))
}

/// The panel, window, and strategy-pane roots below contain data tables, figures, names, or logs.
///
/// Breakage: changing any listed render root from `design::mono()` to `design::ui_font()` makes
/// values and row comparisons proportional, so users can no longer scan aligned data reliably.
#[test]
fn data_render_roots_keep_the_mono_family() {
    for (path, render_impl, surface) in [
        (
            "shell/render.rs",
            "impl Render for Shell",
            "the Shell trade and status data",
        ),
        (
            "panels/log/view.rs",
            "impl Render for LogPanel",
            "log lines",
        ),
        (
            "panels/orders/render.rs",
            "impl Render for OrdersPanel",
            "order-table values",
        ),
        (
            "panels/report/render.rs",
            "impl Render for ReportPanel",
            "report rows",
        ),
        (
            "panels/report/trade_log/view.rs",
            "impl Render for TradeLog",
            "trade-log lines",
        ),
        (
            "panels/assets/render.rs",
            "impl Render for AssetsView",
            "asset figures",
        ),
        (
            "panels/core_status/render.rs",
            "impl Render for CoreStatusView",
            "core-status figures",
        ),
        (
            "panels/alerts/mod.rs",
            "impl Render for AlertsPanel",
            "alert rows",
        ),
        (
            "panels/news/mod.rs",
            "impl Render for NewsView",
            "news timestamps and tickers",
        ),
        (
            "analytics/render.rs",
            "impl Render for AnalyticsView",
            "analytics figures",
        ),
        (
            "analytics/profit_monitor/render.rs",
            "impl Render for ProfitMonitorView",
            "profit-monitor rows",
        ),
        (
            "screener/view.rs",
            "impl Render for ScreenerView",
            "screener rows",
        ),
        (
            "strategies/mod.rs",
            "impl Render for StrategiesView",
            "strategy rows and names",
        ),
    ] {
        let source = read_src(path);
        let root = render_root(&source, render_impl);
        let mono = if path == "panels/log/view.rs" {
            ".font_family(crate::design::mono())"
        } else {
            ".font_family(design::mono())"
        };
        assert!(
            root.contains(mono),
            "{path}:{render_impl} must keep mono for {surface}; a proportional root makes compared values drift"
        );
    }

    for (path, outer, function, surface) in [
        (
            "strategies/tree/mod.rs",
            "impl StrategiesView",
            "pub(super) fn tree_panel(",
            "strategy tree names and row values",
        ),
        (
            "strategies/params/panel.rs",
            "impl StrategiesView",
            "pub(in crate::strategies) fn params_panel(",
            "strategy parameter values",
        ),
        (
            "strategies/versions.rs",
            "impl StrategiesView",
            "pub(super) fn versions_panel(",
            "strategy-version timestamps and values",
        ),
    ] {
        let source = read_src(path);
        let outer = braced_body(&source, outer);
        let body = code_only(braced_body(outer, function));
        assert!(
            body.contains(".font_family(design::mono())"),
            "{path}:{function} must keep mono for {surface}; a proportional pane breaks comparison scanning"
        );
    }
}

/// Each independently placed crowd board must carry its own mono family in both layouts.
/// Reverting one branch to UI text must fail even when its sibling boards still use mono.
#[test]
fn independently_placed_crowd_boards_keep_the_mono_family() {
    let source = read_src("crowd.rs");
    let boards = braced_body(&source, "pub(crate) fn boards(");
    for branch in [
        "if this.parts.minute",
        "if this.parts.coins",
        "if this.parts.traders",
    ] {
        assert!(
            code_only(braced_body(boards, branch)).contains(".font_family(design::mono())"),
            "crowd.rs:{branch} must set mono on its independent data root"
        );
    }
}

/// Chart glyphs, chart-tab names, and header figures are data, not prose.
///
/// Breakage: replacing their mono face with the UI face changes the width of prices, axes, coin
/// names, timestamps, tickers, and balances while the adjacent geometry remains data-oriented.
#[test]
fn chart_and_header_data_text_keep_the_mono_family() {
    let text = read_src("chartdx/text/mod.rs");
    for function in [
        "fn draw_text_run(",
        "fn measure_text_run(",
        "fn draw_label_text_run(",
        "fn measure_label_text_run(",
        "fn measure_run_width(",
    ] {
        assert!(
            code_only(braced_body(&text, function)).contains("gpui::font(crate::design::mono())"),
            "chartdx/text/mod.rs:{function} must keep mono because chart axis and order-line text are compared figures"
        );
    }
    let captions = read_src("chartdx/text/captions/measure.rs");
    for function in ["fn measure_caption_run(", "fn draw_caption_run("] {
        assert!(
            code_only(braced_body(&captions, function))
                .contains("gpui::font(crate::design::mono())"),
            "chartdx/text/captions/measure.rs:{function} must keep mono because chart captions carry figures and labels with aligned geometry"
        );
    }
    let runs = read_src("chartdx/text/runs.rs");
    assert!(
        code_only(braced_body(&runs, "impl RenderState"))
            .contains("gpui::font(crate::design::mono())"),
        "chartdx/text/runs.rs:RenderState must keep mono for retained chart-text runs"
    );
    let stack = read_src("chart_tabs/stack.rs");
    assert_eq!(
        code_only(braced_body(&stack, "pub(super) fn chart_stack_card("))
            .matches(".font_family(crate::design::mono())")
            .count(),
        2,
        "chart stack coin/core titles and their trailing data note must both stay mono"
    );
    for (path, function, surface) in [
        (
            "chrome/clock.rs",
            "fn render_header_clock(",
            "the header timestamp",
        ),
        (
            "chrome/terminal_chrome.rs",
            "fn ticker_readout(",
            "the ticker readout",
        ),
        (
            "chrome/terminal_chrome.rs",
            "fn balance_label(",
            "the balance figure",
        ),
    ] {
        let source = read_src(path);
        assert!(
            code_only(braced_body(&source, function)).contains(".font_family(design::mono())"),
            "{path}:{function} must keep mono for {surface}, which users compare as a figure"
        );
    }
    // `analytics::report_strategy_combo...` already pins report/controls.rs:strategy_combo's
    // `design::mono()` call. Keep that existing assertion as the single oracle for this site.
}

/// Issue #675: the Sells-to-zone cursor badge is a mode glyph, not a compared figure.
///
/// Breakage: drawing it with `design::mono()` puts it back in the readout cluster's face, so
/// one small glyph among identical small glyphs is again the only armed-mode marker.
#[test]
fn sells_zone_cursor_badge_uses_the_ui_face() {
    let text = read_src("chartdx/text/mod.rs");
    for function in [
        "fn draw_cursor_badge_text_run(",
        "fn measure_cursor_badge_text_run(",
    ] {
        let body = code_only(braced_body(&text, function));
        assert!(
            body.contains("gpui::font(crate::design::ui_font())"),
            "chartdx/text/mod.rs:{function} must use the UI face because the badge is a mode glyph"
        );
        assert!(
            !body.contains("gpui::font(crate::design::mono())"),
            "chartdx/text/mod.rs:{function} must not inherit the mono readout face"
        );
    }
}

/// Settings changes its root to the UI face, while its input and numeric value containers remain data.
///
/// Breakage: omitting one re-pin makes a typed value, slider endpoint, or counter render in Inter
/// after the Settings root changes, despite users reading it as a comparable value.
#[test]
fn settings_values_and_connections_repin_the_mono_family() {
    let general = read_src("settings/general.rs");
    let common = read_src("settings/common.rs");
    // Both number-field builders draw through `NumField`, whose render re-pins the mono face.
    for (source, signature) in [
        (&common, "pub(super) fn num_input("),
        (&general, "pub(super) fn num_input_on("),
    ] {
        assert!(
            code_only(braced_body(source, signature)).contains("NumField {"),
            "settings number fields must draw through NumField: {signature}"
        );
    }
    assert!(
        code_only(braced_body(&common, "impl RenderOnce for NumField"))
            .contains(".font_family(design::mono())"),
        "settings number fields must keep their compared values mono: NumField"
    );
    let badges = read_src("settings/badges.rs");
    let badge_row = code_only(braced_body(&badges, "fn badge_row("));
    // The ordinal, name and code inputs share one mono builder; the short code and the status
    // badge carry their own.
    assert_eq!(
        badge_row.matches("input(format!(\"badge-").count(),
        3,
        "the ordinal, name and code inputs must go through the row's mono input builder"
    );
    assert_eq!(
        badge_row.matches(".mono(true)").count(),
        3,
        "the shared input builder, the optional short-code, and the status badge values must all stay mono after Settings becomes proportional"
    );
    let common = read_src("settings/common.rs");
    assert!(
        code_only(braced_body(&common, "pub(super) fn slider_field("))
            .contains(".font_family(design::mono())"),
        "slider endpoints and current numeric value must share a mono container after Settings becomes proportional"
    );
    let settings = read_src("settings/render.rs");
    let render = render_root(&settings, "impl Render for SettingsView");
    // The bounded branch hosts Cores. It pins no face on the whole page:
    // labels and captions are prose in the UI face, and every value sets mono itself.
    let bounded = chain_between(&render, "if bounded {", "} else {", "Settings bounded body");
    assert!(
        !bounded.contains(".font_family(design::mono())"),
        "Settings bounded body must not pin mono: it would paint the Cores labels in the data face"
    );
    let cores = read_src("settings/connections/cores.rs");
    for input in [
        "core-card-name-input",
        "core-card-key",
        "core-card-addr",
        "core-card-bundle-input",
    ] {
        let at = cores
            .find(&format!("MoonInput::new(\"{input}\")"))
            .unwrap_or_else(|| panic!("Cores card input {input} is missing"));
        // The builder chain right after the constructor: `.state(..)` then `.mono(true)`.
        let builder = &cores[at..(at + 160).min(cores.len())];
        assert!(
            builder.contains(".mono(true)"),
            "Cores card input {input} holds a value and must stay mono"
        );
    }

    let security = read_src("settings/security.rs");
    assert!(
        code_only(braced_body(&security, "fn password_row(")).contains(".mono(true)"),
        "settings/security.rs:password_row must keep every revealable secret mono"
    );
    assert!(
        code_only(braced_body(&security, "fn machines_row("))
            .contains(".font_family(design::mono())"),
        "settings/security.rs:machines_row must keep its machine-slot figures mono"
    );
    assert!(
        code_only(braced_body(&security, "fn strength_meter("))
            .contains(".font_family(design::mono())"),
        "settings/security.rs:strength_meter must keep its security.bits entropy figure mono"
    );

    let import_preview = read_src("settings/import_preview.rs");
    assert!(
        code_only(braced_body(&import_preview, "fn value_el("))
            .contains(".font_family(design::mono())"),
        "settings/import_preview.rs:value_el must keep old and new setting values mono"
    );

    let hotkeys = read_src("settings/hotkeys/tab.rs");
    let pull_line = code_only(braced_body(&hotkeys, "fn pull_change_line("));
    assert!(
        pull_line.contains(".font_family(design::mono())"),
        "settings/hotkeys/tab.rs:pull_change_line must keep the compared bindings mono"
    );
    let page = read_src("settings/hotkeys/page.rs");
    let row = code_only(braced_body(&page, "fn table_row("));
    assert!(
        row.contains(".font_family(design::mono())"),
        "settings/hotkeys/page.rs:table_row must set the MoonBot command name in mono"
    );

    let tree = read_src("strategies/tree/mod.rs");
    let action_bar = code_only(braced_body(&tree, "fn action_bar("));
    let staged_slot = chain_between(
        &action_bar,
        "let staged_slot = div()",
        ".child(staged_label.unwrap_or_default())",
        "Strategies staged-count slot",
    );
    assert!(
        staged_slot.contains(".font_family(design::mono())"),
        "strategies/tree/mod.rs:action_bar must keep its staged count mono"
    );

    let strategy_settings = read_src("strategies/settings.rs");
    let settings_width = code_only(braced_body(
        &strategy_settings,
        "fn settings_content_width(",
    ));
    let group_width = chain_between(
        &settings_width,
        "let group_width =",
        "let checkbox_label_width =",
        "Strategies group-caption measurement",
    );
    assert!(
        group_width.contains("true"),
        "strategies/settings.rs:group_width must measure MoonGroupBox's hardcoded mono caption"
    );
}

/// Widths and rendered control captions must use one font family, while row-fit keeps its mono cache identity.
///
/// Breakage: changing only one side shifts the quiet toggle and ticker popup, or preserves stale
/// header shedding thresholds after a mono/UI-family font change.
#[test]
fn width_measurements_agree_with_their_rendered_family_and_cache_key() {
    let quiet = read_src("chrome/quiet.rs");
    assert!(
        code_only(braced_body(&quiet, "pub(crate) fn header_quiet_width("))
            .contains("design::ui_text_width_zoomed("),
        "header_quiet_width must measure the toggle's own zoomed tier text because shell::ticker reuses this width as its popup offset"
    );
    assert!(
        code_only(braced_body(&quiet, "pub(crate) fn header_quiet_cluster("))
            .contains(".mono(false)"),
        "the quiet toggle's label must render in the UI family that header_quiet_width measures"
    );
    // Its twin, the header's Lite toggle, is measured and rendered the same way.
    let lite = read_src("chrome/lite.rs");
    assert!(
        code_only(braced_body(&lite, "pub(crate) fn header_lite_width("))
            .contains("design::ui_text_width_zoomed("),
        "header_lite_width must measure the toggle's own zoomed tier text, like header_quiet_width"
    );
    assert!(
        code_only(braced_body(&lite, "pub(crate) fn header_lite_cluster("))
            .contains(".mono(false)"),
        "the Lite toggle's label must render in the UI family that header_lite_width measures"
    );
    let wrap_fit = read_src("controls/wrap_fit.rs");
    let signature = code_only(braced_body(&wrap_fit, "pub(crate) fn signature("));
    assert!(
        signature.contains("design::text_metrics_key_zoomed(")
            && signature.contains("design::CONTROL_TIER.control_metrics().font_size,")
            && signature.contains("400.0,")
            && signature.contains("true,"),
        "row-fit signature must hash the mono family used by its Report filter caller"
    );
}

/// Every font the terminal draws with is registered by `moon_ui::init`; the binary embeds none.
///
/// Breakage: registering a second copy of "Inter" or "Geist Mono" here — even one weight — puts
/// two files under one PostScript name. The macOS text system maps a shaped run back to its font
/// by that name, so text shaped with one file is rasterized with the other's glyph order: every
/// mono string renders as the wrong letters (#558). Windows keys fonts by face pointer and never
/// shows it, which is why this ban is static rather than a platform test.
#[test]
fn startup_registers_no_fonts_of_its_own() {
    for path in ["startup.rs", "startup/boot.rs", "startup/unlock.rs"] {
        let source = code_only(&read_src(path));
        for banned in ["add_fonts(", "include_bytes!(\"../../../assets/fonts/"] {
            assert!(
                !source.contains(banned),
                "{path} must not register fonts ({banned:?}): MoonUI bundles Inter and Geist Mono at \
                 400/500/600/700, and a second file under an existing PostScript name garbles mono \
                 text on macOS (#558)"
            );
        }
    }
}

/// Prose tooltips use the UI face; a value-only tooltip stays mono.
///
/// Breakage: sending `text_tooltip` back through `MoonTooltipView` paints sentences, including
/// the By-coin "fewer trades than N" hint, in Geist Mono. Echoing the caller's bool, or merely
/// mentioning `design::ui_font` without comparing it to the family `MoonTooltip` paints, lets
/// the face drift while this test still passes.
#[test]
fn prose_tooltips_use_the_ui_family_and_values_stay_mono() {
    let common = read_src("panels/common.rs");
    let face = render_root(&common, "impl Render for TooltipFace");
    assert!(
        face.contains("design::ui_font()")
            && face.contains("design::mono()")
            && face.contains("MoonTooltip::new")
            && face.contains(".mono(mono)"),
        "the tooltip face must request design::ui_font or design::mono and paint that choice through MoonTooltip::mono"
    );
    assert!(
        face.contains("\"Geist Mono\" => true") && face.contains("\"Inter\" => false"),
        "the mono flag must follow the two families MoonTooltip can paint, not the caller's bool"
    );
    assert!(
        !face.contains(".mono(self.mono)")
            && !face.contains(".mono(true)")
            && !face.contains(".mono(false)")
            && !face.contains("=> flag"),
        "echoing the caller's bool leaves a renamed UI font on the other face"
    );
    assert!(
        !face.contains("MoonTooltipView::new"),
        "MoonTooltipView hard-codes the mono face"
    );
    let prose = code_only(braced_body(&common, "pub(crate) fn text_tooltip("));
    assert!(
        prose.contains("tooltip_face(text, false)"),
        "text_tooltip must request the proportional face"
    );
    let value = code_only(braced_body(&common, "pub(crate) fn text_tooltip_value("));
    assert!(
        value.contains("tooltip_face(text, true)"),
        "text_tooltip_value must keep a bare number, coin, or name in the mono face"
    );
    for path in [
        "analytics/tuner/shared.rs",
        "analytics/tuner/shell.rs",
        "analytics/tuner/coins/fields.rs",
        "analytics/tuner/time/grid.rs",
        "analytics/tuner/ticks/mod.rs",
        "analytics/tuner/ticks/cfg.rs",
        "analytics/tuner/list/mod.rs",
    ] {
        assert!(
            !read_src(path).contains("MoonTooltipView::new"),
            "{path} must build tuner tooltips through text_tooltip so the face cannot drift"
        );
    }
}

/// A core name in the Summary per-core table is a value, so its cell and its width measurement
/// are both mono.
///
/// Breakage: switching the name cell back to `design::ui_font()` draws core names in the UI face
/// beside mono figures; measuring it with the UI width helper clips or pads the name column.
#[test]
fn summary_core_names_keep_the_mono_family() {
    let cores = read_src("analytics/summary/cores.rs");
    let row = code_only(braced_body(&cores, "fn core_row_el("));
    let name_cell = chain_between(
        &row,
        "\"sum-cores-name-{k}\"",
        "sum-cores-trades-",
        "core name cell",
    );
    assert!(
        name_cell.contains(".font_family(design::mono())")
            && !name_cell.contains("design::ui_font()"),
        "the Summary core-name cell must draw names in the mono family"
    );
    let measure = code_only(braced_body(&cores, "fn of("));
    assert!(
        measure.contains("c.name.max(square + mono(&r.name"),
        "the Summary core-name column must be measured in the mono family it draws in"
    );
}
