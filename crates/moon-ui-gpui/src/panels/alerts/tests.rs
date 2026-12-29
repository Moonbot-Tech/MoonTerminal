//! Signature regressions for translated alert rows.

use super::{alerts_should_rebuild, locale_data_sig};
use crate::panels::common::GateStep;

/// Measure cold projection and sorting of 300 stored figures across 20 cores.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_alerts_rebuild() {
    use super::model::{AlertsViewState, FigRow, sort_rows};
    use crate::test_support::{
        bench,
        fixtures::{EPOCH_MS, PanelFixture},
    };
    use moon_core::figures::{DrawStyle, Figure, FigureKind, FigureStore, tools::HLine};
    use moon_core::market::{MarketDataSource, MarketStore};
    use std::collections::HashMap;

    crate::test_locale::warm();
    let fixture = PanelFixture::new(20, 100, 0, 0, 300);
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    let mut figures = FigureStore::default();
    for session in &fixture.sessions {
        for (index, detect) in fixture
            .store
            .core(session.id)
            .unwrap()
            .detects
            .iter()
            .enumerate()
        {
            figures.add(
                session.id,
                &detect.market,
                Figure::new(
                    FigureKind::HLine(HLine {
                        price: index as f64 + 10.0,
                    }),
                    DrawStyle::default(),
                    EPOCH_MS as f64 + index as f64,
                ),
            );
        }
    }
    let view = AlertsViewState::default();
    bench::measure("alerts_rebuild_cold_300_figure_rows", 24, || {
        let names: HashMap<_, _> = fixture.sessions.iter().map(|s| (s.id, &s.name)).collect();
        let mut by_core: HashMap<_, Vec<_>> = HashMap::new();
        for (core, market, fig) in figures.all().filter(|(core, _, fig)| {
            names.contains_key(core) && view.scope_accepts(fig.tool().def().alertable, fig.alert)
        }) {
            by_core
                .entry(core)
                .or_default()
                .push((market.to_owned(), fig.clone()));
        }
        let mut rows = Vec::new();
        for (core, figures) in by_core {
            let markets: Vec<_> = figures.iter().map(|(market, _)| market.as_str()).collect();
            let labels = source.market_labels(core, &markets);
            rows.extend(
                figures
                    .into_iter()
                    .zip(labels)
                    .map(|((market, fig), label)| {
                        FigRow::new(
                            core,
                            names[&core].clone(),
                            market,
                            label.display_coin().to_string(),
                            &fig,
                            super::NO_STRATEGY.to_owned(),
                            true,
                        )
                    }),
            );
        }
        rows.retain(|row| row.matches(""));
        sort_rows(&mut rows, view.sort, view.sort_asc);
        assert_eq!(rows.len(), 300);
        rows
    });
}

/// Omitting catalogue revisions freezes labels on coins resolved before a market-list update.
#[test]
fn catalogue_revision_moves_data_sig() {
    use super::catalogue_data_sig;

    let initial = catalogue_data_sig(17, Some((1, 2, 3)));
    assert_ne!(initial, catalogue_data_sig(17, Some((1, 2, 4))));
    assert_ne!(initial, catalogue_data_sig(17, Some((1, 3, 3))));
    assert_ne!(initial, catalogue_data_sig(17, Some((2, 2, 3))));
    assert_ne!(initial, catalogue_data_sig(17, None));
    assert_eq!(initial, catalogue_data_sig(17, Some((1, 2, 3))));
}

/// Rebuilding resolved rows each second wastes work; failing to retry fallback labels freezes them.
#[test]
fn repaint_rebuilds_only_with_unresolved_coin() {
    assert!(!alerts_should_rebuild(false, GateStep::Repaint, false));
    assert!(alerts_should_rebuild(false, GateStep::Repaint, true));
    assert!(!alerts_should_rebuild(false, GateStep::Idle, true));
    assert!(alerts_should_rebuild(true, GateStep::Idle, false));
    assert!(alerts_should_rebuild(false, GateStep::Rebuild, false));
}

/// Omitting the locale strands tool labels in the previous language on an idle account.
#[test]
fn locale_change_moves_data_sig() {
    let en = locale_data_sig(17, "en");
    assert_ne!(en, locale_data_sig(17, "ru"));
    assert_ne!(en, locale_data_sig(18, "en"));
    assert_eq!(en, locale_data_sig(17, "en"));
}

/// A new live field must also survive import and export of this panel's columns.
#[test]
fn portable_columns_match_the_panel_catalogue() {
    use moon_core::config::presets::sections::columns::ALERT_KEYS;
    assert_eq!(
        ALERT_KEYS,
        super::model::AlCol::ALL
            .map(super::model::AlCol::key)
            .as_slice()
    );
}

/// A header drag in a previously unconfigured copy must never change the bare table.
#[test]
fn tablefix_drag_in_copy() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(concat!(module_path!(), "::tablefix_drag_in_copy"), |t| {
        let (panel, state) = t.step(|b, w, cx| {
            let panel = cx.new(|cx| {
                super::AlertsPanel::for_block(b.clone(), instance("Alerts~ab12"), None, w, cx)
            });
            let state = panel.read(cx).table_state.clone();
            (panel, state)
        });
        t.drag(
            "Alerts~ab12",
            state,
            moon_core::config::presets::sections::columns::ALERT_KEYS,
        );
        drop(panel);
    });
}

/// Figures are local even while the selected core is offline.
#[test]
fn tablefix_local_figures_keep_their_count() {
    use crate::panels::common::tests::{instance, with_panel};
    with_panel(
        concat!(module_path!(), "::tablefix_local_figures_keep_their_count"),
        |t| {
            t.publish(
                "Alerts",
                serde_json::json!({"settings":{"kind":"table","cores":"all"}}),
            );
            t.step(|b, _, cx| {
                let b = b.read(cx);
                let block = instance("Alerts");
                let scope = block.scope(b, crate::workspace::RetainedCoreScope::All);
                assert!(!scope.ids().is_empty());
                assert!(block.missing(b, &scope).is_none());
            });
        },
    );
}

/// Check real alerts figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::AlertsPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });

            t.check_figures(panel, None, 3);
        },
    );
}

/// A shared mask reaches an untouched tab but cannot overwrite a detached or edited one.
#[test]
fn table_follow_alerts_visibility() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_follow_alerts_visibility"),
        |t| {
            let (first, copy) = t.step(|b, w, cx| {
                let first =
                    cx.new(|cx| super::AlertsPanel::new(b.clone(), "UNIT_01".into(), w, cx));
                let copy = cx.new(|cx| {
                    super::AlertsPanel::for_block(b.clone(), instance("Alerts~ab12"), None, w, cx)
                });
                (first, copy)
            });
            let window = t.detached::<super::AlertsPanel>("Alerts~cd34");
            let core = super::AlCol::Core.bit();
            let coin = super::AlCol::Coin.bit();
            t.step(|_, _, cx| super::AlertsPanel::mutate(&first, cx, |v| v.columns &= !core));
            copy.read_with(&t.app, |p, _| assert_eq!(p.view.columns & core, 0));
            window.read_with(&t.app, |p, _| assert_ne!(p.view.columns & core, 0));
            t.step(|_, _, cx| super::AlertsPanel::mutate(&copy, cx, |v| v.columns &= !coin));
            t.step(|_, _, cx| super::AlertsPanel::mutate(&first, cx, |v| v.columns |= core));
            copy.read_with(&t.app, |p, _| assert_eq!(p.view.columns & (core | coin), 0));
        },
    );
}

/// The first detached window inherits the dock mask. A saved window mask then takes precedence.
#[test]
fn table_regression_alerts_detach() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_alerts_detach"),
        |t| {
            let first = t.step(|b, w, cx| {
                cx.new(|cx| super::AlertsPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });
            let hidden = super::AlCol::Core.bit() | super::AlCol::Coin.bit();
            t.step(|_, _, cx| super::AlertsPanel::mutate(&first, cx, |v| v.columns &= !hidden));
            let expected = first.read_with(&t.app, |p, _| p.view.columns);
            for name in ["Alerts", "Alerts~ab12"] {
                let window = t.detached::<super::AlertsPanel>(name);
                window.read_with(&t.app, |p, _| {
                    assert_eq!(p.view.columns, expected, "{name}")
                });
            }
            let window = t.detached::<super::AlertsPanel>("Alerts");
            t.step(|_, _, cx| super::AlertsPanel::mutate(&window, cx, |v| v.columns |= hidden));
            let reopened = t.detached::<super::AlertsPanel>("Alerts");
            reopened.read_with(&t.app, |p, _| assert_eq!(p.view.columns, expected | hidden));
        },
    );
}
