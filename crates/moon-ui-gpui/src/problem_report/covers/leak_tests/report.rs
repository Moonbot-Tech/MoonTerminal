//! One replicated trade, with only the pane displaying its selected comment.

use crate::panels::ReportPanel;
use gpui::{App, Entity};
use rusqlite::types::Value;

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
