//! An order's end from the feed's event turn to the answer a later host gives, over the real
//! owner, `operation_get` and the journal on disk.

use std::path::PathBuf;

use moon_core::automation::order_trace::OrderFinal;
use moon_core::feed::{FeedMsg, OrderRow, OrderRows};
use moon_core::station_api::mcp::{EntryFill, OrderEnd, OrderEndKind};

use super::super::*;
use crate::mcp::Host;
use crate::mcp::auth::{Auth, Principal, tests::signed_in};

const CORE: u64 = 11;
const UID: u64 = 442_416_365_379_930_293;
const MARKET: &str = "0GUSDT";

/// One run of the program: its own cores, owner and queue over the journal at `path`.
struct Run {
    cores: SessionManager,
    cfg: AppConfig,
    shared: Arc<Shared>,
    owner: Owner,
    runtime: tokio::runtime::Runtime,
    _calls: mpsc::Receiver<crate::mcp::Call>,
}

impl Run {
    fn over(auth: Auth) -> Self {
        let cfg = AppConfig::headless(Vec::new());
        let mut cores = SessionManager::start(&cfg, 0.0, None, None);
        cores.store_mut().ensure(CORE);
        let (shared, _calls) =
            Shared::hosted(String::new(), auth, Default::default(), Host::station());
        Self {
            cores,
            cfg,
            shared,
            owner: Owner::default(),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .enable_time()
                .build()
                .unwrap(),
            _calls,
        }
    }

    fn incarnation(&self) -> u64 {
        self.cores
            .store()
            .core(CORE)
            .unwrap()
            .operation_incarnation()
    }

    fn tick(&mut self) {
        self.owner.tick(&self.cores, &self.cfg, &self.shared);
    }

    /// The operation as an applied `order_place` leaves it once its order was matched.
    fn place(&mut self, who: &Principal, retain: Duration) {
        let who = Arc::new(McpAccess {
            auth: self.shared.auth.clone(),
            who: who.clone(),
        });
        let mut follow = Follow::new(traced());
        follow.save(|order| who.audit_order("op", order));
        assert_eq!(follow.unsaved, None);
        self.owner.operations.insert(
            "op".into(),
            Operation {
                who,
                core: CORE,
                epoch: 0,
                incarnation: self.incarnation(),
                origin: None,
                action: Action::OrderCancel { uid: 1 },
                expected: json!({}),
                expires: Instant::now() + Duration::from_secs(60),
                retain_until: Instant::now() + retain,
                submitted: true,
                receipt: None,
                admission: None,
                result: json!({"status":"submitted"}),
                sent: Vec::new(),
                outcomes: BTreeMap::new(),
                trace: Some(Trace::Bound(follow)),
            },
        );
    }

    /// The feed's batch after the core ended the order: the order is in no snapshot, only its
    /// last turn and its final state are left.
    fn end(&mut self, last: OrderFinal) {
        let row = OrderRow {
            uid: last.uid,
            ..ended_row()
        };
        let core = self.cores.store_mut().core_mut(CORE).unwrap();
        core.apply(FeedMsg::Orders(OrderRows {
            captured_turns: vec![vec![row], Vec::new()],
            finals: vec![last],
            ..Vec::new().into()
        }));
    }

    fn ask(&mut self, who: &Principal) -> Result<Value> {
        let reply = self.owner.call(
            &self.cores,
            &self.cfg,
            &self.shared,
            &Caller::Mcp(who.clone()),
            "operation_get",
            json!({"operation_id":"op"}),
            &self.runtime.handle().clone(),
        )?;
        match reply {
            OwnerReply::ScopedValue { value, .. } => Ok(value),
            OwnerReply::ScopedRead { result, .. } => self.runtime.block_on(result).unwrap(),
            OwnerReply::Report(read) => self.runtime.block_on(read),
        }
    }
}

/// The order right after it was matched, before the core's clock was measured.
fn traced() -> TracedOrder {
    TracedOrder {
        market: MARKET.into(),
        short: false,
        uid: UID,
        entry_created_ms: Some(1_780_000_000_000),
        core_offset_secs: None,
        entry: None,
        end: None,
    }
}

/// The core's cancel of the whole 129, nothing bought.
fn cancelled() -> OrderFinal {
    OrderFinal {
        uid: UID,
        entry_created_ms: Some(1_780_000_000_000),
        entry: Some(EntryFill {
            ordered_quantity: Some(129.0),
            bought_quantity: 0.0,
            seen_ms: 1_780_000_060_000,
        }),
        end: OrderEnd {
            how: OrderEndKind::Cancelled,
            fill_resolved: true,
            seen_ms: 1_780_000_060_000,
        },
    }
}

fn ended_row() -> OrderRow {
    OrderRow {
        market: MARKET.into(),
        market_display: MARKET.into(),
        coin: "0G".into(),
        quote: "USDT".into(),
        is_short: false,
        size: 129.0,
        remaining_size: 129.0,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 0.058,
        sell_price: 0.0,
        create_time_ms: 1_780_000_000_000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 0.06,
        fill_pct: 0.0,
        strat: String::new(),
        strat_name: String::new(),
        strat_id: 0,
        status: "BuyCancel".into(),
        uid: UID,
        target: UID.into(),
        emulator: true,
        job_is_done: true,
        pending: false,
        filled: false,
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

/// A journal holding one placement of the signed-in client.
fn journal(scopes: &[Scope]) -> (PathBuf, Auth, Principal) {
    let path = std::env::temp_dir().join(format!("moon-follow-{}.json", auth::random().unwrap()));
    let (mut auth, who) = signed_in(path.clone(), scopes);
    auth.audit(AuditEntry {
        at_ms: 1,
        grant_id: who.grant_id.clone(),
        action: "order_place".into(),
        cores: vec![CORE],
        outcome: "submitted".into(),
        operation: "op".into(),
        client_name: String::new(),
        subject: None,
        changes: Vec::new(),
        changes_omitted: 0,
        strategies: 0,
        order: None,
    })
    .unwrap();
    (path, auth, who)
}

/// The reported case: placed, cancelled in the bot, asked again. The same call answers at once,
/// after the operation left memory and after the host restarted.
#[test]
fn a_cancel_is_answered_at_once_and_after_a_restart() {
    let (path, auth, who) = journal(&[Scope::Read, Scope::Trading]);
    let expect = |deal: &Value| {
        assert_eq!(deal["status"], "cancelled", "{deal}");
        assert_eq!(deal["bought_quantity"], 0.0);
        assert_eq!(deal["ordered_quantity"], 129.0);
        assert_eq!(deal["final_state_at_ms"], 1_780_000_060_000_i64);
        assert_eq!(deal["traced_order"]["uid"], UID.to_string());
        assert!(deal.get("final_state_not_recorded").is_none(), "{deal}");
    };
    let mut first = Run::over(auth);
    first.place(&who, Duration::from_secs(60));
    first.tick();
    let resting = first.ask(&who).unwrap();
    assert_eq!(resting["deal"]["status"], "unknown");
    first.end(cancelled());
    first.tick();
    expect(&first.ask(&who).unwrap()["deal"]);
    drop(first);

    let mut second = Run::over(Auth::open(path.clone()).unwrap());
    second.tick();
    let answer = second.ask(&who).unwrap();
    assert_eq!(answer["receipt_source"], "bounded_station_audit");
    expect(&answer["deal"]);
    let _ = std::fs::remove_file(path);
}

/// An order can outlive the operation's stay in memory: its end is still recorded.
#[test]
fn an_order_is_followed_past_its_operations_retention() {
    let (path, auth, who) = journal(&[Scope::Read, Scope::Trading]);
    let mut run = Run::over(auth);
    run.place(&who, Duration::ZERO);
    run.tick();
    assert!(run.owner.operations.is_empty());
    assert_eq!(run.owner.past.len(), 1);
    run.end(cancelled());
    run.tick();
    assert!(
        run.owner.past.is_empty(),
        "a recorded end needs no follower"
    );
    assert_eq!(run.ask(&who).unwrap()["deal"]["status"], "cancelled");
    let _ = std::fs::remove_file(path);
}

/// The host was down for the end: the journal's order is taken up again, and without the order or
/// its end the answer stays unknown. A client that lost the core reads nothing of it.
#[test]
fn a_missed_end_stays_unknown_and_private() {
    let (path, mut auth, who) = journal(&[Scope::Read, Scope::Trading]);
    auth.audit_order(
        "op",
        &TracedOrder {
            entry: Some(EntryFill {
                bought_quantity: 20.0,
                ..cancelled().entry.unwrap()
            }),
            ..traced()
        },
    )
    .unwrap();
    let mut run = Run::over(Auth::open(path.clone()).unwrap());
    run.tick();
    assert_eq!(run.owner.past.len(), 1);
    let deal = run.ask(&who).unwrap()["deal"].clone();
    assert_eq!(deal["status"], "unknown");
    assert_eq!(deal["last_seen"]["bought_quantity"], 20.0);

    let (narrowed, _) = signed_in(path.clone(), &[Scope::Trading]);
    *run.shared.auth.lock().unwrap() = narrowed;
    if let Ok(answer) = run.ask(&who) {
        assert!(answer.get("deal").is_none(), "{answer}");
        assert_eq!(answer["receipt_source"], "unavailable");
    }
    let _ = std::fs::remove_file(path);
}

/// A search costs nothing until the core's orders move, and a journal that failed is written
/// again when they do.
#[test]
fn a_follower_acts_only_when_the_orders_moved() {
    let (path, auth, _) = journal(&[Scope::Read]);
    let mut run = Run::over(auth);
    let mut follow = Follow::new(traced());
    run.end(cancelled());
    follow.advance(&run.cores, CORE, |_| Err(anyhow::anyhow!("disk full")));
    assert!(follow.order.end.is_some());
    assert!(follow.unsaved.as_ref().unwrap().contains("disk full"));
    assert!(!follow.settled());
    follow.advance(&run.cores, CORE, |_| panic!("nothing moved"));
    run.end(cancelled());
    follow.advance(&run.cores, CORE, |_| Ok(Kept::Saved));
    assert!(follow.settled());
    follow.advance(&run.cores, CORE, |_| panic!("settled"));

    // A reader's own journal is never written, and the end is still known and said so.
    let mut reader = Follow::new(traced());
    reader.advance(&run.cores, CORE, |_| Ok(Kept::ReadOnly));
    assert!(reader.order.end.is_some() && !reader.settled());
    assert!(reader.unsaved.as_ref().unwrap().contains("only read"));
    let _ = std::fs::remove_file(path);
}

/// While the core is not connected, an end under another UID is not ours, however well its entry
/// matches: our order may still rest, and a cancel recorded for it would make the client buy twice.
#[test]
fn an_end_under_another_uid_is_not_ours_while_the_core_is_away() {
    let (path, auth, who) = journal(&[Scope::Read, Scope::Trading]);
    let mut run = Run::over(auth);
    run.place(&who, Duration::from_secs(60));
    run.end(OrderFinal {
        uid: 12_332_212_519_224_877_588,
        ..cancelled()
    });
    run.tick();
    let deal = run.ask(&who).unwrap()["deal"].clone();
    assert_eq!(deal["status"], "unknown", "{deal}");
    assert_eq!(deal["traced_order"]["uid"], UID.to_string());
    let _ = std::fs::remove_file(path);
}

/// A recorded end is weighed against the report alone: the live list is not asked, so nothing
/// listed there, nor a core that is away, can stand in for an order that is over.
#[test]
fn a_recorded_end_is_not_looked_for_live() {
    use moon_core::automation::order_trace::Located;
    let (path, auth, _) = journal(&[Scope::Read]);
    let run = Run::over(auth);
    let ended = TracedOrder {
        end: Some(cancelled().end),
        ..traced()
    };
    assert!(run.cores.automation_order_locate(CORE, &traced()).is_err());
    assert_eq!(
        run.cores.automation_order_locate(CORE, &ended).unwrap(),
        Located::Missing
    );
    let _ = std::fs::remove_file(path);
}
