//! Which row is a core of this computer, and what is said before one is stopped.

use moon_core::feed::{ConnStatus, OrderRow};
use moon_core::local_core::LocalCore;
use moon_core::session::store::CoreData;

use super::{Exposure, LocalAct, LocalCores, exposure};

/// An order of `coin`, filled by `fill_pct` percent.
fn order(coin: &str, fill_pct: f32, filled: bool) -> OrderRow {
    OrderRow {
        market_display: coin.into(),
        coin: coin.into(),
        market: coin.into(),
        quote: "USDT".into(),
        is_short: false,
        size: 1.0,
        remaining_size: 1.0,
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
        create_time_ms: 1_000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 11.0,
        fill_pct,
        strat: "UNIT_01".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid: 1,
        target: 1u64.into(),
        emulator: false,
        job_is_done: false,
        pending: false,
        filled,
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
    }
}

/// A partly filled entry already holds a position; an order the core is done with holds nothing.
#[test]
fn a_question_names_positions_and_waiting_orders() {
    let done = OrderRow {
        job_is_done: true,
        ..order("DONE", 100.0, true)
    };
    let mut data = CoreData::default();
    data.status = ConnStatus::Ready;
    data.orders = vec![
        order("BTC", 100.0, true),
        order("ETH", 40.0, false),
        order("SOL", 0.0, false),
        done,
    ];
    assert_eq!(
        exposure(&data),
        Some(Exposure {
            positions: vec!["BTC".into(), "ETH".into()],
            orders: 1,
        })
    );
    // What a lost connection left behind is not what the core holds now.
    data.status = ConnStatus::Disconnected;
    assert_eq!(exposure(&data), None);
}

/// Only this computer's own address at an installed core's port is that core: the same port on a
/// server, or another program's port here, is somebody else's.
#[test]
fn a_row_is_local_by_its_address_and_port() {
    let dir = std::env::temp_dir().join("moon-local-core");
    let mut cores = LocalCores::default();
    cores.keep(LocalCore::fixture(dir.clone(), 5107));
    assert!(cores.at("127.0.0.1", 5107).is_some());
    assert!(cores.at("localhost", 5107).is_some());
    assert!(cores.at("203.0.113.7", 5107).is_none());
    assert!(cores.at("127.0.0.1", 5000).is_none());

    // Moved to another port, it is the same core and no longer found at the old one.
    cores.keep(LocalCore::fixture(dir, 5108));
    assert!(cores.at("127.0.0.1", 5107).is_none());
    assert!(cores.at("127.0.0.1", 5108).is_some());
    // Deleted by the wizard, by its port.
    cores.forget_port(5108);
    assert!(cores.at("127.0.0.1", 5108).is_none());
}

/// One thing at a time is done with a core, whichever row asks for it. Mutation: drop the busy
/// check and a second click starts a second administrator's prompt.
#[test]
fn one_thing_at_a_time_is_done_with_a_core() {
    let root = std::env::temp_dir().join("moon-busy-core");
    let core = LocalCore::fixture(root.join("core-1"), 5111);
    let other = LocalCore::fixture(root.join("core-2"), 5112);
    let mut cores = LocalCores::default();
    assert!(cores.begin(&core, LocalAct::Stop));
    assert!(!cores.begin(&core, LocalAct::Start));
    assert_eq!(cores.busy(&core), Some(LocalAct::Stop));
    assert!(cores.begin(&other, LocalAct::Start));
    cores.end(&core);
    assert_eq!(cores.busy(&core), None);
    assert!(cores.begin(&core, LocalAct::Restart));
}
