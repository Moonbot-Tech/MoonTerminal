//! The live push channel over a real loopback socket, with a scripted host behind it.
//!
//! The oracle is the channel's contract as the page relies on it: a print reaches the page once,
//! within about one read interval, and a socket is refused exactly where an HTTP route would be —
//! a launch that is not a credential, a chat no longer paired, a core or market the host refuses —
//! with a close code the page can act on. None of those values come from the code under test.

use std::collections::VecDeque;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use super::{
    CLIENT_SILENCE, Cursor, HELLO_TIMEOUT, LiveFeed, MAX_LIVE_SOCKETS, MAX_UNADMITTED, READ_EVERY,
    RENEW_EVERY,
};
use crate::config::Secret;
use crate::config::telegram_access::TelegramReportAccess;
use crate::telegram::web::dto::{ChartStateDto, LiveFrameDto};
use crate::telegram::web::tests::{
    BOT_TOKEN, PAIRED_USER, signed_at, stable_unix_now, with_forged_hash,
};
use crate::telegram::web::{
    MiniAppApiError, MiniAppApiRequest, MiniAppServer, MiniAppServerConfig,
};

/// One print in the wire shape: `[t_ms, price, qty, side]`.
fn print(t_ms: i64, price: f64) -> (i64, f64, f64, u8) {
    (t_ms, price, 1.0, 1)
}

/// A repeat of the cursor's millisecond is dropped, a second identical print in it is not and
/// brings that millisecond whole, a read with nothing new sends nothing, and a truncated read
/// sends everything.
///
/// Mutation: compare against the edge without counting matches — the second identical print is
/// lost; send the new twin without the millisecond's earlier prints — the page takes it for their
/// repeat and drops it; drop the `< since` filter or the edge — every read resends the boundary and
/// a quiet market sends a frame ten times a second.
#[test]
fn cursor_sends_each_print_once() {
    let mut cursor = Cursor::new(None);
    let first = cursor.take(vec![print(1, 1.0), print(2, 2.0), print(2, 2.5)], false);
    assert_eq!(first.len(), 3);
    assert_eq!(cursor.since(), Some(2));
    // The inclusive read repeats millisecond 2, which now also holds a second print equal to an
    // earlier one, and a new millisecond.
    let second = cursor.take(
        vec![print(2, 2.0), print(2, 2.5), print(2, 2.0), print(3, 3.0)],
        false,
    );
    // A new print at the cursor's millisecond brings that millisecond whole — the two sent
    // before, then the late twin — so the page, which drops repeats there one for one against
    // what it holds, keeps the twin.
    assert_eq!(
        second,
        vec![print(2, 2.0), print(2, 2.5), print(2, 2.0), print(3, 3.0)]
    );
    assert!(cursor.take(vec![print(3, 3.0)], false).is_empty());
    assert!(cursor.take(Vec::new(), false).is_empty());
    assert_eq!(
        cursor.take(vec![print(3, 3.0), print(4, 4.0)], true),
        vec![print(3, 3.0), print(4, 4.0)]
    );
    // The page's own cursor: its prints at that millisecond are not known, so they go again once.
    let mut resumed = Cursor::new(Some(4));
    assert_eq!(
        resumed.take(vec![print(3, 3.0), print(4, 4.0)], false),
        vec![print(4, 4.0)]
    );
}

/// A third inclusive read must not replay the first trade twice within the same millisecond.
#[test]
fn cursor_replaces_the_whole_edge_after_each_late_arrival() {
    let mut cursor = Cursor::new(None);
    let mut batch = Vec::new();
    for price in [10., 11., 12., 12.] {
        batch.push(print(5, price));
        assert_eq!(cursor.take(batch.clone(), false), batch);
        assert!(cursor.take(batch.clone(), false).is_empty());
    }
}

/// What the scripted host's feed hands out and what it was asked.
#[derive(Clone, Default)]
struct Script {
    /// Prints the next reads return, one batch per read, then nothing new.
    batches: Arc<Mutex<VecDeque<Vec<(i64, f64, f64, u8)>>>>,
    /// The cursor of every read, in order.
    asked: Arc<Mutex<Vec<Option<i64>>>>,
    /// The chat's grant is gone: every admission, renewals included, is refused `Rejected`.
    revoked: Arc<AtomicBool>,
    /// The chat was demoted: every market is admitted under a viewer's grant.
    demoted: Arc<AtomicBool>,
    /// The host is stalled: admissions are taken and never answered.
    stalled: Arc<AtomicBool>,
}

/// A market the scripted host admits under a viewer's grant; any other is the owner's.
const VIEWER_MARKET: &str = "VIEWUSDT";

/// A feed that repeats the inclusive cursor like the real host and returns the scripted prints.
struct ScriptFeed(Script);

impl LiveFeed for ScriptFeed {
    fn read(&mut self, since_ms: Option<i64>, _book: bool) -> LiveFrameDto {
        self.0.asked.lock().unwrap().push(since_ms);
        let ticks = self
            .0
            .batches
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default();
        LiveFrameDto {
            state: ChartStateDto::Live,
            now_ms: crate::util::now_unix_ms_i64(),
            last_tick_ms: ticks.last().map(|tick| tick.0),
            truncated: false,
            ticks,
            book: None,
        }
    }
}

/// A listener whose host admits every market but `GONEUSDT` with a feed over `script` — under a
/// viewer's grant for [`VIEWER_MARKET`] (or every market once `script.demoted`), else the
/// owner's — refuses everything once `script.revoked`, and answers nothing once `script.stalled`.
fn serve(script: &Script) -> MiniAppServer {
    let mut server = MiniAppServer::bind(MiniAppServerConfig {
        token: Secret::new(BOT_TOKEN),
        authorized_chat_ids: vec![PAIRED_USER],
    })
    .expect("loopback bind");
    let events = server.take_events().expect("event receiver");
    let script = script.clone();
    thread::spawn(move || {
        let mut unanswered = Vec::new();
        while let Ok(event) = events.recv() {
            if let MiniAppApiRequest::LiveOpen { market, reply, .. } = event {
                if script.stalled.load(Ordering::SeqCst) {
                    unanswered.push(reply);
                    continue;
                }
                let access = if market == VIEWER_MARKET || script.demoted.load(Ordering::SeqCst) {
                    TelegramReportAccess::Viewer(vec![7])
                } else {
                    TelegramReportAccess::Owner
                };
                let answer = if script.revoked.load(Ordering::SeqCst) {
                    Err(MiniAppApiError::Rejected)
                } else if market == "GONEUSDT" {
                    Err(MiniAppApiError::NotFound)
                } else {
                    let feed: Box<dyn LiveFeed> = Box::new(ScriptFeed(script.clone()));
                    Ok((feed, access))
                };
                let _ = reply.send(answer);
            }
        }
    });
    server
}

/// Open a socket to the listener's live route.
fn connect(port: u16) -> Result<WebSocket<TcpStream>, tungstenite::Error> {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("the listener accepts");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    tungstenite::client(format!("ws://127.0.0.1:{port}/api/live"), stream)
        .map(|(ws, _)| ws)
        .map_err(|error| match error {
            tungstenite::HandshakeError::Failure(error) => error,
            tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::ConnectionClosed,
        })
}

/// Send the page's first message.
fn hello(ws: &mut WebSocket<TcpStream>, init_data: &str, market: &str, since: Option<i64>) {
    let body = json!({"init_data": init_data, "core": 7, "market": market, "since_ms": since});
    ws.send(Message::text(body.to_string()))
        .expect("hello sent");
}

/// The next JSON frame, or the close code once the listener closes.
fn next(ws: &mut WebSocket<TcpStream>) -> Result<Value, u16> {
    loop {
        match ws.read() {
            Ok(Message::Text(text)) => {
                return Ok(serde_json::from_str(text.as_str()).expect("JSON frame"));
            }
            Ok(Message::Close(frame)) => {
                return Err(frame.map_or(1005, |frame| u16::from(frame.code)));
            }
            Ok(_) => {}
            Err(_) => return Err(1006),
        }
    }
}

/// The next frame that carries prints.
fn next_ticks(ws: &mut WebSocket<TcpStream>) -> Value {
    loop {
        let frame = next(ws).expect("a frame before any close");
        if frame["t"] == "ticks" && !frame["ticks"].as_array().unwrap().is_empty() {
            return frame;
        }
    }
}

/// An admitted socket gets `ready`, then each print once, from the page's cursor on, within about
/// one read interval of the host having it; a chat unpaired meanwhile is closed `4403`.
#[test]
fn admitted_socket_pushes_new_prints_once() {
    let script = Script::default();
    let mut server = serve(&script);
    let mut ws = connect(server.port()).expect("upgrade");
    hello(
        &mut ws,
        &signed_at(stable_unix_now()),
        "BTCUSDT",
        Some(1000),
    );
    assert_eq!(next(&mut ws).expect("ready")["t"], "ready");
    script
        .batches
        .lock()
        .unwrap()
        .push_back(vec![print(1000, 1.0), print(1001, 1.1)]);
    let first = next_ticks(&mut ws);
    assert_eq!(
        first["ticks"],
        json!([[1000, 1.0, 1.0, 1], [1001, 1.1, 1.0, 1]])
    );
    assert_eq!(script.asked.lock().unwrap().first(), Some(&Some(1000)));
    let pushed = Instant::now();
    script
        .batches
        .lock()
        .unwrap()
        .push_back(vec![print(1001, 1.1), print(1002, 1.2)]);
    let second = next_ticks(&mut ws);
    let latency = pushed.elapsed();
    assert_eq!(second["ticks"], json!([[1002, 1.2, 1.0, 1]]));
    assert!(
        latency < READ_EVERY * 4,
        "a print reached the page {latency:?} after the host had it"
    );
    assert!(script.asked.lock().unwrap().contains(&Some(1001)));
    server.update(Vec::new(), std::collections::BTreeMap::new());
    let closed = loop {
        if let Err(code) = next(&mut ws) {
            break code;
        }
    };
    assert_eq!(closed, 4403);
    server.stop();
}

/// A socket is refused where an HTTP route would refuse its request, each with its own code: a
/// forged launch `4401`, a malformed first message `4400`, a market the host refuses `4404`.
#[test]
fn socket_refusals_match_the_routes() {
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let fresh = signed_at(stable_unix_now());
    let mut forged = connect(port).expect("upgrade");
    hello(&mut forged, &with_forged_hash(&fresh), "BTCUSDT", None);
    assert_eq!(next(&mut forged), Err(4401));
    let mut stale = connect(port).expect("upgrade");
    hello(
        &mut stale,
        &signed_at(stable_unix_now() - 3601),
        "BTCUSDT",
        None,
    );
    assert_eq!(next(&mut stale), Err(4401));
    let mut unknown = connect(port).expect("upgrade");
    let body = json!({"init_data": fresh, "core": 7, "market": "BTCUSDT", "extra": 1});
    unknown.send(Message::text(body.to_string())).expect("sent");
    assert_eq!(next(&mut unknown), Err(4400));
    let mut gone = connect(port).expect("upgrade");
    hello(&mut gone, &fresh, "GONEUSDT", None);
    assert_eq!(next(&mut gone), Err(4404));
    server.stop();
}

/// At most [`MAX_LIVE_SOCKETS`] sockets at once: one more is refused at the upgrade, and a slot
/// freed by a page that left is taken by the next.
#[test]
fn socket_cap_refuses_and_frees() {
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let fresh = signed_at(stable_unix_now());
    let mut open: Vec<_> = (0..MAX_LIVE_SOCKETS)
        .map(|_| {
            let mut ws = connect(port).expect("upgrade under the cap");
            hello(&mut ws, &fresh, "BTCUSDT", None);
            assert_eq!(next(&mut ws).expect("ready")["t"], "ready");
            ws
        })
        .collect();
    match connect(port) {
        Err(tungstenite::Error::Http(response)) => assert_eq!(response.status().as_u16(), 503),
        other => panic!(
            "a socket over the cap must be refused, got {:?}",
            other.map(|_| ())
        ),
    }
    let mut leaving = open.pop().expect("an open socket");
    leaving.close(None).expect("close sent");
    let _ = next(&mut leaving);
    let deadline = Instant::now() + Duration::from_secs(3);
    let admitted = loop {
        if let Ok(ws) = connect(port) {
            break Some(ws);
        }
        assert!(
            Instant::now() < deadline,
            "the freed slot was never given back"
        );
        thread::sleep(Duration::from_millis(50));
    };
    assert!(admitted.is_some());
    server.stop();
}

/// Open a socket and have it admitted for `market`.
fn open_ready(port: u16, init_data: &str, market: &str) -> WebSocket<TcpStream> {
    let mut ws = connect(port).expect("upgrade under the cap");
    hello(&mut ws, init_data, market, None);
    assert_eq!(next(&mut ws).expect("ready")["t"], "ready");
    ws
}

/// Keep `sockets` answering pings for `span` and return each one's close code, `None` for a socket
/// still open at the end. An idle test socket that read nothing would be cut for client silence.
fn pump(sockets: &mut [WebSocket<TcpStream>], span: Duration) -> Vec<Option<u16>> {
    let mut closed = vec![None; sockets.len()];
    for ws in sockets.iter_mut() {
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_millis(10)))
            .expect("read timeout");
    }
    let until = Instant::now() + span;
    while Instant::now() < until {
        for (ws, closed) in sockets.iter_mut().zip(closed.iter_mut()) {
            if closed.is_some() {
                continue;
            }
            match ws.read() {
                Ok(Message::Close(frame)) => {
                    *closed = Some(frame.map_or(1005, |frame| u16::from(frame.code)));
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => *closed = Some(1006),
            }
        }
    }
    for ws in sockets.iter_mut() {
        let _ = ws.get_ref().set_read_timeout(Some(Duration::from_secs(5)));
    }
    closed
}

/// Viewers hold at most every slot but one: the next viewer is closed `1013` (busy, which the page
/// answers by staying on the poll and retrying on its backoff) while the owner is still admitted;
/// an owner socket that leaves frees its slot for the owner, never for a viewer past the share,
/// and a viewer that leaves frees a slot for the next viewer.
///
/// Mutation: claim the slot without the viewers' share (or count a viewer as the owner) — the
/// fourth viewer is admitted and the owner is refused at the upgrade, pushed back to the poll.
#[test]
fn viewers_leave_a_slot_for_the_owner() {
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let fresh = signed_at(stable_unix_now());
    let mut viewers: Vec<_> = (0..MAX_LIVE_SOCKETS - 1)
        .map(|_| open_ready(port, &fresh, VIEWER_MARKET))
        .collect();
    let mut extra = connect(port).expect("the upgrade does not know the role yet");
    hello(&mut extra, &fresh, VIEWER_MARKET, None);
    assert_eq!(
        next(&mut extra),
        Err(1013),
        "a viewer past the viewers' share must be refused as busy"
    );
    let owner = open_ready(port, &fresh, "BTCUSDT");
    match connect(port) {
        Err(tungstenite::Error::Http(response)) => assert_eq!(response.status().as_u16(), 503),
        other => panic!("every slot is held, got {:?}", other.map(|_| ())),
    }
    let mut owners = vec![owner];
    let mut leaving = owners.pop().expect("the owner socket");
    leaving.close(None).expect("close sent");
    let _ = next(&mut leaving);
    // The owner's slot is free again, but not for a viewer past the share.
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut again = loop {
        if let Ok(ws) = connect(port) {
            break ws;
        }
        assert!(
            Instant::now() < deadline,
            "the owner's slot never came back"
        );
        thread::sleep(Duration::from_millis(20));
    };
    hello(&mut again, &fresh, VIEWER_MARKET, None);
    assert_eq!(next(&mut again), Err(1013));
    owners.push(open_ready(port, &fresh, "BTCUSDT"));
    // A viewer leaving frees a viewer's slot.
    let mut gone = viewers.pop().expect("a viewer socket");
    gone.close(None).expect("close sent");
    let _ = next(&mut gone);
    let deadline = Instant::now() + Duration::from_secs(3);
    let admitted = loop {
        if let Ok(mut ws) = connect(port) {
            hello(&mut ws, &fresh, VIEWER_MARKET, None);
            if let Ok(frame) = next(&mut ws) {
                break frame;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the viewer's slot never came back"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(admitted["t"], "ready");
    server.stop();
}

/// A socket counts under the grant its renewal comes back with: the owner's socket demoted to a
/// viewer while the viewers' share is full is closed `1013` on its next renewal, which hands the
/// slot back for the owner; and a viewer whose grant is revoked mid-stream is closed `4403` and
/// gives its slot back.
///
/// Mutation: keep the role the socket was admitted under — the demoted socket keeps streaming as
/// a fourth viewer and the owner finds no slot; drop the slot only on a clean close — the revoked
/// viewers' slots stay held and the next viewers are refused.
#[test]
fn slots_follow_the_grant_on_renewal() {
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let fresh = signed_at(stable_unix_now());
    let mut sockets: Vec<_> = (0..MAX_LIVE_SOCKETS - 1)
        .map(|_| open_ready(port, &fresh, VIEWER_MARKET))
        .collect();
    sockets.push(open_ready(port, &fresh, "BTCUSDT"));
    script.demoted.store(true, Ordering::SeqCst);
    let closed = pump(&mut sockets, RENEW_EVERY * 3);
    assert_eq!(
        closed,
        vec![None, None, None, Some(1013)],
        "only the demoted socket, past the viewers' share, is closed"
    );
    script.demoted.store(false, Ordering::SeqCst);
    sockets.pop();
    let deadline = Instant::now() + Duration::from_secs(3);
    let owner = loop {
        if let Ok(mut ws) = connect(port) {
            hello(&mut ws, &fresh, "BTCUSDT", None);
            if let Ok(frame) = next(&mut ws) {
                assert_eq!(frame["t"], "ready");
                break ws;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the demoted socket's slot never came back"
        );
        thread::sleep(Duration::from_millis(20));
    };
    sockets.push(owner);
    script.revoked.store(true, Ordering::SeqCst);
    let closed = pump(&mut sockets, RENEW_EVERY * 3);
    assert_eq!(
        closed,
        vec![Some(4403); MAX_LIVE_SOCKETS],
        "a revoked grant drops every socket"
    );
    drop(sockets);
    script.revoked.store(false, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut reopened = Vec::new();
    while reopened.len() < MAX_LIVE_SOCKETS - 1 {
        assert!(
            Instant::now() < deadline,
            "the revoked sockets' slots never came back"
        );
        if let Ok(mut ws) = connect(port) {
            hello(&mut ws, &fresh, VIEWER_MARKET, None);
            if next(&mut ws).is_ok_and(|frame| frame["t"] == "ready") {
                reopened.push(ws);
                continue;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    server.stop();
}

/// While the host has not answered, at most [`MAX_LIVE_SOCKETS`] credentialed sockets wait for
/// it: the next is closed `1013` at once instead of holding a thread and a queued admission for
/// the whole reply timeout.
///
/// Mutation: drop the bound on admissions in flight — the extra socket waits out the host's reply
/// timeout (5 s) before it is closed, and every such socket is one more thread.
#[test]
fn admissions_in_flight_are_bounded() {
    let script = Script::default();
    script.stalled.store(true, Ordering::SeqCst);
    let mut server = serve(&script);
    let port = server.port();
    let fresh = signed_at(stable_unix_now());
    let mut waiting: Vec<_> = (0..MAX_LIVE_SOCKETS)
        .map(|_| {
            let mut ws = connect(port).expect("upgrade");
            hello(&mut ws, &fresh, "BTCUSDT", None);
            ws
        })
        .collect();
    // Every socket above has reached the host before the extra one asks.
    assert_eq!(
        pump(&mut waiting, Duration::from_millis(300)),
        vec![None; MAX_LIVE_SOCKETS],
        "the waiting sockets stay open while the host is silent"
    );
    let mut extra = connect(port).expect("no slot is held, so the upgrade passes");
    let asked = Instant::now();
    hello(&mut extra, &fresh, "BTCUSDT", None);
    assert_eq!(next(&mut extra), Err(1013));
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "the extra socket waited {:?} for a host that answers nobody",
        asked.elapsed()
    );
    server.stop();
}

/// A socket on a busy market — a frame every read, so the silence heartbeat never fires — stays
/// open past the client-silence limit: it is pinged on its own clock and the page's pongs count.
///
/// Mutation: send the ping only with the silence heartbeat. The page sends nothing after its
/// first message, so the socket is dropped at the limit and reconnects every minute.
#[test]
fn busy_socket_is_pinged_and_kept() {
    let script = Script::default();
    let mut server = serve(&script);
    let mut ws = connect(server.port()).expect("upgrade");
    hello(&mut ws, &signed_at(stable_unix_now()), "BTCUSDT", Some(0));
    assert_eq!(next(&mut ws).expect("ready")["t"], "ready");
    let reads = (CLIENT_SILENCE * 3).as_millis() / READ_EVERY.as_millis();
    {
        let mut batches = script.batches.lock().unwrap();
        for i in 0..reads as i64 {
            batches.push_back(vec![print(2000 + i, 2.0)]);
        }
    }
    let until = Instant::now() + CLIENT_SILENCE * 2;
    while Instant::now() < until {
        if let Err(code) = next(&mut ws) {
            panic!("a busy socket was closed ({code}) though its page answers every ping");
        }
    }
    server.stop();
}

/// A socket that never completes its first message — a frame trickling in a byte at a time, which
/// no read timeout ends — is cut on the first upgrade after the hello window, even while the
/// waiting pool has room and evicts nobody.
///
/// Mutation: drop the reaping of unadmitted sockets. The trickles then go on until the pool fills,
/// each holding a thread and a waiting place for as long as its frame lasts.
#[test]
fn trickling_sockets_are_cut_after_the_hello_window() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let stop = Arc::new(AtomicBool::new(false));
    let cut = Arc::new(AtomicUsize::new(0));
    let count = MAX_UNADMITTED - 1;
    let trickles: Vec<_> = (0..count)
        .map(|_| {
            let mut ws = connect(port).expect("upgrade");
            let (stop, cut) = (Arc::clone(&stop), Arc::clone(&cut));
            thread::spawn(move || {
                // A masked text frame announcing 16383 bytes, then its payload one byte at a time.
                let stream = ws.get_mut();
                let _ = stream.write_all(&[0x81, 0xFE, 0x3F, 0xFF, 1, 2, 3, 4]);
                while !stop.load(Ordering::SeqCst) {
                    if stream.write_all(b"x").is_err() {
                        cut.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            })
        })
        .collect();
    thread::sleep(HELLO_TIMEOUT + Duration::from_millis(200));
    // The next upgrade reaps; the page behind it is admitted as usual.
    let mut page = connect(port).expect("upgrade");
    hello(&mut page, &signed_at(stable_unix_now()), "BTCUSDT", None);
    assert_eq!(next(&mut page).expect("ready")["t"], "ready");
    let deadline = Instant::now() + Duration::from_secs(3);
    while cut.load(Ordering::SeqCst) < count && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        cut.load(Ordering::SeqCst),
        count,
        "every trickle past the hello window must be cut"
    );
    stop.store(true, Ordering::SeqCst);
    for trickle in trickles {
        let _ = trickle.join();
    }
    server.stop();
}

/// Sockets without a credential — fresh ones, re-opened as fast as they are cut — never keep the
/// page that has one off the channel: they take no admitted slot, and a full waiting pool makes
/// room for the newcomer.
///
/// Mutation: claim the slot at the upgrade (or refuse a newcomer while the waiting pool is full).
/// The anonymous sockets then hold every slot and the page is refused.
#[test]
fn anonymous_sockets_never_starve_the_page() {
    let script = Script::default();
    let mut server = serve(&script);
    let port = server.port();
    let anonymous: Vec<_> = (0..MAX_UNADMITTED + MAX_LIVE_SOCKETS)
        .map(|_| connect(port).expect("an upgrade is never refused for waiting sockets"))
        .collect();
    let mut page = connect(port).expect("upgrade");
    hello(&mut page, &signed_at(stable_unix_now()), "BTCUSDT", None);
    assert_eq!(
        next(&mut page).expect("ready while anonymous sockets wait")["t"],
        "ready"
    );
    drop(anonymous);
    server.stop();
}

/// What one socket costs the host to frame and send, per read, for a busy market: the cursor, the
/// JSON and the WebSocket frame of 50 new prints (a fast futures market's 100 ms), measured over
/// a loopback socket. Ignored: a measurement, not a check. Run with
/// `cargo test -p moon-core --target x86_64-pc-windows-msvc --release live_socket_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn live_socket_cost() {
    let script = Script::default();
    let mut server = serve(&script);
    let mut ws = connect(server.port()).expect("upgrade");
    hello(&mut ws, &signed_at(stable_unix_now()), "BTCUSDT", Some(0));
    assert_eq!(next(&mut ws).expect("ready")["t"], "ready");
    let mut cursor = Cursor::new(Some(0));
    let frames = 2000;
    let started = Instant::now();
    let mut t = 1;
    let mut bytes = 0usize;
    for _ in 0..frames {
        let batch: Vec<_> = (0..50)
            .map(|i| print(t + i, 100.0 + i as f64 * 0.01))
            .collect();
        t += 50;
        let mut frame = LiveFrameDto {
            state: ChartStateDto::Live,
            now_ms: t,
            last_tick_ms: Some(t),
            ticks: batch,
            ..LiveFrameDto::default()
        };
        frame.ticks = cursor.take(std::mem::take(&mut frame.ticks), false);
        let text = serde_json::to_string(&super::Tagged {
            t: "ticks",
            body: &frame,
        })
        .expect("JSON");
        bytes += text.len();
        ws.send(Message::text(text)).expect("frame sent");
    }
    let per_frame = started.elapsed() / frames;
    println!(
        "live socket framing: {per_frame:?} per 50-print frame, {} bytes each; at 10 frames/s that is {:.3} % of one core",
        bytes / frames as usize,
        per_frame.as_secs_f64() * 10.0 * 100.0
    );
    // The host read on a ring: `live_core_ticks` walks the whole retained ring under its view and
    // keeps the rows inside `[since, now]` (`replay.rs`, `LiveCapture::push`). The same walk over
    // the largest ring moonproto keeps (58 000 prints, Binance spot), for a 100 ms delta.
    let ring: Vec<(f64, f32, f32)> = (0..58_000)
        .map(|i| {
            (
                1_700_000_000_000.0 + i as f64 * 15.0,
                100.0 + (i % 50) as f32,
                1.0,
            )
        })
        .collect();
    let (from, to) = (ring[57_990].0 as i64, ring[57_999].0 as i64 + 100);
    let walks = 500;
    let walk_started = Instant::now();
    let mut kept = 0usize;
    for _ in 0..walks {
        let mut out = Vec::new();
        for &(time_ms, price, qty) in std::hint::black_box(&ring) {
            if !time_ms.is_finite()
                || !price.is_finite()
                || price <= 0.0
                || !(from..=to).contains(&(time_ms as i64))
            {
                continue;
            }
            out.push((time_ms, price, qty));
        }
        kept += out.len();
    }
    let per_walk = walk_started.elapsed() / walks;
    println!(
        "ring walk: {per_walk:?} per read of a 58 000-print ring ({} kept); at 10 reads/s that is {:.3} % of one core",
        kept / walks as usize,
        per_walk.as_secs_f64() * 10.0 * 100.0
    );
    server.stop();
}
