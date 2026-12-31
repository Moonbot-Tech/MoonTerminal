//! One replicated trade, with only the pane displaying its selected comment.

use super::{Draw, Surface, analytics, draw, fixtures, trade};
use crate::panels::{OrdersPanel, ReportPanel};
use gpui::{App, AppContext, Entity};
use moon_ui::PanelView;
use rusqlite::types::Value;
use std::{collections::HashSet, rc::Rc};

/// Opposite signs and unequal advances expose both colour and length leaks.
pub(super) fn percent(suffix: char) -> f64 {
    if suffix == 'A' { -1.55 } else { 12345.67 }
}

/// Keep all other values, including the money and the public prices, unchanged.
fn picture(name: &'static str, suffix: char) -> Draw {
    if name == "Ticks" {
        return analytics::picture(if suffix == 'A' { "ticks-loss" } else { "ticks" }, 'A')
            .unwrap();
    }
    draw(1.5, |window, cx| {
        let backend = super::super::tests::dock_backend(false, cx);
        let pct = percent(suffix);
        match name {
            "Report" => {
                let view = cx.new(|cx| ReportPanel::new(backend, "UNIT_01".into(), window, cx));
                view.set_active(true, window, cx);
                view.update(cx, |panel, _| {
                    panel.show_report_fixture(
                        [
                            "id",
                            "profitpct",
                            "profitabs",
                            "valuation_profit_usdt",
                            "coin",
                        ]
                        .map(String::from)
                        .into(),
                        vec![
                            Value::Integer(1),
                            Value::Real(pct),
                            Value::Real(pct * 2.),
                            if suffix == 'D' {
                                Value::Null
                            } else {
                                Value::Real(12.)
                            },
                            Value::Text("XALPHA".into()),
                        ],
                    )
                });
                Surface::Dock(Rc::new(view))
            }
            "Orders" => {
                let view = cx.new(|cx| OrdersPanel::new(backend, "UNIT_01".into(), window, cx));
                view.set_active(true, window, cx);
                view.update(cx, |panel, _| {
                    panel.set_return_fixture((suffix != 'D').then_some(pct))
                });
                Surface::Dock(Rc::new(view))
            }
            "TradeWindow" => Surface::Hosted(trade::window(backend, 'A', pct, window, cx)),
            _ => Surface::Sample(name, suffix, backend),
        }
    })
}

/// A lost return wrapper must fail even when the amount beside it is still opaque.
#[test]
fn changing_only_returns_never_changes_the_picture() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::changing_only_returns_never_changes_the_picture"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                let mut failed = Vec::new();
                for name in [
                    "Report",
                    "Orders",
                    "TradeWindow",
                    "TradeResult",
                    "PercentOnly",
                    "Ticks",
                    "Ratios",
                ] {
                    if std::panic::catch_unwind(|| {
                        let a = picture(name, 'A');
                        let b = picture(name, 'B');
                        let (tokens, public): (&[&str], _) = match name {
                            "Report" => (&["-1.55%", "-3.10%"], "XALPHA"),
                            "Orders" => (&["-1.55%"], "100%"),
                            "Ticks" => (&["-1.25"], "6.75"),
                            "Ratios" => (&["4.5", "0.32"], "6.75"),
                            "TradeWindow" => (&["-1.55%"], "LONG"),
                            _ => (&["-1.55%"], "50%"),
                        };
                        let changed = a.private_against(&b);
                        if matches!(name, "Report" | "Orders") {
                            let missing = picture(name, 'D');
                            let (dash, count) = if name == "Report" {
                                ("—", 2)
                            } else {
                                ("–", 1)
                            };
                            assert!(
                                missing
                                    .glyphs
                                    .iter()
                                    .filter(|g| g.text.as_ref() == dash && !missing.covers(g))
                                    .count()
                                    >= count,
                                "{name} hid missing results"
                            );
                        }
                        for token in tokens {
                            assert!(
                                changed.iter().any(|g| g.text.contains(token)),
                                "{name} missing {token}"
                            );
                        }
                        assert!(
                            a.glyphs
                                .iter()
                                .any(|g| g.text.contains(public) && !a.covers(g)),
                            "{name} hid {public}"
                        );
                        for (here, other) in [(&a, &b), (&b, &a)] {
                            for g in here.private_against(other) {
                                assert!(here.covers(g), "{name} exposed {g:?}");
                            }
                        }
                        assert_eq!(
                            a.plates.iter().collect::<HashSet<_>>(),
                            b.plates.iter().collect::<HashSet<_>>(),
                            "{name} moved a plate"
                        );
                    })
                    .is_err()
                    {
                        failed.push(name);
                    }
                }
                assert!(failed.is_empty(), "exposed result scenes: {failed:?}");
            })
        },
    );
}

/// Each text column has a different private token so a missing column cannot pass.
pub(super) fn seed(view: Entity<ReportPanel>, suffix: char, cx: &mut App) {
    let columns = [
        "id",
        "coin",
        "core_name",
        "profitabs",
        "fname",
        "exorderid",
        "extra_label",
        "extra_amount",
        "quantity",
        "boughtq",
        "spentbtc",
        "gainedbtc",
        "profitbtc",
        "valuation_profit_usdt",
        "sellreason",
        "signaltype",
        "channelname",
        "comment",
    ];
    let amount = |whole: f64| {
        Value::Real(
            whole
                + match suffix {
                    'L' => 123_456.78,
                    'A' => 0.25,
                    _ => 0.75,
                },
        )
    };
    let row = vec![
        Value::Integer(1),
        Value::Text("XALPHA".into()),
        Value::Text(format!("CORE_{suffix}")),
        Value::Real(4.5),
        Value::Text(format!("FILE_{suffix}")),
        Value::Text(format!("REF_{suffix}")),
        Value::Text(format!("EXTRA_{suffix}")),
        amount(37.),
        amount(31.),
        amount(32.),
        amount(33.),
        amount(34.),
        amount(35.),
        amount(36.),
        Value::Text(format!("EXIT_{suffix}")),
        Value::Text(format!("SIGN_{suffix}")),
        Value::Text(format!("CHAN_{suffix}")),
        Value::Text(format!("NOTE_{suffix}")),
    ];
    view.update(cx, |panel, _| {
        panel.show_report_fixture(columns.map(String::from).into(), row)
    });
}
