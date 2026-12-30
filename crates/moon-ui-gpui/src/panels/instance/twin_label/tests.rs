//! Strip-local differences take priority over positional numbers and use local labels.

use super::*;
use moon_core::config::presets::sections::blocks::{
    BooksBlock, ChartBlock, ChartTab, TableBlock, TableCores, TableKind,
};

/// The tab strip and overflow label must retain the user's caption and expose the
/// first differing definition setting. An identical third tab needs a number.
#[test]
fn shared_captions_distinguish_own_tabs_by_period_and_button_style() {
    use crate::test_support::fixtures;
    use moon_core::config::presets::{
        actions::{ButtonAction, WindowAction},
        library::{Button, ButtonColor, Figure, OwnBlock, ReportMetric, Tile, TilePeriod},
    };
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::shared_captions_distinguish_own_tabs_by_period_and_button_style"
        ),
        1,
        |backend, app| {
            let _en = crate::test_locale::force("en");
            let group = "UNIT_01";
            let names = [
                "Tile",
                "Tile~other",
                "Button",
                "Button~other",
                "Button~third",
            ]
            .map(String::from);
            backend.update(app, |b, _| {
                for name in &names {
                    let block = if name.starts_with("Tile") {
                        OwnBlock::Tile(Tile {
                            title: Some("Profit".into()),
                            figure: Figure::Report {
                                metric: ReportMetric::Profit,
                                period: if name == "Tile" {
                                    TilePeriod::Today
                                } else {
                                    TilePeriod::Yesterday
                                },
                            },
                            ..Default::default()
                        })
                    } else {
                        OwnBlock::Button(Button {
                            action: Some(ButtonAction::Window(WindowAction::Analytics)),
                            label: Some("Inspect".into()),
                            color: if name == "Button" {
                                ButtonColor::Neutral
                            } else {
                                ButtonColor::Red
                            },
                            ..Default::default()
                        })
                    };
                    let id = std::sync::Arc::make_mut(&mut b.presets.library)
                        .add(block)
                        .unwrap();
                    let entry = b
                        .presets
                        .group_mut(group)
                        .live_manual
                        .blocks
                        .entries
                        .entry(name.clone())
                        .or_default();
                    entry.settings = Some(if name.starts_with("Tile") {
                        BlockSettings::Tile { library: id }
                    } else {
                        BlockSettings::Button { library: id }
                    });
                }
            });
            app.default_global::<Strips>().0.insert(
                group.into(),
                Group {
                    backend: backend.downgrade(),
                    strips: vec![names.to_vec()],
                    tabbed: names.to_vec(),
                },
            );
            let other = title(group, "Tile~other", app).unwrap();
            assert_eq!(
                &*other,
                format!("Profit · {}", t!("report.period.yesterday"))
            );
            let button = title(group, "Button~other", app).unwrap();
            assert_eq!(&*button, format!("Inspect · {}", t!("editor.red")));
            assert_ne!(title(group, "Button~third", app), Some(button));
        },
    );
}

/// Use a known locale and neutral local names for every displayed field.
fn suffix(kind: &str, settings: BlockSettings, label: Option<&str>) -> Option<String> {
    // Compare trade modes on the same core scope, since a missing table means all cores.
    let original = matches!(settings, BlockSettings::Table(_)).then(|| BlockEntry {
        settings: Some(BlockSettings::Table(TableBlock {
            cores: TableCores::Active,
            real: None,
            filter_row: None,
            columns: None,
        })),
        ..Default::default()
    });
    let entry = BlockEntry {
        settings: Some(settings),
        label: label.map(str::to_string),
        ..Default::default()
    };
    let copy = format!("{kind}~copy");
    distinguish(
        &copy,
        &[kind.into(), copy.clone()],
        |name| {
            if name == copy {
                Some(&entry)
            } else {
                original.as_ref()
            }
        },
        |uid| Some(if uid == 2 { "CORE_B" } else { "CORE_C" }.into()),
    )
}

/// A special setting on the bare original must not turn its ordinary twin into a number.
#[test]
fn original_only_overrides_have_spoken_defaults() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let table = |cores| BlockEntry {
        settings: Some(BlockSettings::Table(TableBlock {
            cores,
            real: None,
            filter_row: None,
            columns: None,
        })),
        ..Default::default()
    };
    let original = table(TableCores::Uids(vec![2]));
    let names = ["Orders", "Orders~copy"].map(String::from);
    for (core, expected) in [
        (TableCores::Active, "Active core"),
        (TableCores::All, "All cores"),
    ] {
        let copy = table(core);
        assert_eq!(
            distinguish(
                &names[1],
                &names,
                |n| Some(if n == names[0] { &original } else { &copy }),
                |_| Some("CORE_B".into())
            )
            .as_deref(),
            Some(expected)
        );
    }
    let book = BlockEntry {
        settings: Some(BlockSettings::Books(BooksBlock {
            style: Some(BookKind::Ladder),
            venues: None,
            coin: CoinRef::Stack,
        })),
        ..Default::default()
    };
    let names = ["ExchangeBooks", "ExchangeBooks~copy"].map(String::from);
    assert_eq!(
        distinguish(
            &names[1],
            &names,
            |n| (n == names[0]).then_some(&book),
            |_| None
        )
        .as_deref(),
        Some("Depth")
    );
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
    crate::test_locale::warm();
    let strip = ["Orders", "Report", "Orders~copy", "Orders~more"].map(String::from);
    for (name, expected) in strip.iter().zip([None, None, Some("2"), Some("3")]) {
        assert_eq!(
            distinguish(name, &strip, |_| None, |_| None).as_deref(),
            expected
        );
    }
}

/// An absent table preference covers all cores, while a deleted pick has no data.
#[test]
fn table_scope_defaults_and_missing_picks() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let names = ["Orders", "Orders~copy"].map(String::from);
    let pick = |uid| BlockEntry {
        settings: Some(BlockSettings::Table(TableBlock {
            cores: TableCores::Uids(vec![uid]),
            real: None,
            filter_row: None,
            columns: None,
        })),
        ..Default::default()
    };
    let original = pick(1);
    let missing = pick(2);
    for (entry, expected) in [(None, "All cores"), (Some(&missing), "No core")] {
        assert_eq!(
            distinguish(
                &names[1],
                &names,
                |n| if n == names[0] {
                    Some(&original)
                } else {
                    entry
                },
                |uid| (uid == 1).then(|| "CORE_A".into())
            )
            .as_deref(),
            Some(expected)
        );
    }
}

/// Including a copy among its own peers hides the first distinct title.
#[test]
fn first_copy_without_original() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let names = ["Orders~copy", "Orders~more"].map(String::from);
    let mut entry = BlockEntry {
        settings: Some(BlockSettings::Table(TableBlock {
            cores: TableCores::Uids(vec![1]),
            real: None,
            filter_row: None,
            columns: None,
        })),
        ..Default::default()
    };
    for (label, expected) in [(Some("Local"), "Local"), (None, "CORE_A")] {
        entry.label = label.map(str::to_string);
        assert_eq!(
            distinguish(
                &names[0],
                &names,
                |n| (n == names[0]).then_some(&entry),
                |_| Some("CORE_A".into())
            )
            .as_deref(),
            Some(expected)
        );
    }
}
