//! The Coins dock shares its account cells with the Screener. Only the dock can be captured.
use crate::controls::{MaxCeiling, MaxOrderReadout};
use crate::screener::table::{COLS, Entry, RowStyle, coins_row};
use gpui::{AnyElement, App, AppContext, IntoElement, ParentElement, Styled};
use moon_core::market::SharedScreenerRow;
use moon_ui::{MoonDataTable, MoonDataTableColumn, MoonDataTableState, MoonPalette};

/// One known ordinal can carry a private DEX suffix. Unknown names can imitate a directory caption.
#[test]
fn venue_privacy_follows_the_caption_source() {
    use crate::problem_report::covers::private_venue;
    use moon_core::venue::CoreVenue;
    let known = CoreVenue::identify(3, "", Some("EX_A"));
    assert!(!private_venue(&known));
    let dex = CoreVenue::identify(3, "EX_A", None);
    assert!(private_venue(&dex));
    let unknown = CoreVenue::identify(255, "", Some("Binance Spot"));
    assert!(private_venue(&unknown));
    assert!(!private_venue(&CoreVenue::identify(255, "", None)));
}

/// Render all account columns even when the user's table has them hidden.
pub(in super::super) fn row(suffix: char, cx: &mut App) -> AnyElement {
    let cents = if suffix == 'A' { 0.21 } else { 0.22 };
    let entry = Entry::single(
        SharedScreenerRow {
            core: 7,
            core_pnl: 71. + cents,
            session: Some(72. + cents),
            pos_size: 73. + cents,
            ..Default::default()
        },
        format!("CORE_{suffix}").into(),
        crate::screener::entry_venue(&moon_core::venue::CoreVenue::identify(
            255,
            "",
            Some(&format!("EX_{suffix}")),
        )),
    );
    let cols: Vec<_> = COLS
        .iter()
        .filter(|col| {
            matches!(
                col.0,
                "core" | "exchange" | "pnl" | "session_profit" | "pos"
            )
        })
        .collect();
    let columns: Vec<_> = cols
        .iter()
        .map(|col| MoonDataTableColumn::new(col.0, col.1, 150.))
        .collect();
    let style = RowStyle::new(cx, false);
    let state = cx.new(|_| MoonDataTableState::new());
    moon_ui::v_flex()
        .size_full()
        .child(
            MoonDataTable::new("coin-cells", 1, move |_, _, _| {
                coins_row(&entry, &cols, &style)
            })
            .columns(columns)
            .state(&state)
            .style(crate::design::table_style(MoonPalette::active(cx))),
        )
        .into_any_element()
}

/// Changing the account limit must leave the exchange maximum visible in the same frame.
pub(in super::super) fn ceiling(suffix: char, cx: &App) -> AnyElement {
    let cap = if suffix == 'A' { 741. } else { 742. };
    let palette = MoonPalette::active(cx);
    moon_ui::h_flex()
        .gap_4()
        .children(
            [
                MaxCeiling::CapBinds {
                    cap,
                    order: Some(900.),
                },
                MaxCeiling::OrderBinds {
                    cap: 950.,
                    order: MaxOrderReadout::Stated(888.),
                },
            ]
            .map(|ceiling| {
                ceiling.toolbar_readout(
                    ceiling.format_compact(|n| n.to_string(), "USD"),
                    palette.text,
                    cx,
                )
            }),
        )
        .into_any_element()
}
