//! The Trades tab answers from what it holds: a stale list at once with its age, one read behind
//! it, one warm-up read per bot start, and never a list admitted under another grant.

use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;

use moon_core::config::ServerConfig;
use moon_core::config::telegram_access::TelegramChatAccess;
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::TradesDto;

use super::super::reads::{mini_trades, warm_trades};
use super::scale::ScaleHost;
use crate::{HostKind, TelegramState};

type Answer = Result<TradesDto, MiniAppApiError>;

/// One configured core; the fixture never starts its session.
fn server() -> ServerConfig {
    ServerConfig {
        id: 1,
        uid: 1,
        name: "CORE_A".into(),
        active: true,
        feed: Default::default(),
        key: moon_core::config::Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: "Synthetic".into(),
        market: "BTCUSDT".into(),
        color: [0, 0, 0],
        synthetic: true,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config: false,
        strat_slots: None,
        manual_strategy: None,
        trade: None,
        transport: None,
        workspace_membership: Default::default(),
        total_mode: Default::default(),
    }
}

/// Ask for the Trades tab as chat 7.
fn ask(host: &mut ScaleHost) -> Receiver<Answer> {
    let (reply, answer) = sync_channel(1);
    mini_trades(host, 7, reply);
    answer
}

/// Run the one read in flight and apply it on the owner.
fn finish_read(host: &mut ScaleHost) {
    let job = host.job.take().expect("a read in flight");
    job()(host);
}

/// Put the held list `age` into the past, as if it had been read then.
fn age_cache(host: &mut ScaleHost, age: Duration) {
    let cached = host.state.mini_trades_last.as_mut().expect("a held list");
    cached.at = cached.at.checked_sub(age).expect("clock");
    cached.read_at = cached.read_at.checked_sub(age).expect("clock");
}

/// Close one synthetic trade in the replica.
fn close_trade(conn: &rusqlite::Connection, id: i64) {
    conn.execute(
        "INSERT INTO orders_rep VALUES (?1,'CORE_A',?2,?2,'XALPHA',100,?3,1,100,1,0)",
        (id % 2 + 1, id, 1_700_000_000 + id),
    )
    .unwrap();
}

/// Row count and age of an answer that must already be there.
fn listed(answer: &Receiver<Answer>) -> (usize, u64) {
    let dto = answer
        .try_recv()
        .expect("answered at once")
        .expect("a list");
    (dto.trades.len(), dto.age_ms)
}

#[test]
fn trades_tab_answers_from_what_it_holds() {
    // The data root is one per process, so the fixture runs in a process of its own.
    const CHILD: &str = "MOON_TG_TRADES_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "mini_app::tests::trades::trades_tab_answers_from_what_it_holds",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("isolated Trades fixture process");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed"),
            "child failed: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let mut host = ScaleHost::with_servers(Vec::new(), None);
    let conn = rusqlite::Connection::open(moon_core::config::paths::reports_db_path()).unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER)").unwrap();
    close_trade(&conn, 1);
    let _permit = moon_core::db::report_recovery::prepare().expect("private replica lease");

    // Nothing is read before the cores are listed, or while the Mini App is off.
    warm_trades(&mut host);
    assert!(host.job.is_none());
    host.config.servers = vec![server()];
    host.config.telegram.mini_app_enabled = false;
    warm_trades(&mut host);
    assert!(host.job.is_none());

    // Then exactly once for this bot start, and the first opening is answered from it.
    host.config.telegram.mini_app_enabled = true;
    warm_trades(&mut host);
    finish_read(&mut host);
    warm_trades(&mut host);
    assert!(host.job.is_none(), "one warm-up read, not a loop");
    assert_eq!(listed(&ask(&mut host)).0, 1);
    assert!(host.job.is_none(), "a fresh list needs no read");

    // A list whose rows may have moved: answered at once with its age, one read behind it.
    close_trade(&conn, 2);
    age_cache(&mut host, Duration::from_secs(90));
    let (rows, age) = listed(&ask(&mut host));
    assert_eq!(rows, 1);
    assert!((90_000..100_000).contains(&age), "{age}");
    let read = host.job.take().expect("a read behind the stale answer");
    let (rows, age) = listed(&ask(&mut host));
    assert_eq!(rows, 1);
    assert!(age >= 90_000, "still the old list while the read runs");
    assert!(host.job.is_none(), "one read at a time");
    read()(&mut host);
    let (rows, age) = listed(&ask(&mut host));
    assert_eq!(rows, 2);
    assert!(age < 15_000, "the next poll gets the fresh rows: {age}");

    // A failed read behind the page takes nothing away: the list stays, older, and the next request
    // tries again. A page with no list of its own hears the failure.
    age_cache(&mut host, Duration::from_secs(90));
    conn.execute_batch("ALTER TABLE orders_rep RENAME COLUMN core_name TO core_label")
        .unwrap();
    for _ in 0..2 {
        let (rows, age) = listed(&ask(&mut host));
        assert_eq!(rows, 2);
        assert!(age >= 90_000, "a failure does not make the list younger");
        finish_read(&mut host);
    }
    let held = host.state.mini_trades_last.take();
    let waiting = ask(&mut host);
    assert!(waiting.try_recv().is_err(), "nothing to answer yet");
    finish_read(&mut host);
    assert!(matches!(
        waiting.try_recv().unwrap(),
        Err(MiniAppApiError::ReadFailed)
    ));
    host.state.mini_trades_last = held;
    conn.execute_batch("ALTER TABLE orders_rep RENAME COLUMN core_label TO core_name")
        .unwrap();

    // Another grant never gets the old list, neither fresh nor stale.
    for age in [Duration::ZERO, Duration::from_secs(90)] {
        host.config.telegram.owner_chat_id = Some(7);
        host.config.telegram.chat_access.clear();
        host.state = TelegramState::new(&host.config.telegram, HostKind::Station);
        let owner = ask(&mut host);
        finish_read(&mut host);
        assert_eq!(listed(&owner).0, 2);
        age_cache(&mut host, age);
        host.config.telegram.owner_chat_id = Some(8);
        host.config.telegram.chat_access = vec![TelegramChatAccess {
            chat_id: 7,
            core_uids: vec![1],
            ..Default::default()
        }];
        let viewer = ask(&mut host);
        assert!(viewer.try_recv().is_err(), "a list of the previous grant");
        assert!(host.state.mini_trades_last.is_none());
        finish_read(&mut host);
        assert_eq!(listed(&viewer).0, 1);
    }

    // A grant withdrawn while the read behind a stale answer runs: its rows are not kept.
    age_cache(&mut host, Duration::from_secs(90));
    assert_eq!(listed(&ask(&mut host)).0, 1);
    host.config.telegram.authorized_chat_ids.clear();
    finish_read(&mut host);
    assert!(host.state.mini_trades_last.is_none());
}
