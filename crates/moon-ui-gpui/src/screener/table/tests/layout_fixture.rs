//! Synthetic Screener rows for the minimum-width rendering test.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
    TestAppContext, VisualTestContext, WeakEntity, Window, div, px,
};
use moon_core::{
    config::UiThemeMode,
    feed::ExchangeId,
    market::{ScreenerRow, listing::Listing},
    venue::{Brand, MarketKind},
};
use moon_ui::{MoonDataTable, MoonDataTableState, MoonPalette, MoonTheme};

use crate::screener::{
    prepared::{Prepared, SelectedRow},
    table::{COLS, ColDef, Entry, EntryVenue, RowStyle, screener_row, window_columns},
    view::{CoinQuery, min_window_size},
};

pub(in crate::screener::table) const LONG_COIN: &str = "XALPHAEXCEPTIONALLYLONGSYMBOL";
pub(super) const LONG_CORE: &str = "CORE_XALPHA_LONG_LABEL_33";
/// The width MoonUI stops a drag of a divider at.
pub(super) const MIN_DRAG_WIDTH: f32 = 40.0;
pub(super) const LONG_VENUE: &str = "XALPHA International Quarterly Futures Exchange";

/// Create a grouped market with mixed leverage and a singleton with a long core name.
fn entry(core: u64) -> Entry {
    let coin = if core < 33 { LONG_COIN } else { "XBETA" };
    let market = format!("{coin}USDT");
    Entry {
        row: ScreenerRow {
            core,
            provider: core,
            market: market.clone(),
            coin: coin.into(),
            vol_24h: 1_234_567.0,
            vol_1h: 98_765.0,
            vol_5m: 12_345.0,
            vol_1m: 2_345.0,
            ask: 0.000_000_029_72,
            price_step: 0.000_000_000_01,
            d_24h: 25.27,
            d_1h: 14.26,
            d_15m: 2.29,
            funding_pct: -0.08,
            leverage_x: if core == 0 { 5 } else { 20 },
            max_leverage: 20,
            isolated: Some(core == 0),
            core_pnl: -19.35,
            pos_size: 987_654.32,
            orders: 9,
            listing: Listing::FuturesOnly,
            ..Default::default()
        }
        .into(),
        core_name: format!("CORE_XALPHA_LONG_LABEL_{core}").into(),
        market_uc: market.into(),
        coin_uc: coin.into(),
        venue: EntryVenue {
            label: LONG_VENUE.into(),
            private: false,
            id: Some(ExchangeId::new(4)),
            brand: Some(Brand::Binance),
            kind: Some(MarketKind::Quarterly),
        },
    }
}

/// Draw production cells with the column schema and width fitting used by the Screener.
struct LayoutTable {
    prepared: Arc<Prepared>,
    rows: Rc<Vec<SelectedRow>>,
    cols: Rc<Vec<&'static ColDef>>,
    style: Rc<RowStyle>,
    state: gpui::Entity<MoonDataTableState>,
}

impl Render for LayoutTable {
    /// Render the rows without connecting a navigation target or a backend.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = MoonPalette::active(cx);
        let prepared = self.prepared.clone();
        let rows = self.rows.clone();
        let cols = self.cols.clone();
        let style = self.style.clone();
        let view = WeakEntity::new_invalid();
        let columns = window_columns(&cols, &self.state, cx);
        div().size_full().child(
            MoonDataTable::new("screener-layout", rows.len(), move |ix, _, _| {
                // An alert stands on the coin with the long name.
                let belled = prepared.entries[rows[ix].lead].row.coin == LONG_COIN;
                screener_row(&rows[ix], &prepared, &view, palette, &cols, &style, belled)
            })
            .columns(columns)
            .state(&self.state)
            .style(crate::design::table_style(palette)),
        )
    }
}

/// The smallest Screener window in the theme and locale the test installed.
pub(super) fn min_size(cx: &mut TestAppContext) -> gpui::Size<Pixels> {
    cx.update(|cx| min_window_size(cx))
}

/// Open the smallest supported Screener window, optionally with a column at a width the trader set,
/// which leaves one row in it.
pub(in crate::screener::table) fn open(
    cx: &mut TestAppContext,
    keys: &[&str],
    resized: Option<(&'static str, f32)>,
) -> VisualTestContext {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        );
    });
    assert!(crate::media::exchange_logos::exchange_logo(Brand::Binance).is_some());
    let cols = Rc::new(COLS.iter().filter(|col| keys.contains(&col.0)).collect());
    let prepared = Arc::new(Prepared::new((0..34).map(entry).collect(), "market", false));
    let ranks: Vec<_> = (0..34).map(Some).collect();
    let mut selection = prepared.select(
        &ranks,
        &CoinQuery::new(""),
        &[0.0; 34],
        "market",
        false,
        true,
    );
    if resized.is_some() {
        selection.rows.truncate(1);
    }
    let style = Rc::new(cx.update(|cx| RowStyle::new(cx, true)));
    let window_size = min_size(cx);
    let window = cx.open_window(window_size, move |_, cx| LayoutTable {
        state: cx.new(|_| {
            let mut state = MoonDataTableState::default();
            if let Some((key, width)) = resized {
                state.set_column_width(key, width);
            }
            state
        }),
        prepared,
        rows: Rc::new(selection.rows),
        cols,
        style,
    });
    VisualTestContext::from_window(window.into(), cx)
}

/// The retained state of the table drawn in the window [`open`] gave.
pub(in crate::screener::table) fn state(
    visual: &mut VisualTestContext,
) -> gpui::Entity<MoonDataTableState> {
    visual.update(|window, cx| {
        let table = window.root::<LayoutTable>().flatten().expect("the table");
        table.read(cx).state.clone()
    })
}

/// Flush the layout feedback from the table's viewport into its fitted columns.
pub(in crate::screener::table) fn draw(visual: &mut VisualTestContext) {
    for _ in 0..4 {
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
}

/// Look up a MoonUI selector generated from a row and column index.
pub(in crate::screener::table) fn bounds(
    visual: &mut VisualTestContext,
    selector: String,
) -> Bounds<Pixels> {
    let selector = Box::leak(selector.into_boxed_str());
    visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing bounds for {selector}"))
}

/// Bring the column's always-mounted header divider into view before asking for
/// a virtualized body element. Undo the applied scroll so different columns
/// can be compared in the same table coordinates, even at the end of the range.
pub(in crate::screener::table) fn column_bounds(
    visual: &mut VisualTestContext,
    key: &str,
    selector: String,
) -> Bounds<Pixels> {
    let table = state(visual);
    let scroll = visual.read(|cx| table.read(cx).horizontal_scroll_handle());
    let viewport = scroll.bounds();
    let divider = bounds(visual, format!("screener-layout:resize:{key}"));
    if divider.left() < viewport.left() || divider.right() > viewport.right() {
        let mut offset = scroll.offset();
        offset.x += viewport.center().x - divider.center().x;
        scroll.set_offset(offset);
        draw(visual);
    }
    let mut cell = bounds(visual, selector);
    cell.origin.x -= scroll.offset().x;
    cell
}

/// Allow half a pixel of layout rounding on each edge.
pub(in crate::screener::table) fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    let slop = px(0.5);
    inner.left() + slop >= outer.left()
        && inner.right() <= outer.right() + slop
        && inner.top() + slop >= outer.top()
        && inner.bottom() <= outer.bottom() + slop
}
