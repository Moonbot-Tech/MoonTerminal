//! Regression tests for Orders header and legacy sorting.

use std::collections::{HashMap, HashSet};

use moon_core::feed::OrderRow;

use super::{apply_main_lift, sort_entries};
use crate::panels::orders::{OrdCol, OrderEntry, OrdersViewState, prepare_entries};

/// Build one sortable order with only the fields relevant to these comparator tests varied later.
fn entry(core: u64, uid: u64, coin: &str, size: f64) -> OrderEntry {
    OrderEntry::new(
        core,
        format!("Core {core}").into(),
        std::sync::Arc::new(OrderRow {
            market: format!("{coin}USDT"),
            market_display: format!("{coin}USDT"),
            coin: coin.to_string(),
            quote: "USDT".to_string(),
            is_short: false,
            size,
            remaining_size: size,
            sl_on: false,
            ts_on: false,
            vstop_on: false,
            sl_fixed: false,
            ts_fixed_pct: None,
            vstop_fixed: false,
            vstop_level: 0.0,
            vstop_vol: 0.0,
            buy_price: 10.0,
            sell_price: 12.0,
            create_time_ms: uid as f64,
            sell_create_time_ms: 0.0,
            entry_fill_time_ms: 0.0,
            exit_close_time_ms: 0.0,
            price: 11.0,
            fill_pct: 100.0,
            strat: "EMA".to_string(),
            strat_name: String::new(),
            strat_id: 1,
            status: "BuyDone".to_string(),
            uid,
            target: uid.into(),
            emulator: false,
            job_is_done: false,
            pending: false,
            filled: true,
            stop_loss: None,
            trailing: None,
            take_profit: None,
            vstop: None,
            pending_cond: None,
            liq: None,
            panic_sell: false,
            immune_for_clicks: false,
            is_moon_shot: false,
            corridor_price_down: 0.0,
            corridor_price_up: 0.0,
            buy_trace: None,
            sell_trace: None,
        }),
    )
}

/// `orders/sort.rs:sort_entries` must apply both directions to the selected numeric column.
///
/// Mutation: ignore `ascending` for `OrdCol::Size`. The second assertion reddens and proves a
/// repeated Size-header click would leave the row order pointing opposite to its arrow.
#[test]
fn numeric_header_sort_follows_both_arrow_directions() {
    let overlays = HashMap::new();
    let mut view = OrdersViewState {
        header_sort: Some((OrdCol::Size, true)),
        ..OrdersViewState::default()
    };
    let mut rows = [entry(1, 1, "AAA", 2.0), entry(1, 2, "BBB", 1.0)];
    sort_entries(&mut rows, &view, &overlays);
    assert_eq!(
        rows.iter().map(|row| row.row.size).collect::<Vec<_>>(),
        vec![1.0, 2.0]
    );

    view.header_sort = Some((OrdCol::Size, false));
    sort_entries(&mut rows, &view, &overlays);
    assert_eq!(
        rows.iter().map(|row| row.row.size).collect::<Vec<_>>(),
        vec![2.0, 1.0]
    );
}

/// `orders/sort.rs:sort_entries` must compare the Token text shown in the cells.
///
/// Mutation: compare `market` instead of `coin`. Exchange-specific market syntax could reorder a
/// different token sequence than the visible column, and the asserted display-token order reddens.
#[test]
fn text_header_sort_uses_the_displayed_token() {
    let overlays = HashMap::new();
    let view = OrdersViewState {
        header_sort: Some((OrdCol::Token, true)),
        ..OrdersViewState::default()
    };
    let mut first = entry(1, 1, "ZED", 1.0);
    std::sync::Arc::make_mut(&mut first.row).market = "@1".to_string();
    let mut second = entry(1, 2, "ALPHA", 1.0);
    std::sync::Arc::make_mut(&mut second.row).market = "ZZZUSDT".to_string();
    let mut rows = [first, second];

    sort_entries(&mut rows, &view, &overlays);

    assert_eq!(
        rows.iter()
            .map(|row| row.row.coin.as_str())
            .collect::<Vec<_>>(),
        vec!["ALPHA", "ZED"]
    );
}

/// `orders/sort.rs:sort_entries` must keep dash-valued strategy names after real names both ways.
///
/// Mutation: reverse the whole `Option` comparison for descending. The unnamed row would rise to
/// the top under the down arrow, and the second assertion reddens.
#[test]
fn missing_header_values_stay_last_in_both_directions() {
    let overlays = HashMap::new();
    let mut named = entry(1, 1, "AAA", 1.0);
    std::sync::Arc::make_mut(&mut named.row).strat_name = "Trend".to_string();
    let unnamed = entry(1, 2, "BBB", 1.0);
    let mut rows = [unnamed, named];
    for ascending in [true, false] {
        let view = OrdersViewState {
            header_sort: Some((OrdCol::StratName, ascending)),
            ..OrdersViewState::default()
        };
        sort_entries(&mut rows, &view, &overlays);
        assert_eq!(rows[0].row.strat_name, "Trend");
        assert!(rows[1].row.strat_name.is_empty());
    }
}

/// `orders/sort.rs:sort_entries` must use the optimistic stop value the cell currently displays.
///
/// Mutation: compare only `OrderRow::sl_on`. The overlaid OFF row remains first instead of moving
/// after the baked OFF row, so the asserted uid order reddens while the table visibly says OFF/OFF.
#[test]
fn stop_sort_uses_the_optimistic_display_value() {
    let mut baked_on = entry(1, 1, "AAA", 1.0);
    std::sync::Arc::make_mut(&mut baked_on.row).sl_on = true;
    let baked_off = entry(1, 2, "BBB", 1.0);
    let mut overlays = HashMap::new();
    overlays.insert((1, 1, 0), (false, std::time::Instant::now()));
    let view = OrdersViewState {
        header_sort: Some((OrdCol::Sl, true)),
        ..OrdersViewState::default()
    };
    let mut rows = [baked_on, baked_off];

    sort_entries(&mut rows, &view, &overlays);

    assert_eq!(
        rows.iter().map(|row| row.row.uid).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

/// `orders/sort.rs:sort_entries` must break equal visible keys by stable identity, not input order.
///
/// Mutation: remove the `(core, uid)` fallback. Reversing the input below would survive the sort,
/// and rows with equal PnL would reshuffle whenever feeds rebuild the same visible table.
#[test]
fn equal_header_values_use_a_direction_independent_identity_tie() {
    let overlays = HashMap::new();
    let view = OrdersViewState {
        header_sort: Some((OrdCol::Size, false)),
        ..OrdersViewState::default()
    };
    let mut rows = [entry(2, 1, "BBB", 1.0), entry(1, 2, "AAA", 1.0)];

    sort_entries(&mut rows, &view, &overlays);

    assert_eq!(
        rows.iter().map(|row| row.core).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

/// `orders/sort.rs:sort_entries` must retain the old SellFirst/newest behavior without an override.
///
/// Mutation: route `header_sort = None` through a column comparator. The pending BUY would no
/// longer trail the executed SELL, changing every existing user's first-launch order.
#[test]
fn missing_header_override_keeps_the_legacy_default() {
    let overlays = HashMap::new();
    let executed = entry(1, 1, "AAA", 1.0);
    let mut pending = entry(1, 2, "BBB", 1.0);
    let pending_row = std::sync::Arc::make_mut(&mut pending.row);
    pending_row.status.clear();
    pending_row.filled = false;
    let mut rows = [pending, executed];

    sort_entries(&mut rows, &OrdersViewState::default(), &overlays);

    assert_eq!(
        rows.iter().map(|row| row.row.uid).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

/// `orders/sort.rs:apply_main_lift` must keep comparator order while a header sort is active,
/// and lift highlighted Main rows when it is not.
///
/// Mutation: drop the `header_sort.is_some()` gate. A PNL header sort would lift a Main row
/// out of comparator order, and the first assertion reddens.
/// Mutation: skip the Highlighted lift entirely. The default Main-on-top list would leave the
/// non-Main row first, and the last assertion reddens.
#[test]
fn explicit_header_sort_outranks_the_main_lift() {
    let highlighted = HashSet::from([(1u64, 2u64)]);
    let main_open = HashSet::from([(1u64, "BBBUSDT".to_string())]);
    // Comparator order: extreme PNL first (uid 1), highlighted Main row second (uid 2).
    let comparator_order = [entry(1, 1, "AAA", 10.0), entry(1, 2, "BBB", 1.0)];

    let view_header = OrdersViewState {
        header_sort: Some((OrdCol::Pnl, false)),
        ..OrdersViewState::default()
    };
    let mut with_header = comparator_order.clone();
    apply_main_lift(&mut with_header, &view_header, &highlighted, &main_open);
    assert_eq!(
        with_header
            .iter()
            .map(|row| row.row.uid)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );

    let mut without_header = comparator_order;
    apply_main_lift(
        &mut without_header,
        &OrdersViewState::default(),
        &highlighted,
        &main_open,
    );
    assert_eq!(
        without_header
            .iter()
            .map(|row| row.row.uid)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
}

/// Precomputed PnL keys must equal the original order-math calls for every comparator.
#[test]
fn precomputed_pnl_keys_match_order_math() {
    for mut row in [
        entry(1, 1, "AAA", 2.0),
        entry(2, 2, "BBB", 0.5),
        entry(3, 3, "CCC", 4.0),
    ] {
        {
            let inner = std::sync::Arc::make_mut(&mut row.row);
            inner.sell_price = 0.0;
            inner.status = "SellSet".into();
        }
        let pnl = moon_core::feed::order_math::order_pnl(&row.row);
        let pnl_pct = moon_core::feed::order_math::order_pnl_pct(&row.row);
        let pnl_tp = moon_core::feed::order_math::order_pnl_at_tp(&row.row);
        let rebuilt = OrderEntry::new(row.core, row.core_name.clone(), row.row.clone());
        assert_eq!(rebuilt.pnl, pnl);
        assert_eq!(rebuilt.pnl_pct, pnl_pct);
        assert_eq!(rebuilt.pnl_tp, pnl_tp);
    }
}

/// Swapping numeric keys between row IDs must invalidate the cached permutation.
#[test]
fn numeric_key_swap_does_not_reuse_a_colliding_permutation() {
    let view = OrdersViewState {
        kind: super::OrderKind::All,
        header_sort: Some((OrdCol::CurP, true)),
        ..OrdersViewState::default()
    };
    let priced = |uid, price| {
        let mut row = entry(1, uid, "AAA", 1.0);
        std::sync::Arc::make_mut(&mut row.row).price = price;
        row
    };
    let first = prepare_entries(
        vec![priced(1, 10.0), priced(2, 11.0)],
        &view,
        &HashMap::new(),
        &[],
        None,
    );
    let second = prepare_entries(
        vec![priced(1, 11.0), priced(2, 10.0)],
        &view,
        &HashMap::new(),
        &first.0,
        Some(first.3),
    );
    assert_eq!(
        second.0.iter().map(|row| row.row.uid).collect::<Vec<_>>(),
        vec![2, 1]
    );
}
