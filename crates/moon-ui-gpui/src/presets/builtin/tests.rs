//! File-level checks discover new shipped definitions without a hardcoded test list.

use super::*;
use moon_core::config::presets::sections::{chart_view::ChartViews, lite::LiteSectionPayload};
use moon_core::config::presets::{PresetName, codec};

/// No preset or legacy visibility override may strand the operator in one mode.
#[test]
fn factory_picker_is_always_visible() {
    use crate::chrome::lite::{LiteControl, LiteView};
    use moon_core::config::WindowLayout;
    use moon_core::config::presets::sections::bars::BarId;
    for preset in BUILTINS.iter() {
        let lite: LiteSectionPayload =
            serde_json::from_value(preset.sections["lite"].clone()).expect("lite");
        let control = LiteControl::WorkspaceMode;
        for legacy in [false, true] {
            let mut cfg = lite.cfg.clone();
            if legacy {
                cfg.on = true;
                cfg.set_shown(control.key(), true, false);
            }
            let mut layout = WindowLayout::default();
            layout.lite_by_group.insert("A".into(), cfg);
            let view = LiteView::for_group(&layout, "A");
            assert!(view.shows(control), "{}", preset.id.0);
            assert_eq!(
                view.row(&BarId::Header)
                    .iter()
                    .filter(|item| item.key() == control.key() && item.shown())
                    .count(),
                1,
                "{} must retain one workspace switch in the inherited header",
                preset.id.0
            );
        }
    }
}

/// Scalping follows its current tab. Arbitrage pins Depth even when a retained tab uses Ladder.
#[gpui::test]
fn exchange_books_start_in_the_presets_requested_style(cx: &mut gpui::TestAppContext) {
    use crate::panels::ExchangeBooksPanel;
    use crate::shell::presets::sections::manual_dock;
    use gpui::AppContext;
    use moon_core::config::{BookKind, presets::PresetTopology};
    let style = cx.new(|_| Some(BookKind::Bars));
    for (id, kind, pinned) in [
        ("scalping", BookKind::Ladder, None),
        ("arbitrage", BookKind::Bars, Some(BookKind::Bars)),
    ] {
        let preset = find(PresetMode::Manual, &PresetId::builtin(id)).expect("built-in");
        let mut tree: PresetTopology =
            serde_json::from_value(preset.sections["manual_dock"].clone()).expect("dock");
        let views: ChartViews =
            serde_json::from_value(preset.sections["chart_view"].clone()).expect("chart");
        assert_eq!(views.main.expect("main").chart_graphics.book_kind, kind);
        assert_eq!(tree.exchange_books, pinned);
        manual_dock::available(&mut tree, &[], false);
        cx.update(|app| {
            manual_dock::apply_book(&tree, &style, app);
            assert_eq!(*style.read(app), pinned, "{id}");
            for chart in [kind, BookKind::Bars, BookKind::Ladder, BookKind::Bars] {
                assert_eq!(
                    ExchangeBooksPanel::resolve_kind(*style.read(app), Some(chart)),
                    pinned.unwrap_or(chart)
                );
            }
            let chosen = if kind == BookKind::Bars {
                BookKind::Ladder
            } else {
                BookKind::Bars
            };
            ExchangeBooksPanel::select_kind(&style, Some(chosen), app);
            for chart in [BookKind::Ladder, BookKind::Bars] {
                assert_eq!(
                    ExchangeBooksPanel::resolve_kind(*style.read(app), Some(chart)),
                    chosen
                );
            }
            manual_dock::apply_book(&tree, &style, app);
            assert_eq!(*style.read(app), pinned);
        });
    }
}

/// Check each actual translation, never the runtime fallback dictionary.
#[test]
fn every_embedded_definition_has_valid_sections_and_translations() {
    let mut ids = std::collections::HashSet::new();
    let mut keys = vec![
        "presets.name.mine".to_owned(),
        "presets.migrated".to_owned(),
        "presets.skipped".to_owned(),
    ];
    for file in FILES.files() {
        let preset = parse_local_preset(file.contents_utf8().expect("UTF-8 definition"))
            .expect("shipped preset");
        let dock = if preset.mode == PresetMode::Manual {
            "manual_dock"
        } else {
            "auto_dock"
        };
        let tree: moon_core::config::presets::PresetTopology =
            serde_json::from_value(preset.sections[dock].clone()).expect("dock");
        assert_eq!(
            tree.panel_names()
                .iter()
                .any(|name| name == "ExchangeBooks"),
            matches!(
                preset.id.0.as_str(),
                "builtin.scalping" | "builtin.arbitrage"
            ),
            "{}",
            preset.id.0
        );
        assert!(preset.id.0.starts_with("builtin.") && ids.insert(preset.id.clone()));
        for (key, value) in &preset.sections {
            codec(key)
                .expect("shipped section has a local codec")
                .validate(value, preset.mode)
                .expect("valid section");
        }
        assert_eq!(find(preset.mode, &preset.id), Some(&preset));
        for label in [preset.name, preset.description] {
            let PresetName::Key(key) = label else {
                panic!("built-in metadata must be localized")
            };
            keys.push(key);
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    for locale in std::fs::read_dir(root)
        .expect("locale directory")
        .flatten()
        .filter(|p| p.path().is_dir())
    {
        let lang = locale.file_name();
        let data = std::fs::read_to_string(
            locale
                .path()
                .join(format!("presets.{}.yml", lang.to_string_lossy())),
        )
        .expect("preset translations");
        for key in &keys {
            assert!(
                data.lines().any(|line| line
                    .split_once(':')
                    .is_some_and(|(k, v)| k == key && !v.trim().trim_matches('"').is_empty())),
                "{lang:?} {key}"
            );
        }
    }
}

/// Resolve the actual chrome defaults so Lite trims only the header and trade row.
#[test]
fn scalping_keeps_the_full_chart_strip_and_trims_the_header_and_trade_row() {
    use crate::chrome::lite::{LiteControl, LiteSection, LiteView};
    use moon_core::config::{BookKind, TradeKind, WindowLayout};

    let preset = find(PresetMode::Manual, &PresetId::builtin("scalping")).expect("Scalping");
    let sections = &preset.sections;
    let lite: LiteSectionPayload = serde_json::from_value(sections["lite"].clone()).expect("lite");
    let mut layout = WindowLayout::default();
    layout.lite_by_group.insert("GROUP_A".into(), lite.cfg);
    let view = LiteView::for_group(&layout, "GROUP_A");
    for control in LiteControl::ALL {
        let expected = match control.section() {
            LiteSection::Header => control != LiteControl::ManualStrategy,
            LiteSection::Toolbar => matches!(
                control,
                LiteControl::SizeButtons
                    | LiteControl::TakeProfit
                    | LiteControl::SellButtons
                    | LiteControl::Screener
                    | LiteControl::Settings
            ),
            LiteSection::ChartStrip => true,
            LiteSection::Panels => continue,
        };
        assert_eq!(view.shows(control), expected, "{control:?}");
    }
    assert_eq!((view.size_buttons(), view.sell_buttons()), (6, 6));
    assert_eq!(sections["chart_tabs"], serde_json::json!(["main"]));
    let charts: ChartViews = serde_json::from_value(sections["chart_view"].clone()).expect("view");
    let main = charts.main.expect("Main");
    assert_eq!(main.orderbook_enabled, Some(true));
    assert_eq!(main.show_zone, Some(true));
    assert_eq!(main.chart_graphics.book_kind, BookKind::Ladder);
    assert_eq!(main.chart_graphics.trade_kind, TradeKind::Bubbles);
    assert_ne!(main.candle_view.trade_candles, 0, "trade zone disabled");
    let dock: moon_core::config::presets::PresetTopology =
        serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    assert_eq!(
        dock.panel_names(),
        ["ChartTabs", "ExchangeBooks", "Orders", "Log"]
    );
}

/// A failed catalogue parse cannot silently shorten the embedded set.
#[test]
fn p2_fix_catalogue_loads_every_embedded_file() {
    assert_eq!(BUILTINS.len(), FILES.files().count());
}
