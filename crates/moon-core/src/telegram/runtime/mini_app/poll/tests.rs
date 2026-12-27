//! Typed relay regressions for queue coalescing and response fanout.

use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex};

use crate::telegram::web::MiniAppApiError;

use super::{MiniAppPolls, PollKey};
use crate::telegram::init_data::{SignedInitData, SignedUser};
use crate::telegram::runtime::{Work, WorkSender};
use crate::telegram::web::MiniAppApiRequest;
use crate::telegram::web::dto::OrdersDto;

/// Build a bounded owner queue and record every causal wake without timing or live transport.
fn work_channel(capacity: usize) -> (WorkSender, Receiver<Work>, Receiver<()>) {
    let (tx, receiver) = sync_channel(capacity);
    let (wake, wakes) = std::sync::mpsc::channel();
    let sender = WorkSender {
        tx,
        waker: Arc::new(Mutex::new(Some(Arc::new(move || {
            wake.send(()).expect("wake receiver");
        })))),
    };
    (sender, receiver, wakes)
}

/// Synthetic verified identity; no transport or real account is involved.
fn identity() -> SignedInitData {
    SignedInitData {
        auth_date: 1,
        user: SignedUser {
            id: 7,
            first_name: "UNIT_01".into(),
            last_name: None,
            username: None,
            language_code: None,
        },
        chat: None,
        query_id: None,
    }
}

/// Build one Orders poll and its HTTP-side receiver.
fn orders(
    chat: i64,
) -> (
    MiniAppApiRequest,
    Receiver<Result<OrdersDto, MiniAppApiError>>,
) {
    let (reply, receiver) = sync_channel(1);
    (
        MiniAppApiRequest::Orders {
            identity: identity(),
            chat_id: chat,
            reply,
        },
        receiver,
    )
}

/// Respond to the only queued Orders read with an empty synthetic page.
fn answer_orders(work: Work) {
    let Work::MiniApp(MiniAppApiRequest::Orders { reply, .. }) = work else {
        panic!("expected one Orders Work item")
    };
    reply
        .send(Ok(OrdersDto {
            orders: Vec::new().into(),
            can_control: true,
        }))
        .expect("shared receiver");
}

/// Dropping duplicate Work items would return 503 to a burst; bypassing WorkSender loses its wake.
#[test]
fn identical_polls_share_one_work_item_and_fan_out_the_result() {
    let (tx, rx, wakes) = work_channel(64);
    let mut polls = MiniAppPolls::default();
    let mut waiters = Vec::new();
    for _ in 0..128 {
        let (request, receiver) = orders(7);
        polls.relay(&tx, request);
        waiters.push(receiver);
    }
    assert_eq!(polls.pending.len(), 1);
    let queued: Vec<_> = rx.try_iter().collect();
    assert_eq!(queued.len(), 1);
    assert_eq!(wakes.try_iter().count(), 1);
    answer_orders(queued.into_iter().next().expect("one read"));
    polls.drain();
    assert!(polls.pending.is_empty());
    for waiter in waiters {
        assert_eq!(
            waiter.try_recv().expect("shared answer"),
            Ok(OrdersDto {
                orders: Vec::new().into(),
                can_control: true,
            })
        );
    }
}

/// Another chat needs its own read and wake; rejected or coalesced reads must not emit a wake.
#[test]
fn distinct_charts_and_failed_admission_keep_their_own_lifecycle() {
    let (tx, rx, wakes) = work_channel(2);
    let mut polls = MiniAppPolls::default();
    let (first, _first_rx) = orders(7);
    let (second, _second_rx) = orders(8);
    polls.relay(&tx, first);
    polls.relay(&tx, second);
    assert_eq!(polls.pending.len(), 2);
    assert_eq!(wakes.try_iter().count(), 2);
    let (third, third_rx) = orders(9);
    polls.relay(&tx, third);
    assert!(third_rx.try_recv().is_err());
    assert_eq!(polls.pending.len(), 2);
    let (duplicate, _duplicate_rx) = orders(7);
    polls.relay(&tx, duplicate);
    assert_eq!(rx.try_iter().count(), 2);
    assert_eq!(polls.pending.len(), 2);
    assert_eq!(wakes.try_iter().count(), 0);
}

/// A new polling interval is a different chart read even on the same core and market.
#[test]
fn chart_arguments_are_part_of_the_poll_key() {
    let (reply, _rx) = sync_channel(1);
    let first = MiniAppApiRequest::CoinTicks {
        identity: identity(),
        chat_id: 7,
        core: 1,
        market: "XALPHAUSDT".into(),
        tf: crate::telegram::web::dto::CoinTfDto::M1,
        since_ms: Some(100),
        session_from_ms: None,
        reply,
    };
    let super::PollSplit::Poll((first_key, _, _)) = super::Poll::split(first) else {
        panic!("chart poll")
    };
    let (reply, _rx) = sync_channel(1);
    let second = MiniAppApiRequest::CoinTicks {
        identity: identity(),
        chat_id: 7,
        core: 1,
        market: "XALPHAUSDT".into(),
        tf: crate::telegram::web::dto::CoinTfDto::M1,
        since_ms: Some(101),
        session_from_ms: None,
        reply,
    };
    let super::PollSplit::Poll((second_key, _, _)) = super::Poll::split(second) else {
        panic!("chart poll")
    };
    assert_ne!(first_key, second_key);
    assert!(matches!(
        first_key,
        PollKey::CoinTicks {
            since_ms: Some(100),
            ..
        }
    ));
    // The session start is part of the read too: one poll's `session_usd` is not another's.
    let (reply, _rx) = sync_channel(1);
    let with_session = MiniAppApiRequest::CoinTicks {
        identity: identity(),
        chat_id: 7,
        core: 1,
        market: "XALPHAUSDT".into(),
        tf: crate::telegram::web::dto::CoinTfDto::M1,
        since_ms: Some(100),
        session_from_ms: Some(1_700_000_000_000),
        reply,
    };
    let super::PollSplit::Poll((session_key, _, _)) = super::Poll::split(with_session) else {
        panic!("chart poll")
    };
    assert_ne!(first_key, session_key);
}

/// Money commands must retain one Work item and owner wake each even when their arguments match.
#[test]
fn commands_are_never_coalesced() {
    let (tx, rx, wakes) = work_channel(4);
    let mut polls = MiniAppPolls::default();
    for _ in 0..2 {
        let (reply, _rx) = sync_channel(1);
        polls.relay(
            &tx,
            MiniAppApiRequest::CancelOrder {
                identity: identity(),
                chat_id: 7,
                core: 1,
                uid: 2,
                phase: "BuySet".into(),
                reply,
            },
        );
    }
    assert!(polls.pending.is_empty());
    assert_eq!(rx.try_iter().count(), 2);
    assert_eq!(wakes.try_iter().count(), 2);
}

/// An admitted write must split pre-write reads from later reads and wake for all three items.
#[test]
fn writes_split_identical_poll_generations() {
    let (tx, rx, wakes) = work_channel(4);
    let mut polls = MiniAppPolls::default();
    let (first, first_rx) = orders(7);
    polls.relay(&tx, first);
    let (reply, _command_rx) = sync_channel(1);
    polls.relay(
        &tx,
        MiniAppApiRequest::CancelOrder {
            identity: identity(),
            chat_id: 7,
            core: 1,
            uid: 2,
            phase: "BuySet".into(),
            reply,
        },
    );
    let (second, second_rx) = orders(7);
    polls.relay(&tx, second);
    assert_eq!(polls.pending.len(), 2);
    let queued: Vec<_> = rx.try_iter().collect();
    assert_eq!(queued.len(), 3);
    assert_eq!(wakes.try_iter().count(), 3);
    let mut queued = queued.into_iter();
    answer_orders(queued.next().expect("first read"));
    answer_orders(queued.last().expect("second read"));
    polls.drain();
    assert!(first_rx.try_recv().is_ok());
    assert!(second_rx.try_recv().is_ok());
}

/// A rejected write must neither wake the owner nor split a later poll from its existing read.
#[test]
fn failed_write_does_not_split_an_inflight_poll() {
    let (tx, rx, wakes) = work_channel(1);
    let mut polls = MiniAppPolls::default();
    let (first, first_rx) = orders(7);
    polls.relay(&tx, first);
    assert_eq!(wakes.try_iter().count(), 1);
    let (reply, _command_rx) = sync_channel(1);
    polls.relay(
        &tx,
        MiniAppApiRequest::CancelOrder {
            identity: identity(),
            chat_id: 7,
            core: 1,
            uid: 2,
            phase: "BuySet".into(),
            reply,
        },
    );
    let (second, second_rx) = orders(7);
    polls.relay(&tx, second);
    assert_eq!(polls.pending.len(), 1);
    let queued: Vec<_> = rx.try_iter().collect();
    assert_eq!(queued.len(), 1);
    assert_eq!(wakes.try_iter().count(), 0);
    answer_orders(queued.into_iter().next().expect("existing read"));
    polls.drain();
    assert!(first_rx.try_recv().is_ok());
    assert!(second_rx.try_recv().is_ok());
}

/// Pending replies must not sit behind the ordinary 50 ms owner-loop wait.
#[test]
fn pending_replies_cap_the_idle_wait() {
    let (tx, _rx, _wakes) = work_channel(1);
    let mut polls = MiniAppPolls::default();
    let base = std::time::Duration::from_millis(50);
    assert_eq!(polls.idle_interval(base), base);
    let (request, _receiver) = orders(7);
    polls.relay(&tx, request);
    assert_eq!(
        polls.idle_interval(base),
        std::time::Duration::from_millis(1)
    );
}

/// A Detects poll is a read: identical polls share one Work item and its answer, the switch is
/// part of the key, and it never splits the generation of another read the way a write does.
#[test]
fn detects_polls_coalesce_per_switch_without_splitting_other_reads() {
    use crate::telegram::web::dto::DetectsDto;
    let (tx, rx, _wakes) = work_channel(64);
    let mut polls = MiniAppPolls::default();
    let detects = |show: bool| {
        let (reply, receiver) = sync_channel(1);
        (
            MiniAppApiRequest::Detects {
                identity: identity(),
                chat_id: 7,
                show_add_to_chart: show,
                reply,
            },
            receiver,
        )
    };
    let (orders_first, _) = orders(7);
    polls.relay(&tx, orders_first);
    let (first, first_rx) = detects(false);
    let (second, second_rx) = detects(false);
    let (shown, _) = detects(true);
    polls.relay(&tx, first);
    polls.relay(&tx, second);
    polls.relay(&tx, shown);
    let (orders_again, _) = orders(7);
    polls.relay(&tx, orders_again);
    assert!(polls.pending.contains_key(&(
        0,
        PollKey::Detects {
            chat: 7,
            show_add_to_chart: false
        }
    )));
    assert_eq!(
        polls.pending.len(),
        3,
        "Orders once, Detects once per switch; the repeated Orders joined the first"
    );
    let queued: Vec<_> = rx.try_iter().collect();
    assert_eq!(queued.len(), 3);
    let answer = DetectsDto {
        run: "r".into(),
        now_ms: 5,
        detects: Vec::new(),
    };
    for work in queued {
        if let Work::MiniApp(MiniAppApiRequest::Detects {
            show_add_to_chart: false,
            reply,
            ..
        }) = work
        {
            reply.send(Ok(answer.clone())).expect("shared receiver");
        }
    }
    polls.drain();
    assert_eq!(first_rx.try_recv(), Ok(Ok(answer.clone())));
    assert_eq!(second_rx.try_recv(), Ok(Ok(answer)));
}

/// The chart's trading writes are never coalesced and each starts a new write generation, while
/// its market read and search keep their own Work item without splitting the polls around them.
///
/// Mutation: route a `ChartTrade` through a poll key, or let `ChartMarket` bump the generation.
/// Two taps then share one order's answer, or every market read splits the Orders polls in flight.
#[test]
fn chart_trades_are_never_coalesced_and_chart_reads_leave_the_generation_alone() {
    use crate::telegram::web::dto::ChartTradeDto;
    let (tx, rx, _wakes) = work_channel(64);
    let mut polls = MiniAppPolls::default();
    let trade = || {
        let (reply, _rx) = sync_channel(1);
        MiniAppApiRequest::ChartTrade {
            identity: identity(),
            chat_id: 7,
            intent: "tap-0001".into(),
            command: ChartTradeDto::Join {
                core: 1,
                market: "XALPHAUSDT".into(),
                short: false,
            },
            reply,
        }
    };
    polls.relay(&tx, trade());
    polls.relay(&tx, trade());
    assert_eq!(rx.try_iter().count(), 2, "each write is its own Work item");
    assert_eq!(polls.write_generation, 2);
    for _ in 0..2 {
        let (reply, _rx) = sync_channel(1);
        polls.relay(
            &tx,
            MiniAppApiRequest::ChartMarket {
                identity: identity(),
                chat_id: 7,
                core: 1,
                market: "XALPHAUSDT".into(),
                reply,
            },
        );
    }
    assert_eq!(
        rx.try_iter().count(),
        2,
        "each market read is its own Work item"
    );
    assert_eq!(
        polls.write_generation, 2,
        "a read starts no write generation"
    );
    // The tick chart's minute history and a live socket's admission are reads too: neither may
    // split the coalescing of the polls around it.
    let (reply, _rx) = sync_channel(1);
    polls.relay(
        &tx,
        MiniAppApiRequest::CoinHistory {
            identity: identity(),
            chat_id: 7,
            core: 1,
            market: "XALPHAUSDT".into(),
            page: None,
            reply,
        },
    );
    let (reply, _rx) = sync_channel(1);
    polls.relay(
        &tx,
        MiniAppApiRequest::LiveOpen {
            identity: identity(),
            chat_id: 7,
            core: 1,
            market: "XALPHAUSDT".into(),
            reply,
        },
    );
    assert_eq!(rx.try_iter().count(), 2, "each is its own Work item");
    assert_eq!(
        polls.write_generation, 2,
        "the history read and the live admission start no write generation"
    );
}

/// An intent read sent after a write reaches the owner after that write, in its own Work item,
/// even with an identical intent read already pending: the owner then has run the write before it
/// answers, so a lost answer is never reported `absent` while its order is still queued.
///
/// Mutation: coalesce `ChartIntent` like a poll. The second read then joins the first, which was
/// queued before the write, and answers from a ledger the write has not reached yet.
#[test]
fn an_intent_read_queues_behind_the_write_before_it() {
    use crate::telegram::web::dto::ChartTradeDto;
    let (tx, rx, _wakes) = work_channel(64);
    let mut polls = MiniAppPolls::default();
    let intent_read = || {
        let (reply, _rx) = sync_channel(1);
        MiniAppApiRequest::ChartIntent {
            identity: identity(),
            chat_id: 7,
            intent: "tap-0001".into(),
            reply,
        }
    };
    polls.relay(&tx, intent_read());
    let (reply, _rx) = sync_channel(1);
    polls.relay(
        &tx,
        MiniAppApiRequest::ChartTrade {
            identity: identity(),
            chat_id: 7,
            intent: "tap-0001".into(),
            command: ChartTradeDto::Join {
                core: 1,
                market: "XALPHAUSDT".into(),
                short: false,
            },
            reply,
        },
    );
    polls.relay(&tx, intent_read());
    let order: Vec<&str> = rx
        .try_iter()
        .map(|work| match work {
            Work::MiniApp(MiniAppApiRequest::ChartIntent { .. }) => "intent",
            Work::MiniApp(MiniAppApiRequest::ChartTrade { .. }) => "trade",
            _ => "other",
        })
        .collect();
    assert_eq!(order, ["intent", "trade", "intent"]);
    assert!(
        polls.pending.is_empty(),
        "no intent read waits in a coalescing group"
    );
}
