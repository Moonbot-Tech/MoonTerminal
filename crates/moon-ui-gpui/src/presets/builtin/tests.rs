//! File-level checks discover new shipped definitions without a hardcoded test list.

use super::*;
use moon_core::config::LiteCfg;
use moon_core::config::presets::sections::{chart_view::ChartViews, lite::LiteSectionPayload};
use moon_core::config::presets::{
    BUILTIN_DETECTS, BUILTIN_FULL, BUILTIN_FULL_AUTO, BUILTIN_LITE, PresetName, codec,
};

/// Check each actual translation, never the runtime fallback dictionary.
#[test]
fn every_embedded_definition_has_valid_sections_and_translations() {
    let mut ids = std::collections::HashSet::new();
    let mut keys = vec![
        "presets.name.mine".to_owned(),
        "presets.description.mine".to_owned(),
        "presets.skipped".to_owned(),
    ];
    for file in FILES.files() {
        let preset = parse_local_preset(file.contents_utf8().expect("UTF-8 definition"))
            .expect("shipped preset");
        assert!(preset.builtin_version >= 1);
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
    for id in [
        BUILTIN_FULL,
        BUILTIN_FULL_AUTO,
        BUILTIN_DETECTS,
        BUILTIN_LITE,
    ] {
        assert!(ids.contains(&PresetId::from(id)), "missing {id}");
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

/// The file remains the newcomer reset, with only candles and own orders on Main.
#[test]
fn lite_is_the_newcomer_and_detects_streams_to_main() {
    let manual = |id: &str| find(PresetMode::Manual, &PresetId::from(id)).expect("manual");
    let lite = |id: &str| {
        serde_json::from_value::<LiteSectionPayload>(manual(id).sections["lite"].clone())
            .expect("lite")
    };
    let view = |id: &str| {
        serde_json::from_value::<ChartViews>(manual(id).sections["chart_view"].clone())
            .expect("view")
    };
    let newcomer = LiteCfg {
        on: true,
        ..Default::default()
    };
    assert_eq!(lite(BUILTIN_LITE).cfg, newcomer);
    assert!(lite(BUILTIN_LITE).silence_hidden_hotkeys);
    let main = view(BUILTIN_LITE).main.expect("Main");
    assert_eq!(
        main.candle_view.mode,
        moon_core::market::candles::CANDLE_MODE_FILLED
    );
    assert_eq!(
        (
            main.candle_view.hide_candles,
            main.candle_view.trade_candles
        ),
        (0, 0)
    );
    assert!(main.chart_graphics.core_order_lines && !main.chart_graphics.last_price_line);
    assert_eq!(main.chart_labels.used_rows(), 0);
    assert_eq!(view(BUILTIN_DETECTS).main_detects, Some(true));
    let detects = lite(BUILTIN_DETECTS);
    assert!(
        detects.cfg.shows("header.manual_strategy", false)
            && detects.cfg.shows("header.core_gear", false)
    );
    assert!(!detects.silence_hidden_hotkeys);
    assert!(!lite(BUILTIN_FULL).cfg.on);
}

/// Resolve the actual chrome defaults so a newcomer change cannot hide a trading control.
#[test]
fn scalping_keeps_the_full_header_except_strategies_and_only_the_trade_row() {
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
                    | LiteControl::Settings
            ),
            _ => continue,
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

/// The picker follows file order, so a rename must not move either new layout ahead of the originals.
#[test]
fn manual_catalogue_appends_scalping_then_moonbot() {
    let mut ids = BUILTINS
        .iter()
        .filter(|preset| preset.mode == PresetMode::Manual)
        .map(|preset| preset.id.0.as_str());
    let originals = ids.by_ref().take(3).collect::<Vec<_>>();
    for id in [BUILTIN_FULL, BUILTIN_LITE, BUILTIN_DETECTS] {
        assert!(originals.contains(&id), "missing initial preset {id}");
    }
    assert_eq!(ids.next(), Some("builtin.scalping"));
    assert_eq!(ids.next(), Some("builtin.style_moonbot"));
}

/// A failed catalogue parse cannot silently shorten the embedded set.
#[test]
fn p2_fix_catalogue_loads_every_embedded_file() {
    assert_eq!(BUILTINS.len(), FILES.files().count());
}
