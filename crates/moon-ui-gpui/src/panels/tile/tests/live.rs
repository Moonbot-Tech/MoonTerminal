//! Real synthetic backend scopes must survive every live read, including zero and missing data.

use moon_core::config::presets::library::{Figure, Tile, TileView};
use moon_core::config::presets::sections::blocks::TableCores;
use moon_core::config::{TotalMode, WorkspaceMembership, WorkspaceMode};
use moon_core::db::QuoteCurrency;
use moon_core::feed::{AccountWallet, ConnStatus, CoreSysStatus, FeedMsg};

use super::super::live::{Live, Reading, resolve};
use super::super::{Gap, Number, Unit};
use crate::Backend;
use crate::test_support::fixtures;

/// Run through the tile's public resolver, including the workspace and block intersection.
fn read(b: &Backend, cores: TableCores, figure: Figure) -> Result<Live, Gap> {
    let tile = Tile {
        title: None,
        figure,
        view: TileView::Number,
        cores,
    };
    let Reading::Live(live) = resolve(b, "UNIT_01", &tile, 0)? else {
        panic!("live figure produced a Report request");
    };
    Ok(live)
}

/// Original scalar, preserving a typed gap instead of defaulting to zero.
fn number(b: &Backend, cores: TableCores, figure: Figure) -> Result<Number, Gap> {
    read(b, cores, figure).map(|live| live.number)
}

/// A partial count can be displayed only with an explicit numerator and denominator.
fn check_coverage(b: &Backend, figure: Figure, answered: usize, selected: usize) {
    let live = read(b, TableCores::All, figure).unwrap();
    assert_eq!((live.answered, live.selected), (answered, selected));
}

/// With real money on B, the empty intersection of A and the rail must not reach Assets' All.
#[test]
fn pinned_balance_never_falls_through_to_another_wallet() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::pinned_balance_never_falls_through_to_another_wallet"
        ),
        3,
        |backend, cx| {
            backend.update(cx, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                for (id, value) in [(1, 23.), (2, 400.), (3, 700.)] {
                    let core = b.session.store_mut().core_mut(id).unwrap();
                    core.assets.global.usd_rate_known = true;
                    core.assets.global.free_usdt = value;
                    core.assets.global.total_usdt = value * 2.;
                }
                let balance = |b: &Backend, selection| number(b, selection, Figure::FreeBalance);
                let all = balance(b, TableCores::All).unwrap();
                assert_eq!(
                    (all.value, all.unit),
                    (1123., Unit::Money(QuoteCurrency::usdt()))
                );
                check_coverage(b, Figure::FreeBalance, 3, 3);
                b.session
                    .store_mut()
                    .core_mut(3)
                    .unwrap()
                    .apply(FeedMsg::Status(ConnStatus::Disconnected));
                assert_eq!(balance(b, TableCores::All), Err(Gap::Stale));
                b.config.servers[2].total_mode = TotalMode::Exclude;
                assert_eq!(balance(b, TableCores::All).unwrap().value, 423.);
                check_coverage(b, Figure::FreeBalance, 2, 2);
                // A second core reading the same wallet also makes the sum complete.
                b.config.servers[2].total_mode = TotalMode::Auto;
                let account = moon_core::venue::merge_key(
                    Some(moon_core::venue::Venue {
                        brand: moon_core::venue::Brand::Binance,
                        kind: moon_core::venue::MarketKind::Futures,
                    }),
                    moon_core::account::AccountIdentity::from_auth("", "", 777),
                );
                for id in [2, 3] {
                    b.session.store_mut().core_mut(id).unwrap().assets.account = account.clone();
                }
                // Without a reported wallet, Assets chooses the larger computed reading.
                // Here that is the disconnected core and the total must remain unavailable.
                assert_eq!(balance(b, TableCores::All), Err(Gap::Stale));
                for id in [2, 3] {
                    let global = &mut b.session.store_mut().core_mut(id).unwrap().assets.global;
                    global.wallet = AccountWallet::SharedUsd {
                        free_usdt: global.free_usdt,
                        total_usdt: global.total_usdt,
                    };
                }
                assert_eq!(balance(b, TableCores::All).unwrap().value, 423.);
                check_coverage(b, Figure::FreeBalance, 2, 3);
                b.config.servers[1].workspace_membership = WorkspaceMembership::AutoOnly;
                b.config.servers[2].workspace_membership = WorkspaceMembership::AutoOnly;
                assert_eq!(balance(b, TableCores::All).unwrap().value, 23.);
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_01".into(), WorkspaceMode::AutoTrading);
                b.layout
                    .auto_workspace_core_by_group
                    .insert("UNIT_01".into(), 2);
                for figure in [
                    Figure::TotalBalance,
                    Figure::FreeBalance,
                    Figure::OpenOrders,
                    Figure::OpenPnl,
                    Figure::ConnectedCores,
                    Figure::ExchangePing,
                ] {
                    assert_eq!(
                        number(b, TableCores::Uids(vec![1]), figure),
                        Err(Gap::NoCore)
                    );
                }
                assert_eq!(balance(b, TableCores::All).unwrap().value, 400.);
                assert_eq!(
                    number(b, TableCores::Active, Figure::TotalBalance)
                        .unwrap()
                        .value,
                    800.
                );
                let global = &mut b.session.store_mut().core_mut(2).unwrap().assets.global;
                global.wallet = AccountWallet::Unknown;
                global.usd_rate_known = false;
                assert_eq!(balance(b, TableCores::All), Err(Gap::Unpriced));
                let core = b.session.store_mut().core_mut(2).unwrap();
                core.assets.global.usd_rate_known = true;
                core.assets.global.free_usdt = 0.;
                assert_eq!(balance(b, TableCores::All).unwrap().value, 0.);
                b.session.store_mut().core_mut(2).unwrap().assets_stale = true;
                assert_eq!(balance(b, TableCores::All), Err(Gap::Stale));
            });
        },
    );
}

/// Exclusions apply only to balance sums. A genuinely missing requested core still counts.
#[test]
fn owner_exclusions_do_not_make_complete_balance_tiles_partial() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::owner_exclusions_do_not_make_complete_balance_tiles_partial"
        ),
        3,
        |backend, app| {
            let _en = crate::test_locale::force("en");
            backend.update(app, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                for id in 1..=3 {
                    let wallet = &mut b.session.store_mut().core_mut(id).unwrap().assets.global;
                    wallet.usd_rate_known = true;
                    wallet.free_usdt = 10.;
                    wallet.total_usdt = 25.;
                }
                b.config.servers[1].total_mode = TotalMode::Exclude;
                let caption = |figure, cores, expected| {
                    let tile = Tile {
                        figure,
                        cores,
                        ..Default::default()
                    };
                    let reading = resolve(b, "UNIT_01", &tile, 0);
                    let Ok(Reading::Live(live)) = &reading else {
                        panic!("{reading:?}")
                    };
                    assert_eq!(live.number.value, expected);
                    super::super::labels::scope(b, "UNIT_01", &tile, &reading)
                };
                for (figure, amount) in [(Figure::FreeBalance, 20.), (Figure::TotalBalance, 50.)] {
                    assert_eq!(
                        caption(figure.clone(), TableCores::All, amount),
                        "All cores"
                    );
                    assert_eq!(
                        caption(figure.clone(), TableCores::Uids(vec![1, 2, 3]), amount),
                        "CORE_A, CORE_C"
                    );
                    assert_eq!(
                        caption(figure, TableCores::Uids(vec![1, 2, 3, 4]), amount),
                        "Data 2/3 · CORE_A, CORE_C"
                    );
                }
                assert_eq!(
                    caption(Figure::ConnectedCores, TableCores::Uids(vec![1, 2, 3]), 3.),
                    "CORE_A, CORE_B, CORE_C"
                );
                assert_eq!(
                    number(b, TableCores::Uids(vec![2]), Figure::FreeBalance),
                    Err(Gap::Excluded)
                );
            });
        },
    );
}

/// A missing order snapshot, a pending buy and a confirmed empty snapshot are distinct.
#[test]
fn order_count_and_pnl_use_real_rows_and_require_fresh_marks() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::order_count_and_pnl_use_real_rows_and_require_fresh_marks"
        ),
        2,
        |backend, cx| {
            backend.update(cx, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                let count = |b: &Backend| number(b, TableCores::All, Figure::OpenOrders);
                let pnl = |b: &Backend| number(b, TableCores::All, Figure::OpenPnl);
                assert_eq!(count(b), Err(Gap::Awaiting));
                for id in 1..=2 {
                    b.session
                        .store_mut()
                        .core_mut(id)
                        .unwrap()
                        .apply(FeedMsg::OrdersConfirmed);
                }
                assert_eq!(count(b).unwrap().value, 0.);
                assert_eq!(pnl(b), Err(Gap::NoOrders));
                let mut row = fixtures::order_row(0, &[]);
                let emulator = row.clone();
                row.emulator = false;
                row.price = 13.;
                let mut pending = row.clone();
                pending.filled = false;
                pending.fill_pct = 0.;
                pending.status = "BuySet".into();
                let mut short = row.clone();
                short.is_short = true;
                short.price = 14.;
                b.session.store_mut().core_mut(1).unwrap().orders = vec![row, emulator, pending];
                b.session.store_mut().core_mut(2).unwrap().orders = vec![short];
                assert_eq!(count(b).unwrap().value, 3.);
                let amount = pnl(b).unwrap();
                assert_eq!(amount.value, -1.);
                assert_eq!(amount.unit, Unit::Money(QuoteCurrency::usdt()));
                assert_eq!(
                    number(b, TableCores::Uids(vec![1]), Figure::OpenPnl)
                        .unwrap()
                        .value,
                    3.
                );
                b.session.store_mut().core_mut(2).unwrap().orders[0].quote = "BTC".into();
                assert_eq!(pnl(b), Err(Gap::Unpriced));
                b.session.store_mut().core_mut(1).unwrap().orders[0].price = f32::NAN;
                assert_eq!(
                    number(b, TableCores::Uids(vec![1]), Figure::OpenPnl),
                    Err(Gap::Unpriced)
                );
                b.session
                    .store_mut()
                    .core_mut(2)
                    .unwrap()
                    .apply(FeedMsg::Status(ConnStatus::Disconnected));
                assert_eq!(count(b).unwrap().value, 2.);
                check_coverage(b, Figure::OpenOrders, 1, 2);
                b.session.store_mut().core_mut(1).unwrap().orders[0].price = 13.;
                assert_eq!(pnl(b).unwrap().value, 3.);
                check_coverage(b, Figure::OpenPnl, 1, 2);
                b.session.store_mut().core_mut(1).unwrap().orders.clear();
                assert_eq!(
                    pnl(b),
                    Err(Gap::PartialOrders {
                        answered: 1,
                        selected: 2
                    })
                );
                b.session.store_mut().core_mut(1).unwrap().orders_confirmed = false;
                assert_eq!(count(b), Err(Gap::Awaiting));
            });
        },
    );
}

/// The Ready count includes a core with no ping, but a missing exchange measurement is not zero.
#[test]
fn ready_and_ping_ignore_stale_client_measurements() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::ready_and_ping_ignore_stale_client_measurements"
        ),
        2,
        |backend, cx| {
            backend.update(cx, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                let ping = |b: &Backend| number(b, TableCores::All, Figure::ExchangePing);
                let ready = |b: &Backend| number(b, TableCores::All, Figure::ConnectedCores);
                assert_eq!(ping(b), Err(Gap::NoPing));
                for (id, ms) in [(1, 35), (2, 65)] {
                    b.session
                        .store_mut()
                        .core_mut(id)
                        .unwrap()
                        .apply(FeedMsg::SysStatus(CoreSysStatus {
                            order_api_latency_ms: Some(ms),
                            ..Default::default()
                        }));
                }
                assert_eq!(ready(b).unwrap().value, 2.);
                assert_eq!(ping(b).unwrap().value, 50.);
                b.session
                    .store_mut()
                    .core_mut(2)
                    .unwrap()
                    .apply(FeedMsg::Status(ConnStatus::Disconnected));
                assert_eq!(ready(b).unwrap().value, 1.);
                assert_eq!(ping(b).unwrap().value, 35.);
                assert_eq!(
                    number(b, TableCores::Uids(vec![2]), Figure::ExchangePing),
                    Err(Gap::Offline)
                );
                b.session
                    .store_mut()
                    .core_mut(2)
                    .unwrap()
                    .apply(FeedMsg::Status(ConnStatus::Ready));
                assert_eq!(
                    number(b, TableCores::Uids(vec![2]), Figure::ExchangePing),
                    Err(Gap::NoPing)
                );
                assert_eq!(ping(b).unwrap().value, 35.);
                check_coverage(b, Figure::ExchangePing, 1, 2);
                check_coverage(b, Figure::ConnectedCores, 2, 2);
            });
        },
    );
}
