//! Shell chrome: the status bar, the header cluster, the trading toolbar, the shared core
//! selectors, the log panel's exchange headers and the core-status table.

use super::support::*;

/// Protects durable per-group Main-core selection and authoritative target ownership.
///
/// The plausible edit is restoring a separate `trade_core_override` map or writing the current
/// Main target from a child stack or on every sync. Restart would forget manual choices, while a
/// hidden, detached, or stale cross-group chart could overwrite the visible anchor and route
/// trading hotkeys to the wrong core.
#[test]
fn active_trade_core_selection_is_layout_backed_and_sticky() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let main = fs::read_to_string(root.join("main.rs")).unwrap();
    let startup = read_startup();
    let backend = read_backend();
    let chrome = fs::read_to_string(root.join("chrome").join("terminal_chrome.rs")).unwrap();
    let chart_tabs = code_only(&read_unsplit("chart_tabs/mod.rs"));
    let main_stack = fs::read_to_string(root.join("chart_tabs").join("main_stack.rs")).unwrap()
        + &read_src("chart_tabs/main_stack/open.rs")
        + &read_src("chart_tabs/main_stack/close.rs")
        + &read_src("chart_tabs/main_stack/prefs.rs")
        + &read_src("chart_tabs/main_stack/focus.rs")
        + &read_src("chart_tabs/main_stack/tabs.rs")
        + &read_src("chart_tabs/main_stack/render.rs");
    let ingest = fs::read_to_string(root.join("chart_tabs").join("ingest.rs")).unwrap();
    let windows = fs::read_to_string(root.join("chart_tabs").join("windows.rs")).unwrap();
    let layout = read_unsplit("../../moon-core/src/config/layout.rs");
    let production = format!("{main}\n{startup}\n{backend}\n{chrome}");

    assert!(
        !production.contains("trade_core_override"),
        "the superseded Backend-only active-core path must stay removed"
    );
    assert!(
        layout.contains("pub active_trade_core_by_group: HashMap<String, u64>")
            && braced_body(&startup, "cx.new(|cx| Backend {")
                .lines()
                .any(|line| line.trim() == "layout,"),
        "the stable per-group core UID must live in the layout loaded at startup"
    );
    assert!(
        chart_tabs.contains(
            "this.handle_open_request(false, cx);\n        this.initialize_main_chart_target(cx);"
        ),
        "restored Main state must initialize its runtime target without replacing the saved core"
    );
    let initial_target_start = backend
        .find("pub(crate) fn initialize_main_chart_target")
        .expect("initial Main target setter must exist");
    let initial_target_end = backend[initial_target_start..]
        .find("pub(crate) fn set_main_chart_target")
        .map(|offset| initial_target_start + offset)
        .expect("runtime Main target setter must follow initialization");
    let initial_target_setter = &backend[initial_target_start..initial_target_end];
    assert!(
        initial_target_setter.contains("self.store_main_chart_target(group, target);")
            && !initial_target_setter.contains("set_active_trade_core"),
        "startup target initialization must preserve the durable manual header selection"
    );

    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    let mut target_publishers = Vec::new();
    for path in sources {
        let source = fs::read_to_string(&path).unwrap();
        for (line_ix, line) in source.lines().enumerate() {
            if line.contains(".set_main_chart_target(") {
                target_publishers.push(format!("{}:{}", path.display(), line_ix + 1));
            }
        }
    }
    assert_eq!(
        target_publishers.len(),
        1,
        "only the window projection may publish the Main target; found: {target_publishers:?}"
    );
    let publish = braced_body(&chart_tabs, "fn publish_host(");
    let projection = code_only(braced_body(&backend, "fn refresh_chart_window("));
    assert!(
        braced_body(&chart_tabs, "fn initialize_main_chart_target(")
            .contains("self.publish_host(true, cx)")
            && braced_body(&chart_tabs, "fn sync_main_chart_target(")
                .contains("self.publish_host(false, cx)")
            && publish.contains("let keys = self.screen_target(cx)")
            && publish.contains("let leads = self.leads_header(cx)")
            && publish.contains("hosts.by_name.get_mut(&self.host)")
            && braced_body(publish, "if leads {").contains("state.target = keys.market()")
            && publish.contains("b.refresh_chart_window(&self.group, initial)")
            && !main_stack.contains(".set_main_chart_target("),
        "ChartTabs must publish its own anchor-aware target and preserve initialization semantics"
    );
    assert!(
        projection.contains(".main_host(group)")
            && projection.contains("let target = state.and_then(|s| s.target.clone())")
            && braced_body(&projection, "if initial {")
                .contains("self.initialize_main_chart_target(group, target)")
            && braced_body(&projection, "else if tab.is_none() {")
                .contains("self.set_main_chart_target(group, target)"),
        "only a runtime change of the leading host may update the saved selection"
    );
    assert!(
        // The OBSERVER is the contract, not what its closure calls the entity: the same observer
        // now also relays captions edited from a chart's own right-click menu, which needs the
        // handle rather than a discarded argument.
        chart_tabs.contains("cx.observe(&main, |this,")
            && chart_tabs.contains("this.sync_main_chart_target(cx);")
            && ingest.contains("self.watch_regular_stack_target(&panel, cx);")
            && windows.contains("this.watch_regular_stack_target(&panel, cx);"),
        "Main plus runtime-created and restored ordinary stacks must refresh the authoritative target"
    );
    let detach_start = windows
        .find("pub(super) fn detach")
        .expect("chart detach handler must exist");
    let detach_end = windows[detach_start..]
        .find("fn open_chart_window")
        .map(|offset| detach_start + offset)
        .expect("detached-window opener must follow the detach handler");
    let detach_handler = &windows[detach_start..detach_end];
    assert!(
        detach_handler.contains("if self.active == tab {")
            && detach_handler.contains("self.active = Tab::Main;")
            && detach_handler.contains("self.sync_main_chart_target(cx);"),
        "detaching the active comparison tab must replace its target with visible Main"
    );

    let target_start = backend
        .find("pub(crate) fn set_main_chart_target")
        .expect("Main target setter must exist");
    let target_end = backend[target_start..]
        .find("pub(crate) fn main_chart_target")
        .map(|offset| target_start + offset)
        .expect("Main target getter must follow its setter");
    let target_setter = &backend[target_start..target_end];
    assert!(
        target_setter.contains("Self::classic_trade_core_for_main_transition(")
            && target_setter
                .matches("Self::classic_trade_core_for_main_transition(")
                .count()
                == 1
            && target_setter.contains("self.set_active_trade_core(group, new_core);")
            && target_setter
                .matches("self.set_active_trade_core(group, new_core);")
                .count()
                == 1,
        "one canonical transition decision must guard the sole durable Classic writer"
    );
    assert!(
        target_setter
            .contains("target.filter(|(core, _)| self.core_belongs_to_group(group, *core))"),
        "invalid incoming Main targets must be discarded before persistence"
    );

    assert!(
        braced_body(&backend, "fn live_target<'a>(")
            .contains(".filter(|(core, _)| self.core_belongs_to_group(group, *core))")
    );
    for (getter, value) in [
        ("main_chart_target_ref", "shown"),
        ("header_chart", "market"),
        ("leading_chart_target", "self.main_chart_targets.get(group)"),
        ("books_target_ref", "books"),
    ] {
        let body = braced_body(&backend, &format!("fn {getter}("));
        assert!(
            code_only(body).contains(&format!("self.live_target(group, {value})")),
            "{getter} must return None after a core leaves the group"
        );
    }

    let active_start = backend
        .find("pub(crate) fn active_trade_core")
        .expect("active trade-core resolver must exist");
    let active_end = backend[active_start..]
        .find("pub(crate) fn set_active_trade_core")
        .map(|offset| active_start + offset)
        .expect("active trade-core setter must follow its resolver");
    let active_resolver = &backend[active_start..active_end];
    assert!(
        active_resolver.contains("self.layout.active_trade_core_by_group.get(group)")
            && active_resolver.contains("self.core_belongs_to_group(group, core)")
            && active_resolver.contains("self.leading_chart_target(group)"),
        "saved cores must be used only while a live session still belongs to the same group"
    );

    let setter_start = active_end;
    let setter_end = backend[setter_start..]
        .find("/// Refresh the cached fallback ticker")
        .map(|offset| setter_start + offset)
        .expect("ticker method must follow the active trade-core setter");
    let active_setter = &backend[setter_start..setter_end];
    assert!(
        active_setter.contains("if !self.core_belongs_to_group(group, core)")
            && active_setter.contains(".active_trade_core_by_group")
            && active_setter.contains(".insert(group.to_string(), core);")
            && active_setter.contains("self.layout_dirty = true;")
            && chrome.contains("b.set_active_trade_core(&group, id);"),
        "manual selection must update layout, mark persistence dirty, and use the shared setter"
    );
}

/// A core-bound face can appear in any strip. Both native and visiting paths must suppress
/// Overview before a control can read the Classic fallback or offer manual strategy actions.
#[test]
fn overview_chrome_and_toolbar_do_not_read_an_arbitrary_trade_core() {
    let chrome = code_only(&read_src("chrome/terminal_chrome.rs"));
    let header = braced_body(&chrome, "pub fn header(");
    let scope = braced_body(&chrome, "fn header_scope(");
    let fit = code_only(&read_src("chrome/terminal_chrome/fit.rs"));
    let probe = braced_body(braced_body(&fit, "impl ScaleProbe"), "fn new(");
    for path in [header, probe] {
        assert!(
            path.contains("let (overview, scoped_core) = header_scope(b, group);")
                && path.contains("scoped_readouts(b, scoped_core)")
                && !path.contains("active_trade_core("),
            "both displayed and measured readouts must use the Overview gate"
        );
    }
    let placed = code_only(braced_body(
        &read_src("chrome/controls/header.rs"),
        "fn header_control(",
    ));
    let manual = code_only(braced_body(
        &read_src("controls/manual_strat.rs"),
        "fn manual_strategy_controls(",
    ));
    for body in [scope, &placed, &manual] {
        assert!(
            body.contains("b.scoped_trade_core(group)") && !body.contains("b.active_trade_core("),
            "header controls must use the scoped core even when relocated"
        );
    }
    let ordered = code_only(braced_body(
        &read_src("chrome/terminal_chrome/ordered.rs"),
        "fn compose(",
    ));
    // The test-only free functions paint single fixtures. Check the RowControls methods
    // that own the live dispatch and the corresponding cached-view inputs.
    let rows = read_src("chrome/controls/mod.rs");
    let dispatch = code_only(braced_body(&rows, "pub(crate) fn draw(\n        &self,"));
    let facts = code_only(braced_body(&rows, "pub(crate) fn facts(\n        &self,"));
    assert!(
        ordered
            .find("placements::unavailable(")
            .expect("native scope check")
            < ordered
                .find("host.header_control(")
                .expect("native header face")
            && dispatch.find("unavailable(").expect("visitor scope check")
                < dispatch.find("header::draw").expect("header dispatch")
            && facts
                .find("unavailable(")
                .expect("visitor input scope check")
                < facts.find("header::facts(").expect("header inputs"),
        "check Overview before reading or drawing any per-account trigger"
    );

    let toolbar = code_only(braced_body(
        &read_unsplit("controls/toolbar.rs"),
        "pub fn toolbar(",
    ));
    assert!(
        toolbar.contains("let overview = b.is_auto_overview_scope(group);")
            && toolbar.contains(
                "let focus_core = if overview {\n            None\n        } else {\n            b.active_trade_core(group)\n        };"
            ),
        "toolbar leverage must use no core in Auto Overview before reading active_trade_core"
    );
}

#[test]
fn status_bar_states_no_latency_it_did_not_measure() {
    // The banned "ping 32ms" readout is a literal: nothing in the code measures RTT, and in a
    // trading terminal an invented latency is worse than none, because people act on it.
    // The ban is narrow on purpose — it forbids bringing back the PLACEHOLDER specifically, while
    // a real RTT would arrive through a format! over live metrics and never match it.
    let text = read_src("shell/status_bar.rs");
    for banned in ["MoonStatusItem::new(\"ping\")", "\"32ms\""] {
        assert!(
            !text.contains(banned),
            "status_bar.rs must not hard-code a latency readout: found {banned}"
        );
    }
}

/// A moved ticker follows the actual clicked placement. A clock, preset or another ticker
/// changing width must never be subtracted from the popup position by hand.
#[test]
fn the_ticker_uses_its_painted_trigger_and_the_clock_keeps_its_precision() {
    let text = code_only(&read_src("shell/ticker.rs"));
    let owner = code_only(&read_src("shell/header/placement.rs"));
    let layers = braced_body(&text, "fn ticker_popup_layers(");
    assert!(
        text.contains("self.header_places.ticker(cx)")
            && owner.contains("self.active.get(&Popup::Ticker)")
            && owner.contains(".bounds.get()")
            && text.contains(".filter(|_| on_header)")
            && text.contains("needs.ticker_corner")
            && layers.contains("native.unwrap_or_else(|| trigger.bottom_right())")
            && layers.contains(".position(position)")
            && layers.contains(".snap_to_window()")
            && !text.contains("header_clock_width")
            && !text.contains("header_quiet_width")
            && !text.contains("HeaderFit"),
        "ticker placement must follow its painted trigger without neighbouring width arithmetic"
    );
    let ordered = code_only(&read_src("chrome/terminal_chrome/ordered.rs"));
    let layout = code_only(&read_src("chrome/terminal_chrome/header_row.rs"));
    let picker = code_only(braced_body(
        &read_src("chrome/lite.rs"),
        "fn header_preset_picker(",
    ));
    assert!(
        ordered.contains("matches!(key, MODE | PRESET)")
            && ordered.contains("selectors = selectors.child(")
            && ordered.contains("TourTarget::Presets")
            && layout
                .find(".child(self.selectors)")
                .expect("left selectors")
                < layout.find(".child(self.trading").expect("core controls")
            && picker.contains("MoonPopoverPlacement::BottomStart"),
        "the pinned preset selector belongs to the left cluster and opens below it"
    );

    // A compact clock cannot silently replace the seconds face budgeted by the strip.
    let clock = read_src("chrome/clock.rs");
    let width = fn_body(&clock, "fn header_clock_width");
    let full = fn_body(&clock, "fn header_clock(");
    let renderer = fn_body(&clock, "fn render_header_clock(");
    assert!(
        width.contains("clock_parts(") && width.contains("ClockPrecision::Seconds"),
        "header_clock_width must measure the shared full-precision clock parts"
    );
    assert!(
        full.contains("render_header_clock(backend, p, ClockPrecision::Seconds, cx)"),
        "header_clock must keep the same seconds precision measured beside the ticker"
    );
    assert!(
        renderer.contains("clock_parts(selected, now, precision)"),
        "both visible clock modes must derive their strings from the measured clock-parts model"
    );
}

/// Protect every shared multi-select core picker from regressing to passive exchange labels.
///
/// Regression target: replacing one panel's `core_combo` batch callback with an individual-only
/// selector leaves that panel's exchange headers inert while Analytics continues to work. The
/// handler assertions also catch moving refresh work outside the helper's changed-selection guard
/// or duplicating it, which would requery or rebuild once per exchange member.
#[test]
fn shared_core_selectors_batch_exchange_changes_once() {
    let selector_cases = [
        (
            "Analytics",
            "analytics/toolbar.rs",
            "fn core_combo(",
            "t.toggle_exchange_cores(exchange_cores, c);",
        ),
        (
            "Orders",
            "panels/orders/controls.rs",
            "pub(super) fn source_combo(",
            "t.toggle_exchange_cores(exchange_cores, c);",
        ),
        (
            "Report",
            "panels/report/controls.rs",
            "pub(super) fn core_combo(",
            "t.toggle_exchange_cores(exchange_cores, c);",
        ),
        (
            "Assets",
            "panels/assets/table.rs",
            "pub(super) fn core_combo(",
            "t.toggle_exchange_cores(exchange_cores, c);",
        ),
        (
            "Core Status",
            "panels/core_status/core_bar.rs",
            "fn core_bar(",
            "t.toggle_exchange_cores(exchange_cores, c);",
        ),
    ];
    for (panel, path, signature, callback) in selector_cases {
        let source = read_src(path);
        let body = braced_body(&source, signature);
        assert!(
            body.contains("crate::controls::core_combo(") && body.contains(callback),
            "{panel} must wire its exchange row to one batch-selection callback"
        );
    }

    let shared = code_only(&read_src("controls/core_combo.rs"));
    let shared_body = braced_body(&shared, "pub(crate) fn core_combo<");
    assert!(
        shared_body.contains(
            "MoonMenuItem::action_label(format!(\"{id}-exchange-{section_index}\"), exchange_label)"
        ) && shared_body.contains("on_section(exchange_cores.clone(), app);")
            && !shared_body.contains("MoonMenuItem::label(exchange_label)"),
        "every exchange section, including the unnamed one, must be a clickable batch row now — \
         it has no reported exchange identity, but its members are still a batch worth toggling \
         at once"
    );

    let handler_cases: [(&str, &str, &str, &[&str]); 4] = [
        (
            "Orders",
            "panels/orders/mod.rs",
            "pub(super) fn toggle_exchange_cores(",
            &["self.rebuild_cache(", "cx.notify()"],
        ),
        (
            "Report",
            "panels/report/actions.rs",
            "pub(super) fn toggle_exchange_cores(",
            &["self.request_requery("],
        ),
        (
            "Assets",
            "panels/assets/mod.rs",
            "pub(super) fn toggle_exchange_cores(",
            &["self.rebuild_cache(", "cx.notify()"],
        ),
        (
            "Core Status",
            "panels/core_status/interactions.rs",
            "pub(super) fn toggle_exchange_cores(",
            &["self.rebuild_cache(", "cx.notify()"],
        ),
    ];
    for (panel, path, signature, effects) in handler_cases {
        let source = read_src(path);
        let body = braced_body(&source, signature);
        assert!(
            body.contains("if crate::controls::toggle_exchange_cores("),
            "{panel} must skip downstream work for a stale-only exchange batch"
        );
        let changed_branch = braced_body(body, "if crate::controls::toggle_exchange_cores(");
        assert!(
            !changed_branch.contains("for ")
                && !changed_branch.contains("while ")
                && !changed_branch.contains(".for_each("),
            "{panel} must not repeat downstream work per exchange member"
        );
        for effect in effects {
            assert_eq!(
                changed_branch.matches(effect).count(),
                1,
                "{panel} must perform `{effect}` once inside the changed-selection guard"
            );
            assert_eq!(
                body.matches(effect).count(),
                changed_branch.matches(effect).count(),
                "{panel} must not perform `{effect}` outside the changed-selection guard"
            );
        }
    }
}

/// The pinned Orders scope must fit its own label — Overview phrase or live name — without
/// widening Classic.
///
/// Plausible regression: restoring the fixed shared width clips "Полная сводка" to an ellipsis on
/// a chip that can open no menu to spell it out; dropping the ceiling lets a long core name crowd
/// the trailing controls in a narrow dock; applying the fit to the Classic branch changes the
/// interactive toolbar; or rendering the pinned scope as a disabled dropdown instead of through
/// the shared static host reopens the click-through hole `pinned_scope_label`'s own contract
/// closes. The live firetest independently verifies that the fitted cap shows the observed name.
#[test]
fn orders_pinned_scope_selector_fits_its_own_label() {
    let controls = code_only(&read_src("panels/orders/controls.rs"));
    let render = code_only(&read_src("panels/orders/render.rs"));
    let combo = braced_body(&controls, "pub(super) fn source_combo(");
    let owned_branch = combo
        .split_once("if workspace_owned {")
        .and_then(|(_, rest)| rest.split_once("let view = cx.entity();"))
        .map(|(body, _)| body)
        .expect("Orders pinned scope must stay inside the workspace_owned guard");
    let classic_branch = combo
        .split_once("let view = cx.entity();")
        .map(|(_, rest)| rest)
        .expect("Orders Classic core selector must build the interactive combo");
    let width_pinned = owned_branch
        .split_once("let width = px(")
        .and_then(|(_, rest)| rest.split_once("));"))
        .map(|(body, _)| body)
        .expect("the pinned Orders scope must resolve one bounded width");

    assert!(
        combo.contains("crate::display_text::flatten_lines(name)")
            && width_pinned.contains("crate::controls::pinned_scope_width(")
            && width_pinned.contains("crate::controls::CORE_COMBO_TRIGGER_W,")
            && width_pinned.contains("AUTO_CORE_TRIGGER_MAX_W,")
            && !owned_branch.contains("crate::controls::wrap_fit::action_width(")
            && owned_branch.contains("crate::panels::pinned_scope_host(")
            && owned_branch.contains("\"orders-source-tip\",")
            && owned_branch.contains("\"orders-source\",")
            && !owned_branch.contains(".disabled(")
            && !owned_branch.contains("crate::controls::core_combo(")
            && classic_branch.contains("crate::controls::core_combo(")
            && !classic_branch.contains("pinned_scope_host("),
        "the pinned Orders scope must fit its own label within its bounded budget and render it \
         through the shared non-interactive pinned-scope host, never a disabled dropdown"
    );
    let max_width = controls
        .lines()
        .find(|line| {
            line.trim_start()
                .starts_with("const AUTO_CORE_TRIGGER_MAX_W: f32 =")
        })
        .and_then(|line| line.split_once('=').map(|(_, value)| value))
        .and_then(|value| value.trim().trim_end_matches(';').parse::<f32>().ok())
        .expect("Orders Auto core maximum width must remain a numeric constant");
    let max_font_scale = 16.5_f32 / 10.5;
    let conservative_source_line_width = max_width * max_font_scale + 16.0;
    assert!(
        conservative_source_line_width <= 420.0,
        "the fitted source needs {conservative_source_line_width}px at the maximum font scale"
    );
    let render_body = braced_body(&render, "fn render(");
    let (auto_layout, classic_tail) = render_body
        .split_once("let controls = if auto_core {")
        .and_then(|(_, rest)| rest.split_once("} else {"))
        .expect("Orders must isolate the wrapping AutoCore layout from Classic");
    let classic_layout = classic_tail
        .split_once("};")
        .map(|(body, _)| body)
        .expect("Orders Classic layout branch must end before the table");
    // Both actions retain their slots while the editor covers the corner of this block.
    for layout in [auto_layout, classic_layout] {
        let actions = layout
            .split_whitespace()
            .collect::<String>()
            .replace(",)", ")");
        assert!(
            actions
                .contains(".child(crate::shell::editor::corner_control(self.columns_menu(cx),cx))")
                && actions.contains(
                    ".child(crate::shell::editor::corner_control(self.sort_menu(cx),cx))"
                ),
            "both Orders layouts must reserve the columns and sort menus at the corner"
        );
    }
    assert!(
        render_body.contains("let scope = self.effective_scope(self.backend.read(cx));")
            && render_body.split_whitespace().collect::<String>().contains(
                "letauto_core=self.block.header_scope(self.backend.read(cx),scope.clone()).is_auto_core();"
            )
            && combo.contains("let scope = self.block.header_scope(b, self.effective_scope(b));")
            && auto_layout.contains("controls.flex_wrap()")
            && auto_layout.contains(".ml_auto()")
            && classic_layout.contains(".child(div().flex_1())")
            && !classic_layout.contains(".flex_wrap()")
            && !classic_layout.contains(".ml_auto()")
            && !render_body.contains("overflow_x_scroll"),
        "only AutoCore may wrap its right-aligned Orders action group"
    );
    assert!(
        combo.contains("if workspace_owned {")
            && combo.contains("&effective_selection")
            && combo.contains("&self.sel_cores")
            && combo.contains("view.update(app, |t, c| t.toggle_core(id, c));")
            && combo.contains("t.toggle_exchange_cores(exchange_cores, c);")
            && !combo.contains("overflow_x_scroll"),
        "content fitting must not alter Orders scope, Classic callbacks, or narrow-row policy"
    );
}

/// The Assets Wallets-section header caret must stay a passive `MoonDisclosure::glyph`.
///
/// Plausible edit: swap `MoonDisclosure::glyph(!collapsed)` for `MoonDisclosure::button(id, ..)`
/// so the caret "looks" clickable on its own. In this fork `should_insert_hitbox` inserts a
/// hitbox for a cursor, a hover style OR a listener — `button` installs all three — so the caret
/// would then own a hitbox that swallows the click meant for the enclosing `assets-wallets-toggle`
/// row, which is what actually flips `wallets_collapsed`. Clicking the label beside the caret
/// still works, so this is invisible without clicking the caret itself.
#[test]
fn the_assets_wallets_header_caret_stays_passive() {
    let table = read_src("panels/assets/table.rs");
    let body = code_only(braced_body(&table, "pub(super) fn bottom("));
    let chain = chain_between(
        &body,
        "\"assets-wallets-toggle\"",
        "\"assets.wallets_hint\"",
        "the Assets wallets header toggle row",
    );
    assert!(
        chain.contains("MoonDisclosure::glyph(!collapsed)"),
        "the wallets header caret must stay a passive MoonDisclosure::glyph, not ::button"
    );
    assert!(
        !chain.contains("MoonDisclosure::button("),
        "an interactive MoonDisclosure::button here would take a hitbox and swallow the row's click"
    );
}

/// The Assets wallet roster groups core rows by venue identity and resolves logos only after an
/// off-thread prewarm, while every core keeps the trust-aware balance figure and click behavior.
///
/// Mutation: remove the cached automatic width from `bottom`, its render refill, its cache
/// invalidation, the name tooltip, or the non-shrinking figure wrapper. The pure width helper
/// would remain green while live Wallets either used a stale/default width or clipped a balance
/// into a misleading number beside a name the user could no longer recover on hover.
///
/// The roster has two shapes — grouped under exchange headings and flat, chosen by the section's
/// persisted preference — and both must reach the SAME row builder: a second copy of the row would
/// be the one that forgets the transfer-asset refresh a click owes the core it selects. So the
/// roster's body here is the section plus that shared builder, and the flat branch is required to
/// call it rather than build a row of its own.
#[test]
fn assets_wallet_roster_reuses_canonical_exchange_sections_and_logos() {
    let assets = read_src("panels/assets/mod.rs");
    let table = read_src("panels/assets/table.rs");
    let constructor = braced_body(&assets, "pub(super) fn new(");
    let section = braced_body(&table, "pub(super) fn bottom(");
    let panes = braced_body(&table, "fn wallet_panes(");
    let interactive = braced_body(&table, "fn wallet_core_row(");
    let row = braced_body(&table, "fn roster_line(");
    let selection = interactive.split_whitespace().collect::<String>();
    assert!(
        selection.contains("Self::roster_line(agg,agg.name.clone(),marker,p,cx)")
            && selection.contains(".on_click(cx.listener(move|this,_,window,cx|"),
        "the selectable row must draw the measured name and wallet figures"
    );
    assert_eq!(
        section.matches("self.wallet_core_row(").count(),
        2,
        "both roster shapes — grouped and flat — must build their rows through wallet_core_row"
    );
    // Counting the calls alone would still pass if one branch called the builder and the other
    // grew a hand-written row beside it. A row needs an identity, and the roster's identity is
    // spelled once — inside the builder — so an inline copy shows up here as a second spelling.
    assert!(
        !section.contains(r#"format!("asset-core-{cid}")"#),
        "a roster row built outside wallet_core_row is the copy that forgets the refresh a click \
         owes the core it selects"
    );
    assert!(
        row.contains(r#"format!("asset-core-{cid}")"#),
        "the shared row builder must own the core row identity"
    );
    let bottom = format!("{section}\n{interactive}\n{row}\n{panes}");

    for needle in [
        "cx.background_spawn(async { crate::media::exchange_logos::prewarm() })",
        "this.exchange_logos_ready = true",
        "cx.notify()",
    ] {
        assert!(
            constructor.contains(needle),
            "Assets prewarm must retain {needle:?}"
        );
    }
    for needle in [
        "moon_core::session::core_order::exchange_sections(",
        "crate::controls::venue_section_label(venue)",
        ".then_some(venue)",
        ".and_then(|venue| venue.brand())",
        "crate::media::exchange_logos::exchange_logo",
        "img(logo)",
        "super::balances::figure(Some(agg), p, cx)",
        ".id(SharedString::from(format!(\"asset-core-name-{cid}\")))",
        ".tooltip(crate::panels::common::text_tooltip_value(core_name.clone()))",
        ".flex_none()",
        "this.overview_wallet_pick = Some(cid)",
        "this.selected_core = Some(cid)",
        ".cached_roster_auto_w",
        "roster_width::resolved(&self.roster_widths.read(cx).column_widths, widths.auto_base)",
        "wallet_panes(left.into_any_element(), right, base_w, widths.minimum, cx)",
        ".min_w(minimum)",
        ".flex_shrink_1()",
    ] {
        assert!(
            bottom.contains(needle),
            "grouped Assets roster must retain {needle:?}"
        );
    }
    let widths = braced_body(&table, "fn roster_widths_for");
    assert!(
        widths.contains("design::font_w_px(cx, roster_width::MIN_BASE_W)")
            && widths.contains("minimum.max("),
        "the live amount floor may only raise the original roster minimum"
    );
    let figure_child = row
        .find(".child(super::balances::figure(Some(agg), p, cx))")
        .expect("wallet core rows must render a balance figure");
    let figure_cell = row[..figure_child]
        .rsplit_once(".child(")
        .expect("the balance figure must remain inside its own wrapper")
        .1;
    assert!(
        figure_cell.contains(".flex_none()"),
        "the wallet balance figure must stay in a non-shrinking wrapper"
    );
    assert!(
        bottom.contains("asset-exchange-unknown") && !bottom.contains("status_dot"),
        "unknown exchange headings stay explicit without a fake logo or status dot"
    );

    let render = code_only(&read_src("panels/assets/render.rs"));
    assert!(
        render.contains("self.ensure_roster_auto_w(cx);"),
        "Assets render must refill the automatic roster width before building Wallets"
    );
    let cache = code_only(&read_src("panels/assets/cache.rs"));
    assert!(
        cache.contains("self.cached_roster_auto_w = None;"),
        "Assets cache rebuild must invalidate the automatic roster width with its aggregates"
    );
}

/// The wallet roster's grouping preference must own exactly one optional layout key and one write
/// path, and every string it shows must exist in the Assets locales.
///
/// The plausible edit is a bare `bool` in the layout, or a second writer that flips the field
/// without marking the layout dirty: the first loses the absent-versus-disabled distinction, the
/// second makes the gear's choice survive until restart and then silently revert.
#[test]
fn assets_wallet_grouping_owns_one_layout_key_and_one_writer() {
    let settings = read_src("panels/assets/settings.rs");
    let table = read_src("panels/assets/table.rs");
    let view = read_src("panels/assets/mod.rs");
    let layout = read_unsplit("../../moon-core/src/config/layout.rs");
    for key in [
        "assets.settings.title",
        "assets.settings.display",
        "assets.settings.group_by_venue",
    ] {
        assert!(
            settings.contains(key),
            "the settings popup does not consume {key}"
        );
        assert_locale_key_in_every_language("assets", key);
    }

    let declaration = "pub assets_group_by_venue: Option<bool>";
    assert!(
        layout.contains(declaration),
        "the grouping preference must remain an optional layout key"
    );
    let at = layout.find(declaration).expect("missing declaration");
    assert!(
        layout[at.saturating_sub(120)..at]
            .contains("#[serde(default, deserialize_with = \"de_lenient\")]"),
        "a malformed hand edit must not discard the whole layout"
    );
    assert_eq!(
        settings
            .matches("layout.assets_group_by_venue = Some(value)")
            .count(),
        1,
        "exactly one writer may store the preference"
    );
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut production_sources = Vec::new();
    rust_sources(&src_root, &mut production_sources);
    for path in production_sources {
        let text = fs::read_to_string(&path).unwrap();
        let rel = path.to_string_lossy().replace('\\', "/");
        if rel.ends_with("panels/assets/settings.rs") {
            continue;
        }
        assert!(
            !text.contains("assets_group_by_venue = Some("),
            "{rel} writes the preference behind the settings module's back"
        );
    }
    assert!(
        settings.contains("backend.layout_dirty = true"),
        "an edit that never marks the layout dirty is forgotten at restart"
    );
    // Resolved where it is drawn, never cached in the view: the global "⧉" window and an Auto dock
    // tab can both show a wallet section, and a per-view copy would leave the surface that did not
    // host the gear drawing the old shape until restart.
    assert!(
        !view.contains("group_by_venue"),
        "the preference must not be copied into AssetsView state"
    );
    assert!(
        settings.contains("pub(super) fn group_by_venue(&self, cx: &App) -> bool")
            && settings.contains("self.backend"),
        "the reader must resolve the preference from the shared layout"
    );
    assert!(
        table.contains("self.group_by_venue(cx)")
            && table.contains("self.wallet_settings_popover(p, cx)"),
        "the wallet section must read the preference and carry the gear beside its refresh button"
    );
}

#[test]
fn status_bar_connection_and_license_are_localized() {
    // Neither caption is on the deliberately-untranslated list in locales/README.md, so an English
    // literal here is a localization regression rather than policy. The status bar does carry
    // entries from that list — the ticks/book/fps/CPU/RAM metrics string and the PRO/FREE plan
    // names — which is exactly why the ban names these two keys instead of banning English text.
    let text = read_src("shell/status_bar.rs");
    for key in ["status.connection", "status.license"] {
        assert!(
            text.contains(&format!("t!(\"{key}\"")),
            "status_bar.rs must render its label through t!(\"{key}\")"
        );
    }
    for banned in ["\"Connection:", "\"License:"] {
        assert!(
            !text.contains(banned),
            "status_bar.rs must not hard-code the English label {banned}"
        );
    }
}

/// The three status groups must remain visibly distinct while retaining every live RAM metric.
///
/// Plausible production regression: in `shell/status_bar.rs:Shell::status_bar`, replace the
/// `group_separator()` immediately after `license_text` with `separator()`. The named group-count
/// assertion reddens, because connection/license and BOOK/FPS would collapse into one dotted run.
#[test]
fn status_bar_keeps_three_glanceable_groups() {
    let text = read_src("shell/status_bar.rs");
    let left_items = text
        // A vec, not an array literal: the report-download item joins the first group only
        // while a catch-up runs.
        .split_once("let mut items = vec![")
        .expect("status bar must define its left items")
        .1
        .split_once(".right_items(right_items)")
        .expect("status bar must keep actions in the right region")
        .0;
    let groups = left_items
        .split("MoonStatusItem::group_separator()")
        .collect::<Vec<_>>();
    assert_eq!(
        groups.len(),
        3,
        "status_bar.rs must keep exactly three ordered left-side groups"
    );
    for (group, required) in [
        (groups[0], ["status_text", "license_text"].as_slice()),
        (
            groups[1],
            ["\"BOOK\"", "book_levels", "\"UI FPS\"", "fps"].as_slice(),
        ),
        (
            groups[2],
            [
                "\"CPU APP/SYS\"",
                "snap.cpu_process",
                "snap.cpu_system",
                "\"GPU\"",
                "snap.gpu_process",
                "\"RAM\"",
                "snap.mem_mb",
                "snap.mem_delta_mb",
            ]
            .as_slice(),
        ),
    ] {
        for marker in required {
            assert!(
                group.contains(marker),
                "status-bar group must contain {marker}"
            );
        }
    }
}

/// `shell/status_bar.rs:Shell::status_bar` must add terminal-version before moonbot.pro. Moving
/// the version item below that link makes the running-version readout the first trailing item a
/// narrow start-justified status region clips away.
#[test]
fn status_bar_prioritizes_the_running_version_before_the_moonbot_link() {
    let status_bar = code_only(&read_src("shell/status_bar.rs"));
    let right_items = status_bar
        .split_once("let mut right_items = Vec::new();")
        .expect("status bar must construct right items")
        .1
        .split_once(".right_items(right_items)")
        .expect("status bar must pass right items to MoonStatusBar")
        .0;
    let version = right_items
        .find(".id(\"terminal-version\")")
        .expect("right items must include the running-version readout");
    let moonbot = right_items
        .find(".id(\"moonbot-link\")")
        .expect("right items must include the moonbot.pro link");

    assert!(
        version < moonbot,
        "terminal-version must precede moonbot.pro so it survives narrow status-bar clipping"
    );
}

/// Protects the row viewport both log surfaces scroll sideways in.
///
/// The plausible edits are dropping the list's own `Hidden` scrollbar — which would ride the right
/// edge of the CONTENT, off screen, while a second bar appeared over the rows — and softening the
/// horizontal bar to a visibility that only shows it while scrolling. The wheel is deliberately
/// restricted to one axis, so a bar nobody can see is a tail nobody can reach.
#[test]
fn log_row_viewports_keep_a_reachable_horizontal_scrollbar() {
    let line_list = read_src("panels/line_list.rs");
    let viewport = braced_body(&line_list, "pub(crate) fn hscroll_viewport(");
    assert!(
        viewport.contains("MoonScrollAxis::Horizontal")
            && viewport.contains("MoonScrollbarVisibility::Always")
            && viewport.contains(".restrict_scroll_to_axis()"),
        "the shared row viewport must keep a permanently visible horizontal scrollbar"
    );
    let log_view = read_src("panels/log/view.rs");
    let trade_log_view = read_src("panels/report/trade_log/view.rs");
    for (surface, text) in [
        ("panels/log/view.rs", &log_view),
        ("panels/report/trade_log/view.rs", &trade_log_view),
    ] {
        assert!(
            text.contains(".scrollbar_visibility(MoonScrollbarVisibility::Hidden)")
                && text.contains("line_list::hscroll_viewport(")
                // Not merely hidden: a bar drawn HERE would ride the content and leave the viewport
                // to draw a second one over the rows.
                && !text.contains(".horizontal_scrollbar(")
                && !text.contains(".vertical_scrollbar("),
            "{surface} must hand its scrollbars to the shared viewport, not draw its own"
        );
    }
    // Following the tail has to yield to the bar as well as to the wheel: a drag that moved the
    // list would otherwise be undone by the next reload. The body is read, not just the call, or an
    // emptied listener would still pass on the wheel handler's own `pause_follow`.
    let grab = log_view
        .split_once(".capture_any_mouse_down(")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    assert!(
        grab.split("}))")
            .next()
            .unwrap_or_default()
            .contains("pause_follow"),
        "grabbing a Log scrollbar must pause tail following"
    );
}

/// `panels/log/controls.rs:source_combo` must keep raw identity inside the known exchange action;
/// replacing it with a label makes the heading inert, while storing the formatted label makes its
/// live membership empty even though the selector still reads correctly.
#[test]
fn log_exchange_headers_select_a_live_exchange_aggregate() {
    let controls = read_src("panels/log/controls.rs");
    let combo = braced_body(&controls, "pub(super) fn source_combo(");
    let known_exchange = braced_body(combo, "if let Some(venue) = venue");
    let unknown_exchange = braced_body(combo, "} else {");
    assert!(
        known_exchange.contains("MoonMenuItem::action_label(")
            && known_exchange.contains("let exchange = venue.id;")
            && known_exchange.contains("this.set_source(LogSource::Exchange(exchange), cx);")
            && !known_exchange.contains("MoonMenuItem::label(exchange_label)")
            && unknown_exchange.contains("MoonMenuItem::label(exchange_label)")
            && !unknown_exchange.contains("MoonMenuItem::action_label("),
        "known Log exchange headers must select an exchange source while Unknown stays passive"
    );

    let panel = code_only(&read_src("panels/log/mod.rs"));
    let snapshot = braced_body(&panel, "fn snapshot(");
    let membership = braced_body(&panel, "fn resolve_membership(");
    let pull = braced_body(&panel, "fn pull_rows(");
    let reload = braced_body(&panel, "fn reload_rows(");
    // The reload, file-selection guard and selector each classify exchanges as aggregates.
    // Count them separately so a duplicated check cannot hide a missing one.
    let view = code_only(&read_src("panels/log/view.rs"));
    let set_file = braced_body(&panel, "fn set_file(");
    let arms = |text: &str| {
        text.matches("LogSource::Aggregate | LogSource::Exchange(_)")
            .count()
    };
    assert!(
        panel.contains("Exchange(ExchangeId)")
            && snapshot.contains("LogSource::Exchange(_)")
            && snapshot.contains("exchange_membership")
            && arms(reload) == 1
            && arms(set_file) == 1
            && arms(&view) == 1
            && braced_body(reload, "if !is_agg").contains("self.refresh_available_files(")
            && braced_body(&view, "if !is_agg").contains("self.file_combo(")
            && membership.contains("render::exchange_core_ids(")
            // A membership change cannot be appended to: rows written by a departed core would stay
            // under the selected exchange's label. Only a full reload drops them.
            && braced_body(pull, "if exchange_membership_changed(").contains("self.reload_rows(b, cx);")
            && chain_between(reload, "self.buf.clear();", "let fresh =", "Log reload").contains("self.cursors.clear();"),
        "the selected Log exchange source must read only its current live membership"
    );

    let render = read_src("panels/log/render.rs");
    let signature = braced_body(&render, "pub(super) fn log_sig(");
    assert!(
        signature.contains("LogSource::Exchange(exchange)")
            && signature.contains("selected_core_log_sig(")
            && render.contains("pub(super) fn exchange_chart_candidates"),
        "exchange rows, refresh signatures, and chart candidates must share exchange scope"
    );
}

/// An open Log tab must extend its buffer, never rebuild it.
///
/// This is a cost contract, and it is invisible to every other kind of check: a full rebuild
/// produces exactly the same rows, so the panel looks correct while an open tab re-reads and
/// re-parses its whole source on every backend revision. Measured here at ten cores that was
/// ~25 ms per revision at 4 Hz — about a tenth of a core — against ~0.3 ms for the append path,
/// and it cost the same whether the errors-only filter kept a thousand rows or none.
///
/// The plausible regressions are a one-line "just reload, it's simpler" in `view.rs`, reading the
/// retained Classic source after effective Auto scope was resolved, or a parse creeping back into
/// the filter pass. All are shaped exactly like code that existed before the incremental path.
#[test]
fn an_open_log_tab_appends_new_lines_instead_of_rebuilding() {
    let view = read_src("panels/log/view.rs");
    let render_fn = braced_body(&view, "fn render(");
    assert!(
        render_fn.contains("self.pull_rows(backend.read(cx), cx);")
            && !render_fn.contains("self.reload_rows("),
        "an observed revision must take the incremental path, not a full reload"
    );

    let panel = read_src("panels/log/mod.rs");
    let pull = braced_body(&panel, "fn pull_rows(");
    let coherent_anchors = [
        "let (source, file, workspace_owned) = self.effective_selection(b);",
        "let membership = self.resolve_membership(b, &source);",
        "let sources = self.data_sources(b, &source, workspace_owned);",
        ".record_reload(render::log_sig(b, &self.group, &source));",
        "let fresh = self.cursors.pull(b, &source, &sources, membership.as_ref());",
        "self.append_rows(fresh, cx);",
    ];
    let anchor_positions = coherent_anchors.map(|anchor| {
        pull.find(anchor)
            .unwrap_or_else(|| panic!("the incremental Log path must contain `{anchor}`"))
    });
    assert!(
        anchor_positions.windows(2).all(|pair| pair[0] < pair[1])
            && !pull.contains("self.snapshot("),
        "the incremental path must snapshot one effective scope, record its signature, pull its \
         cursors, and append without rebuilding"
    );

    // Parsing belongs to arrival. The filter passes run over buffered rows — `refilter` over the
    // whole buffer on every keystroke, `passes` once per row — and must only READ what arrival
    // already computed. Naming the parsing calls rather than grepping for `to_lowercase` is
    // deliberate: an earlier spelling of this check passed the moment the lowering moved one
    // function along, which is placement, not the property.
    let buffer = read_src("panels/log/buffer.rs");
    let parsing = ["LineView::parse", "flatten_lines", "find_coin", "classify_"];
    for scope in ["fn refilter(", "fn passes(", "fn extend_view_from("] {
        let body = braced_body(&buffer, scope);
        assert!(
            parsing.iter().all(|call| !body.contains(call)),
            "{scope} must not re-parse buffered rows"
        );
    }
    assert!(
        braced_body(&buffer, "fn ingest(").contains("LineView::parse"),
        "new lines are the only ones that get parsed"
    );

    // The steady state of a busy source is a buffer sitting AT its cap, so eviction happens on
    // every revision. Rebasing the visible indices has to stay arithmetic; re-running the filters
    // over the whole buffer there would put the full pass back on the per-revision path by the
    // back door, with every other check here still green.
    let evict = braced_body(&buffer, "fn evict(");
    assert!(
        !evict.contains("refilter") && evict.contains("-= dropped"),
        "eviction must rebase the visible list, not refilter it"
    );

    // Splicing rows in above what is on screen moves the positions a selection is stored as. The
    // buffer reports that; dropping the report is how a held selection silently starts addressing
    // lines the user never picked.
    assert!(
        braced_body(&buffer, "fn ingest(").contains("Disturbance::Moved")
            && braced_body(&panel, "fn append_rows(").contains("self.selection.clear()"),
        "movement under a selection must reach the selection"
    );
}

/// The Log panel's cost must stay visible in `render_diag.log`.
///
/// This work is invisible to every other signal: the panel does it inside `render`, so a regression
/// shows up only as process CPU mixed in with the charts — which is exactly why the original defect
/// survived. Each counter has to sit at the site that does the work it names, or the number drifts
/// away from the thing it is trusted to measure and the log starts lying with confidence.
#[test]
fn the_log_panels_work_is_counted_where_it_happens() {
    let diag = read_src("diag.rs");
    // Inside the macro invocation, not merely somewhere in the file: a counter declared as a bare
    // `static` would still read as present here while `snapshot_and_reset` never samples or clears
    // it, so it would print nothing and silently accumulate.
    let declared = diag
        .split_once("diag_counters!(")
        .and_then(|(_, rest)| rest.split_once("\n);"))
        .map(|(list, _)| list)
        .expect("the counter list must stay a single macro invocation");
    for counter in [
        "LOG_RENDER",
        "LOG_PULL",
        "LOG_LINES_PARSED",
        "LOG_ROWS_FILTERED",
        "LOG_ROWS_EVICTED",
        "LOG_REFILTER",
        "LOG_RELOAD",
        "LOG_WORK_US",
    ] {
        assert!(
            declared.contains(counter),
            "{counter} must be declared inside diag_counters!, or it is never sampled"
        );
    }

    let buffer = read_src("panels/log/buffer.rs");
    let panel = read_src("panels/log/mod.rs");
    let view = read_src("panels/log/view.rs");

    // The render rate, as every sibling panel reports it. Without it a per-frame cost reads as a
    // per-revision one.
    assert!(
        braced_body(&view, "fn render(").contains("LOG_RENDER"),
        "the Log panel must report its render rate like Orders, Assets and News do"
    );

    // Volumes must be summed, not counted per call: `bump` here instead of `bump_by` would turn
    // "lines parsed" into "batches parsed" and hide a whole-buffer re-parse behind a rate of 4.
    for (scope, source, counter) in [
        ("fn ingest(", &buffer, "LOG_LINES_PARSED"),
        ("fn extend_view_from(", &buffer, "LOG_ROWS_FILTERED"),
        ("fn evict(", &buffer, "LOG_ROWS_EVICTED"),
    ] {
        let body = braced_body(source, scope);
        // Spelled as two independent facts rather than one exact call string: rustfmt reflows a long
        // call across lines, and a test pinned to one layout would go green by accident.
        assert!(
            body.contains(counter)
                && body.contains("bump_by(")
                && !body.contains(&format!("bump(&crate::diag::{counter}")),
            "{scope} must add its VOLUME to {counter}, not one event per call"
        );
    }

    // Whole-buffer filter passes and full re-reads are events, counted where they happen.
    assert!(
        braced_body(&buffer, "fn refilter(")
            .contains("crate::diag::bump(&crate::diag::LOG_REFILTER")
            && braced_body(&panel, "fn reload_rows(")
                .contains("crate::diag::bump(&crate::diag::LOG_RELOAD"),
        "whole passes and full re-reads must be counted at their own sites"
    );

    // Eviction must count what it DROPPED. Counting the rows that stayed would sit at the cap
    // forever — a busy panel is always at its cap — and print the correct state as a fault.
    let evict = braced_body(&buffer, "fn evict(");
    assert!(
        evict.contains("LOG_ROWS_EVICTED, dropped as u64")
            && !evict.contains("cap + self.view.len()"),
        "eviction must count dropped rows, not the buffer that survived"
    );

    // The revision path is timed at both ends of it, or the figure silently excludes the expensive
    // half: a full re-read is where the old whole-source cost lived.
    for scope in ["fn pull_rows(", "fn reload_rows("] {
        let body = braced_body(&panel, scope);
        assert!(
            body.contains("diag_timer()") && body.contains("record_work_us(timer)"),
            "{scope} must be timed into log_work_us"
        );
    }

    // `pull_rows` returns early into `reload_rows` for the cases a buffer cannot absorb. The bump
    // has to sit AFTER those, or reloads are reported as incremental reads — the one confusion that
    // would make the whole set say the opposite of the truth.
    let pull = braced_body(&panel, "fn pull_rows(");
    let bump_at = pull
        .find("LOG_PULL")
        .expect("the incremental read must be counted");
    let last_reload = pull
        .rfind("self.reload_rows(b, cx);")
        .expect("pull_rows must still fall back to a full reload");
    assert!(
        bump_at > last_reload,
        "LOG_PULL must be bumped after the reload fallbacks, not on every call"
    );
}

#[test]
fn toolbar_row_budget_counts_every_rule_it_draws() {
    // `controls::toolbar::row_fit` decides which of the row's labels collapse by summing the row's
    // fixed width, and it restates the row's structure to do so — the rule count among it. The row
    // itself is built 250 lines below, so the two are coupled only by hand.
    //
    // Plausible future edit, and the reason this test exists: a sixth section is added to the row
    // with its `design::chrome_divider` sibling, and `row_fit` is not touched. Nothing fails to
    // compile, and at any comfortable window width nothing looks wrong — the budget is short by one
    // rule plus its gaps, so at some narrow width a label stays on screen after the row has already
    // outgrown the window and the trailing window buttons clip off the right edge. That is the
    // exact failure `row_fit` exists to prevent, so an undercount defeats the mechanism silently.
    //
    // Static, because this harness has no gpui `App` and cannot lay a row out; it pins the COUPLING
    // rather than any pixel value, the same way the header ticker's popup test does.
    let text = read_unsplit("controls/toolbar.rs");
    let drawn = fn_body(&text, "pub fn toolbar(")
        .matches("design::chrome_divider(cx, p)")
        .count();
    let budgeted = fn_body(&text, "fn gap_counts(")
        .split_once("let sections: [usize; ")
        .and_then(|(_, rest)| rest.split_once(']'))
        .and_then(|(value, _)| value.parse::<usize>().ok())
        .expect("each possible divider belongs to one section");

    assert_eq!(
        budgeted, drawn,
        "row_fit budgets {budgeted} rules while toolbar() draws {drawn}: the collapse thresholds \
         are off by the difference, which shows up only as the trailing cluster clipping at a \
         narrow window"
    );
}

/// `controls/mod.rs:lev_bounds_for` must preserve the terminal fallback only for an unknown cap
/// and otherwise end at the coin cap; restoring an account-current maximum lets users choose
/// leverage the exchange rejects.
#[test]
fn leverage_slider_bounds_end_at_the_known_coin_maximum() {
    let controls = read_src("controls/mod.rs");
    let bounds = code_only(fn_body(&controls, "pub fn lev_bounds_for("));

    assert!(
        bounds.contains("if coin_max <= 0 {\n        return LEV_BOUNDS;\n    }"),
        "an unknown or spot coin must retain the exact terminal fallback bounds"
    );
    assert!(
        bounds.contains("(min, coin_max as f32, step)"),
        "a known coin maximum must be the slider upper bound"
    );
    assert!(
        !bounds.contains(".max("),
        "the upper bound must not grow to preserve an above-cap current leverage"
    );
}

/// `controls/metric.rs:metric_popup_content` must keep its only `set_leverage` call in the Apply
/// button; adding one to a preset makes a single x50 click change real account leverage without
/// confirmation.
#[test]
fn leverage_presets_only_stage_values_until_apply() {
    let metric = code_only(braced_body(
        &read_src("controls/metric.rs"),
        "pub fn metric_popup_content(",
    ));
    assert_eq!(
        metric.matches(".set_leverage(").count(),
        1,
        "metric_popup_content must contain exactly one exchange leverage write"
    );
    let apply = chain_between(
        &metric,
        "MoonButton::new(\"toolbar-lev-apply\")",
        ".render();",
        "leverage Apply button",
    );
    assert!(
        braced_body(apply, ".on_click(").contains("b.session.set_leverage("),
        "the only exchange leverage write must remain inside toolbar-lev-apply"
    );
}

/// `controls/toolbar.rs:row_fit` must budget the Profit Monitor launcher; changing its control-tier
/// glyph multiplier back to four makes this assertion red and lets the trailing launcher clip at narrow
/// Main-window widths.
#[test]
fn toolbar_budget_includes_every_singleton_launcher() {
    let text = read_unsplit("controls/toolbar.rs");
    let budget = fn_body(&text, "fn row_fit(");
    // The native row, overflow menu and placed launcher faces all use `launch_target`.
    let toolbar = fn_body(&text, "pub(super) fn launch_target(");
    let drawn = toolbar.matches("=> LaunchTarget {").count();
    assert_eq!(
        drawn, 5,
        "row_fit must budget every launcher rendered by toolbar"
    );
    assert!(
        budget.contains("design::glyph_btn_w(cx) * 5.0"),
        "row_fit must reserve icon width for every open_window_button rendered by toolbar"
    );
    assert!(toolbar.contains("\"toolbar-profit-monitor\""));
    assert!(toolbar.contains("crate::analytics::profit_monitor::open"));
}

/// `controls/toolbar.rs:toolbar` must retain the requested launcher order and the two
/// semantic dividers: after Screener, then after Analytics. Moving any launcher or divider
/// changes the operator's stable target sequence even though every destination still opens.
#[test]
fn toolbar_orders_launchers_around_one_semantic_divider() {
    let text = read_unsplit("controls/toolbar.rs");
    let toolbar = code_only(fn_body(&text, "pub fn toolbar("));
    // The descriptions (and their ids) live in `launch_target`, in row order; the draw sites and
    // the dividers stay in `toolbar`.
    let targets = code_only(fn_body(&text, "pub(super) fn launch_target("));
    let ids = [
        "toolbar-profit-monitor",
        "toolbar-screener",
        "toolbar-strategies",
        "toolbar-analytics",
        "toolbar-settings",
    ];
    let positions = ids.map(|id| {
        targets
            .find(&format!("\"{id}\""))
            .unwrap_or_else(|| panic!("{id} launcher must remain present"))
    });

    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "launcher order must be Profit Monitor, Screener, Strategies, Analytics, Settings"
    );
    // The row draws each launcher through `button(Launcher::..)`; the sections and dividers are
    // checked against those draw sites.
    let drawn = [
        "ProfitMonitor",
        "Screener",
        "Strategies",
        "Analytics",
        "Settings",
    ];
    let positions = drawn.map(|name| {
        toolbar
            .find(&format!("button(Launcher::{name})"))
            .unwrap_or_else(|| panic!("{name} launcher must be drawn"))
    });
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "launcher draw order must be Profit Monitor, Screener, Strategies, Analytics, Settings"
    );
    let between_first_and_last = &toolbar[positions[0]..positions[4]];
    assert!(
        !toolbar[positions[0]..positions[1]].contains(".child(design::chrome_divider(cx, p))"),
        "Profit Monitor and Screener must share the leading launcher section"
    );
    assert!(
        !toolbar[positions[2]..positions[3]].contains(".child(design::chrome_divider(cx, p))"),
        "Strategies and Analytics must share one section"
    );
    assert_eq!(
        between_first_and_last
            .matches(".child(design::chrome_divider(cx, p))")
            .count(),
        2,
        "the trailing cluster must contain two internal dividers"
    );
    assert!(
        toolbar[positions[1]..positions[2]].contains(".child(design::chrome_divider(cx, p))"),
        "the first trailing divider must sit between Screener and Strategies"
    );
    assert!(
        toolbar[positions[3]..positions[4]].contains(".child(design::chrome_divider(cx, p))"),
        "the second trailing divider must sit between Analytics and Settings"
    );
}

/// `controls/toolbar.rs:row_fit` must derive all four optional launcher widths from their live
/// localized labels, while `open_window_button` must emit either the whole label or only a tooltip.
/// Reintroducing a fixed width or an always-present text segment clips translations at font scale.
#[test]
fn toolbar_launcher_labels_are_measured_and_all_or_none() {
    let text = read_module_tree("controls/toolbar.rs");
    let fit = fn_body(&text, "fn row_fit(");
    let measure = fn_body(&text, "fn launcher_label_width(");
    let captions = fn_body(&text, "fn translated(");
    let resolve = fn_body(&text, "fn resolve_row(");
    let toolbar = fn_body(&text, "pub fn toolbar(");
    let button = fn_body(&text, "fn open_window_button(");

    assert!(measure.contains("design::ui_text_width_zoomed("));
    assert!(measure.contains("design::BODY_TEXT"));
    assert!(measure.contains("TOOLBAR_LAUNCHER_TEXT_WEIGHT"));
    assert!(
        measure.contains("false,"),
        "launcher widths must measure the UI family their labeled controls render in, or narrow-header shedding clips captions or hides them too early"
    );
    let labeled_launchers = chain_between(
        toolbar,
        "shows_any(&[Launcher::Strategies",
        "overflow_button(folded",
        "labeled launcher containers",
    );
    assert_eq!(
        labeled_launchers
            .matches(".font_family(design::ui_font())")
            .count(),
        2,
        "the Strategies/Analytics section and Settings hosting div must both render control captions in the UI family measured by launcher_label_width"
    );
    assert!(measure.contains(".max(design::glyph_btn_w(cx))"));
    assert!(
        toolbar.contains("Captions::for_window(window, cx)")
            && captions.contains("labels.map(|label| launcher_label_width(cx, &label))")
            && resolve.contains("captions,")
            && fit.contains("] = captions.launchers;"),
        "the toolbar must pass measured launcher widths into every fit"
    );
    let mut previous = 0;
    for (label, width) in [
        ("toolbar.screener", "fit.screener_width"),
        ("toolbar.analytics", "fit.analytics_width"),
        ("toolbar.strategies", "fit.strategies_width"),
        ("shell.settings_btn", "fit.settings_width"),
    ] {
        let start = captions.find(&format!("t!(\"{label}\")")).expect(label);
        assert!(start > previous, "launcher order changed at {label}");
        previous = start;
        assert!(
            fit.contains(width.trim_start_matches("fit.")),
            "row_fit must budget the measured width of {label}"
        );
        assert!(
            toolbar.contains(width),
            "toolbar must pass {width} to open_window_button"
        );
    }
    assert!(!text.contains("SETTINGS_BTN_W"));
    assert!(measure.contains("TOOLBAR_LAUNCHER_PAD_X"));
    assert!(button.contains("if labeled_width.is_some()"));
    assert!(button.contains("padding_x(TOOLBAR_LAUNCHER_PAD_X)"));
    assert!(button.contains("btn.text_segment(label") || button.contains(".text_segment(label"));
    assert!(button.contains("btn.tooltip(label)"));
}

/// `core_status/table.rs:core_status_row` and `servers_view.rs:server_card` must keep each
/// protocol-v4 field bound to its correctly scoped UI metric. The By-IP process row is gone
/// with the tree; a card shows the machine CPU and free RAM the server header used to show.
/// Swapping process/system CPU or process/free memory compiles but gives the operator a
/// believable number with the wrong scope.
#[test]
fn core_status_table_binds_scoped_telemetry_columns() {
    let text = read_src("panels/core_status/table.rs");
    let flat_row = braced_body(&text, "fn core_status_row(");
    let cell_text = braced_body(&text, "pub(super) fn cell_text_for(");
    let version_cell = braced_body(&text, "fn version_hover_cell(");
    let servers = read_src("panels/core_status/servers_view.rs");
    let server_card = braced_body(&servers, "fn server_card(");
    let mark_src = read_src("panels/core_status/version_mark.rs");

    for key in [
        "core_status.col.server",
        "core_status.col.version",
        "core_status.col.cpu_proc",
        "core_status.col.cpu_sys",
        "core_status.col.cpus",
    ] {
        assert!(
            text.contains(key),
            "core_status/table.rs must bind the scoped telemetry column `{key}`"
        );
    }
    for banned in [
        "core_status.col.cpu_avg",
        "core_status.col.mem_app",
        "core_status.col.mem_sys",
        "core_status.col.free_page",
    ] {
        assert!(
            !text.contains(banned),
            "core_status/table.rs must not resurrect the removed column `{banned}` (v4 \
             KernelHealth has no source for it; `cpu_avg` mislabels machine CPU as an average)"
        );
    }
    let cell_text = code_only(cell_text);
    for (key, formatter) in [
        ("cpu_proc", "percent(sys.process_cpu_percent)"),
        ("cpu_sys", "percent(sys.system_cpu_percent)"),
        ("mem_used", "memory_u16(sys.used_memory_mb)"),
        ("free_phys", "memory_u16(sys.free_physical_memory_mb)"),
        ("cpus", "count(sys.logical_cpu_count)"),
    ] {
        assert!(
            cell_text.contains(&format!("\"{key}\" => {formatter}")),
            "cell_text_for lost the scoped telemetry arm `{key}` -> `{formatter}`"
        );
    }
    let flat_row = code_only(flat_row);
    for key in ["cpu_proc", "cpu_sys", "mem_used", "free_phys", "cpus"] {
        assert!(
            flat_row.contains(&format!("cell_text_for(r, \"{key}\")")),
            "the Flat row must draw `{key}` through cell_text_for"
        );
    }
    assert!(
        !flat_row.contains("scoped_text("),
        "scoped_text must not sit between the row and cell_text_for"
    );
    for binding in [
        "cpu_load(group.system_cpu_percent, group.logical_cpu_count)",
        "memory_free(group.process_memory_mb, group.free_physical_memory_mb)",
        "group_build_parts(&group.version)",
    ] {
        assert!(
            code_only(server_card).contains(binding),
            "the server card lost the scoped telemetry binding `{binding}`"
        );
    }
    assert!(
        code_only(version_cell)
            .contains("build_parts(r.server_version, r.server_version_suffix.as_deref())"),
        "the Flat row lost the Core Status build binding"
    );
    let mark = code_only(braced_body(&mark_src, "fn version_mark("));
    assert!(
        mark.contains("MoonBadge::new(")
            && mark.contains(".font_family(design::mono())")
            && mark.contains(".when(!shown,")
            && mark.contains(".invisible()"),
        "the build letter must stay a mono number plus a reserved MoonBadge slot"
    );
    assert!(
        code_only(version_cell).contains("version_mark("),
        "the Flat build cell must paint the same number-and-tag mark"
    );
}

/// `core_status/servers_view.rs:servers_view` must not capture a strong
/// `CoreStatusView` entity in a card callback; replacing the weak owner with
/// `let tree_owner = cx.entity();` leaks the panel and its observers.
#[test]
fn core_status_tree_renderer_holds_a_weak_owner() {
    let text = read_src("panels/core_status/servers_view.rs");

    assert!(
        text.contains("let weak_view = cx.entity().downgrade();") && text.contains(".upgrade()"),
        "Core Status card callbacks must downgrade and conditionally upgrade their view owner"
    );
    assert!(
        !text.contains("let tree_owner = cx.entity();"),
        "Core Status MoonTree retained a strong panel handle and created an ownership cycle"
    );
}

/// Publishing status on every backend drain floods the panel with telemetry repaints. The shared
/// warning-engine clock owns that throttle; bypassing its CPU average makes the number flicker.
#[test]
fn core_status_throttles_repaints_and_averages_cpu() {
    let text = code_only(&read_src("panels/core_status/mod.rs"));
    let boot = code_only(&read_src("startup/boot.rs"));
    let sample = braced_body(&boot, "if telemetry_tick {");
    assert!(boot.contains("let telemetry_tick = b.warn.tick_due(elapsed_ms)"));
    assert!(sample.contains("b.core_status_revision.update(cx, |_, cx| cx.notify())"));
    let observer = braced_body(&text, "cx.observe(&core_status_revision,");
    assert!(observer.contains("this.refresh_sample(cx)"));
    let backend_observer = braced_body(&text, "cx.observe(&backend,");
    assert!(braced_body(backend_observer, "if !update_changed").contains("return;"));
    assert!(
        backend_observer.find("if !update_changed").unwrap()
            < backend_observer.find("this.refresh_sample(cx)").unwrap(),
        "ordinary backend drains must not bypass the telemetry clock; only update transitions may refresh immediately"
    );
    // Detection and CPU averaging moved to the backend engine; the panel must read the smoothed
    // value from it rather than the raw last sample. `collect` lives in the cache-pipeline module.
    let cache = read_src("panels/core_status/cache.rs");
    assert!(
        cache.contains("b.warn.avg_cpu("),
        "Core Status must display CPU smoothed by the backend warning engine, not the raw last sample"
    );
    let engine = read_src("backend/core_warn.rs");
    assert!(
        engine.contains("fn averaged(") && engine.contains("CPU_WINDOW_SECS"),
        "the warning engine must average CPU over the window"
    );
}

/// Protects the market popups from letting the wheel reach whatever they cover.
///
/// The plausible edit is dropping `occlude()` while reshuffling a popup's chrome — it reads as a
/// no-op next to the `stop_propagation` already there. The chart reads the wheel through an
/// ordinary gpui handler gated on its own hitbox, so without the occluder a scroll over the coin
/// list also rescales the chart behind it, and a scroll over the header ticker reaches the
/// surface under the header. Neither shows up in any unit test: it is visible only in a running
/// build.
#[test]
fn market_popups_occlude_the_wheel_from_the_surface_behind() {
    let coin_search = read_unsplit("controls/coin_search.rs");
    let ticker = read_src("shell/ticker.rs");

    let popup = braced_body(&coin_search, "pub(crate) fn render_popup<F, G, H, E>(");
    assert!(
        popup.contains(".occlude()"),
        "the coin-search popup must occlude, or the wheel over its results rescales the chart \
         behind them"
    );

    let layers = braced_body(&ticker, "pub(super) fn ticker_popup_layers(");
    assert!(
        layers.contains(".occlude()"),
        "the header ticker's popup box must occlude: its caption and query input sit ABOVE the \
         occluding results list, so that band would still pass the wheel through"
    );
}

/// Protects the header ticker picker from closing when the pointer moves onto its result list.
///
/// The results list occludes (see the test above), so GPUI's hit test stops at it and the popup
/// box behind it reports `on_hover(false)` the moment the pointer steps from the query field onto
/// a row — before any click. Closing from the box's leave therefore closed the picker on the way
/// to the venue (#1313). The plausible edit is moving the close back into the box's hover handler,
/// where it reads as the natural place; the leave must come from the dismiss layer, which both
/// occluders hide and which is therefore hovered only when the pointer is outside the popup.
#[test]
fn header_ticker_picker_closes_on_the_dismiss_layer_hover_not_the_box_leave() {
    let ticker = read_src("shell/ticker.rs");
    let layers = braced_body(&ticker, "pub(super) fn ticker_popup_layers(");
    let box_at = layers
        .find("\"header-ticker-popup-box\"")
        .expect("the popup box id must stay in ticker_popup_layers");
    let dismiss_at = layers
        .find("\"header-ticker-popup-dismiss\"")
        .expect("the dismiss layer id must stay in ticker_popup_layers");
    assert!(
        box_at < dismiss_at,
        "the box is built before its dismiss layer"
    );
    // The box is armed against outside presses after it is built; that close is not its leave.
    let armed_at = layers
        .find("coin_search::dismissible(")
        .expect("the box must close on a press outside it");
    let popup_box = &layers[box_at..armed_at];
    let dismiss = &layers[dismiss_at..];
    assert!(
        !popup_box.contains("close_ticker_popup"),
        "the popup box must not close the picker: its leave fires when the pointer steps onto \
         the occluding result list, still inside the popup"
    );
    let hover_at = dismiss
        .find(".on_hover(")
        .expect("the dismiss layer must carry the leave-to-close hover handler");
    assert!(
        dismiss[hover_at..].contains("close_ticker_popup"),
        "the dismiss layer's hover must close the picker"
    );
}

/// Protects every stack card's gutter from being decided by a literal at the call site.
///
/// The plausible edit is passing `true` (or `!fullscreen`) straight into `chart_stack_card`.
/// The gutter is 8px of panel colour drawn BELOW the card, and it also
/// shortens the chart body by that much — so a stack holding one tile shows an empty strip under
/// the chart, and Main's right-click gesture moved the chart vertically for no visible reason.
/// Both stacks must route the decision through the one predicate that knows how many tiles there
/// are.
#[test]
fn stack_cards_take_their_gutter_from_the_shared_decision() {
    let stack = read_src("chart_tabs/stack.rs");
    assert!(
        stack.contains("pub(super) fn tile_gutter("),
        "the shared gutter decision must live in stack.rs beside the card that draws it"
    );

    for rel in ["chart_tabs/main_stack/tabs.rs", "chart_tabs/add_stack.rs"] {
        let source = read_src(rel);
        let call = chain_between(&source, "chart_stack_card(", ");", rel);
        assert!(
            call.contains("tile_gutter("),
            "{rel}: the chart_stack_card call must take its gutter from tile_gutter, not a literal"
        );
    }
}

/// Protects the Main tab row from appearing where it says nothing, and its handlers from
/// addressing charts by a number that moves.
///
/// Two plausible edits, both silent. Rendering the row unconditionally costs a strip of chart
/// height to name a market the card header already names. And keeping the click handlers' snapshot
/// as indices — the shape the tab strip above it uses, where tabs do not renumber — would let an
/// expiring chart or a comparison lock reordering the stack slide a different market under a
/// perfectly in-range index, so a click selects, fullscreens or CLOSES the wrong chart.
#[test]
fn the_main_tab_row_is_gated_and_addresses_charts_by_identity() {
    let main_stack = read_src("chart_tabs/main_stack/tabs.rs")
        + &read_src("chart_tabs/main_stack/focus.rs")
        + &read_src("chart_tabs/main_stack/close.rs");

    let row = braced_body(&main_stack, "fn render_tab_row(");
    assert!(
        row.contains("live.len() < 2"),
        "the row must be suppressed below two charts"
    );
    assert!(
        row.contains("Rc<Vec<(CoreId, String)>>"),
        "its handlers must snapshot chart IDENTITY, never indices"
    );

    // Both gestures funnel through one selection method, and THAT is where the identity is turned
    // into a current index — at the moment the handler fires, not when the row was drawn.
    let select = braced_body(&main_stack, "fn select_market(");
    assert!(
        select.contains("self.index_of("),
        "select_market must resolve the identity to a current index when it fires"
    );
    for name in ["fn focus_market(", "fn fullscreen_market("] {
        let body = braced_body(&main_stack, name);
        assert!(
            body.contains("self.select_market("),
            "{name} must go through the shared selection, not resolve or assign on its own"
        );
    }

    let close_at = braced_body(&main_stack, "fn close_at(");
    assert!(
        close_at.contains("remap_active_index("),
        "close_at must re-resolve the active chart by identity: removing an earlier entry shifts \
         every index after it"
    );
    assert!(
        close_at.contains("remove_chart_at("),
        "and must release the panel and any comparison lock through the shared removal, not a \
         second copy of it"
    );
}

/// Protects the chart tab strips from going back to absolute layout plus overlay chrome.
///
/// The plausible edit is restoring `.bounds(MoonRect::new(0, 0, viewport, h))` and an
/// `.absolute().right(...)` toolbar cluster: that is how the old strip was wired, and it reads as
/// "give the widget a size." The widget then made its own root absolute, clipped overflow, and the
/// toolbar painted on top of tab labels. Main's coin row wrapped the same strip in
/// `overflow_x_scroll`, which jumped because the children were absolute.
///
/// The contract is: both call sites opt into the overflow menu, the strip yields with
/// `flex_1`/`min_w_0`, and neighbouring chrome is a flex sibling rather than an overlay.
/// The shared row also paints `shell_high` across that sibling and carries the strip's full-width
/// one-pixel bottom rule: deleting either builder during a layout refactor restores the dark
/// toolbar band or the visibly broken hairline at the strip/chrome seam.
///
/// Both are the Flat skin's. Under the Facet skin `MoonTabStrip` paints no fill, so the row must
/// paint none either and its line must fade: an ungated `shell_high` there draws a flat band
/// across the top of the chart area, under the Obsidian theme only, where no screenshot of the
/// five Flat themes would show it.
#[test]
fn chart_tab_strips_are_in_flow_and_yield_to_chrome() {
    let strip = code_only(braced_body(
        &read_src("chart_tabs/strip.rs"),
        "fn render(&mut self, window: &mut Window",
    ));
    assert!(
        strip.contains(".overflow_menu(true)"),
        "the Main/Add strip must opt into the overflow chevron"
    );
    assert!(
        !strip.contains(".bounds(MoonRect::new("),
        "bounds() was the absolute-root workaround; the strip sizes in-flow"
    );
    assert!(
        strip.contains("let right_cluster = h_flex()") && strip.contains(".flex_none()"),
        "the right chrome cluster must be a flex sibling, not an overlay"
    );
    assert!(
        !strip.contains("let right_cluster = div()"),
        "restoring a div overlay for the cluster puts tab labels under the toolbar again"
    );
    assert!(
        strip.contains(".flex_1()") && strip.contains(".min_w_0()"),
        "the strip must yield remaining width to the cluster"
    );
    assert!(
        strip.contains(".children(fig_dismiss)"),
        "the dismiss layer must stay on the chart body so it cannot cover the in-row cluster"
    );
    let flat = strip.split_whitespace().collect::<Vec<_>>().join(" ");
    let tab_row = chain_between(
        &flat,
        "lite.editor_lane( BarId::Chart, h_flex() .h(px(strip_h))",
        ".child(right_cluster) .into_any_element(),",
        "the shared chart tab row",
    );
    let flat_fill = ".when(!facet, |row| row.bg(rgb(p_strip.shell_high)))";
    assert!(
        tab_row.contains(flat_fill),
        "the shared tab row must paint shell_high behind the in-flow chrome cluster under the \
         Flat skin"
    );
    assert_eq!(
        tab_row.matches(".bg(rgb(p_strip.shell_high))").count(),
        1,
        "and nowhere else: under the Facet skin the row stays unfilled"
    );
    assert!(
        strip.contains("let facet = design::is_facet(cx);"),
        "the gate must read the active skin"
    );
    let continued_rule = chain_between(
        tab_row,
        flat_fill,
        ".child(div().flex_1().min_w_0().h_full().child(strip))",
        "the chart tab row surface and strip slot",
    );
    assert!(
        continued_rule.contains(
            ".child( div() .absolute() .left(px(0.0)) .bottom(px(0.0)) .w_full() .h(px(1.0))"
        ) && continued_rule.contains("line.bg(rgba_from(p_strip.border, 0.78))"),
        "the row must continue the strip's full-width one-pixel bottom rule behind the chrome"
    );
    let facet_rule = chain_between(
        continued_rule,
        "if facet {",
        "} else {",
        "the Facet arm of the chart tab row's bottom line",
    );
    assert!(
        facet_rule.contains("fading_rule_h(") && !facet_rule.contains("p_strip.border"),
        "under the Facet skin that line must be a fading rule, not the solid border ink"
    );

    let row = code_only(braced_body(
        &read_src("chart_tabs/main_stack/tabs.rs"),
        "fn render_tab_row(",
    ));
    assert!(
        row.contains(".overflow_menu(true)"),
        "the Main coin row must opt into the overflow chevron"
    );
    assert!(
        !row.contains("overflow_x_scroll"),
        "the strip scrolls itself; wrapping it in overflow_x_scroll was the jumpy path"
    );
    assert!(
        !row.contains(".bounds(MoonRect::new("),
        "the coin row must not restore the absolute-root bounds workaround"
    );
}

/// Protects every path that removes a Main chart from doing its own teardown.
///
/// The plausible edit is independently popping the entry and closing its panel in each path.
/// Each chart also owns state OUTSIDE its own entry — a comparison lock it may be
/// the anchor of, and the published list of markets Orders highlights — and a removal that skips
/// those leaves surviving charts locked to a leader that is gone, or Orders pointing at charts that
/// no longer exist. It is invisible until a user hits Shift+Escape or waits out the idle timer.
#[test]
fn every_main_chart_removal_goes_through_the_shared_teardown() {
    let main_stack = read_src("chart_tabs/main_stack/close.rs");

    for name in ["fn close_active(", "fn close_at(", "fn prune_idle("] {
        let body = braced_body(&main_stack, name);
        assert!(
            body.contains("remove_chart_at("),
            "{name} must release the chart through the shared removal"
        );
        assert!(
            !body.contains("self.charts.remove("),
            "{name} must not take a chart out of the stack itself"
        );
    }

    // `close_all` drains the whole stack rather than removing one entry, so it settles the same
    // state itself; what it must not do is forget it. `sync_compare` ends a comparison whose
    // anchor chart is gone.
    let close_all = braced_body(&main_stack, "fn close_all(");
    assert!(
        close_all.contains("self.sync_compare(cx)")
            && close_all.contains("sync_backend_open_markets("),
        "close_all must drop the comparison anchor and republish the open-market list"
    );

    // The idle sweep must re-resolve the selection by identity: an EARLIER chart expiring shifts
    // every later index, so a clamped number selects somebody else's market.
    let prune = braced_body(&main_stack, "fn prune_idle(");
    assert!(
        prune.contains("remap_active_index("),
        "prune_idle must re-resolve the active chart by identity, not clamp its old index"
    );
}

/// Protects the coin-search popup's multi-select hint from wrapping onto a second line.
///
/// The plausible edit is dropping `whitespace_nowrap` while restyling the note, or adding a longer
/// translation and assuming the box will cope. It will not: wrapped, the hint doubles the popup's
/// header and pushes the first result out of view. The popup's width is font-scaled while the
/// dictionary values are not, so the guarantee has to be structural — the line clips rather than
/// folds — and nothing else in the popup would fail if it folded.
#[test]
fn the_multi_select_hint_clips_instead_of_wrapping() {
    let coin_search = read_unsplit("controls/coin_search.rs");
    let popup = braced_body(&coin_search, "pub(crate) fn render_popup<F, G, H, E>(");
    let hint = chain_between(
        popup,
        "if multi_select {",
        "chart.coin.multi_hint",
        "the multi-select hint",
    );

    assert!(
        hint.contains(".whitespace_nowrap()") && hint.contains(".overflow_hidden()"),
        "the hint must be pinned to one line and clip: wrapped, it hides the first result"
    );
}

/// Protects one-server Auto search from repeating the server or covering a result row.
///
/// The plausible edit is changing `when(show_server_per_row, ..)` to `when(true, ..)` while
/// restyling the row. The popup would still show the correct Auto context above the list, but every
/// row would regain the redundant `@server` suffix and recreate the clutter this context removes.
/// Restoring a tooltip to the result row would cover that row, so the server remains visible only in
/// the popup context. A detached Buttons panel and the native strip share the same search
/// builder because the owner determines the search scope in both windows.
#[test]
fn single_server_auto_search_names_the_server_once() {
    let coin_search = read_unsplit("controls/coin_search.rs");
    let context = code_only(braced_body(
        &coin_search,
        "pub(crate) fn single_server_context(",
    ));
    assert!(
        context.contains("let [core] = cores.as_slice()"),
        "the popup context must require the actual search scope to resolve to exactly one core"
    );

    let popup = code_only(braced_body(
        &coin_search,
        "pub(crate) fn render_popup<F, G, H, E>(",
    ));
    assert!(
        popup.contains("let show_server_per_row = server_context.is_none()")
            && popup.contains("chart.coin.server_context"),
        "a popup-level server context must be the sole decision that suppresses row attribution"
    );
    let popup_server_context = code_only(chain_between(
        &popup,
        "if let Some(server) = server_context {",
        "if multi_select {",
        "the single-server popup context",
    ));
    assert!(
        popup_server_context.contains("t!(\"chart.coin.server_context\", server = server)")
            && popup_server_context.contains(".child(context)"),
        "the single-server popup must visibly name its server above the result rows"
    );
    let rows = code_only(braced_body(&coin_search, "fn push_section<F, G, E>("));
    assert!(
        rows.contains(".when(show_server_per_row, |row|"),
        "single-server Auto rows must omit the repeated visible @server suffix"
    );
    let result_row = code_only(chain_between(
        &rows,
        "let on_pick_row = on_pick.clone();",
        "if !open || members <= 1 {",
        "the grouped coin result row",
    ));
    assert!(
        !result_row.contains(".tooltip(") && !result_row.contains("text_tooltip("),
        "the grouped coin result row must not attach a tooltip that can cover it"
    );

    let source = read_src("chart_tabs/strip.rs");
    let render = code_only(braced_body(
        &source,
        "fn render(&mut self, window: &mut Window",
    ));
    let trigger = code_only(braced_body(
        &read_src("chart_tabs/placed.rs"),
        "fn render(self, window: &mut Window",
    ));
    assert!(
        render.contains(".market_list("),
        "the chart strip must use the shared market list"
    );
    assert!(
        trigger.contains(".market_list("),
        "a detached panel must draw the same market list for its owner"
    );
    let list = code_only(braced_body(&source, "fn market_list("));
    assert!(
        list.contains("auto_workspace_chart_core")
            && list.contains("coin_search_bucket")
            && list.contains("single_server_context")
            && list.contains("server_context,"),
        "ChartTabs must Auto-gate the context and derive it from the active search bucket"
    );
}

/// Protects the movers suggestion from offering one market once per core that can open it.
///
/// The plausible edit is restoring the `flat_map` over every consumer core — it looks like the
/// generous choice, and it is what the typed search does. But a mover is a property of the MARKET,
/// so on a config where dozens of cores share an exchange the top of eight becomes the same coin
/// repeated down the entire list, which is what the section is for reading past.
///
/// "First" means the first consumer that can open the market: a Compact core holds only the
/// markets it loaded, so the pick walks the consumers in order and stops at the first that
/// carries the mover — still one core per mover.
#[test]
fn the_movers_suggestion_offers_each_market_once() {
    let coin_search = read_unsplit("controls/coin_search.rs");
    let suggest = braced_body(&coin_search, "pub(crate) fn suggest_volatile(");
    let code: String = suggest
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        code.contains(".1.iter().find(") && code.contains("})?;"),
        "each mover must resolve to the FIRST core that can open it"
    );
    assert!(
        !code.contains(".flat_map(|mover|"),
        "and must not fan a mover out across every consuming core"
    );
}

/// Protects every core-settings write handler from bypassing its seeded-target guard — and the
/// expert window, whose cores are picked by name, from bypassing the shared send that guard hands
/// the page to.
///
/// A Classic chart switch must not retarget the popup. Reads and actions in
/// its renderer use the captured address even before the next repaint.
///
/// Comments are stripped first: the doc comments beside these guards name
/// `resolve_core_settings_write` in prose, so a raw substring search would stay green with the
/// call itself deleted.
#[test]
fn core_settings_writes_go_through_the_guard_or_the_shared_send() {
    // The popup is split across a frame and its tabs; a handler moved into one of the tab modules
    // must not escape this check, which is exactly what happened when the tabs were introduced.
    for module in [
        "shell/core_settings_popup.rs",
        "shell/core_settings_popup/widgets.rs",
        "shell/core_settings_popup/general.rs",
        "shell/core_settings_popup/autostart.rs",
    ] {
        let src = code_only(&read_src(module));
        assert!(
            !src.contains("active_trade_core("),
            "{module} must not follow the active chart"
        );
        if module != "shell/core_settings_popup/general.rs" {
            assert!(
                src.contains("resolve_core_settings_write("),
                "{module} must check the original target before acting"
            );
        }
    }

    let core_settings = code_only(&read_src("shell/core_settings.rs"));
    for signature in [
        "pub(super) fn reconcile_core_settings_popup(",
        "pub(super) fn core_settings_armed_click(",
    ] {
        let body = braced_body(&core_settings, signature);
        assert!(
            body.contains("resolve_core_settings_write("),
            "{signature} must resolve its write address through resolve_core_settings_write"
        );
    }

    // The OK press is the one write that carries the whole staged draft, so it is the one that must
    // never fall back to whatever core is active when the button is clicked. The popup's send
    // resolves its address through the guard and then hands the page to `send_core_config_to`,
    // the one function BOTH surfaces end in: the clamp, the mask and the client-side filter halves
    // live there once, so a second copy of the send is how the two would come to disagree.
    let draft = code_only(&read_src("shell/core_settings/draft.rs"));
    let send = braced_body(&draft, "pub(crate) fn send_core_config(");
    assert!(
        send.contains("resolve_core_settings_write("),
        "send_core_config must resolve its write address through resolve_core_settings_write, \
         not a bare b.active_trade_core(group)"
    );
    assert!(
        send.contains("send_core_config_to("),
        "send_core_config must hand the resolved core to send_core_config_to rather than carry a \
         second copy of the clamp and the mask"
    );
    let commit = braced_body(&draft, "pub(crate) fn commit_core_draft(");
    assert!(
        commit.contains("send_core_config("),
        "commit_core_draft must send through send_core_config, which carries the seeded-target \
         guard, the leverage clamp and the section mask"
    );

    // The expert window is the second surface. Its cores are picked by name in its own list, so
    // the active-core guard does not apply to it — but it must not grow its own send either:
    // `edit_core_config` there would bypass the clamp, the mask and the client-side halves in one
    // step. The module's root, its directory AND its pages: `read_module` reads neither
    // `core_expert.rs` itself nor any subdirectory, and the pages under `core_expert/pages/` are
    // where every control that stages a value lives.
    let expert_module = code_only(&format!(
        "{}\n{}\n{}",
        read_src("core_expert.rs"),
        read_module("core_expert"),
        read_module("core_expert/pages")
    ));
    assert!(
        !expert_module.contains("edit_core_config("),
        "the expert core-settings window must reach the core through send_core_config_to, never \
         call session.edit_core_config directly"
    );
    // OK and Apply share ONE send; it is that function that must reach the wire through the
    // shared helper, and both buttons must go through it rather than grow a send of their own.
    let expert_commit_src = code_only(&read_src("core_expert/commit.rs"));
    let send_expert = braced_body(&expert_commit_src, "fn send(");
    assert!(
        send_expert.contains("send_core_config_to("),
        "CoreExpertView::send must send every target's page through send_core_config_to"
    );
    // And what it sends is each target's OWN latest snapshot with the staged fields laid over it,
    // never the anchor's page: a bulk OK that copied one core's whole page onto another would
    // overwrite every parameter the two held differently.
    assert!(
        send_expert.contains(".overlay(") && send_expert.contains("live_core_config()"),
        "CoreExpertView::send must overlay the staged changes on each target's live snapshot"
    );
    for button in ["fn commit(", "fn apply("] {
        let body = braced_body(&expert_commit_src, button);
        assert!(
            body.contains("self.send(") && !body.contains("send_core_config_to("),
            "{button} must send through CoreExpertView::send, not a copy of it"
        );
    }
}

/// The expert window's pages must own their control ids, and must not draw a control they never
/// declared.
///
/// Ids address ONE store shared by the whole window (`shell::core_settings::editors`), and a page
/// looks a control up by id at draw time. Two failures follow from that and neither is visible at
/// runtime: two pages claiming one id share a single control — whichever draws second moves the
/// other's row — and a body that asks for an id no spec declared simply draws nothing, silently,
/// which on one of the deliberately dead rows nobody would ever notice.
///
/// Checked over the sources because the specs cannot be called from a test: they take a
/// `CoreConfig`, which is projected from the wire and deliberately has no `Default`.
#[test]
fn expert_pages_own_their_control_ids() {
    // Every page and the prefix its ids carry. A new page is a line here, which is the point: the
    // prefix is what keeps two pages' ids apart in one store.
    const PAGES: [(&str, &str); 9] = [
        ("general", "exp-gen-"),
        ("login", "exp-log-"),
        ("telegram", "exp-tlg-"),
        ("autobuy", "exp-buy-"),
        ("autostart", "exp-as-"),
        ("interface", "exp-int-"),
        ("hotkeys", "exp-hk-"),
        ("special", "exp-sp-"),
        // Moonbot's appearance block, drawn under the Interface page on the same tab.
        ("view", "exp-view-"),
    ];

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("core_expert")
        .join("pages");
    let files: Vec<String> = fs::read_dir(&root)
        .expect("core_expert/pages must exist")
        .map(|entry| entry.expect("readable page entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .map(|path| {
            path.file_stem()
                .expect("page file name")
                .to_string_lossy()
                .to_string()
        })
        // The repo's conventional siblings are not pages: unit tests live beside their module and
        // shared helpers in `common.rs`. Without this they would fail here with a message about id
        // prefixes, which is not what would be wrong with them.
        .filter(|name| !matches!(name.as_str(), "tests" | "common" | "mod"))
        .collect();
    for page in &files {
        assert!(
            PAGES.iter().any(|(name, _)| name == page),
            "core_expert/pages/{page}.rs is not listed in this test: give it an id prefix of its \
             own so its controls cannot collide with another page's"
        );
    }

    let mut owners: Vec<(&str, String)> = Vec::new();
    for (page, prefix) in PAGES {
        assert!(
            files.iter().any(|name| name == page),
            "this test lists a page {page} that no longer exists"
        );
        let src =
            code_only(&fs::read_to_string(root.join(format!("{page}.rs"))).expect("readable page"));
        let ids: Vec<String> = src
            .split('"')
            .filter(|part| part.starts_with("exp-"))
            .map(str::to_string)
            .collect();
        for id in &ids {
            assert!(
                id.starts_with(prefix),
                "{page}.rs declares {id}, which does not carry that page's prefix {prefix}"
            );
        }
        // A control the body draws must also be declared: every `widgets::` helper that takes the
        // store returns None for an id no spec built, and the row then renders without its control
        // and without a word. Whitespace is collapsed first, because rustfmt wraps roughly half of
        // these calls between the helper and its id — matching the raw source silently skipped
        // them, which is every draw site on two of the pages.
        let flat = src.split_whitespace().collect::<Vec<_>>().join(" ");
        for id in &ids {
            let draws: usize = ["slider", "field", "field_masked", "num"]
                .iter()
                .map(|helper| flat.matches(&format!("{helper}(store, \"{id}\"")).count())
                .sum();
            // Counted with the quotes, not as a substring: `exp-as-blink` occurs inside
            // `exp-as-blink-up`, so a bare substring count let a drawn-but-undeclared id pass on the
            // strength of an unrelated longer one beside it. And measured AGAINST the draw sites,
            // not against a fixed two, so an id drawn on two rows and declared by no spec cannot
            // vouch for itself.
            assert!(
                draws == 0 || flat.matches(&format!("\"{id}\"")).count() > draws,
                "{page}.rs draws {id} but declares no spec for it, so the row renders empty"
            );
        }
        // A page that outgrew one file keeps its sections in `pages/<page>/` — the Special page's
        // hang watchdog lives in `special/watchdog.rs`. Those ids are the page's too, so they carry
        // its prefix and join the collision check; the unit-test sibling is not a section.
        let mut unique = ids;
        let dir = root.join(page);
        if dir.is_dir() {
            for entry in fs::read_dir(&dir).expect("readable page folder") {
                let path = entry.expect("readable page section").path();
                let is_section = path.extension().is_some_and(|ext| ext == "rs")
                    && path.file_stem().is_some_and(|stem| stem != "tests");
                if !is_section {
                    continue;
                }
                let src = code_only(&fs::read_to_string(&path).expect("readable page section"));
                for id in src.split('"').filter(|part| part.starts_with("exp-")) {
                    assert!(
                        id.starts_with(prefix),
                        "{page}/{} declares {id}, which does not carry that page's prefix {prefix}",
                        path.display()
                    );
                    unique.push(id.to_string());
                }
            }
        }
        unique.sort_unstable();
        unique.dedup();
        owners.extend(unique.into_iter().map(|id| (page, id)));
    }

    assert!(
        !owners.is_empty(),
        "no expert-page control ids found; this check would pass vacuously"
    );
    let mut ids: Vec<&String> = owners.iter().map(|(_, id)| id).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(
        ids.len(),
        before,
        "two expert pages share one control id: {owners:?}"
    );
}

/// A table host must sit in a container that actually gives it HEIGHT.
///
/// This shipped broken twice in one sitting, both times invisible to every other gate: the build,
/// the unit tests, clippy and FireTest all pass while the panel draws a row counter and no table at
/// all — not even a header — because `MoonDataTable` is a virtual list with no content height of
/// its own. Two ways to lose it, and this panel found both:
///
/// - a bare `div()` is `Display::Block` (gpui `Style::default`), where the host's `flex_1` is inert;
/// - `h_flex()` is `flex_row().items_center()`, and a centred child is laid out at its content
///   height, which for that list is zero.
///
/// In a COLUMN, `flex_1` is the height — so the rule is that the table's container is a `v_flex`
/// carrying `flex_1`, and that the render lays nothing out with `h_flex`. Reverting either half
/// must fail here rather than in a screenshot.
#[test]
fn the_alerts_table_sits_in_a_container_that_gives_it_height() {
    let src = read_src("panels/alerts/mod.rs");
    let render = code_only(braced_body(
        &src,
        "fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement",
    ));
    assert!(
        render.contains("self.table(p, cx)"),
        "the Alerts render no longer builds its table here; move this contract with it"
    );
    let container = render
        .split_once("self.table(p, cx)")
        .expect("checked above")
        .0;
    let container = container
        .rsplit_once("let body = ")
        .unwrap_or_else(|| panic!("the Alerts table must be built into a `body` container"))
        .1;
    assert!(
        container.starts_with("v_flex()"),
        "the Alerts table's container must be a `v_flex`, where `flex_1` is the HEIGHT; it is: {}",
        container.lines().next().unwrap_or_default()
    );
    assert!(
        container.contains(".flex_1()"),
        "the Alerts table's container must claim the remaining height with `flex_1()`"
    );
    assert!(
        !render.contains("h_flex()"),
        "the Alerts render must not lay its body out with `h_flex()`: it centres its children, and          a centred virtual list is drawn at zero height"
    );
}

/// Protects the two menus from silently returning to their fixed 220-pixel widths.
///
/// The plausible production edit is replacing the fitted calls in `controls/coin_menu.rs` and
/// `panels/orders/controls.rs` with their former fixed-width APIs. It compiles and preserves every
/// action, but long core names and translated settings rows clip as in the reported screenshots.
#[test]
fn coin_and_orders_settings_menus_keep_fitted_width_routes() {
    let coin_menu = code_only(&read_src("controls/coin_menu.rs"));
    let orders = code_only(&read_src("panels/orders/controls.rs"));

    assert!(
        coin_menu.contains("window.open_fitted_moon_context_menu(")
            && coin_menu.contains("MENU_MIN_WIDTH,")
            && coin_menu.contains("MENU_MAX_WIDTH,"),
        "the shared coin menu must use the fitted Root-owned MoonUI context-menu route"
    );
    assert!(
        !coin_menu.contains("window.open_moon_context_menu("),
        "the shared coin menu must not restore its fixed-width Root route"
    );
    assert!(
        orders.contains(".fit_menu_width(SETTINGS_MENU_MIN_W, SETTINGS_MENU_MAX_W)")
            && orders.contains(".items(Self::sort_menu_items(&view, self.view))"),
        "Orders settings must fit its existing item model without replacing its callbacks"
    );
    assert!(
        !orders.contains(".menu_width(220.0)"),
        "Orders settings must not restore the fixed width that clips translated rows"
    );
}

/// Protects the two guards that keep a bare-key binding from firing on something the user did not
/// press.
///
/// Caps Lock and a lone modifier reach a window as a change of modifier state, so both windows read
/// them through `MoonHotkeyModifierWatch`. Two edits break that quietly. Dropping `forget()` from
/// the activation observer lets the state a window is RE-TOLD when it regains focus read as a
/// press: Caps Lock flipped in another application, or Alt still held from the Alt+Tab that brought
/// the window back, would run a trading action nobody asked for. Dropping the capture-phase
/// `interrupt()` on mouse-down lets the modifier held for a chart gesture — Moonbot's own Ctrl+Left
/// order move — commit as a binding when the hand comes off it.
#[test]
fn bare_key_bindings_ignore_a_refocused_state_and_a_mouse_gesture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = [
        ("shell/init.rs", root.join("shell").join("init.rs")),
        ("shell/render.rs", root.join("shell").join("render.rs")),
        (
            "detached_host/mod.rs",
            root.join("chart_tabs").join("detached_host").join("mod.rs"),
        ),
        (
            "detached_host/render.rs",
            root.join("chart_tabs")
                .join("detached_host")
                .join("render.rs"),
        ),
        (
            "trade_window/window.rs",
            root.join("trade_window").join("window.rs"),
        ),
        (
            "trade_window/render.rs",
            root.join("trade_window").join("render.rs"),
        ),
    ];
    for (name, path) in files {
        let source = fs::read_to_string(&path).unwrap();
        // #608: `trade_window/window.rs` carries the new deactivation observer — the trade
        // window's `mod.rs` is the VIEW module and has no window-activation wiring of its own, so
        // the heuristic gains `window.rs` rather than matching on `mod.rs` again.
        let observer =
            name.ends_with("init.rs") || name.ends_with("mod.rs") || name.ends_with("window.rs");
        if observer {
            assert!(
                source.contains("modifier_watch.forget()"),
                "{name} must forget the keyboard state when its window loses focus"
            );
        } else {
            assert!(
                source.contains("modifier_watch.interrupt()"),
                "{name} must withdraw a lone-modifier tap when a mouse gesture starts"
            );
            // Through `window::input_hook`, not inline: `Window::on_mouse_event` belongs to the
            // paint phase and `render` runs a phase earlier, which is a debug assertion in the
            // fork and killed the UI-atlas capture build on its first frame. What must not change
            // is that the listener is a WINDOW-level one - the chart consumes its own presses, so
            // a listener on the root element never sees them.
            assert!(
                source.contains("window_mouse_hook(") && source.contains("&MouseDownEvent"),
                "{name} must take mouse-down at the window level, through window::input_hook"
            );
        }
    }
}

/// Pins that every keyboard path which can reach a binding answers the typing question.
///
/// Derived rather than listed, because the failure this guards is a path nobody remembered: a
/// third window root calls `hotkeys::resolve` and inherits the resolver without the answer it
/// needs, or the app-level interceptor — which runs BEFORE actions and before every root, and so
/// no root gate can cover — loses its own check and cancels a live order on the Tab that was meant
/// to leave a search field.
#[test]
fn every_binding_path_answers_the_typing_question() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    let mut resolvers = 0;
    for path in sources {
        // Normalized like `read_src`, and for its reason: a checkout with CRLF would make the
        // statement slice below end at a line break that is not there on this machine.
        let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let source = code_only(&text);
        // Both resolvers, so the test's name holds: the modifier path already takes the flag as a
        // parameter, and a third root could just as easily inherit that one without it.
        let calls: Vec<&str> = source
            .match_indices("hotkeys::resolve")
            .map(|(at, _)| &source[at..])
            .collect();
        if calls.is_empty() {
            // A root that imported the name instead of spelling the path would slip past the scan
            // above, so the import is banned rather than handled.
            assert!(
                !source.contains("use crate::hotkeys::resolve"),
                "{} must call the resolver by its full path, which is what this scan reads",
                path.display()
            );
            continue;
        }
        resolvers += 1;
        assert!(
            source.contains("let typing = window.is_text_input_active();"),
            "{} must read the typing state from the window it received",
            path.display()
        );
        for call in calls {
            // Balanced parens, not "up to the next `;`": one root passes its config through
            // `as_ref()`, and a resolver written as a trailing expression carries no semicolon at
            // all — either would slice the argument list somewhere it does not end.
            let Some(open) = call.find('(') else {
                continue;
            };
            let mut depth = 0usize;
            let mut args = &call[open + 1..];
            for (at, ch) in call[open..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            args = &call[open + 1..open + at];
                            break;
                        }
                    }
                    _ => {}
                }
            }
            assert!(
                args.contains("typing"),
                "{} must resolve with the live typing state, not a constant",
                path.display()
            );
        }
    }
    assert!(
        // #608: the trade window is now a third root that calls `hotkeys::resolve` /
        // `resolve_modifiers`; losing that route must drop this count, not just the trade
        // window's own tests.
        resolvers >= 3,
        "expected all three window roots to resolve hotkeys"
    );
    assert!(
        code_only(&read_src("startup/boot.rs")).contains("is_text_input_active()"),
        "the app-level keystroke interceptor must not act on a press a field is taking"
    );
}

/// A held Tab over a chart must never reach focus navigation, and a repeat must never resend a
/// cancel.
///
/// The desk holds Tab while sweeping the pointer across the order lines it wants gone. Between two
/// lines nothing is hovered, and a repeat let through is one `root::Tab` -> `focus_next` ->
/// `Window::refresh`: focus walks the whole terminal and the window redraws once per repeat
/// (measured 1/s -> 23/s). The interceptor is the only code that sees the key before the action,
/// so it is the only place that can spend the repeat; the `is_held` flag reached it through
/// `KeystrokeEvent` for exactly this. The same flag feeds the panel's cancel route, which would
/// otherwise send the same cancel on every repeat until the core echoed.
#[test]
fn a_held_tab_is_spent_before_focus_navigation() {
    let boot = code_only(&read_src("startup/boot.rs"));
    let at = boot
        .find("cx.intercept_keystrokes(")
        .expect("boot.rs installs the Tab interceptor");
    let body = &boot[at..];
    let body_flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    // The stop must be THIS branch's. Whitespace is intentionally flattened because rustfmt may
    // re-indent this call without changing the interceptor contract.
    assert!(
        body_flat.contains(
            &"if cancelled || repeat_over_chart { cx.stop_propagation();"
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        ),
        "a Tab repeat over a chart must be stopped whether or not it cancelled an order"
    );
    assert!(
        body_flat.contains(
            &"cancel_hovered_order( &tab_backend, &crate::hotkeys::HotkeyPress::key(&ev.keystroke, ev.is_held), window, cx, )"
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        ),
        "the Tab route must hand its HotkeyPress and window to the cancel route"
    );
    // Scoped to the chart under the pointer — away from one, a held Tab keeps the ordinary
    // auto-repeat walk every other application has — and covering Shift+Tab, which walks backwards
    // with the same draw per hop.
    assert!(
        body.contains("let repeat_over_chart = ev.is_held")
            && body.contains("(bare || ev.keystroke.modifiers == Modifiers::shift())")
            && body.contains("&& crate::hotkeys::chart_hovered(&tab_backend, cx);"),
        "the repeat rule must be scoped to a hovered chart and cover Shift+Tab"
    );
    // Every caller of the cancel route, including the Delete path through `on_hotkey`, passes the
    // event's own flag down — a constant would either resend on every repeat or never send at all.
    for path in ["shell/actions.rs", "chart_tabs/detached_host/mod.rs"] {
        let source = code_only(&read_src(path));
        let calls = source.matches("hotkeys::cancel_hovered_order(").count();
        let flagged = source
            .matches("hotkeys::cancel_hovered_order(&self.backend, &press, window, cx)")
            .count();
        assert!(
            calls >= 1 && calls == flagged,
            "{path}: {flagged} of {calls} cancel_hovered_order calls pass the repeat flag"
        );
        assert!(
            source.contains(
                "self.dispatch_hotkey(
            action,
            crate::hotkeys::HotkeyPress::key(&ev.keystroke, ev.is_held),
            window,
            cx,
        )"
            ),
            "{path}: on_hotkey must construct HotkeyPress from the event keystroke and held status"
        );
    }
    let trade = code_only(&read_src("panels/chart/trade.rs"));
    assert!(
        trade.contains("b.cancel_hold.address((core, uid))"),
        "the panel must spend a repeat over the order it already cancelled without resending"
    );
}

/// A caret with a click of its own, inside a row that toggles on a click, toggles twice: the arrow
/// then does nothing. Every fold of Settings is such a row, so its caret is the passive
/// `MoonDisclosure::glyph`. The one exception stops its click from reaching the row.
#[test]
fn a_fold_of_settings_has_no_caret_with_a_click_of_its_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root.join("settings"), &mut sources);
    let own_click: Vec<_> = sources
        .into_iter()
        .filter(|path| {
            code_only(&fs::read_to_string(path).unwrap()).contains("MoonDisclosure::button")
        })
        .collect();
    let tape = root
        .join("settings")
        .join("telegram")
        .join("server_tape.rs");
    assert_eq!(own_click, std::slice::from_ref(&tape));
    let tape = code_only(&fs::read_to_string(tape).unwrap());
    let caret = tape.split_once("MoonDisclosure::button").unwrap().1;
    assert!(caret.split_once("app.stop_propagation()").unwrap().0.len() < 500);
}

/// A renderer that replays an old presentation skips the width guard altogether.
/// Resolve fonts only for measurement, and keep the shared presentation inputs in step.
#[test]
fn replay_and_measurement_share_presentation_inputs() {
    /// Keep the common fields and ignore comments, qualifications and local state.
    fn shared(
        source: &str,
        signature: &str,
        skip: &[&str],
    ) -> std::collections::BTreeMap<String, String> {
        code_only(braced_body(source, signature))
            .lines()
            .skip(1)
            .filter_map(|line| line.trim().split_once(':'))
            .filter(|(name, _)| !skip.contains(name))
            .map(|(name, value)| {
                (
                    name.to_owned(),
                    value.trim().replace("gpui::Pixels", "Pixels"),
                )
            })
            .collect()
    }
    let chrome = read_src("chrome/mod.rs");
    let regions = read_src("shell/regions.rs");
    let local = ["viewport", "active", "maximized", "fullscreen", "focus"];
    let labels = shared(&chrome, "struct MeasureStyle", &["fonts"]);
    assert_eq!(labels, shared(&regions, "struct Presentation", &local));
    assert!(
        ["scale", "zoom", "rem", "locale", "theme"]
            .iter()
            .all(|key| labels.contains_key(*key))
    );
    let reader = braced_body(&chrome, "fn read(");
    let render = braced_body(&regions, "fn region<");
    let measured = shared(reader, "Self {", &["fonts"]);
    let replayed = shared(render, "Presentation {", &local);
    for key in labels.keys() {
        assert_eq!(
            measured.get(key).expect(key),
            replayed.get(key).expect(key),
            "{key}"
        );
    }
}
