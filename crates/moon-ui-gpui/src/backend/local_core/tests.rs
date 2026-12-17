//! Which row is a core of this computer, and what is said before one is stopped.

use std::net::Ipv4Addr;

use moon_core::config::{Secret, ServerConfig, TransportVersion};
use moon_core::core_move::key_packet::ConnectionPacket;
use moon_core::feed::{ConnStatus, OrderRow};
use moon_core::local_core;
use moon_core::session::store::CoreData;

use super::{Exposure, Known, LocalAct, LocalCores, exposure};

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
        ts_fixed: false,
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
    let dir = std::env::temp_dir().join(format!("moon-local-core-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("moonterminal-core.json");
    std::fs::write(&marker, r#"{"port":5107}"#).unwrap();
    let mut cores = LocalCores::default();
    cores.keep(local_core::open(&dir).unwrap());
    assert!(cores.at("127.0.0.1", 5107).is_some());
    assert!(cores.at("localhost", 5107).is_some());
    assert!(cores.at("203.0.113.7", 5107).is_none());
    assert!(cores.at("127.0.0.1", 5000).is_none());

    // Moved to another port, it is the same core and no longer found at the old one.
    std::fs::write(&marker, r#"{"port":5108}"#).unwrap();
    cores.keep(local_core::open(&dir).unwrap());
    assert!(cores.at("127.0.0.1", 5107).is_none());
    assert!(cores.at("127.0.0.1", 5108).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An installed core in a folder of its own, listening at `port`.
fn installed(dir: &std::path::Path, port: u16) -> local_core::LocalCore {
    std::fs::create_dir_all(dir).unwrap();
    let marker = dir.join("moonterminal-core.json");
    std::fs::write(marker, format!(r#"{{"port":{port}}}"#)).unwrap();
    local_core::open(dir).unwrap()
}

/// Row `uid` with a key for `port` on this computer.
fn row(uid: u64, port: u16) -> ServerConfig {
    let key = ConnectionPacket::generate(Ipv4Addr::LOCALHOST, port, TransportVersion::V0);
    let mut row: ServerConfig =
        serde_json::from_value(serde_json::json!({"id": uid, "uid": uid})).unwrap();
    row.key = Secret::new(key.unwrap().export().unwrap());
    row
}

/// What is known of a core that held BTC.
fn btc() -> Known {
    Known {
        name: "Demo".into(),
        coins: vec!["BTC".into()],
        connected: true,
    }
}

/// A core two rows lead to is one core, left only by the last of them; a row that is switched off,
/// or that followed its core to another port, has left nothing.
#[test]
fn a_core_is_left_by_its_last_row() {
    let root = std::env::temp_dir().join(format!("moon-left-core-{}", std::process::id()));
    let ours = installed(&root.join("core-1"), 5111);
    let mut cores = LocalCores::default();
    cores.keep(ours.clone());
    cores.keep(installed(&root.join("core-2"), 5112));
    let left = |cores: &LocalCores, before: &[ServerConfig], now: &[ServerConfig]| {
        let left = cores.left(before, now).into_iter();
        left.map(|(core, rows)| (core.port(), rows[0].uid, rows.len()))
            .collect::<Vec<_>>()
    };
    let (first, second) = (row(7, 5111), row(8, 5111));
    let both = [first.clone(), second.clone()];
    assert!(left(&cores, &both, &both[1..]).is_empty());
    assert_eq!(left(&cores, &both, &[]), [(5111, 7, 2)]);
    // Deleted, or pointed at a server.
    assert_eq!(left(&cores, &both[..1], &[]), [(5111, 7, 1)]);
    let mut away = first.clone();
    away.endpoint_override = "203.0.113.7:5111".into();
    assert_eq!(left(&cores, &both[..1], &[away]), [(5111, 7, 1)]);
    let mut off = first.clone();
    off.active = false;
    assert!(left(&cores, &both[..1], &[off]).is_empty());

    // The core moves to a free port, and is recorded there before its row is.
    cores.keep(installed(&root.join("core-1"), 5113));
    assert!(left(&cores, &both[..1], &[row(7, 5113)]).is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

/// One thing at a time is done with a core, whichever row asks for it. A row that leaves it
/// meanwhile is heard once that has ended, and one the user has stopped himself is not told of.
#[test]
fn a_core_left_while_busy_is_heard_of_after() {
    let root = std::env::temp_dir().join(format!("moon-busy-core-{}", std::process::id()));
    let core = installed(&root.join("core-1"), 5111);
    let other = installed(&root.join("core-2"), 5112);
    let mut cores = LocalCores::default();
    assert!(cores.begin(&core, LocalAct::Stop));
    assert!(!cores.begin(&core, LocalAct::Start));
    assert_eq!(cores.busy(&core), Some(LocalAct::Stop));
    assert!(cores.begin(&other, LocalAct::Start));
    assert_eq!(cores.end(&core), None);

    assert!(cores.begin(&core, LocalAct::Restart));
    assert!(!cores.abandon(&core, btc()));
    assert_eq!(cores.busy(&core), Some(LocalAct::Restart));
    assert_eq!(cores.end(&core), Some(btc()));
    // Free now, and also while the terminal closes, which lets nothing else begin.
    cores.leaving = true;
    assert!(cores.abandon(&core, btc()));
    assert_eq!(cores.end(&core), Some(btc()));
    cores.put_down.insert(core.dir().to_owned());
    assert!(!cores.abandon(&core, btc()));
    assert_eq!(cores.busy(&core), None);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Of two rows the connected one knows what the core holds. A row that is switched off has no
/// session: what its core holds is not known, which is not the same as nothing.
#[test]
fn what_a_core_holds_is_known_from_a_connection() {
    let mut connected = CoreData::default();
    connected.status = ConnStatus::Ready;
    connected.orders = vec![order("BTC", 100.0, true)];
    let silent = CoreData::default();
    assert_eq!(Known::new("Demo", [&connected, &silent].into_iter()), btc());
    let off = Known::new("Demo", std::iter::empty());
    assert!(off.coins.is_empty() && !off.connected);
    // The connection was lost: the last that was seen, and that it may have changed.
    connected.status = ConnStatus::Disconnected;
    let lost = Known::new("Demo", std::iter::once(&connected));
    assert_eq!(
        (lost.coins, lost.connected),
        (vec!["BTC".to_owned()], false)
    );
}

/// One change of a core's start with the computer at a time: a move to a server reaches it twice,
/// and a second click on the card comes while the first prompt is up. Each would ask for the
/// administrator again. Its outcome is what is known after it, and a core deleted meanwhile keeps
/// none.
#[test]
fn a_start_with_the_computer_changes_once_at_a_time() {
    let dir = std::env::temp_dir().join(format!("moon-local-change-{}", std::process::id()));
    let core = installed(&dir, 5111);
    let mut cores = LocalCores::default();
    cores.keep(core.clone());
    cores.set_lives_on(&core, true);
    assert!(cores.begin_change(&core));
    assert!(!cores.begin_change(&core));
    cores.end_change(&core, Some(false));
    assert!(!cores.lives_on(&core));
    // Refused: what was known stays.
    assert!(cores.begin_change(&core));
    cores.end_change(&core, None);
    assert!(!cores.lives_on(&core));
    // Deleted while the prompt was up.
    assert!(cores.begin_change(&core));
    cores.forget(&core);
    cores.end_change(&core, Some(true));
    assert!(!cores.lives_on(&core));
    std::fs::remove_dir_all(&dir).unwrap();
}
