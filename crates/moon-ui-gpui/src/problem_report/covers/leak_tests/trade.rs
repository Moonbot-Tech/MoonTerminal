//! A real card with two exit fills, private returns and public fill shares.

use moon_chart::trade_marks::ExitFill;
use moon_core::db::{ChartTradeRecord, QuoteCurrency};

/// The same replicated record can be opened as a card and in a dedicated window.
fn record(qty: f64, pct: f64) -> ChartTradeRecord {
    ChartTradeRecord {
        core_uid: 7,
        record_id: 1,
        coin: "XALPHA".into(),
        buy_date: 1_700_000_000,
        close_date: 1_700_000_060,
        buy_ms: None,
        close_ms: None,
        sell_set_date: 0,
        sell_set_ms: None,
        buy_set_ms: None,
        corridor: None,
        buy_price: 10.,
        sell_price: 11.,
        quantity: qty * 2.,
        is_short: false,
        emulator: false,
        strategy: None,
        profit: Some(qty * 2.),
        quote: Some(QuoteCurrency::usdt()),
        profit_pct: Some(pct),
        report_uid: Some(10),
        strategy_id: None,
    }
}

/// The real header prints the coin. Plant a private sentinel there to pin its protection.
pub(super) fn window(
    backend: gpui::Entity<crate::Backend>,
    suffix: char,
    pct: f64,
    window: &gpui::Window,
    cx: &mut gpui::App,
) -> gpui::AnyView {
    let mut trade = record(quantity(suffix), pct);
    trade.coin = format!("CORE_{suffix}");
    trade.strategy_id = Some(17);
    trade.profit = Some(if suffix == 'A' { 71.25 } else { 72.25 });
    crate::trade_window::TradeWindowView::report_fixture(
        backend,
        trade,
        format!("RULE_{suffix}"),
        window,
        cx,
    )
}

/// Delete each wrapper's plate independently. The same glyph oracle must see the leak,
/// even with the three other controls and all their covers still present.
pub(super) fn check_mutations(here: &super::Draw, private: &[&super::Glyph]) {
    use super::{Draw, Kind};
    let mut broken = Draw {
        glyphs: Vec::new(),
        plates: here.plates.clone(),
    };
    for (tokens, kind) in [
        (["CORE_", "CORE_"], Kind::Whole),
        (["RULE_", "RULE_"], Kind::Whole),
        (["202.0", "204.0"], Kind::Sum),
        (["71.25", "72.25"], Kind::Sum),
    ] {
        let glyph = private
            .iter()
            .find(|g| tokens.iter().any(|text| g.text.contains(*text)))
            .expect("missing planted trade value");
        assert!(here.covers(glyph), "uncovered before mutation: {glyph:?}");
        assert!(
            here.plates.iter().enumerate().any(|(i, plate)| {
                if plate.kind != kind {
                    return false;
                }
                broken.plates.remove(i);
                let exposed = !broken.covers(glyph);
                broken.plates.insert(i, *plate);
                exposed
            }),
            "no single {kind:?} plate guards {glyph:?}"
        );
    }
}

/// Keep the percentage fixed while pushing the private value past the original digit count.
fn quantity(suffix: char) -> f64 {
    match suffix {
        'L' => 123_456.78,
        'A' => 101.,
        _ => 102.,
    }
}

/// Both amounts and both fills change, keeping the shares at 50 percent.
pub(super) fn card(suffix: char, pct: f64, amount: bool, cx: &gpui::App) -> gpui::Div {
    let qty = quantity(suffix);
    let mut record = record(qty, pct);
    if !amount {
        record.quote = None;
    }
    let exits = [30, 60].map(|s| ExitFill {
        t_ms: (record.buy_date + s) * 1000,
        price: 11.,
        qty,
    });
    crate::panels::ChartPanel::trade_fixture(format!("CORE_{suffix}"), record, &exits, cx)
}
