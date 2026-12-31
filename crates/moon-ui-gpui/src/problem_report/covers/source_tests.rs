//! Review new deferred surfaces, identities and result percentages before they enter a picture.

use std::{fs, path::Path};

/// Walk the binary sources, excluding unit fixtures and the recorder itself.
fn visit(root: &Path, dir: &Path, check: &mut impl FnMut(&str, &str)) {
    for entry in fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            if !matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some("problem_report" | "tests")
            ) {
                visit(root, &path, check);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs")
            && !matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some("tests.rs" | "leak_fixture.rs")
            )
        {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            check(&name, &fs::read_to_string(path).expect("Rust source"));
        }
    }
}

/// Keep multiplicity so a second call in an already reviewed function still needs a decision.
fn inventory(file: &str, source: &str, sites: &mut Vec<String>) {
    let mut function = "";
    for line in source
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
    {
        if let Some((_, rest)) = line.split_once("fn ") {
            function = rest
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap();
        }
        let line: String = line.split_whitespace().collect();
        // Tables often pass a generic `text` to the painter. Inventory the field read
        // even when a formatter or local binding separates it from the cell.
        let separator = |c: char| !c.is_ascii_alphanumeric() && c != '_';
        let selectors = line
            .split_once("=>")
            .into_iter()
            .flat_map(|(keys, _)| keys.split(separator));
        let fields = line
            .split('.')
            .skip(1)
            .filter_map(|s| s.split(separator).next());
        for token in fields.chain(selectors) {
            if result_field(token) {
                sites.push(format!("{file} {function} result:{token}"));
            }
        }
        for (prefix, kind) in [
            ("MoonPopover::new(", "popover"),
            ("MoonPopupMenu::new(", "popup"),
            ("MoonInput::new(", "input"),
            ("MoonMenuItem::with_key(", "keyed-item"),
            ("twin_label::title(", "twin-title"),
            ("deferred(", "deferred"),
            ("open_fitted_moon_context_menu", "menu"),
            (".tooltip(move|", "tip"),
            (".tooltip(|", "tip"),
            ("::result_pct(", "deal-return"),
        ] {
            for (at, _) in line.match_indices(prefix) {
                if kind == "deferred" && at > 0 && line.as_bytes()[at - 1] == b'_' {
                    continue;
                }
                sites.push(format!("{file} {function} {kind}"));
            }
        }
        for sink in [
            ".child(",
            ".label(",
            ".title(",
            ".trigger_tooltip(",
            "MoonDataCell::text(",
            "MoonText::new(",
            "MoonBadge::new(",
            "MoonButtonSegment::new(",
        ] {
            for (at, _) in line.match_indices(sink) {
                let tail = &line[at + sink.len()..];
                if let Some(field) = identity(tail) {
                    sites.push(format!("{file} {function} {sink}{field}"));
                }
            }
        }
    }
}

/// Recognize wire names, calculated returns and named captures in formatted cells.
fn result_field(token: &str) -> bool {
    if token.len() < 6 {
        return false;
    }
    let key = token.to_ascii_lowercase().replace('_', "");
    matches!(
        key.as_str(),
        "profitabs" | "profitabscolumn" | "openpnlpct" | "winrate" | "profitfactor"
    ) || [
        "profitpct",
        "profitpercent",
        "pnlpct",
        "pnlpercent",
        "returnpct",
        "returnpercent",
        "resultpct",
        "resultpercent",
    ]
    .iter()
    .any(|name| key.starts_with(*name))
}

/// Direct field reads, simple bindings and named captures inside formatted captions.
fn identity(expression: &str) -> Option<&str> {
    let name = |field: &str| {
        result_field(field)
            || matches!(
                field,
                "name"
                    | "title"
                    | "label"
                    | "display_name"
                    | "core"
                    | "server"
                    | "group"
                    | "preset"
                    | "strategy"
                    | "core_name"
                    | "server_name"
                    | "group_name"
                    | "preset_name"
                    | "strat_name"
                    | "strategy_name"
                    | "pick_server"
            )
    };
    if let Some(format) = expression.strip_prefix("format!(\"") {
        return format
            .split('"')
            .next()?
            .split('{')
            .skip(1)
            .filter_map(|s| s.split_once('}').map(|(key, _)| key))
            .map(|key| key.split_once(':').map_or(key, |(field, _)| field))
            .find(|key| name(key));
    }
    let first = expression
        .trim_start_matches('&')
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
        .next()?;
    first.split('.').take(2).find(|field| name(field))
}

/// Adding an unreviewed column must fail even if the formatter and painter are separate.
#[test]
fn result_columns_require_review_before_paint() {
    let mut sites = Vec::new();
    inventory(
        "table.rs",
        "fn cell() {\n\"profitpct\" => paint(text),\n}",
        &mut sites,
    );
    assert_eq!(sites, ["table.rs cell result:profitpct"]);
    for field in ["win_rate", "winrate", "profit_factor", "pnl_pct"] {
        sites.clear();
        let source =
            format!("fn row() {{\nlet text = fmt(row.{field});\nMoonDataCell::text(text)\n}}");
        inventory("table.rs", &source, &mut sites);
        assert_eq!(sites, [format!("table.rs row result:{field}")]);
    }
    sites.clear();
    inventory(
        "table.rs",
        "fn row() {\ndb::PROFIT_ABS_COLUMN => paint(text),\n}",
        &mut sites,
    );
    assert_eq!(sites, ["table.rs row result:PROFIT_ABS_COLUMN"]);
    assert_eq!(
        identity("format!(\"{profit_pct:+.2}%\")"),
        Some("profit_pct")
    );
    assert_eq!(identity("row.change_24h_pct"), None);
}

/// Select and combobox menus do not publish a PopoverState. Review every new construction,
/// including one split across two lines, before it can enter a stamped window.
#[test]
fn independent_picker_menus_have_a_guard() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut actual = Vec::new();
    visit(&root, &root, &mut |file, source| {
        if !matches!(
            file.split('/').next(),
            Some(
                "panels"
                    | "shell"
                    | "controls"
                    | "chrome"
                    | "chart_tabs"
                    | "trade_window"
                    | "window"
            )
        ) {
            return;
        }
        let code: String = source
            .lines()
            .filter(|s| !s.trim_start().starts_with("//"))
            .flat_map(str::split_whitespace)
            .collect();
        // Also catch a constructor split over multiple lines, outside the per-line inventory.
        let mut sites = Vec::new();
        inventory(file, source, &mut sites);
        assert_eq!(
            code.matches("MoonInput::new(").count(),
            sites.iter().filter(|s| s.ends_with(" input")).count(),
            "{file}: unreviewed editable field"
        );
        for picker in ["MoonSelect::", "MoonCombobox::", "MoonTextArea::"] {
            for _ in code.matches(picker) {
                actual.push(format!("{file} {picker}"));
            }
        }
    });
    actual.sort();
    assert_eq!(
        actual,
        [
            "chart_tabs/main_stack/empty/arrange.rs MoonSelect::", // Inside a tracked popover.
            "controls/language_picker.rs MoonCombobox::",          // Language names only.
            "panels/report/controls.rs MoonCombobox::",            // Checked in the trigger.
            "shell/core_settings_popup/general.rs MoonTextArea::", // Inside a tracked popover.
        ]
    );
}

/// New layers, identity sinks and percentage readers need an explicit privacy decision.
#[test]
fn every_layer_and_identity_has_a_decision() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut actual = Vec::new();
    visit(&root, &root, &mut |file, source| {
        inventory(file, source, &mut actual)
    });
    let mut expected = Vec::new();
    for line in include_str!("decisions.txt").lines() {
        let (site, reason) = line.rsplit_once(' ').expect("a privacy decision");
        assert!(!reason.is_empty());
        expected.push(site.to_string());
    }
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
}

/// Require the wrapper at each sink, including the fallback for dynamic Report columns.
fn missing(file: &str, source: &str) -> Vec<&'static str> {
    let code: String = source
        .lines()
        .filter(|s| !s.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect();
    REQUIRED
        .iter()
        .filter(|(path, needle, count)| *path == file && code.matches(needle).count() < *count)
        .map(|(_, needle, _)| *needle)
        .collect()
}

/// Removing any reviewed protection must be detected even if a different wrapper survives nearby.
#[test]
fn every_reviewed_sink_rejects_a_missing_cover() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for &(file, needle, _) in REQUIRED {
        let source = fs::read_to_string(root.join(file)).expect("source");
        assert!(
            missing(file, &source).is_empty(),
            "{file}: {:?}",
            missing(file, &source)
        );
        let code: String = source
            .lines()
            .filter(|s| !s.trim_start().starts_with("//"))
            .flat_map(str::split_whitespace)
            .collect();
        let broken = code.replacen(needle, "unwrapped", 1);
        assert!(missing(file, &broken).contains(&needle), "{file}: {needle}");
    }
}

/// Each distinct private value has its own check, including both update row factories.
const REQUIRED: &[(&str, &str, usize)] = &[
    (
        "shell/editor/buttons/marks.rs",
        "covers::covered_if(item.library_id().is_some(),",
        1,
    ),
    (
        "shell/editor/pane/spare.rs",
        "covers::covered_if(self.private,button)",
        1,
    ),
    (
        "shell/editor/pane/spare.rs",
        "private:item.library_id().is_some(),",
        1,
    ),
    (
        "shell/editor/float.rs",
        "covers::covered(covers::Kind::Name(covers::Alias::Preset),label)",
        1,
    ),
    (
        "shell/editor/pane/windows/controls.rs",
        "covers::covered(covers::Kind::Name(covers::Alias::Preset),title)",
        1,
    ),
    (
        "shell/editor/pane/windows/fields.rs",
        "covers::covered_input(input,",
        1,
    ),
    (
        "shell/editor/strip.rs",
        "covers::covered_input(state.strip.field(),",
        1,
    ),
    (
        "shell/editor/strip.rs",
        "covers::covered_if(private,v_flex()",
        1,
    ),
    (
        "shell/editor/pane/cards.rs",
        "covers::covered_input(&state.pane.search,",
        1,
    ),
    (
        "shell/editor/pane/coin.rs",
        "covers::covered_input(input,",
        1,
    ),
    (
        "shell/editor/scene.rs",
        "ifcrate::problem_report::covers::active(){lettitle=panel_meta::panel_title(name);",
        1,
    ),
    (
        "shell/editor/pane/chart/strip.rs",
        "covers::covered_if(matches!(self.action,Action::Open(_)),",
        1,
    ),
    ("shell/editor/pane/chart.rs", "|_|Some(Kind::Whole)", 2),
    (
        "shell/editor/pane/chart.rs",
        "Some(Kind::Name(Alias::Core(*uid)))",
        1,
    ),
    (
        "shell/editor/pane/form.rs",
        "covers::covered_if(options.iter().any(|(key,_,_)|cover(key).is_some()),",
        1,
    ),
    (
        "shell/editor/pane/form.rs",
        "covered(cover(&value),choice_row(",
        1,
    ),
    (
        "shell/editor/pane/form.rs",
        "covered(cover,MoonButton::new(id)",
        1,
    ),
    ("shell/editor/pane/tables.rs", "core_cover(&current)", 1),
    (
        "shell/editor/pane/tables.rs",
        "form::covered(core_cover(&key),",
        1,
    ),
    (
        "shell/editor/pane/columns.rs",
        "covers::covered_if(private,div()",
        1,
    ),
    (
        "shell/editor/pane/columns.rs",
        "form::covered(cover,div()",
        1,
    ),
    (
        "panels/instance.rs",
        "twin_label::title(&self.cx.group,&self.cx.name,cx)",
        3,
    ),
    (
        "panels/instance/twin_label.rs",
        "ifcrate::problem_report::covers::active(){lettitle=panel_meta::panel_title(name);returnSome(matchcopy_number(group,name,app)",
        1,
    ),
    ("trade_window/render.rs", "covered_whole(title_el)", 1),
    ("chart_tabs/strip.rs", "covered_whole(strip)", 1),
    ("panels/log/view.rs", "covered_whole(panel)", 1),
    ("panels/assets/balances.rs", "covered_sum(text)", 1),
    ("panels/assets/table.rs", "pinned_core(", 1),
    (
        "panels/coins/mod.rs",
        "covered_if(private_exchange,exchange_text",
        1,
    ),
    ("screener/table.rs", "covered_if(venue.private,", 1),
    (
        "panels/core_status/table.rs",
        "covered_if(section.private_venue,",
        1,
    ),
    (
        "panels/detects/cards.rs",
        "covered_if(crate::problem_report::covers::private_venue(venue)",
        1,
    ),
    (
        "panels/exchange_books/view.rs",
        "covered_if(crate::problem_report::covers::private_venue(&column.venue)",
        1,
    ),
    (
        "panels/core_status/version_mark.rs",
        "covered_if(shown,MoonBadge::new(label)",
        1,
    ),
    (
        "panels/core_status/updates_pane.rs",
        "covered_if(share.parts.tag.is_some(),text.to_string()",
        1,
    ),
    (
        "screener/table.rs",
        "private_cell(Kind::Name(Alias::Core(r.core)),e.core_name.clone()",
        1,
    ),
    ("screener/table.rs", "private_cell(Kind::Sum,", 3),
    ("panels/report/controls.rs", "pinned_core(", 1),
    (
        "panels/report/controls.rs",
        "covered_name(Alias::Group,trigger)",
        1,
    ),
    ("panels/core_status/core_bar.rs", "pinned_core(", 1),
    (
        "panels/alerts/controls.rs",
        "pinned_core(scope.label(),chip)",
        1,
    ),
    (
        "panels/orders/controls.rs",
        "pinned_core(scope.label(),chip)",
        1,
    ),
    (
        "trade_window/render.rs",
        "covered_whole(strategy::render_block(",
        1,
    ),
    (
        "trade_window/figures.rs",
        "covered_sum(fmt::qty(record.quantity))",
        1,
    ),
    ("trade_window/figures.rs", "covered_sum(profit_text)", 1),
    ("trade_window/figures.rs", "covered_sum(text)", 1),
    ("panels/orders/table.rs", "private_cell(Kind::Sum,text)", 3),
    (
        "panels/tile/face.rs",
        "covers::covered_if(private,plot::sparkline(points,line))",
        2,
    ),
    (
        "panels/tile/face.rs",
        "covers::covered_if(private,value)",
        2,
    ),
    (
        "panels/report/columns.rs",
        "keyifis_return_column(key)=>{ifmissing{display.into_any_element()}else{covered_sum(display)",
        1,
    ),
    (
        "chartdx/text/report.rs",
        "Field::OpenPnlMoney|Field::OpenPnlPct",
        1,
    ),
    (
        "analytics/tuner/ticks/mod.rs",
        "COL_RESULT|COL_PROFIT|COL_PLANif!text.is_empty()&&text!=\"—\"=>{crate::analytics::covered_pnl(text)",
        1,
    ),
    (
        "strategies/distribution/trades.rs",
        "\"profitpct\"|\"valuation_profit_usdt\"=>{if!text.is_empty()&&text!=\"—\"{returnprivate_cell(Kind::Sum,text)",
        1,
    ),
    (
        "window/detached.rs",
        "covered_name(crate::problem_report::covers::Alias::Group,",
        1,
    ),
    (
        "chart_tabs/detached_host/render.rs",
        "covered_whole(self.strip_room.title(",
        1,
    ),
    (
        "panels/core_status/updates_list.rs",
        "private_cell(Kind::Name(Alias::Core(row.id)),row.name.clone()",
        1,
    ),
    (
        "panels/core_status/updates_list.rs",
        "private_cell(Kind::Name(Alias::Core(record.core)),record.core_name.clone()",
        1,
    ),
    (
        "panels/core_status/updates_list.rs",
        "private_cell(Kind::Whole,server)",
        2,
    ),
    (
        "panels/assets/dust.rs",
        "covered_span(Kind::Name(Alias::Core(core)),format!",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "covered_name(Alias::Core(record.core_uid),name",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "covered_name(Alias::Strategy(record.core_uid,record.strategy_wire_id()),",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "covered_sum(format!",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "pct.map(|(text,_)|covered_sum(text))",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "covered_span(Kind::Sum,format!",
        1,
    ),
    (
        "panels/chart/trade_history_hover.rs",
        "covered_sum(amount)",
        1,
    ),
    (
        "panels/chart/warn.rs",
        "reading(covered_name(Alias::Core(core),name)",
        1,
    ),
    (
        "panels/chart/warn.rs",
        "covered_whole(muted_line(cores.join(",
        1,
    ),
    ("panels/report/columns.rs", "_=>covered_whole(display)", 1),
    // Both chart windows must keep routing their search box through the covered placement.
    (
        "chart_tabs/placed.rs",
        "place.field(host,id(\"tabs-coin-search\",\"detached-coin-search\"),cx)",
        1,
    ),
    (
        "chart_tabs/strip_fit/row.rs",
        "host.chart_face(key,self.owner.clone(),form,p,cx)",
        1,
    ),
    (
        "chart_tabs/placed/lifetime.rs",
        "covered_input(&input,MoonInput::new(id).state(&input)",
        1,
    ),
    // A locked target can only show a public, non-focusable placeholder.
    (
        "chart_tabs/placed/buttons.rs",
        "MoonButton::new(\"chart-disabled-search\").small().full_width().label(t!(\"chart.coin.search\").to_string()).tab_stop(false).disabled(true)",
        1,
    ),
    (
        "panels/orders/render.rs",
        "covered_input(&self.coin_input,MoonInput::new(\"orders-coin\").state(&self.coin_input)",
        1,
    ),
    (
        "panels/alerts/controls.rs",
        "covered_input(&self.coin_input,MoonInput::new(\"alerts-coin\").state(&self.coin_input)",
        1,
    ),
    (
        "panels/report/render.rs",
        "covered_input(&self.coin,MoonInput::new(\"rep-coin\").state(&self.coin)",
        1,
    ),
    (
        "panels/report/controls.rs",
        "covered_input(&self.strategy_name_mask_input,MoonInput::new(\"rep-strategy-mask\").state(&self.strategy_name_mask_input)",
        1,
    ),
    (
        "panels/news/mod.rs",
        "covered_input(&self.query,MoonInput::new(\"news-search\").state(&self.query)",
        1,
    ),
    (
        "controls/strips.rs",
        "covered_input(&input,MoonInput::new(\"toolbar-sell-edit\").state(&input)",
        1,
    ),
    ("controls/strips.rs", "covered_cell(segment.render())", 1),
    (
        "shell/ticker.rs",
        "covered_input(&self.ticker_input,MoonInput::new(\"header-ticker-query\").state(&self.ticker_input)",
        1,
    ),
    (
        "panels/orders/render.rs",
        "covered_input(&self.strategy_mask_input,MoonInput::new(\"orders-strategy-mask\").state(&self.strategy_mask_input)",
        1,
    ),
    (
        "panels/core_status/core_bar.rs",
        "covered_input(&self.search_input,MoonInput::new(\"core-status-search\").state(&self.search_input)",
        1,
    ),
    ("panels/report/render.rs", "covered_whole(table_el)", 1),
    (
        "panels/report/render.rs",
        ".map(crate::problem_report::covers::covered_whole)",
        1,
    ),
    (
        "panels/core_status/problems.rs",
        "covered_whole(row.problem.title.clone()",
        1,
    ),
    ("panels/common.rs", "covered_whole(tooltip)", 1),
    (
        "panels/assets/balances.rs",
        "covered_whole(MoonTooltip::empty(",
        1,
    ),
    (
        "panels/report/render.rs",
        "deferred(crate::problem_report::covers::guarded_layer(popup))",
        1,
    ),
    ("chrome/terminal_chrome.rs", "guarded_layer(", 2),
    ("controls/manual_strat.rs", "guarded_layer(", 2),
    ("panels/alerts/table.rs", "guarded_layer(", 1),
    ("panels/core_status/config_popup.rs", "guarded_layer(", 1),
    ("controls/metric.rs", "guarded_layer(", 1),
    ("chart_tabs/common.rs", "guarded_layer(", 1),
    ("chart_tabs/auto_figures_popup/mod.rs", "guarded_layer(", 1),
];

/// A tooltip or popover created by the very first window must already be observable.
#[test]
fn layer_observation_precedes_the_first_window() {
    let source = include_str!("../../startup.rs");
    let startup = source
        .split_once("init_moon_ui(cx);")
        .expect("UI initialization")
        .1;
    let (before, _) = startup
        .split_once("unlock::start(")
        .expect("unlock may open a window");
    let (earlier, _) = before
        .split_once("crate::problem_report::covers::observe_layers(cx);")
        .expect("install layer tracking before unlock");
    assert!(!earlier.contains(".open_window("));
}
