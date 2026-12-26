//! Synthetic equivalence tests and micro-benchmarks for asset row collection.

use super::super::tests::synthetic_servers;
use super::{TotalModeIndex, market_row_visible, market_rows};
use moon_core::config::TotalMode;
use moon_core::feed::AssetRow;
use std::hint::black_box;
use std::time::Instant;

/// Time ownership and default sorting of 200 visible holdings on each of 10 cores.
#[test]
#[ignore = "manual heavy-user timing probe"]
fn bench_goal_b_assets_revision() {
    let cores: Vec<_> = (1..=10)
        .map(|id| {
            (
                id,
                format!("CORE_A{id}"),
                (0..200)
                    .map(|i| {
                        let mut row = row(i);
                        row.value_usdt = ((i * 73) % 200) as f64;
                        row
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let start = Instant::now();
    for _ in 0..100 {
        let mut rows: Vec<_> = black_box(&cores)
            .iter()
            .flat_map(|(id, name, rows)| {
                market_rows(rows, false, 0.0).map(move |row| super::AssetEntry {
                    core: *id,
                    core_name: name.clone(),
                    value: row.value_usdt,
                    display_value: row.value_usdt,
                    free: None,
                    market_exists: true,
                    row,
                })
            })
            .collect();
        super::sort_by_value(&mut rows);
        black_box(rows);
    }
    println!(
        "goal_b_assets_collect_sort: {} ns/iter",
        start.elapsed().as_nanos() / 100
    );
}

/// Builds a complete made-up market row without a session or production data.
fn row(ix: usize) -> AssetRow {
    AssetRow {
        market: format!("COIN{ix}USDT"),
        coin: format!("COIN{ix}"),
        quote: "USDT".into(),
        listed: 1,
        qty: 1.0,
        qty_full: 1.0,
        price: 1.0,
        value_usdt: if ix.is_multiple_of(10) { 5.0 } else { 0.1 },
        min_lot_usd: 0.0,
        is_quote_asset: false,
        pos_size: 0.0,
        hedge: None,
        leverage: 0,
        pnl_usdt: 0.0,
        pnl_live: false,
    }
}

/// Visibility oracle written from the rule itself, branch by branch, on a cloned row.
///
/// A futures core lists positions only, at every threshold. A position is one with a nonzero
/// size; it clears the threshold at a non-positive threshold, when its size is unpriced
/// (non-finite), or when its notional reaches the lot (one USD when unknown). A spot core also
/// lists non-quote holdings at the threshold, and everything at a non-positive one.
fn reference_visible(row: &AssetRow, futures: bool, threshold: f64) -> bool {
    let row = row.clone();
    let min_lot = if row.min_lot_usd > 0.0 {
        row.min_lot_usd
    } else {
        1.0
    };
    let position = if row.pos_size == 0.0 {
        false
    } else if threshold <= 0.0 || !row.pos_size.is_finite() {
        true
    } else {
        // Within one rounding of the lot.
        row.pos_size.abs() * row.price >= min_lot - min_lot * 1e-9
    };
    if futures {
        position
    } else {
        threshold <= 0.0 || position || (!row.is_quote_asset && row.value_usdt >= threshold)
    }
}

/// Breakage: a coin-margined wallet listed in the table. The exchange repeats one coin wallet on
/// every contract of the coin, so a zero threshold put that wallet in the table once per contract
/// (`SOLUSD_PERP`, `SOLUSD_261225`, `SOLUSD_270326`); the wallets section is where it belongs.
#[test]
fn a_futures_core_lists_positions_only_even_at_a_zero_threshold() {
    let mut wallet = row(0);
    wallet.pos_size = 0.0;
    wallet.value_usdt = 420.0;
    let mut position = row(1);
    position.pos_size = 0.002;
    position.price = 44_000.0;
    position.min_lot_usd = 100.0;
    for threshold in [0.0, 1.0] {
        assert!(
            !market_row_visible(&wallet, true, threshold),
            "threshold {threshold}"
        );
    }
    // Below its lot it is still listed at a zero threshold, never above one.
    assert!(market_row_visible(&position, true, 0.0));
    assert!(!market_row_visible(&position, true, 1.0));
    // One 10$ contract at 4.63 comes back from coins as 9.999999999999998$: still its own lot.
    position.price = 4.63;
    position.pos_size = 10.0 / 4.63;
    position.min_lot_usd = 10.0;
    assert!(market_row_visible(&position, true, 1.0));
    // An inverse position the feed could not price stays listed.
    position.pos_size = f64::NAN;
    assert!(market_row_visible(&position, true, 1.0));
}

/// Changing inclusive lot/dust bounds or NaN handling would hide or add holdings and positions.
#[test]
fn asset_visibility_predicate_matches_clone_first_path() {
    for futures in [false, true] {
        for quote in [false, true] {
            for threshold in [-1.0, 0.0, 1.0, 5.0, f64::NAN] {
                for minimum in [-1.0, 0.0, 1.0, 5.0, f64::NAN] {
                    for position in [-5.0, 0.0, 0.5, 1.0, f64::NAN] {
                        for price in [-1.0, 0.0, 1.0, f64::INFINITY, f64::NAN] {
                            for value in [0.0, 0.5, 1.0, 5.0, f64::NAN] {
                                let mut row = row(0);
                                row.is_quote_asset = quote;
                                row.min_lot_usd = minimum;
                                row.pos_size = position;
                                row.price = price;
                                row.value_usdt = value;
                                assert_eq!(
                                    market_row_visible(&row, futures, threshold),
                                    reference_visible(&row, futures, threshold),
                                    "futures={futures}, threshold={threshold}, row={row:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    let rows: Vec<_> = (0..50).map(row).collect();
    for futures in [false, true] {
        for threshold in [0.0, 1.0, 5.0] {
            let expected: Vec<_> = rows
                .iter()
                .filter(|row| reference_visible(row, futures, threshold))
                .cloned()
                .collect();
            let actual: Vec<_> = market_rows(&rows, futures, threshold).collect();
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        }
    }
}

/// Measures market-row ownership for 200 synthetic cores with 50 rows each, 90 percent dust.
#[test]
#[ignore]
fn bench_assets_collect_200_cores_dust_heavy() {
    let cores: Vec<Vec<AssetRow>> = (0..200)
        .map(|core| (0..50).map(|ix| row(core * 50 + ix)).collect())
        .collect();
    let iterations = 1_000;
    let started = Instant::now();
    for _ in 0..iterations {
        let kept: Vec<_> = black_box(&cores)
            .iter()
            .flat_map(|rows| market_rows(rows, false, 1.0))
            .collect();
        assert_eq!(kept.len(), 1_000);
        black_box(kept);
    }
    println!(
        "bench_assets_collect_200_cores_dust_heavy: {} ns/iter",
        started.elapsed().as_nanos() / iterations
    );
}

/// Last-id insertion or skipping absent ids would change the configured contribution to totals.
#[test]
fn total_mode_index_agrees_with_core_total_mode() {
    let mut servers = synthetic_servers();
    for (ix, server) in servers.iter_mut().enumerate() {
        server.total_mode = TotalMode::ALL[ix % TotalMode::ALL.len()];
    }
    // Keep 200 configured entries while introducing duplicate ids with conflicting modes.
    servers[150].id = 1;
    servers[150].total_mode = TotalMode::Exclude;
    servers[199].id = 2;
    servers[199].total_mode = TotalMode::Separate;
    let modes = TotalModeIndex::new(&servers);
    for core in 0..=201 {
        assert_eq!(
            modes.get(core),
            moon_core::session::balances::core_total_mode(&servers, core),
            "core {core}"
        );
    }
    assert_eq!(modes.get(1), TotalMode::Auto);
    assert_eq!(modes.get(2), TotalMode::Exclude);
    assert_eq!(modes.get(151), TotalMode::Auto);
    assert_eq!(TotalModeIndex::new(&[]).get(1), TotalMode::Auto);
}

/// Measures mode preparation plus 200 lookups, including the per-rebuild construction cost.
#[test]
#[ignore]
fn bench_assets_per_core_modes_200() {
    let mut servers = synthetic_servers();
    for (ix, server) in servers.iter_mut().enumerate() {
        server.total_mode = TotalMode::ALL[ix % TotalMode::ALL.len()];
    }
    let iterations = 100_000;
    let started = Instant::now();
    for _ in 0..iterations {
        let modes = TotalModeIndex::new(black_box(&servers));
        let mut signature = 0u64;
        for core in 1..=200 {
            signature = signature
                .wrapping_mul(31)
                .wrapping_add(modes.get(black_box(core)) as u64);
        }
        black_box(signature);
    }
    println!(
        "bench_assets_per_core_modes_200: {} ns/iter",
        started.elapsed().as_nanos() / iterations
    );
}

/// The held quantity and the sale quantity must remain distinct even when all coins are locked.
#[test]
fn wallet_totals_do_not_become_the_sale_amount() {
    let _locale = crate::test_locale::force("en");
    for free in [3.0, 0.0] {
        let wallet = moon_core::feed::TransferAssetRow {
            currency: "COIN".into(),
            amount: free,
            total: 10.0,
            value_usdt: 10.0,
        };
        let holding = super::wallet_asset_row(&wallet, "USDT", false, "COINUSDT".into());
        assert_eq!(holding.qty, free);
        let entry = super::AssetEntry {
            core: 1,
            core_name: "test".into(),
            row: holding,
            value: 10.0,
            display_value: 10.0,
            free: Some(super::SpotAmount::Wallet(free)),
            market_exists: true,
        };
        assert_eq!(super::super::columns::row_qty(&entry), 10.0);
        assert_eq!(entry.free.map(super::SpotAmount::qty), Some(free));
        let mut data = moon_core::session::store::CoreData::new();
        data.transfer_assets.spot.push(wallet);
        data.transfer_assets.arrived_ms[0] = 1;
        assert_eq!(
            super::SpotAmount::Wallet(free).available(&data, "COINUSDT", "COIN"),
            free
        );
        assert_eq!(
            super::SpotAmount::Market(free).available(&data, "COINUSDT", "COIN"),
            0.0
        );
    }
    let mut position = row(1);
    position.pos_size = 5.0;
    position.hedge = Some((5.0, 0.0002));
    for limit in [false, true] {
        let question = super::super::table::close_question(Some(&position), "COIN", limit);
        assert!(
            question.contains("Long 5") && question.contains("Short 0.0002"),
            "{question}"
        );
        assert_eq!(question.contains("at market"), !limit, "{question}");
    }
}

/// A wallet draft cannot use yesterday's balance after the market starts reporting its own.
#[test]
fn a_wallet_sale_rechecks_the_market_and_the_answering_process() {
    use moon_core::feed::{FeedMsg, TransferAssetRow, TransferAssetsSnapshot, WalletKind};
    let mut data = moon_core::session::store::CoreData::new();
    let mut snapshot = TransferAssetsSnapshot {
        spot: vec![TransferAssetRow {
            currency: "COIN1".into(),
            amount: 10.0,
            total: 10.0,
            value_usdt: 10.0,
        }],
        arrived_ms: [1, 0, 0],
        ..Default::default()
    };
    let draft = super::SpotAmount::Wallet(10.0);
    let available =
        |data: &moon_core::session::store::CoreData| draft.available(data, "COIN1USDT", "COIN1");
    data.apply(FeedMsg::TransferAssets(snapshot.clone()));
    assert_eq!(available(&data), 10.0);
    let mut spot = row(1);
    spot.qty = 3.0;
    spot.qty_full = 10.0;
    data.assets.rows.push(spot);
    assert_eq!(available(&data), 3.0);
    data.assets.rows[0].pos_size = 2.0;
    assert_eq!(available(&data), 0.0);
    data.apply(FeedMsg::Status(moon_core::feed::ConnStatus::Disconnected));
    data.apply(FeedMsg::Status(moon_core::feed::ConnStatus::Ready));
    assert_eq!(data.assets.rows[0].pos_size, 2.0);
    data.assets.rows[0].pos_size = 0.0;
    data.assets.rows[0].qty = 10.0;
    assert_eq!(available(&data), 10.0);
    data.apply(FeedMsg::CoreProcessRestarted);
    assert_eq!(available(&data), 0.0);
    snapshot.arrived_ms = [0, 2, 0];
    data.apply(FeedMsg::TransferAssets(snapshot.clone()));
    assert_eq!(available(&data), 0.0);
    assert!(data.transfer_assets.wallet(WalletKind::Spot).is_empty());
    snapshot.spot[0].amount = 3.0;
    snapshot.arrived_ms[0] = 3;
    data.apply(FeedMsg::TransferAssets(snapshot.clone()));
    assert_eq!(available(&data), 3.0);
    snapshot.spot.clear();
    snapshot.arrived_ms[0] = 4;
    data.apply(FeedMsg::TransferAssets(snapshot));
    assert_eq!(data.transfer_assets.arrived_at(WalletKind::Spot), Some(4));
    assert_eq!(available(&data), 0.0);
}
