//! Strip-local differences take priority over positional numbers.

use super::*;
use moon_core::config::presets::sections::blocks::{
    BooksBlock, ChartBlock, ChartTab, TableBlock, TableCores, TableKind,
};

/// Use a known locale and neutral local names for every displayed field.
fn suffix(kind: &str, settings: BlockSettings, label: Option<&str>) -> Option<String> {
    let entry = BlockEntry {
        settings: Some(settings),
        label: label.map(str::to_string),
        ..Default::default()
    };
    let copy = format!("{kind}~copy");
    distinguish(
        &copy,
        &[kind.into(), copy.clone()],
        |name| (name == copy).then_some(&entry),
        |uid| Some(if uid == 2 { "CORE_B" } else { "CORE_C" }.into()),
    )
}

/// A lower-priority trade mode must not replace a more useful core or custom label.
#[test]
fn label_core_and_trade_mode() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let table = |cores, real| {
        BlockSettings::Table(TableBlock {
            cores,
            real: Some(real),
            filter_row: None,
            columns: None,
        })
    };
    let core = table(TableCores::Uids(vec![2]), TableKind::Emu);
    assert_eq!(
        suffix("Orders", core.clone(), Some("Local")).as_deref(),
        Some("Local")
    );
    assert_eq!(suffix("Orders", core, None).as_deref(), Some("CORE_B"));
    let several = table(TableCores::Uids(vec![2, 3]), TableKind::Real);
    assert_eq!(
        suffix("Orders", several, None).as_deref(),
        Some("CORE_B, CORE_C")
    );
    for (real, text) in [
        (TableKind::Real, "Real"),
        (TableKind::Emu, "Emulator"),
        (TableKind::All, "All"),
    ] {
        assert_eq!(
            suffix("Orders", table(TableCores::Active, real), None).as_deref(),
            Some(text)
        );
    }
    assert_eq!(
        panel_meta::tab_label("Orders~copy"),
        panel_meta::tab_label("Orders")
    );
    assert_eq!(panel_meta::strip_height("DetectsStrip~copy"), Some(26.));
}

/// Book style and selected tab break ties only when the market is the same.
#[test]
fn market_style_and_selected_tab() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let book = |coin| {
        BlockSettings::Books(BooksBlock {
            coin,
            style: Some(BookKind::Ladder),
            venues: None,
        })
    };
    assert_eq!(
        suffix("ExchangeBooks", book(CoinRef::Fixed("XALPHA".into())), None).as_deref(),
        Some("XALPHA")
    );
    assert_eq!(
        suffix("ExchangeBooks", book(CoinRef::Stack), None).as_deref(),
        Some("Ladder")
    );
    let tab = |id: &str, kind| ChartTab {
        id: id.into(),
        kind,
        set: None,
        coin: CoinRef::Stack,
        core: CoreRef::Active,
        view: None,
        main_detects: None,
    };
    let chart = BlockSettings::Chart(ChartBlock {
        tabs: vec![tab("main", TabKind::Main), tab("add", TabKind::Add)],
        shown: Some("add".into()),
        strip: None,
    });
    assert_eq!(
        suffix("ChartTabs", chart, None).as_deref(),
        Some("AddToChart")
    );
}

/// Number equal settings within a single kind even with another tab interleaved.
#[test]
fn identical_copies_and_other_panels() {
    let strip = ["Orders", "Report", "Orders~copy", "Orders~more"].map(String::from);
    for (name, expected) in strip.iter().zip([None, None, Some("2"), Some("3")]) {
        assert_eq!(
            distinguish(name, &strip, |_| None, |_| None).as_deref(),
            expected
        );
    }
}
